//! لایهٔ داخلی App Drawer با استایل مدرن سایبر/نارنجی روی پس‌زمینهٔ سیاه خالص
//! رندر متن با cosmic-text روی بافر BGRA `frame`، نمایش آیکون‌های PNG/XPM به روش dwc (با png::Decoder و XPM) و نوار ساعت و تاریخ در بالای پنل.

use crate::input::SecondLang;
use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

type RectPx = (i32, i32, i32, i32);

#[derive(Clone)]
pub struct RealIcon {
    pub w: usize,
    pub h: usize,
    pub bgra: Vec<u8>,
}

#[derive(Clone)]
pub struct AppItem {
    pub name: String,
    pub local_name: Option<String>,
    pub exec_parts: Vec<String>,
    pub exec_str: String,
    pub icon: Option<RealIcon>,
    pub search_blob: String,
}

pub enum DrawerAction {
    None,
    Redraw,
    Close,
    Launch(Vec<String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CalendarKind {
    Gregorian,
    Shamsi,
    Ghamari,
}

impl Default for CalendarKind {
    fn default() -> Self {
        CalendarKind::Gregorian
    }
}

pub fn parse_calendar_kind(s: &str) -> Option<CalendarKind> {
    match s.to_ascii_lowercase().as_str() {
        "gregorian" | "georgian" | "miladi" | "en" | "iso" => Some(CalendarKind::Gregorian),
        "shamsi" | "jalali" | "persian" | "solar" | "fa" => Some(CalendarKind::Shamsi),
        "ghamari" | "qamari" | "hijri" | "islamic" | "lunar" | "ar" => Some(CalendarKind::Ghamari),
        _ => None,
    }
}

pub struct TextEngine {
    font_system: FontSystem,
    swash_cache: SwashCache,
}

impl TextEngine {
    pub fn new() -> Self {
        Self {
            font_system: make_font_system(),
            swash_cache: SwashCache::new(),
        }
    }

    pub fn draw_text(
        &mut self,
        frame: &mut [u8],
        fw: i32,
        fh: i32,
        x: i32,
        y: i32,
        max_w: i32,
        text: &str,
        bgra: [u8; 4],
        px_size: f32,
    ) {
        if text.is_empty() || max_w <= 0 || fw <= 0 || fh <= 0 {
            return;
        }
        let line_h = (px_size * 1.35).ceil();
        let mut buffer = Buffer::new(&mut self.font_system, Metrics::new(px_size, line_h));
        buffer.set_size(&mut self.font_system, Some(max_w as f32), Some(line_h * 2.0));
        buffer.set_text(
            &mut self.font_system,
            text,
            Attrs::new().family(Family::SansSerif),
            Shaping::Advanced,
        );
        buffer.shape_until_scroll(&mut self.font_system, false);

        let col = Color::rgba(bgra[2], bgra[1], bgra[0], bgra[3]);
        let clip_r = (x + max_w).min(fw);

        buffer.draw(
            &mut self.font_system,
            &mut self.swash_cache,
            col,
            |gx, gy, gw, gh, color| {
                let a = color.a() as u32;
                if a == 0 {
                    return;
                }
                let r = color.r() as u32;
                let g = color.g() as u32;
                let b = color.b() as u32;
                let inv = 255 - a;

                let y0 = (y + gy).max(0);
                let y1 = (y + gy + gh as i32).min(fh);
                let x0 = (x + gx).max(x.max(0));
                let x1 = (x + gx + gw as i32).min(clip_r);

                for py in y0..y1 {
                    let row = (py * fw * 4) as usize;
                    for px in x0..x1 {
                        let di = row + (px * 4) as usize;
                        if a == 255 {
                            frame[di] = b as u8;
                            frame[di + 1] = g as u8;
                            frame[di + 2] = r as u8;
                            frame[di + 3] = 255;
                        } else {
                            frame[di] = ((b * a + frame[di] as u32 * inv + 127) / 255) as u8;
                            frame[di + 1] = ((g * a + frame[di + 1] as u32 * inv + 127) / 255) as u8;
                            frame[di + 2] = ((r * a + frame[di + 2] as u32 * inv + 127) / 255) as u8;
                            frame[di + 3] = 255;
                        }
                    }
                }
            },
        );
    }
}

fn make_font_system() -> FontSystem {
    let mut fs = std::panic::catch_unwind(FontSystem::new).unwrap_or_else(|_| {
        let mut db = cosmic_text::fontdb::Database::new();
        db.set_sans_serif_family("DejaVu Sans");
        db.set_monospace_family("DejaVu Sans Mono");
        FontSystem::new_with_locale_and_db("en-US".to_string(), db)
    });
    let mut dirs = Vec::new();
    if let Ok(p) = std::env::var("PREFIX") {
        dirs.push(format!("{}/share/fonts", p));
    }
    if let Ok(h) = std::env::var("HOME") {
        dirs.push(format!("{}/.local/share/fonts", h));
    }
    dirs.push("/system/fonts".to_string());
    dirs.push("/usr/share/fonts".to_string());
    for base in dirs {
        if !Path::new(&base).is_dir() {
            continue;
        }
        let mut stack = vec![PathBuf::from(base)];
        while let Some(dir) = stack.pop() {
            if let Ok(rd) = fs::read_dir(&dir) {
                for ent in rd.flatten() {
                    let path = ent.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("ttf") || e.eq_ignore_ascii_case("otf"))
                        == Some(true)
                    {
                        if let Ok(bytes) = fs::read(&path) {
                            fs.db_mut().load_font_data(bytes);
                        }
                    }
                }
            }
        }
    }
    fs
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ExitChoice {
    Confirm,
    Cancel,
    Reboot,
    PowerOff,
}

impl ExitChoice {
    pub const ALL: [ExitChoice; 4] = [
        ExitChoice::Confirm,
        ExitChoice::Cancel,
        ExitChoice::Reboot,
        ExitChoice::PowerOff,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ExitChoice::Confirm => "Confirm",
            ExitChoice::Cancel => "Cancel",
            ExitChoice::Reboot => "Reboot",
            ExitChoice::PowerOff => "Power Off",
        }
    }
}

pub enum ExitAction {
    None,
    Redraw,
    Cancel,
    ConfirmExit,
    Reboot,
    PowerOff,
}

#[derive(Default)]
pub struct ExitDialogState {
    pub open: bool,
    pub dirty: bool,
    pub selected: usize,
    panel_rect: RectPx,
    btn_rects: [RectPx; 4],
}

impl ExitDialogState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open_dialog(&mut self) {
        self.open = true;
        self.selected = 1;
        self.dirty = true;
    }

    pub fn close_dialog(&mut self) {
        self.open = false;
        self.dirty = false;
    }

    pub fn move_sel(&mut self, delta: isize) {
        self.selected = ((self.selected as isize) + delta).rem_euclid(4) as usize;
        self.dirty = true;
    }

    pub fn activate(&mut self) -> ExitAction {
        let choice = ExitChoice::ALL[self.selected.min(3)];
        self.close_dialog();
        match choice {
            ExitChoice::Confirm => ExitAction::ConfirmExit,
            ExitChoice::Cancel => ExitAction::Cancel,
            ExitChoice::Reboot => ExitAction::Reboot,
            ExitChoice::PowerOff => ExitAction::PowerOff,
        }
    }

