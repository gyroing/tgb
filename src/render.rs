//! رندر ترمینالی پرسرعت با پشتیبانی از Octant (2x4)، Sextant (2x3) و Braille (2x4)
//! شامل حالت سریع O(N) بدون تقسیم (RECIP)، حالت دقیق (--exact)،
//! و حالت Mono با الگوریتم دقیق C99 (octant1bit.c) با حفظ دقیق دو حالت رنگی و مونو.

#![allow(dead_code)]

pub const EMPTY_CHAR: u32 = 0x20;
pub const MONO_FG: (u8, u8, u8) = (255, 241, 204);
pub const MONO_BG: (u8, u8, u8) = (7, 59, 99);

const DITHER_AMP: f32 = 20.0;
const LINE_MIN_RESPONSE: f64 = 12.0;
const LIGHT_LINE_MIN_RESPONSE: f64 = 24.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RenderMode {
    Octant,
    Sextant,
    Braille,
}

impl RenderMode {
    pub fn cell_h(self) -> usize {
        match self {
            RenderMode::Octant | RenderMode::Braille => 4,
            RenderMode::Sextant => 3,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            RenderMode::Octant => "OCT",
            RenderMode::Sextant => "SEX",
            RenderMode::Braille => "BRL",
        }
    }

    pub fn next(self) -> Self {
        match self {
            RenderMode::Octant => RenderMode::Sextant,
            RenderMode::Sextant => RenderMode::Braille,
            RenderMode::Braille => RenderMode::Octant,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RenderColorMode {
    Color,
    Mono,
}

impl RenderColorMode {
    pub fn toggle(&mut self) {
        *self = match *self {
            RenderColorMode::Color => RenderColorMode::Mono,
            RenderColorMode::Mono => RenderColorMode::Color,
        };
    }

    pub fn label(self) -> &'static str {
        match self {
            RenderColorMode::Color => "CLR",
            RenderColorMode::Mono => "MONO",
        }
    }
}

const fn build_octant_table() -> [u32; 256] {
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
            0x00 => 0x0020,
            0x01 => 0x1CEA8,
            0x02 => 0x1CEAB,
            0x03 => 0x1FB82,
            0x05 => 0x2598,
            0x0A => 0x259D,
            0x0F => 0x2580,
            0x14 => 0x1FBE6,
            0x28 => 0x1FBE7,
            0x3F => 0x1FB85,
            0x40 => 0x1CEA3,
            0x50 => 0x2596,
            0x55 => 0x258C,
            0x5A => 0x259E,
            0x5F => 0x259B,
            0x80 => 0x1CEA0,
            0xA0 => 0x2597,
            0xA5 => 0x259A,
            0xAA => 0x2590,
            0xAF => 0x259C,
            0xC0 => 0x2582,
            0xF0 => 0x2584,
            0xF5 => 0x2599,
            0xFA => 0x259F,
            0xFC => 0x2586,
            0xFF => 0x2588,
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

pub const OCTANT_TABLE: [u32; 256] = build_octant_table();

pub const SEXTANT_TABLE: [u32; 64] = [
    0x20, 0x1FB00, 0x1FB01, 0x1FB02, 0x1FB03, 0x1FB04, 0x1FB05, 0x1FB06,
    0x1FB07, 0x1FB08, 0x1FB09, 0x1FB0A, 0x1FB0B, 0x1FB0C, 0x1FB0D, 0x1FB0E,
    0x1FB0F, 0x1FB10, 0x1FB11, 0x1FB12, 0x1FB13, 0x258C, 0x1FB14, 0x1FB15,
    0x1FB16, 0x1FB17, 0x1FB18, 0x1FB19, 0x1FB1A, 0x1FB1B, 0x1FB1C, 0x1FB1D,
    0x1FB1E, 0x1FB1F, 0x1FB20, 0x1FB21, 0x1FB22, 0x1FB23, 0x1FB24, 0x1FB25,
    0x1FB26, 0x1FB27, 0x2590, 0x1FB28, 0x1FB29, 0x1FB2A, 0x1FB2B, 0x1FB2C,
    0x1FB2D, 0x1FB2E, 0x1FB2F, 0x1FB30, 0x1FB31, 0x1FB32, 0x1FB33, 0x1FB34,
    0x1FB35, 0x1FB36, 0x1FB37, 0x1FB38, 0x1FB39, 0x1FB3A, 0x1FB3B, 0x2588,
];

const fn build_bayer8() -> [[u8; 8]; 8] {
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

const BAYER8: [[u8; 8]; 8] = build_bayer8();

#[inline]
pub fn mask_to_octant(mask: u8) -> u32 {
    OCTANT_TABLE[mask as usize]
}

#[inline]
pub fn mask_to_sextant(mask: u8) -> u32 {
    SEXTANT_TABLE[(mask & 0x3F) as usize]
}

#[inline]
pub fn mask_to_braille(mask: u8) -> u32 {
    if mask == 0 {
        return EMPTY_CHAR;
    }
    let b = (mask & 0x01)
        | ((mask & 0x02) << 2)
        | ((mask & 0x04) >> 1)
        | ((mask & 0x08) << 1)
        | ((mask & 0x10) >> 2)
        | (mask & 0x20)
        | (mask & 0x40)
        | (mask & 0x80);
    0x2800 + b as u32
}

#[inline]
pub fn mask_to_glyph(mode: RenderMode, mask: u8) -> u32 {
    match mode {
        RenderMode::Octant => mask_to_octant(mask),
        RenderMode::Sextant => mask_to_sextant(mask),
        RenderMode::Braille => mask_to_braille(mask),
    }
}

#[inline]
fn cluster_fast_n(px: &[[u8; 3]], n: usize) -> (u8, (u8, u8, u8), (u8, u8, u8)) {
    const RECIP: [u32; 9] = [0, 65536, 32768, 21846, 16384, 13108, 10923, 9363, 8192];
    let p0 = px[0];
    let (mut min_r, mut max_r) = (p0[0], p0[0]);
    let (mut min_g, mut max_g) = (p0[1], p0[1]);
    let (mut min_b, mut max_b) = (p0[2], p0[2]);

    for &p in &px[1..n] {
        if p[0] < min_r { min_r = p[0]; } else if p[0] > max_r { max_r = p[0]; }
        if p[1] < min_g { min_g = p[1]; } else if p[1] > max_g { max_g = p[1]; }
        if p[2] < min_b { min_b = p[2]; } else if p[2] > max_b { max_b = p[2]; }
    }

    let dr = max_r - min_r;
    let dg = max_g - min_g;
    let db = max_b - min_b;
    if dr <= 6 && dg <= 6 && db <= 6 {
        let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
        for &p in &px[..n] {
            sr += p[0] as u32;
            sg += p[1] as u32;
            sb += p[2] as u32;
        }
        let half = (n as u32) >> 1;
        let rc = RECIP[n];
        let c = (
            (((sr + half) * rc) >> 16) as u8,
            (((sg + half) * rc) >> 16) as u8,
            (((sb + half) * rc) >> 16) as u8,
        );
        return (0, c, c);
    }

    let axis = if dg >= dr && dg >= db { 1 } else if dr >= db { 0 } else { 2 };
    let mid = match axis {
        0 => (min_r as u16 + max_r as u16) >> 1,
        1 => (min_g as u16 + max_g as u16) >> 1,
        _ => (min_b as u16 + max_b as u16) >> 1,
    } as u8;

    let (mut r1, mut g1, mut b1, mut n1) = (0u32, 0u32, 0u32, 0usize);
    let (mut r2, mut g2, mut b2, mut n2) = (0u32, 0u32, 0u32, 0usize);
    let mut mask = 0u8;

    for (k, &p) in px[..n].iter().enumerate() {
        if p[axis] > mid {
            mask |= 1u8 << k;
            r1 += p[0] as u32; g1 += p[1] as u32; b1 += p[2] as u32; n1 += 1;
        } else {
            r2 += p[0] as u32; g2 += p[1] as u32; b2 += p[2] as u32; n2 += 1;
        }
    }
    if n1 == 0 || n2 == 0 {
        let c = (p0[0], p0[1], p0[2]);
        return (0, c, c);
    }

    let rc1 = RECIP[n1];
    let h1 = (n1 as u32) >> 1;
    let fg = (
        (((r1 + h1) * rc1) >> 16) as u8,
        (((g1 + h1) * rc1) >> 16) as u8,
        (((b1 + h1) * rc1) >> 16) as u8,
    );
    let rc2 = RECIP[n2];
    let h2 = (n2 as u32) >> 1;
    let bg = (
        (((r2 + h2) * rc2) >> 16) as u8,
        (((g2 + h2) * rc2) >> 16) as u8,
        (((b2 + h2) * rc2) >> 16) as u8,
    );
    if fg == bg {
        return (0, bg, bg);
    }
    (mask, fg, bg)
}

#[inline]
pub fn cluster_octant_fast(px: &[[u8; 3]; 8]) -> (u8, (u8, u8, u8), (u8, u8, u8)) {
    let (mask, fg, bg) = cluster_fast_n(px, 8);
    if matches!(mask, 0x01 | 0x02 | 0x14 | 0x28 | 0x40 | 0x80) {
        return (!mask, bg, fg);
    }
    (mask, fg, bg)
}

#[inline]
pub fn cluster_sextant_fast(px: &[[u8; 3]; 6]) -> (u8, (u8, u8, u8), (u8, u8, u8)) {
    cluster_fast_n(px, 6)
}

#[inline]
pub fn cluster_braille_fast(px: &[[u8; 3]; 8]) -> (u8, (u8, u8, u8), (u8, u8, u8)) {
    let (mask, fg, bg) = cluster_fast_n(px, 8);
    if mask.count_ones() > 4 {
        return (!mask, bg, fg);
    }
    (mask, fg, bg)
}

#[inline]
pub fn cluster_octant_exact(px: &[[u8; 3]; 8]) -> (u8, (u8, u8, u8), (u8, u8, u8)) {
    const INV420: [u64; 8] = [0, 420, 210, 140, 105, 84, 70, 60];
    let p0 = px[0];
    let mut flat = true;
    let (mut tot_r, mut tot_g, mut tot_b) = (0u64, 0u64, 0u64);
    for p in px {
        if *p != p0 { flat = false; }
        tot_r += p[0] as u64; tot_g += p[1] as u64; tot_b += p[2] as u64;
    }
    if flat {
        let c = (p0[0], p0[1], p0[2]);
        return (0, c, c);
    }

    let (mut best_mask, mut best_score, mut best_s1, mut best_n1) = (0u8, 0u64, (0u64, 0u64, 0u64), 1u64);
    for mask in 1u8..=127u8 {
        let (mut r1, mut g1, mut b1, mut n1) = (0u64, 0u64, 0u64, 0usize);
        let mut m = mask;
        while m != 0 {
            let k = m.trailing_zeros() as usize;
            let p = px[k];
            r1 += p[0] as u64; g1 += p[1] as u64; b1 += p[2] as u64; n1 += 1;
            m &= m - 1;
        }
        let n2 = 8 - n1;
        let (r2, g2, b2) = (tot_r - r1, tot_g - g1, tot_b - b1);
        let score = (r1 * r1 + g1 * g1 + b1 * b1) * INV420[n1] + (r2 * r2 + g2 * g2 + b2 * b2) * INV420[n2];
        if score > best_score {
            best_score = score; best_mask = mask; best_s1 = (r1, g1, b1); best_n1 = n1 as u64;
        }
    }
    let n2 = 8 - best_n1;
    let fg = (((best_s1.0 + best_n1 / 2) / best_n1) as u8, ((best_s1.1 + best_n1 / 2) / best_n1) as u8, ((best_s1.2 + best_n1 / 2) / best_n1) as u8);
    let bg = ((((tot_r - best_s1.0) + n2 / 2) / n2) as u8, (((tot_g - best_s1.1) + n2 / 2) / n2) as u8, (((tot_b - best_s1.2) + n2 / 2) / n2) as u8);
    if fg == bg { return (0, bg, bg); }
    if matches!(best_mask, 0x01 | 0x02 | 0x14 | 0x28 | 0x40 | 0x80) {
        return (!best_mask, bg, fg);
    }
    (best_mask, fg, bg)
}

#[inline]
pub fn cluster_sextant_exact(px: &[[u8; 3]; 6]) -> (u8, (u8, u8, u8), (u8, u8, u8)) {
    const INV60: [u64; 6] = [0, 60, 30, 20, 15, 12];
    let p0 = px[0];
    let mut flat = true;
    let (mut tot_r, mut tot_g, mut tot_b) = (0u64, 0u64, 0u64);
    for p in px {
        if *p != p0 { flat = false; }
        tot_r += p[0] as u64; tot_g += p[1] as u64; tot_b += p[2] as u64;
    }
    if flat {
        let c = (p0[0], p0[1], p0[2]);
        return (0, c, c);
    }

    let (mut best_mask, mut best_score, mut best_s1, mut best_n1) = (0u8, 0u64, (0u64, 0u64, 0u64), 1u64);
    for mask in 1u8..=31u8 {
        let (mut r1, mut g1, mut b1, mut n1) = (0u64, 0u64, 0u64, 0usize);
        let mut m = mask;
        while m != 0 {
            let k = m.trailing_zeros() as usize;
            let p = px[k];
            r1 += p[0] as u64; g1 += p[1] as u64; b1 += p[2] as u64; n1 += 1;
            m &= m - 1;
        }
        let n2 = 6 - n1;
        let (r2, g2, b2) = (tot_r - r1, tot_g - g1, tot_b - b1);
        let score = (r1 * r1 + g1 * g1 + b1 * b1) * INV60[n1] + (r2 * r2 + g2 * g2 + b2 * b2) * INV60[n2];
        if score > best_score {
            best_score = score; best_mask = mask; best_s1 = (r1, g1, b1); best_n1 = n1 as u64;
        }
    }
    let n2 = 6 - best_n1;
    let fg = (((best_s1.0 + best_n1 / 2) / best_n1) as u8, ((best_s1.1 + best_n1 / 2) / best_n1) as u8, ((best_s1.2 + best_n1 / 2) / best_n1) as u8);
    let bg = ((((tot_r - best_s1.0) + n2 / 2) / n2) as u8, (((tot_g - best_s1.1) + n2 / 2) / n2) as u8, (((tot_b - best_s1.2) + n2 / 2) / n2) as u8);
    if fg == bg { return (0, bg, bg); }
    (best_mask, fg, bg)
}

#[inline]
pub fn cluster_braille_exact(px: &[[u8; 3]; 8]) -> (u8, (u8, u8, u8), (u8, u8, u8)) {
    let (mask, fg, bg) = cluster_octant_exact(px);
    if mask.count_ones() > 4 {
        return (!mask, bg, fg);
    }
    (mask, fg, bg)
}

/* ---------------------------------------------------------------------------
 * Area-average RGBA -> RGB resizer for exact subpixel grid alignment
 * --------------------------------------------------------------------------- */

fn resize_rgba_to_rgb_into(
    src: &[u8],
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
    dst: &mut Vec<u8>,
) {
    dst.resize(dw * dh * 3, 0);
    if sw == dw && sh == dh {
        let n = (sw * sh).min(src.len() / 4);
        for i in 0..n {
            let s = i * 4;
            let d = i * 3;
            dst[d] = src[s];
            dst[d + 1] = src[s + 1];
            dst[d + 2] = src[s + 2];
        }
        return;
    }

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
}

/* ---------------------------------------------------------------------------
 * موتور مونو ۱ بیتی دقیقاً مطابق با الگوریتم C99 (`octant1bit.c`)
 * --------------------------------------------------------------------------- */

fn percentile_u8(bytes: &[u8], p: f64) -> u8 {
    let mut hist = [0usize; 256];
    for &b in bytes {
        hist[b as usize] += 1;
    }
    let target = (((bytes.len() as f64) * p / 100.0).ceil() as usize).max(1);
    let mut acc = 0usize;
    for v in 0..256 {
        acc += hist[v];
        if acc >= target {
            return v as u8;
        }
    }
    255
}

fn clahe_8x8_into(src: &[u8], w: usize, h: usize, clip_limit: f32, out: &mut Vec<u8>) {
    const TILES_X: usize = 8;
    const TILES_Y: usize = 8;
    let mut cdfs = [[0u8; 256]; TILES_X * TILES_Y];

    for ty in 0..TILES_Y {
        let y0 = ty * h / TILES_Y;
        let y1 = (((ty + 1) * h / TILES_Y).max(y0 + 1)).min(h);
        for tx in 0..TILES_X {
            let x0 = tx * w / TILES_X;
            let x1 = (((tx + 1) * w / TILES_X).max(x0 + 1)).min(w);

            let mut hist = [0u32; 256];
            let area = ((x1 - x0) * (y1 - y0)) as u32;
            for y in y0..y1 {
                let row = y * w;
                for x in x0..x1 {
                    hist[src[row + x] as usize] += 1;
                }
            }

            let limit = ((clip_limit * area as f32 / 256.0).round() as u32).max(1);
            let mut excess = 0u32;
            for hv in &mut hist {
                if *hv > limit {
                    excess += *hv - limit;
                    *hv = limit;
                }
            }
            let redist = excess / 256;
            let rem = (excess % 256) as usize;
            for i in 0..256 {
                hist[i] += redist + if i < rem { 1 } else { 0 };
            }

            let mut acc = 0u32;
            let cdf = &mut cdfs[ty * TILES_X + tx];
            let area_f = area.max(1) as f32;
            for i in 0..256 {
                acc += hist[i];
                cdf[i] = ((acc as f32 * 255.0) / area_f).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    out.resize(w * h, 0);
    let wf = w as f32;
    let hf = h as f32;

    for y in 0..h {
        let fy = (y as f32 + 0.5) * (TILES_Y as f32) / hf - 0.5;
        let ty0_i = (fy.floor() as i32).clamp(0, (TILES_Y - 1) as i32);
        let ty0 = ty0_i as usize;
        let ty1 = (ty0 + 1).min(TILES_Y - 1);
        let wy = (fy - ty0_i as f32).clamp(0.0, 1.0);
        let inv_wy = 1.0 - wy;
        let row = y * w;

        for x in 0..w {
            let fx = (x as f32 + 0.5) * (TILES_X as f32) / wf - 0.5;
            let tx0_i = (fx.floor() as i32).clamp(0, (TILES_X - 1) as i32);
            let tx0 = tx0_i as usize;
            let tx1 = (tx0 + 1).min(TILES_X - 1);
            let wx = (fx - tx0_i as f32).clamp(0.0, 1.0);
            let inv_wx = 1.0 - wx;

            let v = src[row + x] as usize;
            let c00 = cdfs[ty0 * TILES_X + tx0][v] as f32;
            let c10 = cdfs[ty0 * TILES_X + tx1][v] as f32;
            let c01 = cdfs[ty1 * TILES_X + tx0][v] as f32;
            let c11 = cdfs[ty1 * TILES_X + tx1][v] as f32;

            let top = c00 * inv_wx + c10 * wx;
            let bot = c01 * inv_wx + c11 * wx;
            out[row + x] = (top * inv_wy + bot * wy).round().clamp(0.0, 255.0) as u8;
        }
    }
}

#[inline]
fn reflect101(mut idx: isize, len: usize) -> usize {
    if len <= 1 {
        return 0;
    }
    let n = len as isize;
    while idx < 0 || idx >= n {
        if idx < 0 {
            idx = -idx;
        }
        if idx >= n {
            idx = 2 * n - 2 - idx;
        }
    }
    idx as usize
}

fn gaussian_blur_into(
    src: &[u8],
    w: usize,
    h: usize,
    sigma: f64,
    tmp: &mut Vec<f32>,
    out: &mut Vec<u8>,
) {
    let radius = ((sigma * 3.0).ceil() as isize).max(1);
    let ksize = (radius * 2 + 1) as usize;
    let mut kernel = [0.0f32; 17];
    let mut sum = 0.0f32;
    let denom = 2.0 * sigma * sigma;
    for i in -radius..=radius {
        let v = ((-(i * i) as f64) / denom).exp() as f32;
        kernel[(i + radius) as usize] = v;
        sum += v;
    }
    for k in &mut kernel[..ksize] {
        *k /= sum;
    }

    tmp.resize(w * h, 0.0);
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut acc = 0.0f32;
            for k in -radius..=radius {
                let sx = reflect101(x as isize + k, w);
                acc += src[row + sx] as f32 * kernel[(k + radius) as usize];
            }
            tmp[row + x] = acc;
        }
    }

    out.resize(w * h, 0);
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut acc = 0.0f32;
            for k in -radius..=radius {
                let sy = reflect101(y as isize + k, h);
                acc += tmp[sy * w + x] * kernel[(k + radius) as usize];
            }
            out[row + x] = acc.round().clamp(0.0, 255.0) as u8;
        }
    }
}

fn morph_cross_3x3_into(src: &[u8], w: usize, h: usize, dilate: bool, out: &mut Vec<u8>) {
    out.resize(w * h, 0);
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut best = src[row + x];
            if dilate {
                if x > 0 { best = best.max(src[row + x - 1]); }
                if x + 1 < w { best = best.max(src[row + x + 1]); }
                if y > 0 { best = best.max(src[row - w + x]); }
                if y + 1 < h { best = best.max(src[row + w + x]); }
            } else {
                if x > 0 { best = best.min(src[row + x - 1]); }
                if x + 1 < w { best = best.min(src[row + x + 1]); }
                if y > 0 { best = best.min(src[row - w + x]); }
                if y + 1 < h { best = best.min(src[row + w + x]); }
            }
            out[row + x] = best;
        }
    }
}

fn otsu_threshold(src: &[u8]) -> f64 {
    let mut hist = [0u64; 256];
    for &b in src {
        hist[b as usize] += 1;
    }
    let total = src.len() as f64;
    if total == 0.0 {
        return 0.0;
    }
    let mut sum_all = 0.0f64;
    for i in 0..256 {
        sum_all += (i as f64) * (hist[i] as f64);
    }
    let mut w_b = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut max_var = -1.0f64;
    let mut best_t = 0usize;

    for t in 0..256 {
        w_b += hist[t] as f64;
        if w_b == 0.0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f == 0.0 {
            break;
        }
        sum_b += (t as f64) * (hist[t] as f64);
        let m_b = sum_b / w_b;
        let m_f = (sum_all - sum_b) / w_f;
        let diff = m_b - m_f;
        let var = w_b * w_f * diff * diff;
        if var > max_var {
            max_var = var;
            best_t = t;
        }
    }
    best_t as f64
}

#[allow(clippy::too_many_arguments)]
fn keep_coherent_strokes_into(
    mask: &[u8],
    w: usize,
    h: usize,
    min_area: usize,
    min_span: usize,
    visited: &mut Vec<u8>,
    qx: &mut Vec<usize>,
    qy: &mut Vec<usize>,
    comp: &mut Vec<usize>,
    out: &mut Vec<u8>,
) {
    let n = w * h;
    visited.clear();
    visited.resize(n, 0);
    out.clear();
    out.resize(n, 0);

    for y in 0..h {
        for x in 0..w {
            let start = y * w + x;
            if mask[start] == 0 || visited[start] != 0 {
                continue;
            }
            visited[start] = 1;
            qx.clear();
            qy.clear();
            comp.clear();
            qx.push(x);
            qy.push(y);
            let mut head = 0usize;
            let (mut min_x, mut max_x, mut min_y, mut max_y) = (x, x, y, y);

            while head < qx.len() {
                let cx = qx[head];
                let cy = qy[head];
                head += 1;
                comp.push(cy * w + cx);
                if cx < min_x { min_x = cx; }
                if cx > max_x { max_x = cx; }
                if cy < min_y { min_y = cy; }
                if cy > max_y { max_y = cy; }

                let y0 = cy.saturating_sub(1);
                let y1 = (cy + 1).min(h - 1);
                let x0 = cx.saturating_sub(1);
                let x1 = (cx + 1).min(w - 1);
                for ny in y0..=y1 {
                    let nrow = ny * w;
                    for nx in x0..=x1 {
                        let ni = nrow + nx;
                        if mask[ni] != 0 && visited[ni] == 0 {
                            visited[ni] = 1;
                            qx.push(nx);
                            qy.push(ny);
                        }
                    }
                }
            }

            if comp.len() >= min_area && (max_x - min_x + 1).max(max_y - min_y + 1) >= min_span {
                for &idx in comp.iter() {
                    out[idx] = 1;
                }
            }
        }
    }
}

#[derive(Default)]
pub struct TerminalRenderer {
    rgb_buf: Vec<u8>,
    gray: Vec<u8>,
    leveled: Vec<u8>,
    tone: Vec<u8>,
    bits: Vec<u8>,
    before_bits: Vec<u8>,
    blur_tmp: Vec<f32>,
    smooth: Vec<u8>,
    morph_t1: Vec<u8>,
    morph_t2: Vec<u8>,
    blackhat: Vec<u8>,
    tophat: Vec<u8>,
    dark_lines: Vec<u8>,
    light_lines: Vec<u8>,
    dark_strokes: Vec<u8>,
    light_strokes: Vec<u8>,
    bfs_visited: Vec<u8>,
    bfs_qx: Vec<usize>,
    bfs_qy: Vec<usize>,
    bfs_comp: Vec<usize>,
}

impl TerminalRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Renders an RGBA buffer into `cols * rows` cells `(char, fg_rgb, bg_rgb)` using
    /// EXACTLY the two modes from `render.rs`:
    /// - `RenderColorMode::Color`: Fast O(N) / exact Octant/Sextant/Braille clustering
    /// - `RenderColorMode::Mono`: Exact C99 `octant1bit.c` 6-stage pipeline with `MONO_FG`/`MONO_BG`
    pub fn render_rgba_cells(
        &mut self,
        rgba: &[u8],
        src_w: usize,
        src_h: usize,
        cols: usize,
        rows: usize,
        mode: RenderMode,
        color_mode: RenderColorMode,
        exact: bool,
    ) -> Vec<(char, (u8, u8, u8), (u8, u8, u8))> {
        if src_w == 0 || src_h == 0 || cols == 0 || rows == 0 || rgba.is_empty() {
            return Vec::new();
        }
        let ch = mode.cell_h();
        let px_w = cols * 2;
        let px_h = rows * ch;

        resize_rgba_to_rgb_into(rgba, src_w, src_h, px_w, px_h, &mut self.rgb_buf);

        match color_mode {
            RenderColorMode::Color => self.render_color_cells(cols, rows, px_w, mode, exact),
            RenderColorMode::Mono => self.render_mono_c99_cells(cols, rows, px_w, px_h, mode),
        }
    }

