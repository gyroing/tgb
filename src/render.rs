//! High-clarity Octant (2x4) Terminal Renderer:
//! - Percentile auto-levels + 8x8 CLAHE local contrast
//! - 8x8 Bayer ordered dithering
//! - Morphological black-hat & top-hat stroke extraction with Otsu thresholding & coherent stroke filtering
//! - Despeckle pass + CIE-Lab k-means chroma quantization & lightness separation
//! - Standard Unicode 16.0 OCTANT_TABLE (all 256 masks, exact bit order)

#![allow(dead_code)]

use std::collections::VecDeque;

const WORK_SCALE: usize = 2;
const DITHER_AMP: f32 = 20.0;
const LINE_MIN_RESPONSE: f64 = 12.0;
const LIGHT_LINE_MIN_RESPONSE: f64 = 24.0;
const COLOR_CLUSTERS: usize = 10;
const MIN_LIGHTNESS_GAP: f32 = 28.0;

// ---------------------------------------------------------------------------
// Unicode 16.0 Octant LUT
// ---------------------------------------------------------------------------

const fn build_octant_lut() -> [u32; 256] {
    const SPECIAL_MASKS: [u8; 26] = [
        0x00, 0x01, 0x02, 0x03, 0x05, 0x0A, 0x0F,
        0x14, 0x28, 0x3F, 0x40, 0x50, 0x55,
        0x5A, 0x5F, 0x80, 0xA0, 0xA5, 0xAA,
        0xAF, 0xC0, 0xF0, 0xF5, 0xFA, 0xFC, 0xFF,
    ];
    let mut table = [0u32; 256];
    let mut mask = 0usize;
    while mask < 256 {
        table[mask] = match mask as u8 {
            0x00 => 0x0020, 0x01 => 0x1CEA8, 0x02 => 0x1CEAB, 0x03 => 0x1FB82,
            0x05 => 0x2598, 0x0A => 0x259D, 0x0F => 0x2580, 0x14 => 0x1FBE6,
            0x28 => 0x1FBE7, 0x3F => 0x1FB85, 0x40 => 0x1CEA3, 0x50 => 0x2596,
            0x55 => 0x258C, 0x5A => 0x259E, 0x5F => 0x259B, 0x80 => 0x1CEA0,
            0xA0 => 0x2597, 0xA5 => 0x259A, 0xAA => 0x2590, 0xAF => 0x259C,
            0xC0 => 0x2582, 0xF0 => 0x2584, 0xF5 => 0x2599, 0xFA => 0x259F,
            0xFC => 0x2586, 0xFF => 0x2588,
            _ => {
                let mut skipped = 0usize;
                let mut i = 0usize;
                while i < SPECIAL_MASKS.len() {
                    if SPECIAL_MASKS[i] < mask as u8 {
                        skipped += 1;
                    }
                    i += 1;
                }
                0x1CD00 + (mask - skipped) as u32
            }
        };
        mask += 1;
    }
    table
}

pub const OCTANT_TABLE: [u32; 256] = build_octant_lut();

#[inline]
pub fn mask_to_octant(mask: u8) -> u32 {
    OCTANT_TABLE[mask as usize]
}

// ---------------------------------------------------------------------------
// Pure-Rust Image / CV Primitives
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct GrayBuf {
    w: usize,
    h: usize,
    data: Vec<u8>,
}

impl GrayBuf {
    fn zeros(w: usize, h: usize) -> Self {
        Self { w, h, data: vec![0u8; w * h] }
    }
    #[inline]
    fn get(&self, x: usize, y: usize) -> u8 {
        self.data[y * self.w + x]
    }
    #[inline]
    fn set(&mut self, x: usize, y: usize, v: u8) {
        self.data[y * self.w + x] = v;
    }
}

fn rgba_to_rgb(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let n = (w * h).min(rgba.len() / 4);
    let mut rgb = vec![0u8; w * h * 3];
    for i in 0..n {
        let s = i * 4;
        let d = i * 3;
        rgb[d] = rgba[s];
        rgb[d + 1] = rgba[s + 1];
        rgb[d + 2] = rgba[s + 2];
    }
    rgb
}