    pub fn handle_mouse_px(&mut self, b: u32, px: i32, py: i32, release: bool) -> ExitAction {
        if b & 64 != 0 {
            let down = (b & 1) != 0;
            self.move_sel(if down { 1 } else { -1 });
            return ExitAction::Redraw;
        }
        if release || (b & 32) != 0 || (b & 3) != 0 {
            return ExitAction::None;
        }
        for (idx, &r) in self.btn_rects.iter().enumerate() {
            if pt_in(px, py, r) {
                self.selected = idx;
                return self.activate();
            }
        }
        let (x0, y0, pw, ph) = self.panel_rect;
        if pw > 0 && ph > 0 && !pt_in(px, py, (x0, y0, pw, ph)) {
            self.close_dialog();
            return ExitAction::Cancel;
        }
        ExitAction::None
    }

    pub fn draw_to_frame(
        &mut self,
        engine: &mut TextEngine,
        frame: &mut [u8],
        fw: i32,
        fh: i32,
        scale: i32,
        clear_bg: bool,
    ) {
        if fw <= 16 || fh <= 16 {
            return;
        }

        let sc = scale.max(1) as f32;
        let pad = (10.0 * sc).round() as i32;
        let btn_h = (34.0 * sc).round() as i32;
        let title_px = 14.5 * sc;
        let body_px = 12.0 * sc;
        let btn_px = 12.0 * sc;

        let min_w = (320.0 * sc) as i32;
        let max_w = (680.0 * sc) as i32;
        let pw = ((fw as f32 * 0.78) as i32)
            .clamp(min_w.min((fw - 12).max(120)), max_w.min((fw - 12).max(120)))
            .min((fw - 12).max(120));
        let ph = ((132.0 * sc) as i32).min((fh - 12).max(90));
        let px = ((fw - pw) / 2).max(6);
        let py = ((fh - ph) / 2).max(6);
        self.panel_rect = (px, py, pw, ph);

        // همان تم رنگی COSMIC
        let col_bg: [u8; 4] = [18, 12, 14, 255];
        let col_border: [u8; 4] = [238, 196, 124, 255];
        let col_sel_border: [u8; 4] = [246, 148, 178, 255];
        let col_text: [u8; 4] = [248, 240, 236, 255];
        let col_dim: [u8; 4] = [162, 142, 132, 255];

        if clear_bg {
            for px_slice in frame.chunks_exact_mut(4) {
                px_slice.copy_from_slice(&col_bg);
            }
        }

        fill_rect(frame, fw, fh, (px, py, pw, ph), col_bg);
        draw_border_px(
            frame,
            fw,
            fh,
            (px, py, pw, ph),
            col_border,
            (2.0 * sc).round().max(1.0) as i32,
        );

        engine.draw_text(
            frame,
            fw,
            fh,
            px + pad,
            py + pad,
            (pw - pad * 2).max(40),
            "Exit wlrun?",
            col_text,
            title_px,
        );
        engine.draw_text(
            frame,
            fw,
            fh,
            px + pad,
            py + pad + (22.0 * sc) as i32,
            (pw - pad * 2).max(40),
            "Select action and press Enter",
            col_dim,
            body_px,
        );

        let gap = (8.0 * sc).round().max(4.0) as i32;
        let inner_w = (pw - pad * 2 - gap * 3).max(40);
        let btn_w = (inner_w / 4).max(20);
        let by = py + ph - btn_h - pad;

        for (idx, choice) in ExitChoice::ALL.iter().enumerate() {
            let bx = px + pad + idx as i32 * (btn_w + gap);
            let br = (bx, by, btn_w, btn_h);
            self.btn_rects[idx] = br;
            let is_sel = idx == self.selected;
            fill_rect(frame, fw, fh, br, col_bg);
            let bcol = if is_sel { col_sel_border } else { col_border };
            let bthick = if is_sel {
                (2.0 * sc).round().max(2.0) as i32
            } else {
                1
            };
            draw_border_px(frame, fw, fh, br, bcol, bthick);
            engine.draw_text(
                frame,
                fw,
                fh,
                br.0 + (6.0 * sc) as i32,
                br.1 + (btn_h as f32 * 0.25) as i32,
                (br.2 - (10.0 * sc) as i32).max(12),
                choice.label(),
                col_text,
                btn_px,
            );
        }

        self.dirty = false;
    }
}

#[derive(Default)]
pub struct DrawerState {
    pub open: bool,
    pub dirty: bool,
    pub apps: Vec<AppItem>,
    pub filtered: Vec<usize>,
    pub query: String,
    pub selected: usize,
    pub scroll: usize,
    pub loaded: bool,
    panel_rect: RectPx,
    row_rects: Vec<RectPx>,
    vis_rows: usize,
}

