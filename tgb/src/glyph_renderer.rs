//! رندر ترمینالی پرسرعت با پشتیبانی از Octant (2x4)، Sextant (2x3) و Braille (2x4)
//! شامل حالت سریع O(N) بدون تقسیم (RECIP)، حالت دقیق (--exact) و خروجی TrueColor / 256 / 16

pub const EMPTY_CHAR: u32 = 0x20;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    Octant,
    Sextant,
    Braille,
}

impl RenderMode {
    pub fn cell_h(self) -> i32 {
        match self {
            RenderMode::Octant | RenderMode::Braille => 4,
            RenderMode::Sextant => 3,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            RenderMode::Octant => "octant",
            RenderMode::Sextant => "sextant",
            RenderMode::Braille => "braille",
        }
    }
}

pub fn parse_render_mode(s: &str) -> Option<RenderMode> {
    match s.to_ascii_lowercase().as_str() {
        "octant" | "oct" | "2x4" => Some(RenderMode::Octant),
        "sextant" | "sexant" | "sex" | "2x3" => Some(RenderMode::Sextant),
        "braille" | "brail" | "br" => Some(RenderMode::Braille),
        _ => None,
    }
}

pub const OCTANT_TABLE: [u32; 256] = [
    0x20, 0x20, 0x20, 0x1FB82, 0x1CD00, 0x2598, 0x1CD01, 0x1CD02,
    0x1CD03, 0x1CD04, 0x259D, 0x1CD05, 0x1CD06, 0x1CD07, 0x1CD08, 0x2580,
    0x1CD09, 0x1CD0A, 0x1CD0B, 0x1CD0C, 0x1CD00, 0x1CD0D, 0x1CD0E, 0x1CD0F,
    0x1CD10, 0x1CD11, 0x1CD12, 0x1CD13, 0x1CD14, 0x1CD15, 0x1CD16, 0x1CD17,
    0x1CD18, 0x1CD19, 0x1CD1A, 0x1CD1B, 0x1CD1C, 0x1CD1D, 0x1CD1E, 0x1CD1F,
    0x1CD03, 0x1CD20, 0x1CD21, 0x1CD22, 0x1CD23, 0x1CD24, 0x1CD25, 0x1CD26,
    0x1CD27, 0x1CD28, 0x1CD29, 0x1CD2A, 0x1CD2B, 0x1CD2C, 0x1CD2D, 0x1CD2E,
    0x1CD2F, 0x1CD30, 0x1CD31, 0x1CD32, 0x1CD33, 0x1CD34, 0x1CD35, 0x1FB85,
    0x20, 0x1CD36, 0x1CD37, 0x1CD38, 0x1CD39, 0x1CD3A, 0x1CD3B, 0x1CD3C,
    0x1CD3D, 0x1CD3E, 0x1CD3F, 0x1CD40, 0x1CD41, 0x1CD42, 0x1CD43, 0x1CD44,
    0x2596, 0x1CD45, 0x1CD46, 0x1CD47, 0x1CD48, 0x258C, 0x1CD49, 0x1CD4A,
    0x1CD4B, 0x1CD4C, 0x259E, 0x1CD4D, 0x1CD4E, 0x1CD4F, 0x1CD50, 0x259B,
    0x1CD51, 0x1CD52, 0x1CD53, 0x1CD54, 0x1CD55, 0x1CD56, 0x1CD57, 0x1CD58,
    0x1CD59, 0x1CD5A, 0x1CD5B, 0x1CD5C, 0x1CD5D, 0x1CD5E, 0x1CD5F, 0x1CD60,
    0x1CD61, 0x1CD62, 0x1CD63, 0x1CD64, 0x1CD65, 0x1CD66, 0x1CD67, 0x1CD68,
    0x1CD69, 0x1CD6A, 0x1CD6B, 0x1CD6C, 0x1CD6D, 0x1CD6E, 0x1CD6F, 0x1CD70,
    0x20, 0x1CD71, 0x1CD72, 0x1CD73, 0x1CD74, 0x1CD75, 0x1CD76, 0x1CD77,
    0x1CD78, 0x1CD79, 0x1CD7A, 0x1CD7B, 0x1CD7C, 0x1CD7D, 0x1CD7E, 0x1CD7F,
    0x1CD80, 0x1CD81, 0x1CD82, 0x1CD83, 0x1CD84, 0x1CD85, 0x1CD86, 0x1CD87,
    0x1CD88, 0x1CD89, 0x1CD8A, 0x1CD8B, 0x1CD8C, 0x1CD8D, 0x1CD8E, 0x1CD8F,
    0x2597, 0x1CD90, 0x1CD91, 0x1CD92, 0x1CD93, 0x259A, 0x1CD94, 0x1CD95,
    0x1CD96, 0x1CD97, 0x2590, 0x1CD98, 0x1CD99, 0x1CD9A, 0x1CD9B, 0x259C,
    0x1CD9C, 0x1CD9D, 0x1CD9E, 0x1CD9F, 0x1CDA0, 0x1CDA1, 0x1CDA2, 0x1CDA3,
    0x1CDA4, 0x1CDA5, 0x1CDA6, 0x1CDA7, 0x1CDA8, 0x1CDA9, 0x1CDAA, 0x1CDAB,
    0x2582, 0x1CDAC, 0x1CDAD, 0x1CDAE, 0x1CDAF, 0x1CDB0, 0x1CDB1, 0x1CDB2,
    0x1CDB3, 0x1CDB4, 0x1CDB5, 0x1CDB6, 0x1CDB7, 0x1CDB8, 0x1CDB9, 0x1CDBA,
    0x1CDBB, 0x1CDBC, 0x1CDBD, 0x1CDBE, 0x1CDBF, 0x1CDC0, 0x1CDC1, 0x1CDC2,
    0x1CDC3, 0x1CDC4, 0x1CDC5, 0x1CDC6, 0x1CDC7, 0x1CDC8, 0x1CDC9, 0x1CDCA,
    0x1CDCB, 0x1CDCC, 0x1CDCD, 0x1CDCE, 0x1CDCF, 0x1CDD0, 0x1CDD1, 0x1CDD2,
    0x1CDD3, 0x1CDD4, 0x1CDD5, 0x1CDD6, 0x1CDD7, 0x1CDD8, 0x1CDD9, 0x1CDDA,
    0x2584, 0x1CDDB, 0x1CDDC, 0x1CDDD, 0x1CDDE, 0x2599, 0x1CDDF, 0x1CDE0,
    0x1CDE1, 0x1CDE2, 0x259F, 0x1CDE3, 0x2586, 0x1CDE4, 0x1CDE5, 0x2588,
];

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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ColorBackend {
    TrueColor,
    Color256,
    Color16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ActiveColor {
    None,
    Rgb(u8, u8, u8),
    Ansi256(u8),
    Ansi16(u8),
}

pub fn parse_color_backend(s: &str) -> Option<ColorBackend> {
    match s.to_ascii_lowercase().as_str() {
        "truecolor" | "24bit" | "rgb" => Some(ColorBackend::TrueColor),
        "256" => Some(ColorBackend::Color256),
        "16" => Some(ColorBackend::Color16),
        _ => None,
    }
}

pub fn detect_color_backend() -> ColorBackend {
    if let Ok(v) = std::env::var("TGB_COLOR").or_else(|_| std::env::var("WLRUN_COLOR")) {
        if let Some(b) = parse_color_backend(&v) {
            return b;
        }
    }
    if let Ok(ct) = std::env::var("COLORTERM") {
        let ct = ct.to_ascii_lowercase();
        if ct.contains("truecolor") || ct.contains("24bit") {
            return ColorBackend::TrueColor;
        }
    }
    if std::env::var_os("TERMUX_VERSION").is_some()
        || std::env::var_os("KITTY_WINDOW_ID").is_some()
        || std::env::var_os("WT_SESSION").is_some()
    {
        return ColorBackend::TrueColor;
    }
    if let Ok(term) = std::env::var("TERM") {
        let t = term.to_ascii_lowercase();
        if t == "linux" || t == "vt100" || t == "dumb" {
            return ColorBackend::Color16;
        }
    }
    ColorBackend::TrueColor
}

#[inline]
#[allow(dead_code)]
pub fn write_usize(out: &mut Vec<u8>, mut n: usize) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&buf[i..]);
}