fn resize_area_rgba_to_rgb(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    if sw == dw && sh == dh {
        return rgba_to_rgb(src, sw, sh);
    }
    let mut dst = vec![0u8; dw * dh * 3];
    let sx_scale = sw as f64 / dw as f64;
    let sy_scale = sh as f64 / dh as f64;

    for dy in 0..dh {
        let y0 = dy as f64 * sy_scale;
        let y1 = (dy + 1) as f64 * sy_scale;
        let iy0 = (y0.floor() as usize).min(sh - 1);
        let iy1 = (y1.ceil() as usize).min(sh);

        for dx in 0..dw {
            let x0 = dx as f64 * sx_scale;
            let x1 = (dx + 1) as f64 * sx_scale;
            let ix0 = (x0.floor() as usize).min(sw - 1);
            let ix1 = (x1.ceil() as usize).min(sw);

            let mut acc = [0.0f64; 3];
            let mut wsum = 0.0f64;

            for sy in iy0..iy1 {
                let wy = (y1.min((sy + 1) as f64) - y0.max(sy as f64)).max(0.0);
                if wy == 0.0 { continue; }
                let row = sy * sw;
                for sx in ix0..ix1 {
                    let wx = (x1.min((sx + 1) as f64) - x0.max(sx as f64)).max(0.0);
                    let w = wx * wy;
                    if w == 0.0 { continue; }
                    let idx = (row + sx) * 4;
                    if idx + 2 < src.len() {
                        acc[0] += src[idx] as f64 * w;
                        acc[1] += src[idx + 1] as f64 * w;
                        acc[2] += src[idx + 2] as f64 * w;
                        wsum += w;
                    }
                }
            }

            let out = (dy * dw + dx) * 3;
            if wsum > 0.0 {
                dst[out] = (acc[0] / wsum).round().clamp(0.0, 255.0) as u8;
                dst[out + 1] = (acc[1] / wsum).round().clamp(0.0, 255.0) as u8;
                dst[out + 2] = (acc[2] / wsum).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
}

fn resize_area_rgb(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    if sw == dw && sh == dh {
        return src.to_vec();
    }
    let mut dst = vec![0u8; dw * dh * 3];
    let sx_scale = sw as f64 / dw as f64;
    let sy_scale = sh as f64 / dh as f64;

    for dy in 0..dh {
        let y0 = dy as f64 * sy_scale;
        let y1 = (dy + 1) as f64 * sy_scale;
        let iy0 = (y0.floor() as usize).min(sh - 1);
        let iy1 = (y1.ceil() as usize).min(sh);

        for dx in 0..dw {
            let x0 = dx as f64 * sx_scale;
            let x1 = (dx + 1) as f64 * sx_scale;
            let ix0 = (x0.floor() as usize).min(sw - 1);
            let ix1 = (x1.ceil() as usize).min(sw);

            let mut acc = [0.0f64; 3];
            let mut wsum = 0.0f64;

            for sy in iy0..iy1 {
                let wy = (y1.min((sy + 1) as f64) - y0.max(sy as f64)).max(0.0);
                if wy == 0.0 { continue; }
                let row = sy * sw;
                for sx in ix0..ix1 {
                    let wx = (x1.min((sx + 1) as f64) - x0.max(sx as f64)).max(0.0);
                    let w = wx * wy;
                    if w == 0.0 { continue; }
                    let idx = (row + sx) * 3;
                    acc[0] += src[idx] as f64 * w;
                    acc[1] += src[idx + 1] as f64 * w;
                    acc[2] += src[idx + 2] as f64 * w;
                    wsum += w;
                }
            }

            let out = (dy * dw + dx) * 3;
            if wsum > 0.0 {
                dst[out] = (acc[0] / wsum).round().clamp(0.0, 255.0) as u8;
                dst[out + 1] = (acc[1] / wsum).round().clamp(0.0, 255.0) as u8;
                dst[out + 2] = (acc[2] / wsum).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
}

fn resize_area_gray(src: &GrayBuf, dw: usize, dh: usize) -> GrayBuf {
    if src.w == dw && src.h == dh {
        return src.clone();
    }
    let mut dst = GrayBuf::zeros(dw, dh);
    let sx_scale = src.w as f64 / dw as f64;
    let sy_scale = src.h as f64 / dh as f64;

    for dy in 0..dh {
        let y0 = dy as f64 * sy_scale;
        let y1 = (dy + 1) as f64 * sy_scale;
        let iy0 = (y0.floor() as usize).min(src.h - 1);
        let iy1 = (y1.ceil() as usize).min(src.h);

        for dx in 0..dw {
            let x0 = dx as f64 * sx_scale;
            let x1 = (dx + 1) as f64 * sx_scale;
            let ix0 = (x0.floor() as usize).min(src.w - 1);
            let ix1 = (x1.ceil() as usize).min(src.w);

            let mut acc = 0.0f64;
            let mut wsum = 0.0f64;

            for sy in iy0..iy1 {
                let wy = (y1.min((sy + 1) as f64) - y0.max(sy as f64)).max(0.0);
                if wy == 0.0 { continue; }
                let row = sy * src.w;
                for sx in ix0..ix1 {
                    let wx = (x1.min((sx + 1) as f64) - x0.max(sx as f64)).max(0.0);
                    let w = wx * wy;
                    acc += src.data[row + sx] as f64 * w;
                    wsum += w;
                }
            }

            if wsum > 0.0 {
                dst.set(dx, dy, (acc / wsum).round().clamp(0.0, 255.0) as u8);
            }
        }
    }
    dst
}

fn rgb_to_gray(rgb: &[u8], w: usize, h: usize) -> GrayBuf {
    let mut out = GrayBuf::zeros(w, h);
    for i in 0..w * h {
        let r = rgb[i * 3] as f32;
        let g = rgb[i * 3 + 1] as f32;
        let b = rgb[i * 3 + 2] as f32;
        out.data[i] = (0.299 * r + 0.587 * g + 0.114 * b).round().clamp(0.0, 255.0) as u8;
    }
    out
}

fn clahe_8x8(src: &GrayBuf, clip_limit: f32) -> GrayBuf {
    let tiles_x = 8usize;
    let tiles_y = 8usize;
    let w = src.w;
    let h = src.h;

    let mut cdfs = vec![[0u8; 256]; tiles_x * tiles_y];

    for ty in 0..tiles_y {
        let y0 = ty * h / tiles_y;
        let y1 = ((ty + 1) * h / tiles_y).max(y0 + 1).min(h);
        for tx in 0..tiles_x {
            let x0 = tx * w / tiles_x;
            let x1 = ((tx + 1) * w / tiles_x).max(x0 + 1).min(w);

            let mut hist = [0u32; 256];
            let area = ((x1 - x0) * (y1 - y0)) as u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    hist[src.get(x, y) as usize] += 1;
                }
            }

            let limit = ((clip_limit * area as f32 / 256.0).round() as u32).max(1);
            let mut excess = 0u32;
            for v in hist.iter_mut() {
                if *v > limit {
                    excess += *v - limit;
                    *v = limit;
                }
            }
            let redist = excess / 256;
            let rem = (excess % 256) as usize;
            for (i, v) in hist.iter_mut().enumerate() {
                *v += redist + if i < rem { 1 } else { 0 };
            }

            let mut acc = 0u32;
            let cdf = &mut cdfs[ty * tiles_x + tx];
            for i in 0..256 {
                acc += hist[i];
                cdf[i] = ((acc as f32 * 255.0) / area as f32).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    let mut dst = GrayBuf::zeros(w, h);
    for y in 0..h {
        let fy = (y as f32 + 0.5) * tiles_y as f32 / h as f32 - 0.5;
        let ty0 = (fy.floor() as isize).clamp(0, tiles_y as isize - 1) as usize;
        let ty1 = (ty0 + 1).min(tiles_y - 1);
        let wy = (fy - ty0 as f32).clamp(0.0, 1.0);

        for x in 0..w {
            let fx = (x as f32 + 0.5) * tiles_x as f32 / w as f32 - 0.5;
            let tx0 = (fx.floor() as isize).clamp(0, tiles_x as isize - 1) as usize;
            let tx1 = (tx0 + 1).min(tiles_x - 1);
            let wx = (fx - tx0 as f32).clamp(0.0, 1.0);

            let v = src.get(x, y) as usize;
            let c00 = cdfs[ty0 * tiles_x + tx0][v] as f32;
            let c10 = cdfs[ty0 * tiles_x + tx1][v] as f32;
            let c01 = cdfs[ty1 * tiles_x + tx0][v] as f32;
            let c11 = cdfs[ty1 * tiles_x + tx1][v] as f32;

            let top = c00 * (1.0 - wx) + c10 * wx;
            let bot = c01 * (1.0 - wx) + c11 * wx;
            dst.set(x, y, (top * (1.0 - wy) + bot * wy).round().clamp(0.0, 255.0) as u8);
        }
    }
    dst
}

#[inline]
fn reflect101(i: isize, len: usize) -> usize {
    if len <= 1 { return 0; }
    let mut idx = i;
    let n = len as isize;
    while idx < 0 || idx >= n {
        if idx < 0 { idx = -idx; }
        if idx >= n { idx = 2 * n - 2 - idx; }
    }
    idx as usize
}

fn gaussian_blur(src: &GrayBuf, sigma: f64) -> GrayBuf {
    let radius = ((sigma * 3.0).ceil() as isize).max(1);
    let ksize = (radius * 2 + 1) as usize;
    let mut kernel = vec![0.0f32; ksize];
    let mut sum = 0.0f32;
    let denom = 2.0 * sigma * sigma;
    for i in -radius..=radius {
        let v = (-(i * i) as f64 / denom).exp() as f32;
        kernel[(i + radius) as usize] = v;
        sum += v;
    }
    for v in kernel.iter_mut() { *v /= sum; }

    let mut tmp = vec![0.0f32; src.w * src.h];
    for y in 0..src.h {
        let row = y * src.w;
        for x in 0..src.w {
            let mut acc = 0.0f32;
            for k in -radius..=radius {
                let sx = reflect101(x as isize + k, src.w);
                acc += src.data[row + sx] as f32 * kernel[(k + radius) as usize];
            }
            tmp[row + x] = acc;
        }
    }

    let mut dst = GrayBuf::zeros(src.w, src.h);
    for y in 0..src.h {
        for x in 0..src.w {
            let mut acc = 0.0f32;
            for k in -radius..=radius {
                let sy = reflect101(y as isize + k, src.h);
                acc += tmp[sy * src.w + x] * kernel[(k + radius) as usize];
            }
            dst.set(x, y, acc.round().clamp(0.0, 255.0) as u8);
        }
    }
    dst
}

fn morph_cross_3x3(src: &GrayBuf, dilate: bool) -> GrayBuf {
    let mut dst = GrayBuf::zeros(src.w, src.h);
    let offsets: [(isize, isize); 5] = [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)];
    for y in 0..src.h {
        for x in 0..src.w {
            let mut best = if dilate { 0u8 } else { 255u8 };
            for &(dx, dy) in &offsets {
                let nx = x as isize + dx;
                let ny = y as isize + dy;
                if nx >= 0 && nx < src.w as isize && ny >= 0 && ny < src.h as isize {
                    let v = src.get(nx as usize, ny as usize);
                    best = if dilate { best.max(v) } else { best.min(v) };
                }
            }
            dst.set(x, y, best);
        }
    }
    dst
}

fn morph_blackhat_3x3(src: &GrayBuf) -> GrayBuf {
    let closed = morph_cross_3x3(&morph_cross_3x3(src, true), false);
    let mut out = GrayBuf::zeros(src.w, src.h);
    for i in 0..src.data.len() {
        out.data[i] = closed.data[i].saturating_sub(src.data[i]);
    }
    out
}

fn morph_tophat_3x3(src: &GrayBuf) -> GrayBuf {
    let opened = morph_cross_3x3(&morph_cross_3x3(src, false), true);
    let mut out = GrayBuf::zeros(src.w, src.h);
    for i in 0..src.data.len() {
        out.data[i] = src.data[i].saturating_sub(opened.data[i]);
    }
    out
}

fn otsu_threshold(src: &GrayBuf) -> f64 {
    let mut hist = [0u64; 256];
    for &b in &src.data { hist[b as usize] += 1; }
    let total = src.data.len() as f64;
    if total == 0.0 { return 0.0; }

    let mut sum_all = 0.0f64;
    for (i, &c) in hist.iter().enumerate() {
        sum_all += i as f64 * c as f64;
    }

    let mut w_b = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut max_var = -1.0f64;
    let mut best_t = 0usize;

    for t in 0..256 {
        w_b += hist[t] as f64;
        if w_b == 0.0 { continue; }
        let w_f = total - w_b;
        if w_f == 0.0 { break; }
        sum_b += t as f64 * hist[t] as f64;
        let m_b = sum_b / w_b;
        let m_f = (sum_all - sum_b) / w_f;
        let var = w_b * w_f * (m_b - m_f) * (m_b - m_f);
        if var > max_var {
            max_var = var;
            best_t = t;
        }
    }
    best_t as f64
}

fn threshold_binary(src: &GrayBuf, thresh: f64) -> GrayBuf {
    let t = thresh.floor() as u8;
    let mut out = GrayBuf::zeros(src.w, src.h);
    for i in 0..src.data.len() {
        if src.data[i] > t { out.data[i] = 255; }
    }
    out
}

fn keep_coherent_strokes(mask: &GrayBuf, min_area: i32, min_span: i32) -> Vec<bool> {
    let w = mask.w;
    let h = mask.h;
    let mut visited = vec![false; w * h];
    let mut out = vec![false; w * h];
    let mut queue = VecDeque::new();
    let mut comp = Vec::new();

    for y in 0..h {
        for x in 0..w {
            let start = y * w + x;
            if mask.data[start] == 0 || visited[start] { continue; }

            visited[start] = true;
            queue.clear();
            comp.clear();
            queue.push_back((x, y));

            let (mut min_x, mut max_x) = (x, x);
            let (mut min_y, mut max_y) = (y, y);

            while let Some((cx, cy)) = queue.pop_front() {
                comp.push(cy * w + cx);
                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);

                let y0 = cy.saturating_sub(1);
                let y1 = (cy + 1).min(h - 1);
                let x0 = cx.saturating_sub(1);
                let x1 = (cx + 1).min(w - 1);

                for ny in y0..=y1 {
                    for nx in x0..=x1 {
                        let ni = ny * w + nx;
                        if mask.data[ni] != 0 && !visited[ni] {
                            visited[ni] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }

            let area = comp.len() as i32;
            let bw = (max_x - min_x + 1) as i32;
            let bh = (max_y - min_y + 1) as i32;
            if area >= min_area && bw.max(bh) >= min_span {
                for &idx in &comp {
                    out[idx] = true;
                }
            }
        }
    }
    out
}

fn percentile_u8(bytes: &[u8], p: f64) -> u8 {
    let mut hist = [0usize; 256];
    for &b in bytes { hist[b as usize] += 1; }
    let target = ((bytes.len() as f64) * p / 100.0).ceil() as usize;
    let mut acc = 0usize;
    for (v, &c) in hist.iter().enumerate() {
        acc += c;
        if acc >= target.max(1) { return v as u8; }
    }
    255
}

const fn bayer8() -> [[u8; 8]; 8] {
    let mut m = [[0u8; 8]; 8];
    let mut size = 1usize;
    while size < 8 {
        let mut y = 0usize;
        while y < size {
            let mut x = 0usize;
            while x < size {
                let v = m[y][x];
                m[y][x] = 4 * v;
                m[y][x + size] = 4 * v + 2;
                m[y + size][x] = 4 * v + 3;
                m[y + size][x + size] = 4 * v + 1;
                x += 1;
            }
            y += 1;
        }
        size *= 2;
    }
    m
}

const BAYER8: [[u8; 8]; 8] = bayer8();

fn process_work_frame(
    work_rgb: &[u8],
    work_w: usize,
    work_h: usize,
    output_width: usize,
    output_height: usize,
    want_color: bool,
) -> (Vec<u8>, Vec<u8>) {
    let gray = rgb_to_gray(work_rgb, work_w, work_h);

    let lo = percentile_u8(&gray.data, 1.0) as i32;
    let p99 = percentile_u8(&gray.data, 99.0) as i32;
    let hi = p99.max(lo + 32);

    let flat = p99 - lo < 8;
    let leveled = GrayBuf {
        w: work_w,
        h: work_h,
        data: if flat {
            gray.data.clone()
        } else {
            gray.data
                .iter()
                .map(|&v| (((v as i32 - lo) * 255) / (hi - lo)).clamp(0, 255) as u8)
                .collect()
        },
    };

    let tone = clahe_8x8(&leveled, 2.0);
    let small = resize_area_gray(&tone, output_width, output_height);

    let rgb_out = if want_color {
        resize_area_rgb(work_rgb, work_w, work_h, output_width, output_height)
    } else {
        Vec::new()
    };

    let mut bits = vec![0u8; output_width * output_height];
    for y in 0..output_height {
        for x in 0..output_width {
            let i = y * output_width + x;
            let b = BAYER8[y % 8][x % 8] as f32;
            let threshold = 127.5 + DITHER_AMP * 2.0 * ((b + 0.5) / 64.0 - 0.5);
            bits[i] = (small.data[i] as f32 > threshold) as u8;
        }
    }

    let smooth = gaussian_blur(&small, 0.6);
    let blackhat = morph_blackhat_3x3(&smooth);
    let otsu = otsu_threshold(&blackhat);
    let dark_lines = threshold_binary(&blackhat, otsu.max(LINE_MIN_RESPONSE));

    let tophat = morph_tophat_3x3(&smooth);
    let otsu_light = otsu_threshold(&tophat);
    let light_lines = threshold_binary(&tophat, otsu_light.max(LIGHT_LINE_MIN_RESPONSE));

    let dark_strokes = keep_coherent_strokes(&dark_lines, 3, 3);
    let light_strokes = keep_coherent_strokes(&light_lines, 3, 3);

    for i in 0..bits.len() {
        if dark_strokes[i] {
            bits[i] = 0;
        } else if light_strokes[i] {
            bits[i] = 1;
        }
    }

    let w = output_width;
    let h = output_height;
    let before = bits.clone();
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let mut sum = 0u8;
            for dy in 0..3usize {
                for dx in 0..3usize {
                    sum += before[(y + dy - 1) * w + (x + dx - 1)];
                }
            }
            let i = y * w + x;
            if before[i] == 1 && sum == 1 {
                bits[i] = 0;
            } else if before[i] == 0 && sum == 8 {
                bits[i] = 1;
            }
        }
    }

    (bits, rgb_out)
}

// ---------------------------------------------------------------------------
// CIE-Lab K-Means Color Layer
// ---------------------------------------------------------------------------

#[inline]
fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

#[inline]
fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

fn rgb_to_lab(rgb: [f32; 3]) -> [f32; 3] {
    let (r, g, b) = (srgb_to_linear(rgb[0]), srgb_to_linear(rgb[1]), srgb_to_linear(rgb[2]));
    let x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883;
    let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn lab_to_rgb_u8(lab: [f32; 3]) -> (u8, u8, u8) {
    let fy = (lab[0] + 16.0) / 116.0;
    let fx = fy + lab[1] / 500.0;
    let fz = fy - lab[2] / 200.0;
    let inv = |t: f32| {
        let t3 = t * t * t;
        if t3 > 0.008856 { t3 } else { (t - 16.0 / 116.0) / 7.787 }
    };
    let (x, y, z) = (inv(fx) * 0.95047, inv(fy), inv(fz) * 1.08883);
    let r = linear_to_srgb(3.2404542 * x - 1.5371385 * y - 0.4985314 * z);
    let g = linear_to_srgb(-0.9692660 * x + 1.8760108 * y + 0.0415560 * z);
    let b = linear_to_srgb(0.0556434 * x - 0.2040259 * y + 1.0572252 * z);
    (
        (r * 255.0).round().clamp(0.0, 255.0) as u8,
        (g * 255.0).round().clamp(0.0, 255.0) as u8,
        (b * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

#[inline]
fn dist2(a: [f32; 2], b: [f32; 2]) -> f32 {
    let (x, y) = (a[0] - b[0], a[1] - b[1]);
    x * x + y * y
}

fn nearest_center(centers: &[[f32; 2]], p: [f32; 2]) -> usize {
    let (mut best, mut best_d) = (0usize, f32::MAX);
    for (i, &c) in centers.iter().enumerate() {
        let d = dist2(c, p);
        if d < best_d { best_d = d; best = i; }
    }
    best
}

fn kmeans_centers(points: &[[f32; 2]], k: usize, iters: usize) -> Vec<[f32; 2]> {
    if points.is_empty() { return Vec::new(); }
    let k = k.min(points.len()).max(1);
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut rnd = move || -> f64 {
        state ^= state << 13; state ^= state >> 7; state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut centers = vec![points[(rnd() * points.len() as f64) as usize % points.len()]];
    while centers.len() < k {
        let d: Vec<f32> = points.iter().map(|&p| centers.iter().map(|&c| dist2(p, c)).fold(f32::MAX, f32::min)).collect();
        let total: f64 = d.iter().map(|&v| v as f64).sum();
        if total <= 0.0 { break; }
        let mut target = rnd() * total;
        let mut chosen = points.len() - 1;
        for (i, &v) in d.iter().enumerate() {
            target -= v as f64;
            if target <= 0.0 { chosen = i; break; }
        }
        centers.push(points[chosen]);
    }
    for _ in 0..iters {
        let mut sum = vec![[0.0f32; 2]; centers.len()];
        let mut cnt = vec![0usize; centers.len()];
        for &p in points {
            let i = nearest_center(&centers, p);
            sum[i][0] += p[0]; sum[i][1] += p[1]; cnt[i] += 1;
        }
        for i in 0..centers.len() {
            if cnt[i] > 0 { centers[i] = [sum[i][0] / cnt[i] as f32, sum[i][1] / cnt[i] as f32]; }
        }
    }
    centers
}

fn separate_lightness(fg: &mut [[f32; 3]], bg: &mut [[f32; 3]], min_gap: f32) {
    for (f, g) in fg.iter_mut().zip(bg.iter_mut()) {
        let gap = f[0] - g[0];
        if gap < min_gap {
            let n = (min_gap - gap) / 2.0;
            f[0] = (f[0] + n).min(100.0);
            g[0] = (g[0] - n).max(0.0);
        }
    }
}

fn cell_colors_lab(bits: &[u8], rgb: &[u8], width: usize, cols: usize, rows: usize) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
    let mut fg = Vec::with_capacity(cols * rows);
    let mut bg = Vec::with_capacity(cols * rows);
    for r in 0..rows {
        for c in 0..cols {
            let (mut sum_on, mut sum_off) = ([0.0f32; 3], [0.0f32; 3]);
            let (mut n_on, mut n_off) = (0.0f32, 0.0f32);
            for dy in 0..4 {
                for dx in 0..2 {
                    let i = (r * 4 + dy) * width + c * 2 + dx;
                    let px = [rgb[i * 3] as f32 / 255.0, rgb[i * 3 + 1] as f32 / 255.0, rgb[i * 3 + 2] as f32 / 255.0];
                    if bits[i] != 0 {
                        for k in 0..3 { sum_on[k] += px[k]; }
                        n_on += 1.0;
                    } else {
                        for k in 0..3 { sum_off[k] += px[k]; }
                        n_off += 1.0;
                    }
                }
            }
            let total = (n_on + n_off).max(1.0);
            let mean = [(sum_on[0] + sum_off[0]) / total, (sum_on[1] + sum_off[1]) / total, (sum_on[2] + sum_off[2]) / total];
            let on = if n_on > 0.0 { [sum_on[0] / n_on, sum_on[1] / n_on, sum_on[2] / n_on] } else { mean };
            let off = if n_off > 0.0 { [sum_off[0] / n_off, sum_off[1] / n_off, sum_off[2] / n_off] } else { mean };
            fg.push(rgb_to_lab(on));
            bg.push(rgb_to_lab(off));
        }
    }
    separate_lightness(&mut fg, &mut bg, MIN_LIGHTNESS_GAP);
    let mut points: Vec<[f32; 2]> = fg.iter().map(|l| [l[1], l[2]]).collect();
    points.extend(bg.iter().map(|l| [l[1], l[2]]));
    let centers = kmeans_centers(&points, COLOR_CLUSTERS, 16);
    if !centers.is_empty() {
        for l in fg.iter_mut().chain(bg.iter_mut()) {
            let c = centers[nearest_center(&centers, [l[1], l[2]])];
            l[1] = c[0]; l[2] = c[1];
        }
        separate_lightness(&mut fg, &mut bg, MIN_LIGHTNESS_GAP);
    }
    (fg, bg)
}

/// Renders an RGBA frame directly into `cols * rows` terminal cells `(ch, fg_rgb, bg_rgb)`
/// using the CLAHE + 8x8 Bayer + Blackhat/Tophat Otsu + CIE-Lab K-Means Octant pipeline.
pub fn render_rgba_to_octant_cells(
    rgba: &[u8],
    src_w: usize,
    src_h: usize,
    cols: usize,
    rows: usize,
    want_color: bool,
) -> Vec<(char, (u8, u8, u8), (u8, u8, u8))> {
    if src_w == 0 || src_h == 0 || cols == 0 || rows == 0 || rgba.is_empty() {
        return Vec::new();
    }

    let px_w = cols * 2;
    let px_h = rows * 4;
    let work_w = if src_w <= px_w * WORK_SCALE { src_w.max(px_w) } else { px_w * WORK_SCALE };
    let work_h = if src_h <= px_h * WORK_SCALE { src_h.max(px_h) } else { px_h * WORK_SCALE };

    let work_rgb = resize_area_rgba_to_rgb(rgba, src_w, src_h, work_w, work_h);
    let (pixels, rgb) = process_work_frame(&work_rgb, work_w, work_h, px_w, px_h, want_color);

    let (cell_fg, cell_bg) = if want_color {
        cell_colors_lab(&pixels, &rgb, px_w, cols, rows)
    } else {
        (Vec::new(), Vec::new())
    };

    const POSITIONS: [(usize, usize, u8); 8] = [
        (0, 0, 0), (1, 0, 1), (0, 1, 2), (1, 1, 3),
        (0, 2, 4), (1, 2, 5), (0, 3, 6), (1, 3, 7),
    ];

    let mut out = Vec::with_capacity(cols * rows);
    for r in 0..rows {
        for c in 0..cols {
            let x = c * 2;
            let y = r * 4;
            let mut mask = 0u8;
            for &(dx, dy, bit) in &POSITIONS {
                if pixels[(y + dy) * px_w + x + dx] != 0 {
                    mask |= 1 << bit;
                }
            }
            let ch = char::from_u32(OCTANT_TABLE[mask as usize]).unwrap_or(' ');
            let (fg, bg) = if want_color {
                let idx = r * cols + c;
                (lab_to_rgb_u8(cell_fg[idx]), lab_to_rgb_u8(cell_bg[idx]))
            } else {
                ((255, 241, 204), (7, 59, 99))
            };
            out.push((ch, fg, bg));
        }
    }
    out
}