impl DrawerState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ensure_loaded(&mut self, second_lang: Option<SecondLang>) {
        if !self.loaded {
            self.apps = scan_graphical_apps_dwc(second_lang);
            self.loaded = true;
            self.refresh_filter(second_lang);
        }
    }

    pub fn open_drawer(&mut self, second_lang: Option<SecondLang>) {
        self.ensure_loaded(second_lang);
        self.open = true;
        self.query.clear();
        self.selected = 0;
        self.scroll = 0;
        self.refresh_filter(second_lang);
        self.dirty = true;
    }

    pub fn close_drawer(&mut self) {
        self.open = false;
        self.dirty = false;
    }

    pub fn push_char(&mut self, ch: char, second_lang: Option<SecondLang>) {
        if self.query.chars().count() >= 96 {
            return;
        }
        self.query.push(ch);
        self.refresh_filter(second_lang);
        self.dirty = true;
    }

    pub fn backspace(&mut self, second_lang: Option<SecondLang>) {
        if self.query.pop().is_some() {
            self.refresh_filter(second_lang);
            self.dirty = true;
        }
    }

    pub fn clear_query(&mut self, second_lang: Option<SecondLang>) {
        if !self.query.is_empty() {
            self.query.clear();
            self.refresh_filter(second_lang);
            self.dirty = true;
        }
    }

    pub fn delete_word(&mut self, second_lang: Option<SecondLang>) {
        if self.query.is_empty() {
            return;
        }
        while self.query.ends_with(' ') {
            self.query.pop();
        }
        while let Some(c) = self.query.chars().last() {
            if c == ' ' {
                break;
            }
            self.query.pop();
        }
        self.refresh_filter(second_lang);
        self.dirty = true;
    }

    pub fn move_sel(&mut self, delta: isize) {
        let len = self.filtered.len();
        if len == 0 {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        let next = (self.selected as isize + delta).rem_euclid(len as isize) as usize;
        self.selected = next;
        self.dirty = true;
    }

    pub fn activate_selected(&self) -> Option<Vec<String>> {
        if let Some(&idx) = self.filtered.get(self.selected) {
            if let Some(app) = self.apps.get(idx) {
                return Some(app.exec_parts.clone());
            }
        }
        let trimmed = self.query.trim();
        if !trimmed.is_empty() {
            let parts: Vec<String> = trimmed.split_whitespace().map(String::from).collect();
            if !parts.is_empty() {
                return Some(parts);
            }
        }
        None
    }

    pub fn refresh_filter(&mut self, second_lang: Option<SecondLang>) {
        let q_raw = self.query.trim();
        if q_raw.is_empty() {
            self.filtered = (0..self.apps.len()).collect();
            self.selected = 0;
            self.scroll = 0;
            return;
        }

        let q_low = q_raw.to_lowercase();
        let mut alt_queries: Vec<String> = Vec::new();
        if let Some(lang) = second_lang {
            let latin = map_str_to_latin(&q_low, lang);
            if !latin.is_empty() && latin != q_low {
                alt_queries.push(latin);
            }
            let local = map_str_to_lang(&q_low, lang);
            if !local.is_empty() && local != q_low {
                alt_queries.push(local);
            }
        } else {
            let latin = map_str_to_latin(&q_low, SecondLang::Persian);
            if !latin.is_empty() && latin != q_low {
                alt_queries.push(latin);
            }
        }

        let mut scored: Vec<(i32, usize)> = Vec::new();
        for (idx, app) in self.apps.iter().enumerate() {
            let mut best = score_app(app, &q_low);
            for aq in &alt_queries {
                let s = score_app(app, aq);
                if s > 0 {
                    let adj = (s - 5).max(1);
                    if adj > best {
                        best = adj;
                    }
                }
            }
            if best > 0 {
                scored.push((best, idx));
            }
        }

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        self.filtered = scored.into_iter().map(|(_, idx)| idx).collect();
        self.selected = 0;
        self.scroll = 0;
    }

    pub fn handle_mouse_px(
        &mut self,
        b: u32,
        px: i32,
        py: i32,
        release: bool,
        has_windows: bool,
    ) -> DrawerAction {
        if b & 64 != 0 {
            let down = (b & 1) != 0;
            self.move_sel(if down { 1 } else { -1 });
            return DrawerAction::Redraw;
        }
        if release || (b & 32) != 0 || (b & 3) != 0 {
            return DrawerAction::None;
        }

        let (x0, y0, pw, ph) = self.panel_rect;
        if pw <= 0 || ph <= 0 {
            return DrawerAction::None;
        }
        let inside = px >= x0 && px < x0 + pw && py >= y0 && py < y0 + ph;
        if !inside {
            if has_windows {
                self.close_drawer();
                return DrawerAction::Close;
            }
            return DrawerAction::None;
        }

        for (pos, r) in self.row_rects.iter().enumerate() {
            if pt_in(px, py, *r) {
                let idx = self.scroll + pos;
                if idx < self.filtered.len() {
                    self.selected = idx;
                    if let Some(argv) = self.activate_selected() {
                        self.close_drawer();
                        return DrawerAction::Launch(argv);
                    }
                } else if self.filtered.is_empty() && pos == 0 {
                    if let Some(argv) = self.activate_selected() {
                        self.close_drawer();
                        return DrawerAction::Launch(argv);
                    }
                }
            }
        }
        DrawerAction::None
    }

    /// رسم پنل Drawer (همراه با ساعت و تاریخ بالا، عرض پهن COSMIC و آیکون‌های پیکسلی) روی بافر BGRA `frame`
    #[allow(clippy::too_many_arguments)]
    pub fn draw_to_frame(
        &mut self,
        engine: &mut TextEngine,
        frame: &mut [u8],
        fw: i32,
        fh: i32,
        scale: i32,
        second_lang: Option<SecondLang>,
        lang_active: bool,
        calendar: CalendarKind,
        win_count: usize,
        clear_bg: bool,
    ) {
        if fw <= 16 || fh <= 16 {
            return;
        }

        let sc = scale.max(1) as f32;
        let clock_h = (22.0 * sc).round() as i32;
        let search_h = (28.0 * sc).round() as i32;
        let row_h = (34.0 * sc).round() as i32;
        let pad = (8.0 * sc).round() as i32;
        let font_px = 13.5 * sc;
        let sub_px = 11.0 * sc;

        // عرض پهن مدرن (تا ۹۲٪ عرض صفحه و تا ۱۲۰۰ پیکسل)
        let min_w = (280.0 * sc) as i32;
        let max_w = (1200.0 * sc) as i32;
        let pw = ((fw as f32 * 0.92) as i32)
            .clamp(min_w.min((fw - 12).max(120)), max_w.min((fw - 12).max(120)))
            .min((fw - 12).max(120));

        let max_panel_h = (fh - 12).max(clock_h + search_h + row_h + pad * 3 + 6);
        let max_list_h = (max_panel_h - clock_h - search_h - pad * 3 - 6).max(row_h);
        let vis_rows = (max_list_h / row_h).max(1) as usize;
        self.vis_rows = vis_rows;

        let ph = (clock_h + search_h + (vis_rows as i32) * row_h + pad * 3 + 6).min(fh.saturating_sub(8).max(16));
        let px = ((fw - pw) / 2).max(4);
        let py = ((fh - ph) / 2).max(4);
        self.panel_rect = (px, py, pw, ph);

        if self.filtered.is_empty() {
            self.selected = 0;
            self.scroll = 0;
        } else {
            if self.selected >= self.filtered.len() {
                self.selected = self.filtered.len() - 1;
            }
            if self.selected < self.scroll {
                self.scroll = self.selected;
            } else if self.selected >= self.scroll + vis_rows {
                self.scroll = self.selected + 1 - vis_rows;
            }
        }

        // تم رنگی COSMIC در بافر BGRA [B, G, R, A] با حفظ دقیق همان الگو و چیدمان پنل
        let col_pure_black: [u8; 4] = [18, 12, 14, 255];        // پس‌زمینهٔ کیهانی تیره (#0e0c12)
        let col_cyber_orange: [u8; 4] = [238, 196, 124, 255];    // فیروزه‌ای COSMIC (#7cc4ee)
        let col_neon_red_orange: [u8; 4] = [246, 148, 178, 255]; // بنفش سحابی/نئون COSMIC (#b294f6)
        let col_white: [u8; 4] = [248, 240, 236, 255];           // متن روشن کیهانی (#ecf0f8)
        let col_dim: [u8; 4] = [162, 142, 132, 255];             // متن ثانویهٔ کیهانی (#848ea2)
        let col_ok: [u8; 4] = [168, 226, 158, 255];              // سبز ملایم COSMIC (#9ee2a8)

        if clear_bg {
            for px_slice in frame.chunks_exact_mut(4) {
                px_slice.copy_from_slice(&col_pure_black);
            }
        }

        // داخل پنل کاملاً سیاه خالص + کادر نارنجی سایبر
        fill_rect(frame, fw, fh, (px, py, pw, ph), col_pure_black);
        let outer_thick = (2.0 * sc).round().max(1.0) as i32;
        draw_border_px(frame, fw, fh, (px, py, pw, ph), col_cyber_orange, outer_thick);

        // 0) نوار ساعت و تاریخ در بالای کادر
        let clock_r = (px + pad, py + pad, pw - pad * 2, clock_h);
        fill_rect(frame, fw, fh, clock_r, col_pure_black);
        draw_border_px(frame, fw, fh, clock_r, col_cyber_orange, 1);
        let clock_txt = current_clock_date_str(calendar);
        let win_txt = if win_count > 0 {
            format!("[W:{}]", win_count)
        } else {
            String::new()
        };
        engine.draw_text(
            frame,
            fw,
            fh,
            clock_r.0 + pad,
            clock_r.1 + (clock_h as f32 * 0.22) as i32,
            (clock_r.2 - pad * 4 - (68.0 * sc) as i32).max(40),
            &clock_txt,
            col_white,
            sub_px,
        );
        if !win_txt.is_empty() {
            engine.draw_text(
                frame,
                fw,
                fh,
                clock_r.0 + clock_r.2 - (72.0 * sc) as i32,
                clock_r.1 + (clock_h as f32 * 0.22) as i32,
                (68.0 * sc) as i32,
                &win_txt,
                col_cyber_orange,
                sub_px,
            );
        }

        // 1) کادر جستجو و نشانگر زبان/تعداد
        let search_y = py + pad * 2 + clock_h;
        let search_r = (px + pad, search_y, pw - pad * 2, search_h);
        fill_rect(frame, fw, fh, search_r, col_pure_black);
        draw_border_px(frame, fw, fh, search_r, col_cyber_orange, 1);

        let badge = match (second_lang, lang_active) {
            (Some(SecondLang::Persian), true) => "[FA]",
            (Some(SecondLang::Arabic), true) => "[AR]",
            (Some(_), false) => "[EN]",
            (None, _) => "",
        };
        let meta_txt = if badge.is_empty() {
            format!("{}/{}", self.filtered.len(), self.apps.len())
        } else {
            format!("{} {}/{}", badge, self.filtered.len(), self.apps.len())
        };
        let meta_w = (100.0 * sc) as i32;
        let q_display = if self.query.is_empty() {
            "Search or type command...".to_string()
        } else {
            format!("❯ {}▌", self.query)
        };
        let q_col = if self.query.is_empty() { col_dim } else { col_white };
        engine.draw_text(
            frame,
            fw,
            fh,
            search_r.0 + pad,
            search_r.1 + (search_h as f32 * 0.24) as i32,
            (search_r.2 - pad * 3 - meta_w).max(40),
            &q_display,
            q_col,
            font_px,
        );
        let badge_col = if lang_active { col_ok } else { col_white };
        engine.draw_text(
            frame,
            fw,
            fh,
            search_r.0 + search_r.2 - meta_w - pad / 2,
            search_r.1 + (search_h as f32 * 0.26) as i32,
            meta_w,
            &meta_txt,
            badge_col,
            sub_px,
        );

        // 2) لیست برنامه‌ها با آیکون پیکسلی (داخل سیاه خالص؛ وقتی سلکت شد فقط دورش نئون نارنجی به سرخ می‌شود)
        let list_y = search_y + search_h + pad;
        let icon_sz = (row_h - (6.0 * sc) as i32).max((16.0 * sc) as i32);
        self.row_rects.clear();

        for pos in 0..vis_rows {
            let ry = list_y + pos as i32 * row_h;
            let rr = (
                px + pad,
                ry,
                pw - pad * 2,
                row_h - (3.0 * sc).round().max(1.0) as i32,
            );
            self.row_rects.push(rr);

            let item_idx = self.scroll + pos;
            if let Some(&app_i) = self.filtered.get(item_idx) {
                let app = &self.apps[app_i];
                let is_sel = item_idx == self.selected;
                fill_rect(frame, fw, fh, rr, col_pure_black);
                if is_sel {
                    let sel_thick = (2.0 * sc).round().max(2.0) as i32;
                    draw_border_px(frame, fw, fh, rr, col_neon_red_orange, sel_thick);
                }

                let ix = rr.0 + (8.0 * sc) as i32;
                let iy = rr.1 + (rr.3 - icon_sz) / 2;
                if let Some(ref ic) = app.icon {
                    blit_scaled_bgra(frame, fw, fh, &ic.bgra, ic.w, ic.h, (ix, iy, icon_sz, icon_sz));
                }

                let label = if let Some(ref ln) = app.local_name {
                    if ln != &app.name {
                        format!("{} — {}", app.name, ln)
                    } else {
                        app.name.clone()
                    }
                } else {
                    app.name.clone()
                };
                let tx = ix + icon_sz + (10.0 * sc) as i32;
                let tw = (rr.0 + rr.2 - tx - pad).max(40);
                engine.draw_text(
                    frame,
                    fw,
                    fh,
                    tx,
                    rr.1 + (rr.3 as f32 * 0.22) as i32,
                    tw,
                    &label,
                    col_white,
                    font_px,
                );
            } else if self.filtered.is_empty() && pos == 0 && !self.query.trim().is_empty() {
                fill_rect(frame, fw, fh, rr, col_pure_black);
                draw_border_px(frame, fw, fh, rr, col_neon_red_orange, 2);
                let run_msg = format!("Run: {}", self.query.trim());
                engine.draw_text(
                    frame,
                    fw,
                    fh,
                    rr.0 + pad,
                    rr.1 + (rr.3 as f32 * 0.22) as i32,
                    (rr.2 - pad * 2).max(40),
                    &run_msg,
                    col_white,
                    font_px,
                );
            }
        }

        self.dirty = false;
    }
}

