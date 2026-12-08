use std::io::{self, Write};
use crate::render;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: (u8, u8, u8),
    pub bg: (u8, u8, u8),
    pub rtl_guard: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: (255, 255, 255),
            bg: (0, 0, 0),
            rtl_guard: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanKind {
    Normal,
    Link,
    Heading,
    Input,
}

impl SpanKind {
    pub fn to_tag(self) -> usize {
        match self {
            SpanKind::Normal => 0,
            SpanKind::Link => 1,
            SpanKind::Heading => 2,
            SpanKind::Input => 3,
        }
    }

    pub fn from_tag(tag: Option<usize>) -> Self {
        match tag {
            Some(1) => SpanKind::Link,
            Some(2) => SpanKind::Heading,
            Some(3) => SpanKind::Input,
            _ => SpanKind::Normal,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MediaRect {
    pub c0: usize,
    pub r0: usize,
    pub c1: usize,
    pub r1: usize,
}

#[derive(Clone, Debug)]
pub struct TextSpan {
    pub col: usize,
    pub row: usize,
    pub clear_c0: usize,
    pub clear_c1: usize,
    pub max_cols: usize,
    pub chars: Vec<(char, SpanKind)>,
}

pub struct HybridCompositor {
    pub cols: usize,
    pub rows: usize,
    front: Vec<Cell>,
    back: Vec<Cell>,
    base_cells: Vec<Cell>,
    out: Vec<u8>,
    force_full: bool,
    clear_screen: bool,
}

impl HybridCompositor {
    pub fn new(cols: usize, rows: usize) -> Self {
        let len = cols * rows;
        Self {
            cols,
            rows,
            front: vec![Cell::default(); len],
            back: vec![Cell::default(); len],
            base_cells: vec![Cell::default(); len],
            out: Vec::with_capacity(len * 20),
            force_full: true,
            clear_screen: true,
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        let len = cols * rows;
        self.front.clear();
        self.front.resize(len, Cell::default());
        self.back.clear();
        self.back.resize(len, Cell::default());
        self.base_cells.clear();
        self.base_cells.resize(len, Cell::default());
        self.force_full = true;
        self.clear_screen = true;
    }

    pub fn invalidate(&mut self) {
        self.force_full = true;
    }

    pub fn invalidate_full_clear(&mut self) {
        self.force_full = true;
        self.clear_screen = true;
    }

    pub fn clear_viewport(&mut self, row_offset: usize) {
        for row in row_offset..self.rows {
            for col in 0..self.cols {
                self.back[row * self.cols + col] = Cell::default();
            }
        }
    }

    /// Renders RGBA frame via CLAHE + 8x8 Bayer + Morphological Stroke + CIE-Lab K-Means Octant pipeline.
    pub fn draw_rgba_octant(&mut self, rgba: &[u8], width: usize, height: usize, row_offset: usize) {
        self.clear_viewport(row_offset);
        if width == 0 || height == 0 || rgba.is_empty() {
            return;
        }
        let cols = self.cols;
        let avail_rows = self.rows.saturating_sub(row_offset);
        if cols == 0 || avail_rows == 0 {
            return;
        }
        let cells = render::render_rgba_to_octant_cells(rgba, width, height, cols, avail_rows, true);
        if cells.len() == cols * avail_rows {
            for r in 0..avail_rows {
                let dst_base = (r + row_offset) * cols;
                let src_base = r * cols;
                for c in 0..cols {
                    let (ch, fg, bg) = cells[src_base + c];
                    self.back[dst_base + c] = Cell { ch, fg, bg, rtl_guard: false };
                }
            }
        }
        self.base_cells.copy_from_slice(&self.back);
    }

    pub fn restore_base_cells(&mut self) {
        if self.base_cells.len() == self.back.len() {
            self.back.copy_from_slice(&self.base_cells);
        }
    }

    /// Clears `[clear_c0..clear_c1)` on `span.row` using the local majority background
    /// color so underlying rendered text pixels are wiped cleanly, then draws the text glyphs.
    pub fn overlay_text(&mut self, spans: &[TextSpan]) {
        for span in spans {
            if span.row >= self.rows || span.col >= self.cols || span.chars.is_empty() {
                continue;
            }
            let c0 = span.clear_c0.min(self.cols);
            let c1 = span.clear_c1.min(self.cols);
            if c1 <= c0 {
                continue;
            }

            let mut sample_bg = self.back[span.row * self.cols + c0].bg;
            let mut best_count = 0usize;
            for c in c0..c1 {
                let cand = self.back[span.row * self.cols + c].bg;
                let mut cnt = 0usize;
                for k in c0..c1 {
                    let other = self.back[span.row * self.cols + k].bg;
                    if cand.0.abs_diff(other.0) <= 18
                        && cand.1.abs_diff(other.1) <= 18
                        && cand.2.abs_diff(other.2) <= 18
                    {
                        cnt += 1;
                    }
                }
                if cnt > best_count {
                    best_count = cnt;
                    sample_bg = cand;
                }
            }

            let lum_bg = (sample_bg.0 as i32 * 3 + sample_bg.1 as i32 * 6 + sample_bg.2 as i32) / 10;
            let base_fg = if lum_bg < 128 { (245, 247, 252) } else { (18, 20, 26) };

            for c in c0..c1 {
                self.back[span.row * self.cols + c] = Cell {
                    ch: ' ',
                    fg: base_fg,
                    bg: sample_bg,
                    rtl_guard: false,
                };
            }

            let has_rtl = span.chars.iter().any(|&(ch, _)| crate::bidi::is_rtl_char(ch));
            let limit = (span.col + span.max_cols).min(c1).min(self.cols);
            let mut c = span.col.min(limit);
            for &(ch, kind) in &span.chars {
                if c >= limit || ch == '\n' || ch == '\r' {
                    break;
                }
                if ch.is_control() {
                    continue;
                }
                let mut cell_fg = match kind {
                    SpanKind::Link => {
                        if lum_bg < 128 { (115, 185, 255) } else { (16, 72, 185) }
                    }
                    SpanKind::Heading => {
                        if lum_bg < 128 { (255, 245, 205) } else { (8, 10, 16) }
                    }
                    SpanKind::Input => {
                        if lum_bg < 128 { (165, 245, 190) } else { (12, 95, 45) }
                    }
                    SpanKind::Normal => base_fg,
                };
                if has_rtl {
                    cell_fg.2 = (cell_fg.2 & !1) | ((c & 1) as u8);
                }
                self.back[span.row * self.cols + c] = Cell {
                    ch,
                    fg: cell_fg,
                    bg: sample_bg,
                    rtl_guard: has_rtl,
                };
                c += 1;
            }
        }
    }

    /// Clean TXT mode renderer: fills the viewport with the page's dominant background
    /// color (ZERO rendered text pixels anywhere), copies ONLY `media_rects` from the
    /// Octant buffer (`base_cells`), and then draws all `TextSpan`s cleanly on top.
    pub fn draw_txt_mode_clean(
        &mut self,
        row_offset: usize,
        media_rects: &[MediaRect],
        spans: &[TextSpan],
    ) {
        let cols = self.cols;
        let rows = self.rows;
        if cols == 0 || row_offset >= rows {
            return;
        }

        // Sample dominant background color from `base_cells`
        let mut sample_bg = (245u8, 247u8, 250u8);
        let step_r = ((rows - row_offset) / 10).max(1);
        let step_c = (cols / 10).max(1);
        let mut samples: Vec<(u8, u8, u8)> = Vec::new();
        let mut r = row_offset;
        while r < rows {
            let mut c = 0;
            while c < cols {
                samples.push(self.base_cells[r * cols + c].bg);
                c += step_c;
            }
            r += step_r;
        }
        let mut best_cnt = 0usize;
        for &cand in &samples {
            let mut cnt = 0usize;
            for &other in &samples {
                if cand.0.abs_diff(other.0) <= 20
                    && cand.1.abs_diff(other.1) <= 20
                    && cand.2.abs_diff(other.2) <= 20
                {
                    cnt += 1;
                }
            }
            if cnt > best_cnt {
                best_cnt = cnt;
                sample_bg = cand;
            }
        }

        let lum_bg = (sample_bg.0 as i32 * 3 + sample_bg.1 as i32 * 6 + sample_bg.2 as i32) / 10;
        let base_fg = if lum_bg < 128 { (245, 247, 252) } else { (18, 20, 26) };

        // 1. Fill entire viewport with clean background (eliminates 100% of rendered text)
        for row in row_offset..rows {
            for col in 0..cols {
                self.back[row * cols + col] = Cell {
                    ch: ' ',
                    fg: base_fg,
                    bg: sample_bg,
                    rtl_guard: false,
                };
            }
        }

        // 2. Copy ONLY non-text media rectangles (images, videos, canvas, SVG) from Octant buffer
        for m in media_rects {
            let r0 = m.r0.max(row_offset).min(rows);
            let r1 = m.r1.min(rows);
            let c0 = m.c0.min(cols);
            let c1 = m.c1.min(cols);
            for row in r0..r1 {
                for col in c0..c1 {
                    let idx = row * cols + col;
                    self.back[idx] = self.base_cells[idx];
                }
            }
        }

        // 3. Draw crisp text spans on the clean background
        for span in spans {
            if span.row >= rows || span.col >= cols || span.chars.is_empty() {
                continue;
            }
            let c1 = span.clear_c1.min(cols);
            let has_rtl = span.chars.iter().any(|&(ch, _)| crate::bidi::is_rtl_char(ch));
            let limit = (span.col + span.max_cols).min(c1).min(cols);
            let mut c = span.col.min(limit);
            for &(ch, kind) in &span.chars {
                if c >= limit || ch == '\n' || ch == '\r' {
                    break;
                }
                if ch.is_control() {
                    continue;
                }
                let mut cell_fg = match kind {
                    SpanKind::Link => {
                        if lum_bg < 128 { (115, 185, 255) } else { (16, 72, 185) }
                    }
                    SpanKind::Heading => {
                        if lum_bg < 128 { (255, 245, 205) } else { (8, 10, 16) }
                    }
                    SpanKind::Input => {
                        if lum_bg < 128 { (165, 245, 190) } else { (12, 95, 45) }
                    }
                    SpanKind::Normal => base_fg,
                };
                if has_rtl {
                    cell_fg.2 = (cell_fg.2 & !1) | ((c & 1) as u8);
                }
                self.back[span.row * cols + c] = Cell {
                    ch,
                    fg: cell_fg,
                    bg: sample_bg,
                    rtl_guard: has_rtl,
                };
                c += 1;
            }
        }
    }

    pub fn draw_bar(&mut self, row: usize, text: &str, fg: (u8, u8, u8), bg: (u8, u8, u8)) {
        if row >= self.rows {
            return;
        }
        for col in 0..self.cols {
            self.back[row * self.cols + col] = Cell { ch: ' ', fg, bg, rtl_guard: false };
        }
        let mut c = 0;
        for ch in text.chars() {
            if c >= self.cols {
                break;
            }
            let safe_ch = if ch.is_control() { ' ' } else { ch };
            self.back[row * self.cols + c] = Cell { ch: safe_ch, fg, bg, rtl_guard: false };
            c += 1;
        }
    }

    pub fn draw_modal_panel(&mut self, title: &str, lines: &[String], selected: Option<usize>) {
        if self.rows < 5 || self.cols < 20 {
            return;
        }
        let box_w = self.cols.saturating_sub(4).min(88);
        let box_h = (lines.len() + 3).min(self.rows.saturating_sub(2)).max(4);
        let start_col = (self.cols - box_w) / 2;
        let start_row = ((self.rows - box_h) / 2).max(1);

        let bg = (12, 14, 20);
        let hdr_bg = (24, 34, 52);
        let sel_bg = (36, 62, 102);
        let fg = (235, 240, 250);

        let visible_items = box_h.saturating_sub(1).max(1);
        let scroll_off = selected
            .map(|s| if s >= visible_items { s + 1 - visible_items } else { 0 })
            .unwrap_or(0);

        for r in 0..box_h {
            let row = start_row + r;
            if row >= self.rows {
                break;
            }
            let item_idx = if r > 0 { Some(scroll_off + r - 1) } else { None };
            let row_bg = if r == 0 {
                hdr_bg
            } else if selected.is_some() && selected == item_idx {
                sel_bg
            } else {
                bg
            };
            for c in 0..box_w {
                let col = start_col + c;
                if col < self.cols {
                    self.back[row * self.cols + col] = Cell {
                        ch: ' ',
                        fg,
                        bg: row_bg,
                        rtl_guard: false,
                    };
                }
            }
            let text_line = if r == 0 {
                format!(" {}  (Enter:OK  Esc:Close)", title)
            } else {
                item_idx.and_then(|i| lines.get(i)).cloned().unwrap_or_default()
            };
            let mut c = 1;
            for ch in text_line.chars() {
                if c + 1 >= box_w || start_col + c >= self.cols {
                    break;
                }
                let safe_ch = if ch.is_control() { ' ' } else { ch };
                self.back[row * self.cols + start_col + c] = Cell {
                    ch: safe_ch,
                    fg,
                    bg: row_bg,
                    rtl_guard: false,
                };
                c += 1;
            }
        }
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.out.clear();
        self.out.extend_from_slice(b"\x1b[?2026h");
        if self.clear_screen {
            self.out.extend_from_slice(b"\x1b[0m\x1b[2J\x1b[3J\x1b[H");
            self.clear_screen = false;
        }

        let mut last_fg: Option<(u8, u8, u8)> = None;
        let mut last_bg: Option<(u8, u8, u8)> = None;
        let mut cursor: Option<(usize, usize)> = None;

        for row in 0..self.rows {
            for col in 0..self.cols {
                let idx = row * self.cols + col;
                let cell = self.back[idx];
                if !self.force_full && cell == self.front[idx] {
                    continue;
                }
                if cursor != Some((col, row)) {
                    let _ = write!(self.out, "\x1b[{};{}H", row + 1, col + 1);
                }
                if (cell.ch != ' ' || cell.rtl_guard) && last_fg != Some(cell.fg) {
                    let _ = write!(
                        self.out,
                        "\x1b[38;2;{};{};{}m",
                        cell.fg.0, cell.fg.1, cell.fg.2
                    );
                    last_fg = Some(cell.fg);
                }
                if last_bg != Some(cell.bg) {
                    let _ = write!(
                        self.out,
                        "\x1b[48;2;{};{};{}m",
                        cell.bg.0, cell.bg.1, cell.bg.2
                    );
                    last_bg = Some(cell.bg);
                }
                let safe_ch = if cell.ch.is_control() { ' ' } else { cell.ch };
                let _ = write!(self.out, "{}", safe_ch);
                self.front[idx] = cell;
                cursor = Some((col + 1, row));
            }
        }

        self.force_full = false;
        if self.out.len() > 8 {
            self.out.extend_from_slice(b"\x1b[0m\x1b[?2026l");
            let mut stdout = io::stdout().lock();
            stdout.write_all(&self.out)?;
            stdout.flush()?;
        }
        Ok(())
    }
}