const U8_LUT: [[u8; 4]; 256] = {
    let mut t = [[0u8; 4]; 256];
    let mut i = 0usize;
    while i < 256 {
        if i >= 100 {
            t[i] = [
                3,
                b'0' + (i / 100) as u8,
                b'0' + ((i / 10) % 10) as u8,
                b'0' + (i % 10) as u8,
            ];
        } else if i >= 10 {
            t[i] = [2, b'0' + (i / 10) as u8, b'0' + (i % 10) as u8, 0];
        } else {
            t[i] = [1, b'0' + i as u8, 0, 0];
        }
        i += 1;
    }
    t
};

#[inline(always)]
fn write_u8(out: &mut Vec<u8>, n: u8) {
    let e = U8_LUT[n as usize];
    out.extend_from_slice(&e[1..1 + e[0] as usize]);
}

#[inline]
fn rgb_to_ansi256(r: u8, g: u8, b: u8) -> u8 {
    if r == g && g == b {
        if r < 8 {
            return 16;
        }
        if r > 248 {
            return 231;
        }
        return 232 + (((r as u16 - 8) * 24) / 247) as u8;
    }
    let ri = ((r as u16 * 5 + 127) / 255) as u8;
    let gi = ((g as u16 * 5 + 127) / 255) as u8;
    let bi = ((b as u16 * 5 + 127) / 255) as u8;
    16 + 36 * ri + 6 * gi + bi
}