pub fn current_clock_minute() -> i64 {
    unsafe {
        let mut tv: libc::timeval = std::mem::zeroed();
        if libc::gettimeofday(&mut tv, std::ptr::null_mut()) == 0 {
            return (tv.tv_sec as i64) / 60;
        }
    }
    0
}

fn gregorian_to_jdn(gy: i32, gm: i32, gd: i32) -> i32 {
    let a = (14 - gm) / 12;
    let y = gy + 4800 - a;
    let m = gm + 12 * a - 3;
    gd + (153 * m + 2) / 5 + 365 * y + y / 4 - y / 100 + y / 400 - 32045
}

fn gregorian_to_shamsi(gy: i32, gm: i32, gd: i32) -> (i32, i32, i32) {
    const G_D_M: [i32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let gy2 = if gm > 2 { gy + 1 } else { gy };
    let mut days = 355666
        + (365 * gy)
        + ((gy2 + 3) / 4)
        - ((gy2 + 99) / 100)
        + ((gy2 + 399) / 400)
        + gd
        + G_D_M[(gm - 1).clamp(0, 11) as usize];
    let mut jy = -1595 + (33 * (days / 12053));
    days %= 12053;
    jy += 4 * (days / 1461);
    days %= 1461;
    if days > 365 {
        jy += (days - 1) / 365;
        days = (days - 1) % 365;
    }
    let (jm, jd) = if days < 186 {
        (1 + (days / 31), 1 + (days % 31))
    } else {
        (7 + ((days - 186) / 30), 1 + ((days - 186) % 30))
    };
    (jy, jm, jd)
}

fn jdn_to_ghamari(jdn: i32) -> (i32, i32, i32) {
    let mut l = jdn - 1948440 + 10632;
    let n = (l - 1) / 10631;
    l = l - 10631 * n + 354;
    let j = ((10985 - l) / 5316) * ((50 * l) / 17719) + (l / 5670) * ((43 * l) / 15238);
    l = l - ((30 - j) / 15) * ((17719 * j) / 50) - (j / 16) * ((15238 * j) / 43) + 29;
    let hm = (24 * l) / 709;
    let hd = l - (709 * hm) / 24;
    let hy = 30 * n + j - 30;
    (hy, hm, hd)
}

fn current_clock_date_str(calendar: CalendarKind) -> String {
    unsafe {
        let mut tv: libc::timeval = std::mem::zeroed();
        if libc::gettimeofday(&mut tv, std::ptr::null_mut()) == 0 {
            let mut tm: libc::tm = std::mem::zeroed();
            let t = tv.tv_sec as libc::time_t;
            if !libc::localtime_r(&t, &mut tm).is_null() {
                let gy = tm.tm_year + 1900;
                let gm = tm.tm_mon + 1;
                let gd = tm.tm_mday;
                let widx = (tm.tm_wday as usize).min(6);
                match calendar {
                    CalendarKind::Gregorian => {
                        const WDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
                        const MONTHS: [&str; 12] = [
                            "Jan", "Feb", "Mar", "Apr", "May", "Jun",
                            "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
                        ];
                        let mo = MONTHS.get(tm.tm_mon as usize).copied().unwrap_or("???");
                        return format!(
                            "{:02}:{:02}  ·  {} {} {:02}, {}",
                            tm.tm_hour, tm.tm_min, WDAYS[widx], mo, gd, gy
                        );
                    }
                    CalendarKind::Shamsi => {
                        const WDAYS_FA: [&str; 7] = [
                            "یکشنبه", "دوشنبه", "سه‌شنبه", "چهارشنبه", "پنجشنبه", "جمعه", "شنبه",
                        ];
                        const MONTHS_FA: [&str; 12] = [
                            "فروردین", "اردیبهشت", "خرداد", "تیر", "مرداد", "شهریور",
                            "مهر", "آبان", "آذر", "دی", "بهمن", "اسفند",
                        ];
                        let (jy, jm, jd) = gregorian_to_shamsi(gy, gm, gd);
                        let mo = MONTHS_FA.get((jm - 1).clamp(0, 11) as usize).copied().unwrap_or("");
                        return format!(
                            "{:02}:{:02}  ·  {} {} {} {}",
                            tm.tm_hour, tm.tm_min, WDAYS_FA[widx], jd, mo, jy
                        );
                    }
                    CalendarKind::Ghamari => {
                        const WDAYS_AR: [&str; 7] = [
                            "الأحد", "الإثنين", "الثلاثاء", "الأربعاء", "الخميس", "الجمعة", "السبت",
                        ];
                        const MONTHS_AR: [&str; 12] = [
                            "محرم", "صفر", "ربیع‌الاول", "ربیع‌الثانی", "جمادی‌الاول", "جمادی‌الثانی",
                            "رجب", "شعبان", "رمضان", "شوال", "ذیقعده", "ذیحجه",
                        ];
                        let jdn = gregorian_to_jdn(gy, gm, gd);
                        let (hy, hm, hd) = jdn_to_ghamari(jdn);
                        let mo = MONTHS_AR.get((hm - 1).clamp(0, 11) as usize).copied().unwrap_or("");
                        return format!(
                            "{:02}:{:02}  ·  {} {} {} {}",
                            tm.tm_hour, tm.tm_min, WDAYS_AR[widx], hd, mo, hy
                        );
                    }
                }
            }
        }
    }
    "--:--".to_string()
}

fn pt_in(x: i32, y: i32, r: RectPx) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

fn fill_rect(frame: &mut [u8], fw: i32, fh: i32, r: RectPx, bgra: [u8; 4]) {
    let x0 = r.0.max(0);
    let y0 = r.1.max(0);
    let x1 = (r.0 + r.2).min(fw);
    let y1 = (r.1 + r.3).min(fh);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    for y in y0..y1 {
        let row = (y * fw * 4) as usize;
        for x in x0..x1 {
            let i = row + (x * 4) as usize;
            frame[i..i + 4].copy_from_slice(&bgra);
        }
    }
}

fn draw_border_px(frame: &mut [u8], fw: i32, fh: i32, r: RectPx, bgra: [u8; 4], thick: i32) {
    let (x, y, w, h) = r;
    let t = thick.max(1);
    fill_rect(frame, fw, fh, (x, y, w, t), bgra);
    fill_rect(frame, fw, fh, (x, y + h - t, w, t), bgra);
    fill_rect(frame, fw, fh, (x, y, t, h), bgra);
    fill_rect(frame, fw, fh, (x + w - t, y, t, h), bgra);
}

/// رندر آیکون به سبک dwc با فیلتر Bilinear و Premultiplied Alpha روی بافر BGRA
fn blit_scaled_bgra(
    frame: &mut [u8],
    fw: i32,
    fh: i32,
    src: &[u8],
    sw: usize,
    sh: usize,
    dst_r: RectPx,
) {
    let (dx, dy, dw, dh) = dst_r;
    if sw == 0 || sh == 0 || dw <= 0 || dh <= 0 || src.len() < sw * sh * 4 {
        return;
    }
    for py in 0..dh {
        let fy = dy + py;
        if fy < 0 || fy >= fh {
            continue;
        }
        let v = ((py as f32 + 0.5) * (sh as f32) / (dh as f32) - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = v.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let ty = v - y0 as f32;

        for px in 0..dw {
            let fx = dx + px;
            if fx < 0 || fx >= fw {
                continue;
            }
            let u = ((px as f32 + 0.5) * (sw as f32) / (dw as f32) - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = u.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let tx = u - x0 as f32;

            let i00 = (y0 * sw + x0) * 4;
            let i10 = (y0 * sw + x1) * 4;
            let i01 = (y1 * sw + x0) * 4;
            let i11 = (y1 * sw + x1) * 4;

            let w00 = (1.0 - tx) * (1.0 - ty);
            let w10 = tx * (1.0 - ty);
            let w01 = (1.0 - tx) * ty;
            let w11 = tx * ty;

            let a00 = src[i00 + 3] as f32 * w00;
            let a10 = src[i10 + 3] as f32 * w10;
            let a01 = src[i01 + 3] as f32 * w01;
            let a11 = src[i11 + 3] as f32 * w11;
            let sa = a00 + a10 + a01 + a11;
            if sa < 1.0 {
                continue;
            }
            let sb = (src[i00] as f32 * a00
                + src[i10] as f32 * a10
                + src[i01] as f32 * a01
                + src[i11] as f32 * a11)
                / sa;
            let sg = (src[i00 + 1] as f32 * a00
                + src[i10 + 1] as f32 * a10
                + src[i01 + 1] as f32 * a01
                + src[i11 + 1] as f32 * a11)
                / sa;
            let sr = (src[i00 + 2] as f32 * a00
                + src[i10 + 2] as f32 * a10
                + src[i01 + 2] as f32 * a01
                + src[i11 + 2] as f32 * a11)
                / sa;

            let a = (sa.round() as u32).min(255);
            let di = ((fy * fw + fx) * 4) as usize;
            if a == 255 {
                frame[di] = sb.round().clamp(0.0, 255.0) as u8;
                frame[di + 1] = sg.round().clamp(0.0, 255.0) as u8;
                frame[di + 2] = sr.round().clamp(0.0, 255.0) as u8;
                frame[di + 3] = 255;
            } else {
                let inv = 255 - a;
                frame[di] = ((sb as u32 * a + frame[di] as u32 * inv + 127) / 255).min(255) as u8;
                frame[di + 1] = ((sg as u32 * a + frame[di + 1] as u32 * inv + 127) / 255).min(255) as u8;
                frame[di + 2] = ((sr as u32 * a + frame[di + 2] as u32 * inv + 127) / 255).min(255) as u8;
                frame[di + 3] = 255;
            }
        }
    }
}

fn score_app(app: &AppItem, q: &str) -> i32 {
    if q.is_empty() {
        return 1;
    }
    let name_l = app.name.to_lowercase();
    if name_l == q {
        return 1000;
    }
    if name_l.starts_with(q) {
        return 500 - (name_l.len() as i32).min(100);
    }
    if let Some(ref ln) = app.local_name {
        let ln_l = ln.to_lowercase();
        if ln_l == q {
            return 950;
        }
        if ln_l.starts_with(q) {
            return 480;
        }
        if ln_l.contains(q) {
            return 320;
        }
    }
    let exec_l = app.exec_str.to_lowercase();
    if exec_l.starts_with(q) {
        return 420;
    }
    if name_l.contains(q) {
        return 300;
    }
    if exec_l.contains(q) {
        return 220;
    }
    if app.search_blob.contains(q) {
        return 140;
    }
    if fuzzy_subseq(&name_l, q) || fuzzy_subseq(&exec_l, q) {
        return 80;
    }
    0
}

fn fuzzy_subseq(hay: &str, needle: &str) -> bool {
    let mut it = hay.chars();
    for nc in needle.chars() {
        if !it.any(|hc| hc == nc) {
            return false;
        }
    }
    true
}

pub fn map_ascii_to_lang(b: u8, lang: SecondLang) -> Option<char> {
    match lang {
        SecondLang::Persian => match b {
            b'q' => Some('ض'), b'w' => Some('ص'), b'e' => Some('ث'), b'r' => Some('ق'),
            b't' => Some('ف'), b'y' => Some('غ'), b'u' => Some('ع'), b'i' => Some('ه'),
            b'o' => Some('خ'), b'p' => Some('ح'), b'[' => Some('ج'), b']' => Some('چ'),
            b'a' => Some('ش'), b's' => Some('س'), b'd' => Some('ی'), b'f' => Some('ب'),
            b'g' => Some('ل'), b'h' => Some('ا'), b'j' => Some('ت'), b'k' => Some('ن'),
            b'l' => Some('م'), b';' => Some('ک'), b'\'' => Some('گ'), b'\\' => Some('پ'),
            b'z' => Some('ظ'), b'x' => Some('ط'), b'c' => Some('ز'), b'v' => Some('ر'),
            b'b' => Some('ذ'), b'n' => Some('د'), b'm' => Some('ئ'), b',' => Some('و'),
            b'C' => Some('ژ'), b'H' => Some('آ'), b'M' => Some('ء'),
            b'0' => Some('۰'), b'1' => Some('۱'), b'2' => Some('۲'), b'3' => Some('۳'),
            b'4' => Some('۴'), b'5' => Some('۵'), b'6' => Some('۶'), b'7' => Some('۷'),
            b'8' => Some('۸'), b'9' => Some('۹'),
            _ => None,
        },
        SecondLang::Arabic => match b {
            b'q' => Some('ض'), b'w' => Some('ص'), b'e' => Some('ث'), b'r' => Some('ق'),
            b't' => Some('ف'), b'y' => Some('غ'), b'u' => Some('ع'), b'i' => Some('ه'),
            b'o' => Some('خ'), b'p' => Some('ح'), b'[' => Some('ج'), b']' => Some('د'),
            b'a' => Some('ش'), b's' => Some('س'), b'd' => Some('ي'), b'f' => Some('ب'),
            b'g' => Some('ل'), b'h' => Some('ا'), b'j' => Some('ت'), b'k' => Some('ن'),
            b'l' => Some('م'), b';' => Some('ك'), b'\'' => Some('ط'), b'\\' => Some('ذ'),
            b'z' => Some('ئ'), b'x' => Some('ء'), b'c' => Some('ؤ'), b'v' => Some('ر'),
            b'b' => Some('ل'), b'n' => Some('ى'), b'm' => Some('ة'),
            b',' => Some('و'), b'.' => Some('ز'), b'/' => Some('ظ'),
            _ => None,
        },
    }
}

fn map_lang_to_latin(c: char, lang: SecondLang) -> Option<char> {
    match lang {
        SecondLang::Persian => match c {
            'ض' => Some('q'), 'ص' => Some('w'), 'ث' => Some('e'), 'ق' => Some('r'),
            'ف' => Some('t'), 'غ' => Some('y'), 'ع' => Some('u'), 'ه' => Some('i'),
            'خ' => Some('o'), 'ح' => Some('p'), 'ج' => Some('['), 'چ' => Some(']'),
            'ش' => Some('a'), 'س' => Some('s'), 'ی' | 'ي' => Some('d'), 'ب' => Some('f'),
            'ل' => Some('g'), 'ا' | 'آ' => Some('h'), 'ت' => Some('j'), 'ن' => Some('k'),
            'م' => Some('l'), 'ک' | 'ك' => Some(';'), 'گ' => Some('\''), 'پ' => Some('\\'),
            'ظ' => Some('z'), 'ط' => Some('x'), 'ز' | 'ژ' => Some('c'), 'ر' => Some('v'),
            'ذ' => Some('b'), 'د' => Some('n'), 'ئ' => Some('m'), 'و' => Some(','),
            '۰' => Some('0'), '۱' => Some('1'), '۲' => Some('2'), '۳' => Some('3'),
            '۴' => Some('4'), '۵' => Some('5'), '۶' => Some('6'), '۷' => Some('7'),
            '۸' => Some('8'), '۹' => Some('9'),
            _ => None,
        },
        SecondLang::Arabic => match c {
            'ض' => Some('q'), 'ص' => Some('w'), 'ث' => Some('e'), 'ق' => Some('r'),
            'ف' => Some('t'), 'غ' => Some('y'), 'ع' => Some('u'), 'ه' => Some('i'),
            'خ' => Some('o'), 'ح' => Some('p'), 'ج' => Some('['), 'د' => Some(']'),
            'ش' => Some('a'), 'س' => Some('s'), 'ي' | 'ی' => Some('d'), 'ب' => Some('f'),
            'ل' => Some('g'), 'ا' | 'أ' | 'إ' | 'آ' => Some('h'), 'ت' => Some('j'), 'ن' => Some('k'),
            'م' => Some('l'), 'ك' | 'ک' => Some(';'), 'ط' => Some('\''), 'ذ' => Some('\\'),
            'ئ' => Some('z'), 'ء' => Some('x'), 'ؤ' => Some('c'), 'ر' => Some('v'),
            'ى' => Some('n'), 'ة' => Some('m'), 'و' => Some(','), 'ز' => Some('.'),
            'ظ' => Some('/'),
            _ => None,
        },
    }
}

fn map_str_to_latin(s: &str, lang: SecondLang) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        out.push(map_lang_to_latin(c, lang).unwrap_or(c));
    }
    out
}

fn map_str_to_lang(s: &str, lang: SecondLang) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for c in s.chars() {
        if c.is_ascii() {
            out.push(map_ascii_to_lang(c as u8, lang).unwrap_or(c));
        } else {
            out.push(c);
        }
    }
    out
}