    fn render_color_cells(
        &self,
        cols: usize,
        rows: usize,
        px_w: usize,
        mode: RenderMode,
        exact: bool,
    ) -> Vec<(char, (u8, u8, u8), (u8, u8, u8))> {
        let ch = mode.cell_h();
        let mut out = Vec::with_capacity(cols * rows);

        match mode {
            RenderMode::Sextant => {
                for cy in 0..rows {
                    for cx in 0..cols {
                        let mut px = [[0u8; 3]; 6];
                        for dy in 0..3 {
                            let row_off = ((cy * ch + dy) * px_w + cx * 2) * 3;
                            px[dy * 2] = [
                                self.rgb_buf[row_off],
                                self.rgb_buf[row_off + 1],
                                self.rgb_buf[row_off + 2],
                            ];
                            px[dy * 2 + 1] = [
                                self.rgb_buf[row_off + 3],
                                self.rgb_buf[row_off + 4],
                                self.rgb_buf[row_off + 5],
                            ];
                        }
                        let (mask, fg, bg) = if exact {
                            cluster_sextant_exact(&px)
                        } else {
                            cluster_sextant_fast(&px)
                        };
                        let cp = mask_to_sextant(mask);
                        let glyph = char::from_u32(cp).unwrap_or(' ');
                        out.push((glyph, fg, bg));
                    }
                }
            }
            RenderMode::Octant | RenderMode::Braille => {
                for cy in 0..rows {
                    for cx in 0..cols {
                        let mut px = [[0u8; 3]; 8];
                        for dy in 0..4 {
                            let row_off = ((cy * ch + dy) * px_w + cx * 2) * 3;
                            px[dy * 2] = [
                                self.rgb_buf[row_off],
                                self.rgb_buf[row_off + 1],
                                self.rgb_buf[row_off + 2],
                            ];
                            px[dy * 2 + 1] = [
                                self.rgb_buf[row_off + 3],
                                self.rgb_buf[row_off + 4],
                                self.rgb_buf[row_off + 5],
                            ];
                        }
                        let (mask, fg, bg) = match (mode, exact) {
                            (RenderMode::Octant, false) => cluster_octant_fast(&px),
                            (RenderMode::Octant, true) => cluster_octant_exact(&px),
                            (RenderMode::Braille, false) => cluster_braille_fast(&px),
                            (RenderMode::Braille, true) => cluster_braille_exact(&px),
                            _ => unreachable!(),
                        };
                        let cp = mask_to_glyph(mode, mask);
                        let glyph = char::from_u32(cp).unwrap_or(' ');
                        out.push((glyph, fg, bg));
                    }
                }
            }
        }
        out
    }