#[inline]
fn rgb_to_ansi16(r: u8, g: u8, b: u8) -> u8 {
    const PAL: [[u8; 3]; 16] = [
        [0, 0, 0], [170, 0, 0], [0, 170, 0], [170, 85, 0],
        [0, 0, 170], [170, 0, 170], [0, 170, 170], [170, 170, 170],
        [85, 85, 85], [255, 85, 85], [85, 255, 85], [255, 255, 85],
        [85, 85, 255], [255, 85, 255], [85, 255, 255], [255, 255, 255],
    ];
    let mut best = 0u8;
    let mut best_d = u32::MAX;
    for (idx, p) in PAL.iter().enumerate() {
        let dr = r as i32 - p[0] as i32;
        let dg = g as i32 - p[1] as i32;
        let db = b as i32 - p[2] as i32;
        let d = (dr * dr + dg * dg + db * db) as u32;
        if d < best_d {
            best_d = d;
            best = idx as u8;
        }
    }
    best
}

#[inline]
#[allow(dead_code)]
pub fn apply_color(
    out: &mut Vec<u8>,
    backend: ColorBackend,
    last: &mut ActiveColor,
    r: u8,
    g: u8,
    b: u8,
    is_bg: bool,
    tol: u8,
) {
    match backend {
        ColorBackend::TrueColor => {
            if let ActiveColor::Rgb(lr, lg, lb) = *last {
                if lr.abs_diff(r) <= tol && lg.abs_diff(g) <= tol && lb.abs_diff(b) <= tol {
                    return;
                }
            }
            *last = ActiveColor::Rgb(r, g, b);
            out.extend_from_slice(if is_bg { b"\x1B[48;2;" } else { b"\x1B[38;2;" });
            write_u8(out, r);
            out.push(b';');
            write_u8(out, g);
            out.push(b';');
            write_u8(out, b);
            out.push(b'm');
        }
        ColorBackend::Color256 => {
            let idx = rgb_to_ansi256(r, g, b);
            if *last == ActiveColor::Ansi256(idx) {
                return;
            }
            *last = ActiveColor::Ansi256(idx);
            out.extend_from_slice(if is_bg { b"\x1B[48;5;" } else { b"\x1B[38;5;" });
            write_u8(out, idx);
            out.push(b'm');
        }
        ColorBackend::Color16 => {
            let idx = rgb_to_ansi16(r, g, b);
            if *last == ActiveColor::Ansi16(idx) {
                return;
            }
            *last = ActiveColor::Ansi16(idx);
            let code = if is_bg {
                if idx < 8 { 40 + idx } else { 100 + (idx - 8) }
            } else if idx < 8 {
                30 + idx
            } else {
                90 + (idx - 8)
            };
            out.extend_from_slice(b"\x1B[");
            write_u8(out, code);
            out.push(b'm');
        }
    }
}