fn command_exists_dwc(cmd: &str) -> bool {
    let path_var = std::env::var("PATH").unwrap_or_default();
    for p in path_var.split(':') {
        if p.is_empty() {
            continue;
        }
        if PathBuf::from(p).join(cmd).is_file() {
            return true;
        }
    }
    false
}

fn parse_desktop_exec_dwc(raw: &str) -> Vec<String> {
    let mut cleaned = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            let _ = chars.next();
        } else {
            cleaned.push(c);
        }
    }
    cleaned.split_whitespace().map(String::from).collect()
}

/// لود ایمن PNG دقیقاً به سبک dwc (`png::Decoder` با `EXPAND` و `STRIP_16` و تبدیل به BGRA)
fn load_png_safe_dwc(path: &Path) -> Option<RealIcon> {
    let file = fs::File::open(path).ok()?;
    let mut decoder = png::Decoder::new(file);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let info_w = reader.info().width as usize;
    let info_h = reader.info().height as usize;
    if info_w == 0 || info_h == 0 || info_w > 512 || info_h > 512 {
        return None;
    }
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let raw = &buf[..info.buffer_size()];
    let w = info.width as usize;
    let h = info.height as usize;

    let mut bgra = vec![0u8; w * h * 4];
    match info.color_type {
        png::ColorType::Rgba => {
            for (dst, src) in bgra.chunks_exact_mut(4).zip(raw.chunks_exact(4)) {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = src[3];
            }
        }
        png::ColorType::Rgb => {
            for (dst, src) in bgra.chunks_exact_mut(4).zip(raw.chunks_exact(3)) {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = 255;
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for (dst, src) in bgra.chunks_exact_mut(4).zip(raw.chunks_exact(2)) {
                dst[0] = src[0];
                dst[1] = src[0];
                dst[2] = src[0];
                dst[3] = src[1];
            }
        }
        png::ColorType::Grayscale => {
            for (dst, &v) in bgra.chunks_exact_mut(4).zip(raw.iter()) {
                dst[0] = v;
                dst[1] = v;
                dst[2] = v;
                dst[3] = 255;
            }
        }
        _ => return None,
    }
    Some(RealIcon { w, h, bgra })
}

/// پارس XPM دقیقاً به سبک dwc
fn parse_xpm_to_bgra_dwc(text: &str) -> Option<RealIcon> {
    let mut lines = Vec::new();
    for line in text.lines() {
        if let Some(q1) = line.find('"') {
            if let Some(q2) = line[q1 + 1..].find('"') {
                lines.push(&line[q1 + 1..q1 + 1 + q2]);
            }
        }
    }
    if lines.is_empty() {
        return None;
    }
    let header_parts: Vec<&str> = lines[0].split_whitespace().collect();
    if header_parts.len() < 4 {
        return None;
    }
    let w: usize = header_parts[0].parse().ok()?;
    let h: usize = header_parts[1].parse().ok()?;
    let ncolors: usize = header_parts[2].parse().ok()?;
    let cpp: usize = header_parts[3].parse().ok()?;
    if w == 0 || h == 0 || w > 128 || h > 128 || cpp == 0 || lines.len() < 1 + ncolors + h {
        return None;
    }

    let mut cmap: HashMap<String, (bool, [u8; 4])> = HashMap::new();
    for c_line in &lines[1..1 + ncolors] {
        if c_line.len() < cpp {
            continue;
        }
        let sym = &c_line[..cpp];
        let rest = &c_line[cpp..];
        let mut is_none = false;
        let mut col_bgra = [255u8, 255u8, 255u8, 255u8];
        if let Some(c_pos) = rest.find(" c ") {
            let hex = rest[c_pos + 3..].split_whitespace().next().unwrap_or("");
            if hex.eq_ignore_ascii_case("None") {
                is_none = true;
            } else if let Some(hx) = hex.strip_prefix('#') {
                if hx.len() >= 6 {
                    let r = u8::from_str_radix(&hx[0..2], 16).unwrap_or(255);
                    let g = u8::from_str_radix(&hx[2..4], 16).unwrap_or(255);
                    let b = u8::from_str_radix(&hx[4..6], 16).unwrap_or(255);
                    col_bgra = [b, g, r, 255];
                }
            }
        }
        cmap.insert(sym.to_string(), (is_none, col_bgra));
    }

    let mut bgra = vec![0u8; w * h * 4];
    for (y, row_str) in lines[1 + ncolors..1 + ncolors + h].iter().enumerate() {
        for x in 0..w {
            let s_idx = x * cpp;
            if s_idx + cpp > row_str.len() {
                break;
            }
            let sym = &row_str[s_idx..s_idx + cpp];
            let dst = (y * w + x) * 4;
            if let Some(&(is_none, c)) = cmap.get(sym) {
                if !is_none {
                    bgra[dst..dst + 4].copy_from_slice(&c);
                }
            }
        }
    }
    Some(RealIcon { w, h, bgra })
}

fn decode_real_icon_file_dwc(path: &Path) -> Option<RealIcon> {
    let ext = path.extension()?.to_str()?.to_lowercase();
    match ext.as_str() {
        "png" => load_png_safe_dwc(path),
        "xpm" => fs::read_to_string(path).ok().and_then(|t| parse_xpm_to_bgra_dwc(&t)),
        _ => None,
    }
}

/// جستجوی آیکون سیستمی دقیقاً به سبک dwc
fn load_real_system_icon_dwc(icon_name: &str) -> Option<RealIcon> {
    let icon_name = icon_name.trim();
    if icon_name.is_empty() {
        return None;
    }
    let p = Path::new(icon_name);
    if p.is_file() {
        return decode_real_icon_file_dwc(p);
    }
    let stem = match p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png" | "svg" | "xpm" | "ico") => {
            p.file_stem().and_then(|s| s.to_str()).unwrap_or(icon_name)
        }
        _ => icon_name,
    };

    for ext in ["png", "xpm"] {
        let direct = PathBuf::from(format!("/usr/share/pixmaps/{}.{}", stem, ext));
        if direct.is_file() {
            if let Some(ic) = decode_real_icon_file_dwc(&direct) {
                return Some(ic);
            }
        }
    }

    let prefix = std::env::var("PREFIX").unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();
    let mut dirs: Vec<String> = Vec::new();
    for base in [prefix.as_str(), home.as_str(), ""] {
        for sub in [
            "share/icons/hicolor",
            ".local/share/icons/hicolor",
            "share/icons/Adwaita",
            "share/icons/Papirus",
            "share/icons/breeze",
            "share/pixmaps",
        ] {
            let full = if base.is_empty() {
                if sub.starts_with('.') {
                    continue;
                }
                format!("/{}", sub)
            } else if sub.starts_with('.') {
                format!("{}/{}", base, sub)
            } else {
                format!("{}/{}", base, sub)
            };
            if !dirs.contains(&full) {
                dirs.push(full);
            }
        }
    }
    let sizes = ["48x48", "32x32", "64x64", "24x24", "128x128", "256x256", "16x16"];
    let cats = ["apps", "places", "devices", "actions", ""];

    for base in &dirs {
        if !Path::new(base).is_dir() {
            continue;
        }
        for sz in sizes {
            for cat in cats {
                for ext in ["png", "xpm"] {
                    let cand = if cat.is_empty() {
                        PathBuf::from(format!("{}/{}/{}.{}", base, sz, stem, ext))
                    } else {
                        PathBuf::from(format!("{}/{}/{}/{}.{}", base, sz, cat, stem, ext))
                    };
                    if cand.is_file() {
                        if let Some(ic) = decode_real_icon_file_dwc(&cand) {
                            return Some(ic);
                        }
                    }
                }
            }
        }
    }
    None
}