    fn render_mono_c99_cells(
        &mut self,
        cols: usize,
        rows: usize,
        px_w: usize,
        px_h: usize,
        mode: RenderMode,
    ) -> Vec<(char, (u8, u8, u8), (u8, u8, u8))> {
        let ch = mode.cell_h();
        let n_px = px_w * px_h;

        // ۱. تبدیل مستقیم RGB -> Grayscale
        self.gray.resize(n_px, 0);
        for i in 0..n_px {
            let s = i * 3;
            let r = self.rgb_buf[s] as f32;
            let g = self.rgb_buf[s + 1] as f32;
            let b = self.rgb_buf[s + 2] as f32;
            self.gray[i] = (0.299 * r + 0.587 * g + 0.114 * b).round().clamp(0.0, 255.0) as u8;
        }

        // ۲. کشش هیستوگرام ۱٪–۹۹٪ (دقیقاً مطابق C99)
        let lo = percentile_u8(&self.gray, 1.0) as i32;
        let p99 = percentile_u8(&self.gray, 99.0) as i32;
        let hi = p99.max(lo + 32);
        let flat = ((hi - lo) < 40) && ((p99 - lo) < 8);

        self.leveled.resize(n_px, 0);
        if flat {
            self.leveled.copy_from_slice(&self.gray);
        } else {
            let denom = hi - lo;
            for (dst, &g) in self.leveled.iter_mut().zip(self.gray.iter()) {
                *dst = (((g as i32 - lo) * 255) / denom).clamp(0, 255) as u8;
            }
        }

        // ۳. CLAHE 8x8 (clip_limit = 2.0)
        clahe_8x8_into(&self.leveled, px_w, px_h, 2.0, &mut self.tone);

        // ۴. دیترینگ Bayer 8x8 (DITHER_AMP = 20.0)
        self.bits.resize(n_px, 0);
        for y in 0..px_h {
            let row = y * px_w;
            let brow = &BAYER8[y & 7];
            for x in 0..px_w {
                let b = brow[x & 7] as f32;
                let threshold = 127.5 + DITHER_AMP * 2.0 * ((b + 0.5) / 64.0 - 0.5);
                self.bits[row + x] = if (self.tone[row + x] as f32) > threshold { 1 } else { 0 };
            }
        }

        // ۵. استخراج خطوط تیره و روشن با گوسی 0.6 + Blackhat/Tophat 3x3 + Otsu + Coherent Strokes
        gaussian_blur_into(&self.tone, px_w, px_h, 0.6, &mut self.blur_tmp, &mut self.smooth);

        morph_cross_3x3_into(&self.smooth, px_w, px_h, true, &mut self.morph_t1);
        morph_cross_3x3_into(&self.morph_t1, px_w, px_h, false, &mut self.morph_t2);
        self.blackhat.resize(n_px, 0);
        for i in 0..n_px {
            self.blackhat[i] = self.morph_t2[i].saturating_sub(self.smooth[i]);
        }

        morph_cross_3x3_into(&self.smooth, px_w, px_h, false, &mut self.morph_t1);
        morph_cross_3x3_into(&self.morph_t1, px_w, px_h, true, &mut self.morph_t2);
        self.tophat.resize(n_px, 0);
        for i in 0..n_px {
            self.tophat[i] = self.smooth[i].saturating_sub(self.morph_t2[i]);
        }

        let d_t = otsu_threshold(&self.blackhat).max(LINE_MIN_RESPONSE).floor() as u8;
        let l_t = otsu_threshold(&self.tophat).max(LIGHT_LINE_MIN_RESPONSE).floor() as u8;
        self.dark_lines.resize(n_px, 0);
        self.light_lines.resize(n_px, 0);
        for i in 0..n_px {
            self.dark_lines[i] = if self.blackhat[i] > d_t { 255 } else { 0 };
            self.light_lines[i] = if self.tophat[i] > l_t { 255 } else { 0 };
        }

        keep_coherent_strokes_into(
            &self.dark_lines, px_w, px_h, 3, 3,
            &mut self.bfs_visited, &mut self.bfs_qx, &mut self.bfs_qy, &mut self.bfs_comp,
            &mut self.dark_strokes,
        );
        keep_coherent_strokes_into(
            &self.light_lines, px_w, px_h, 3, 3,
            &mut self.bfs_visited, &mut self.bfs_qx, &mut self.bfs_qy, &mut self.bfs_comp,
            &mut self.light_strokes,
        );

        for i in 0..n_px {
            if self.dark_strokes[i] != 0 {
                self.bits[i] = 0;
            } else if self.light_strokes[i] != 0 {
                self.bits[i] = 1;
            }
        }

        // ۶. حذف نویز نقطه‌ای تک‌سلولی 3x3
        self.before_bits.resize(n_px, 0);
        self.before_bits.copy_from_slice(&self.bits);
        if px_h >= 2 && px_w >= 2 {
            for y in 1..(px_h - 1) {
                let r_prev = (y - 1) * px_w;
                let r_cur = y * px_w;
                let r_next = (y + 1) * px_w;
                for x in 1..(px_w - 1) {
                    let sum = self.before_bits[r_prev + x - 1]
                        + self.before_bits[r_prev + x]
                        + self.before_bits[r_prev + x + 1]
                        + self.before_bits[r_cur + x - 1]
                        + self.before_bits[r_cur + x]
                        + self.before_bits[r_cur + x + 1]
                        + self.before_bits[r_next + x - 1]
                        + self.before_bits[r_next + x]
                        + self.before_bits[r_next + x + 1];
                    let i = r_cur + x;
                    let b = self.before_bits[i];
                    if b == 1 && sum == 1 {
                        self.bits[i] = 0;
                    } else if b == 0 && sum == 8 {
                        self.bits[i] = 1;
                    }
                }
            }
        }

        // ۷. تولید سلول‌ها با تم ثابت C99
        let mut out = Vec::with_capacity(cols * rows);
        for cy in 0..rows {
            for cx in 0..cols {
                let mut mask = 0u8;
                for dy in 0..ch {
                    let row_px = (cy * ch + dy) * px_w + cx * 2;
                    if self.bits[row_px] != 0 {
                        mask |= 1u8 << (dy * 2);
                    }
                    if self.bits[row_px + 1] != 0 {
                        mask |= 1u8 << (dy * 2 + 1);
                    }
                }
                let cp = mask_to_glyph(mode, mask);
                let glyph = char::from_u32(cp).unwrap_or(' ');
                out.push((glyph, MONO_FG, MONO_BG));
            }
        }
        out
    }
}