#[inline]
pub fn apply_colors_pair(
    out: &mut Vec<u8>,
    backend: ColorBackend,
    last_fg: &mut ActiveColor,
    last_bg: &mut ActiveColor,
    fg: (u8, u8, u8),
    bg: (u8, u8, u8),
    need_fg: bool,
    tol: u8,
) {
    match backend {
        ColorBackend::TrueColor => {
            let fg_chg = need_fg
                && !matches!(
                    *last_fg,
                    ActiveColor::Rgb(lr, lg, lb)
                        if lr.abs_diff(fg.0) <= tol
                            && lg.abs_diff(fg.1) <= tol
                            && lb.abs_diff(fg.2) <= tol
                );
            let bg_chg = !matches!(
                *last_bg,
                ActiveColor::Rgb(lr, lg, lb)
                    if lr.abs_diff(bg.0) <= tol
                        && lg.abs_diff(bg.1) <= tol
                        && lb.abs_diff(bg.2) <= tol
            );
            if !fg_chg && !bg_chg {
                return;
            }
            out.extend_from_slice(b"\x1B[");
            if fg_chg {
                *last_fg = ActiveColor::Rgb(fg.0, fg.1, fg.2);
                out.extend_from_slice(b"38;2;");
                write_u8(out, fg.0);
                out.push(b';');
                write_u8(out, fg.1);
                out.push(b';');
                write_u8(out, fg.2);
                if bg_chg {
                    out.push(b';');
                }
            }
            if bg_chg {
                *last_bg = ActiveColor::Rgb(bg.0, bg.1, bg.2);
                out.extend_from_slice(b"48;2;");
                write_u8(out, bg.0);
                out.push(b';');
                write_u8(out, bg.1);
                out.push(b';');
                write_u8(out, bg.2);
            }
            out.push(b'm');
        }
        ColorBackend::Color256 => {
            let fi = if need_fg { rgb_to_ansi256(fg.0, fg.1, fg.2) } else { 0 };
            let bi = rgb_to_ansi256(bg.0, bg.1, bg.2);
            let fg_chg = need_fg && *last_fg != ActiveColor::Ansi256(fi);
            let bg_chg = *last_bg != ActiveColor::Ansi256(bi);
            if !fg_chg && !bg_chg {
                return;
            }
            out.extend_from_slice(b"\x1B[");
            if fg_chg {
                *last_fg = ActiveColor::Ansi256(fi);
                out.extend_from_slice(b"38;5;");
                write_u8(out, fi);
                if bg_chg {
                    out.push(b';');
                }
            }
            if bg_chg {
                *last_bg = ActiveColor::Ansi256(bi);
                out.extend_from_slice(b"48;5;");
                write_u8(out, bi);
            }
            out.push(b'm');
        }
        ColorBackend::Color16 => {
            let fi = if need_fg { rgb_to_ansi16(fg.0, fg.1, fg.2) } else { 0 };
            let bi = rgb_to_ansi16(bg.0, bg.1, bg.2);
            let fg_chg = need_fg && *last_fg != ActiveColor::Ansi16(fi);
            let bg_chg = *last_bg != ActiveColor::Ansi16(bi);
            if !fg_chg && !bg_chg {
                return;
            }
            out.extend_from_slice(b"\x1B[");
            if fg_chg {
                *last_fg = ActiveColor::Ansi16(fi);
                let fc = if fi < 8 { 30 + fi } else { 90 + (fi - 8) };
                write_u8(out, fc);
                if bg_chg {
                    out.push(b';');
                }
            }
            if bg_chg {
                *last_bg = ActiveColor::Ansi16(bi);
                let bc = if bi < 8 { 40 + bi } else { 100 + (bi - 8) };
                write_u8(out, bc);
            }
            out.push(b'm');
        }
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
pub fn cluster_braille_exact(px: &[[u8; 3]; 8]) -> (u8, (u8, u8, u8), (u8, u8, u8)) {
    let (mask, fg, bg) = cluster_octant_exact(px);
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

pub fn render_rgba_to_ansi(
    rgba: &[u8],
    stride: usize,
    img_w: u32,
    img_h: u32,
    cols: usize,
    rows: usize,
    mode: RenderMode,
    exact: bool,
    backend: ColorBackend,
) -> Vec<u8> {
    use std::io::Write;
    let cols = cols.max(1);
    let rows = rows.max(1);
    let (gw, gh) = match mode {
        RenderMode::Braille | RenderMode::Octant => (2usize, 4usize),
        RenderMode::Sextant => (2usize, 3usize),
    };
    let total_px_w = (cols * gw).max(1) as u64;
    let total_px_h = (rows * gh).max(1) as u64;

    let mut out = Vec::with_capacity(cols * rows * 24 + 64);
    out.extend_from_slice(b"\x1B[H");

    let mut last_fg = ActiveColor::None;
    let mut last_bg = ActiveColor::None;

    for cy in 0..rows {
        for cx in 0..cols {
            let mut px8 = [[0u8; 3]; 8];
            let mut px6 = [[0u8; 3]; 6];
            for gy in 0..gh {
                let sy = (((cy * gh + gy) as u64 * img_h as u64) / total_px_h)
                    .min(img_h.saturating_sub(1) as u64) as usize;
                for gx in 0..gw {
                    let sx = (((cx * gw + gx) as u64 * img_w as u64) / total_px_w)
                        .min(img_w.saturating_sub(1) as u64) as usize;
                    let off = sy.saturating_mul(stride).saturating_add(sx * 4);
                    let rgb = if off + 2 < rgba.len() {
                        [rgba[off], rgba[off + 1], rgba[off + 2]]
                    } else {
                        [0, 0, 0]
                    };
                    let i = gy * gw + gx;
                    if gh == 4 {
                        px8[i] = rgb;
                    } else {
                        px6[i] = rgb;
                    }
                }
            }

            let (mask, fg, bg, codepoint) = match mode {
                RenderMode::Octant => {
                    let (m, f, b) = if exact { cluster_octant_exact(&px8) } else { cluster_octant_fast(&px8) };
                    (m, f, b, mask_to_octant(m))
                }
                RenderMode::Braille => {
                    let (m, f, b) = if exact { cluster_braille_exact(&px8) } else { cluster_braille_fast(&px8) };
                    (m, f, b, mask_to_braille(m))
                }
                RenderMode::Sextant => {
                    let (m, f, b) = if exact { cluster_sextant_exact(&px6) } else { cluster_sextant_fast(&px6) };
                    (m, f, b, mask_to_sextant(m))
                }
            };

            let need_fg = mask != 0;
            apply_colors_pair(&mut out, backend, &mut last_fg, &mut last_bg, fg, bg, need_fg, 0);
            let ch = char::from_u32(codepoint).unwrap_or(' ');
            let mut tmp = [0u8; 4];
            let s = ch.encode_utf8(&mut tmp);
            out.extend_from_slice(s.as_bytes());
        }
        out.extend_from_slice(b"\x1B[0m\n");
        last_fg = ActiveColor::None;
        last_bg = ActiveColor::None;
    }

    let _ = out.flush();
    out
}

#[allow(dead_code)]
pub fn draw_splash(cols: i32, rows: i32, backend: ColorBackend) {
    use std::io::Write;
    const BIG_LOGO: &[&str] = &[
        " ██████╗ ██╗   ██╗██████╗  ██████╗ ██╗███╗   ██╗ ██████╗ ",
        "██╔════╝ ╚██╗ ██╔╝██╔══██╗██╔═══██╗██║████╗  ██║██╔════╝ ",
        "██║  ███╗ ╚████╔╝ ██████╔╝██║   ██║██║██╔██╗ ██║██║  ███╗",
        "██║   ██║  ╚██╔╝  ██╔══██╗██║   ██║██║██║╚██╗██║██║   ██║",
        "╚██████╔╝   ██║   ██║  ██║╚██████╔╝██║██║ ╚████║╚██████╔╝",
        " ╚═════╝    ╚═╝   ╚═╝  ╚═╝ ╚═════╝ ╚═╝╚═╝  ╚═══╝ ╚═════╝ ",
    ];
    const SMALL_LOGO: &[&str] = &[
        "  ___ _   _ ___  ___ ___ _  _  ___ ",
        r" / __| | | | _ \/ _ \_ _| \| |/ __|",
        "| (_ | |_| |   / (_) | || .` | (_ |",
        r" \___|\__, |_|_\\___/___|_|\_|\___|",
        "      |___/                        ",
    ];
    let logo = if cols >= 60 { BIG_LOGO } else { SMALL_LOGO };
    let sub1 = "text graphic buffer (no wayland / x11)";
    let sub2 = "@gyroing : github";

    let total_h = logo.len() as i32 + 3;
    let start_y = ((rows - total_h) / 2).max(1);

    let mut out = Vec::with_capacity(4096);
    out.extend_from_slice(b"\x1B[?2026h\x1B[0m\x1B[2J\x1B[H");

    let grad: &[(u8, u8, u8)] = &[
        (137, 220, 235),
        (116, 199, 236),
        (137, 180, 250),
        (180, 190, 254),
        (203, 166, 247),
        (245, 194, 231),
    ];

    let mut last_fg = ActiveColor::None;
    for (idx, line) in logo.iter().enumerate() {
        let w = line.chars().count() as i32;
        let x = ((cols - w) / 2).max(0) as usize + 1;
        let y = (start_y + idx as i32) as usize + 1;
        let (r, g, b) = grad[idx % grad.len()];
        out.extend_from_slice(b"\x1B[");
        write_usize(&mut out, y);
        out.push(b';');
        write_usize(&mut out, x);
        out.push(b'H');
        apply_color(&mut out, backend, &mut last_fg, r, g, b, false, 0);
        out.extend_from_slice(b"\x1B[1m");
        out.extend_from_slice(line.as_bytes());
    }

    let y1 = (start_y + logo.len() as i32 + 1) as usize + 1;
    let x1 = ((cols - sub1.len() as i32) / 2).max(0) as usize + 1;
    out.extend_from_slice(b"\x1B[0m\x1B[");
    write_usize(&mut out, y1);
    out.push(b';');
    write_usize(&mut out, x1);
    out.push(b'H');
    last_fg = ActiveColor::None;
    apply_color(&mut out, backend, &mut last_fg, 205, 214, 244, false, 0);
    out.extend_from_slice(sub1.as_bytes());

    let y2 = (start_y + logo.len() as i32 + 2) as usize + 1;
    let x2 = ((cols - sub2.len() as i32) / 2).max(0) as usize + 1;
    out.extend_from_slice(b"\x1B[");
    write_usize(&mut out, y2);
    out.push(b';');
    write_usize(&mut out, x2);
    out.push(b'H');
    last_fg = ActiveColor::None;
    apply_color(&mut out, backend, &mut last_fg, 166, 227, 161, false, 0);
    out.extend_from_slice(sub2.as_bytes());

    out.extend_from_slice(b"\x1B[0m\x1B[?2026l");
    let so = std::io::stdout();
    let mut so = so.lock();
    let _ = so.write_all(&out);
    let _ = so.flush();
}