/// اسکن برنامه‌های گرافیکی دقیقاً به سبک dwc (فقط برنامه‌های دارای آیکون واقعی لودشده، با حفظ پشتیبانی دوزبانه)
pub fn scan_graphical_apps_dwc(second_lang: Option<SecondLang>) -> Vec<AppItem> {
    let mut app_dirs: Vec<PathBuf> = Vec::new();
    let mut push_app_dir = |pb: PathBuf| {
        if pb.is_dir() && !app_dirs.contains(&pb) {
            app_dirs.push(pb);
        }
    };

    if let Ok(home) = std::env::var("HOME") {
        let h = home.trim();
        if !h.is_empty() {
            push_app_dir(PathBuf::from(format!("{}/.local/share/applications", h)));
        }
    }
    if let Ok(xdg_data) = std::env::var("XDG_DATA_DIRS") {
        for part in xdg_data.split(':') {
            let t = part.trim();
            if !t.is_empty() {
                push_app_dir(PathBuf::from(format!("{}/applications", t)));
            }
        }
    }
    if let Ok(prefix) = std::env::var("PREFIX") {
        let p = prefix.trim();
        if !p.is_empty() {
            push_app_dir(PathBuf::from(format!("{}/share/applications", p)));
        }
    }
    for sys_dir in [
        "/usr/local/share/applications",
        "/usr/share/applications",
        "/data/data/com.termux/files/usr/share/applications",
    ] {
        push_app_dir(PathBuf::from(sys_dir));
    }

    if let Ok(rd) = fs::read_dir("/opt") {
        for ent in rd.flatten() {
            let p = ent.path().join("share/applications");
            push_app_dir(p);
        }
    }

    let local_key = match second_lang {
        Some(SecondLang::Persian) => Some("Name[fa]"),
        Some(SecondLang::Arabic) => Some("Name[ar]"),
        None => None,
    };

    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for dir in app_dirs {
        let Ok(entries) = fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else { continue };
            let mut app_type: Option<String> = None;
            let mut name: Option<String> = None;
            let mut local_name: Option<String> = None;
            let mut exec_raw: Option<String> = None;
            let mut icon_key: Option<String> = None;
            let mut extra = String::new();
            let mut no_display = false;
            let mut hidden = false;
            let mut terminal_only = false;
            let mut in_entry = false;

            for line in content.lines() {
                let l = line.trim();
                if l.starts_with('[') && l.ends_with(']') {
                    in_entry = l == "[Desktop Entry]";
                    continue;
                }
                if !in_entry || l.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = l.split_once('=') {
                    let k = k.trim();
                    let v = v.trim();
                    if Some(k) == local_key && local_name.is_none() {
                        local_name = Some(v.to_string());
                    }
                    match k {
                        "Type" if app_type.is_none() => app_type = Some(v.to_string()),
                        "Name" if name.is_none() => name = Some(v.to_string()),
                        "Exec" if exec_raw.is_none() => exec_raw = Some(v.to_string()),
                        "Icon" if icon_key.is_none() => icon_key = Some(v.to_string()),
                        "GenericName" | "Keywords" | "GenericName[fa]" | "GenericName[ar]" => {
                            extra.push(' ');
                            extra.push_str(v);
                        }
                        "NoDisplay" if v.eq_ignore_ascii_case("true") => no_display = true,
                        "Hidden" if v.eq_ignore_ascii_case("true") => hidden = true,
                        "Terminal" if v.eq_ignore_ascii_case("true") => terminal_only = true,
                        _ => {}
                    }
                }
            }

            if no_display || hidden || terminal_only {
                continue;
            }
            if let Some(ref t) = app_type {
                if !t.eq_ignore_ascii_case("Application") {
                    continue;
                }
            }
            let (Some(app_name), Some(exec_str), Some(ik)) = (name, exec_raw, icon_key) else {
                continue;
            };
            if ik.trim().is_empty() {
                continue;
            }
            let parts = parse_desktop_exec_dwc(&exec_str);
            let Some(first_tok) = parts.first() else { continue };
            let clean_bin = first_tok.trim_matches('"').trim_matches('\'');
            let exists = if Path::new(clean_bin).is_absolute() {
                Path::new(clean_bin).is_file()
            } else {
                command_exists_dwc(clean_bin)
            };
            if !exists {
                continue;
            }
            let real_icon = load_real_system_icon_dwc(&ik);
            let dedup_key = app_name.to_lowercase();
            if !seen.insert(dedup_key) {
                continue;
            }
            let joined = parts.join(" ");
            let mut blob = format!("{} {} {}", app_name, joined, extra).to_lowercase();
            if let Some(ref ln) = local_name {
                blob.push(' ');
                blob.push_str(&ln.to_lowercase());
            }
            out.push(AppItem {
                name: app_name,
                local_name,
                exec_parts: parts,
                exec_str: joined,
                icon: real_icon,
                search_blob: blob,
            });
        }
    }

    if out.is_empty() {
        let mut seen_bin = HashSet::new();
        let path_var = std::env::var("PATH").unwrap_or_default();
        for dir in path_var.split(':') {
            if dir.is_empty() {
                continue;
            }
            let Ok(rd) = fs::read_dir(dir) else { continue };
            for ent in rd.flatten() {
                let p = ent.path();
                if !p.is_file() {
                    continue;
                }
                let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if fname.starts_with('.') {
                    continue;
                }
                let low = fname.to_ascii_lowercase();
                if !seen_bin.insert(low) {
                    continue;
                }
                let full_s = p.to_string_lossy().into_owned();
                let blob = fname.to_lowercase();
                out.push(AppItem {
                    name: fname.to_string(),
                    local_name: None,
                    exec_parts: vec![full_s.clone()],
                    exec_str: full_s,
                    icon: None,
                    search_blob: blob,
                });
                if out.len() >= 200 {
                    break;
                }
            }
        }
    }

    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}
