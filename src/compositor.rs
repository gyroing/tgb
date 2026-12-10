use std::io::{self, Write};
use crate::render::{self, RenderColorMode, RenderMode, TerminalRenderer};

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
    Button,
    MediaPlaceholder,
}

impl SpanKind {
    pub fn to_tag(self) -> usize {
        match self {
            SpanKind::Normal => 0,
            SpanKind::Link => 1,
            SpanKind::Heading => 2,
            SpanKind::Input => 3,
            SpanKind::Button => 4,
            SpanKind::MediaPlaceholder => 5,
        }
    }

    pub fn from_tag(tag: Option<usize>) -> Self {
        match tag {
            Some(1) => SpanKind::Link,
            Some(2) => SpanKind::Heading,
            Some(3) => SpanKind::Input,
            Some(4) => SpanKind::Button,
            Some(5) => SpanKind::MediaPlaceholder,
            _ => SpanKind::Normal,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TextSpan {
    pub col: usize,
    pub row: usize,
    pub box_c0: usize,
    pub box_c1: usize,
    pub kind: SpanKind,
    pub chars: Vec<(char, SpanKind)>,
}

pub struct HybridCompositor {
    pub cols: usize,
    pub rows: usize,
    front: Vec<Cell>,
    back: Vec<Cell>,
    renderer: TerminalRenderer,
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
            renderer: TerminalRenderer::new(),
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

    /// Pure Graphics Mode renderer: uses EXACTLY the two modes from `render.rs`
    /// (Color fast/exact Octant/Sextant/Braille OR Mono C99 octant1bit.c).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_rgba_gfx(
        &mut self,
        rgba: &[u8],
        width: usize,
        height: usize,
        row_offset: usize,
        mode: RenderMode,
        color_mode: RenderColorMode,
        exact: bool,
    ) {
        self.clear_viewport(row_offset);
        if width == 0 || height == 0 || rgba.is_empty() {
            return;
        }
        let cols = self.cols;
        let avail_rows = self.rows.saturating_sub(row_offset);
        if cols == 0 || avail_rows == 0 {
            return;
        }
        let cells = self.renderer.render_rgba_cells(
            rgba, width, height, cols, avail_rows, mode, color_mode, exact,
        );
        if cells.len() == cols * avail_rows {
            for r in 0..avail_rows {
                let dst_base = (r + row_offset) * cols;
                let src_base = r * cols;
                for c in 0..cols {
                    let (ch, fg, bg) = cells[src_base + c];
                    self.back[dst_base + c] = Cell {
                        ch,
                        fg,
                        bg,
                        rtl_guard: false,
                    };
                }
            }
        }
    }

    /// Pure TXT Mode renderer: ZERO pixel/Octant graphics mixed underneath!
    /// Draws a clean high-contrast solid canvas and places each AccessKit TextSpan
    /// at its exact viewport cell coordinates.
    pub fn draw_txt_mode_pure(
        &mut self,
        row_offset: usize,
        spans: &[TextSpan],
        empty_msg: Option<&str>,
    ) {
        let cols = self.cols;
        let rows = self.rows;
        if cols == 0 || row_offset >= rows {
            return;
        }

        let page_bg = (14u8, 17u8, 23u8);
        let base_fg = (232u8, 237u8, 244u8);
        let input_bg = (24u8, 36u8, 48u8);
        let button_bg = (28u8, 34u8, 46u8);
        let media_bg = (20u8, 24u8, 32u8);

        for row in row_offset..rows {
            for col in 0..cols {
                self.back[row * cols + col] = Cell {
                    ch: ' ',
                    fg: base_fg,
                    bg: page_bg,
                    rtl_guard: false,
                };
            }
        }

        if spans.is_empty() {
            if let Some(msg) = empty_msg {
                let r = row_offset + (rows - row_offset) / 2;
                let msg_len = msg.chars().count();
                let start_c = cols.saturating_sub(msg_len) / 2;
                let mut c = start_c;
                for ch in msg.chars() {
                    if c >= cols {
                        break;
                    }
                    self.back[r * cols + c] = Cell {
                        ch,
                        fg: (150, 170, 200),
                        bg: page_bg,
                        rtl_guard: false,
                    };
                    c += 1;
                }
            }
            return;
        }

        for span in spans {
            if span.row < row_offset || span.row >= rows || span.col >= cols || span.chars.is_empty() {
                continue;
            }
            let cell_bg = match span.kind {
                SpanKind::Input => input_bg,
                SpanKind::Button => button_bg,
                SpanKind::MediaPlaceholder => media_bg,
                _ => page_bg,
            };

            // Paint subtle box fill for inputs/buttons
            if matches!(span.kind, SpanKind::Input | SpanKind::Button) {
                let b0 = span.box_c0.min(cols);
                let b1 = span.box_c1.min(cols);
                for c in b0..b1 {
                    self.back[span.row * cols + c] = Cell {
                        ch: ' ',
                        fg: base_fg,
                        bg: cell_bg,
                        rtl_guard: false,
                    };
                }
            }

            let has_rtl = span.chars.iter().any(|&(ch, _)| crate::bidi::is_rtl_char(ch));
            let mut c = span.col;
            for &(ch, kind) in &span.chars {
                if c >= cols || ch == '\n' || ch == '\r' {
                    break;
                }
                if ch.is_control() {
                    continue;
                }
                let mut cell_fg = match kind {
                    SpanKind::Link => (105, 185, 255),
                    SpanKind::Heading => (255, 232, 165),
                    SpanKind::Input => (150, 245, 185),
                    SpanKind::Button => (255, 205, 145),
                    SpanKind::MediaPlaceholder => (125, 140, 165),
                    SpanKind::Normal => base_fg,
                };
                if has_rtl {
                    cell_fg.2 = (cell_fg.2 & !1) | ((c & 1) as u8);
                }
                self.back[span.row * cols + c] = Cell {
                    ch,
                    fg: cell_fg,
                    bg: cell_bg,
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
            self.back[row * self.cols + col] = Cell {
                ch: ' ',
                fg,
                bg,
                rtl_guard: false,
            };
        }
        let mut c = 0;
        for ch in text.chars() {
            if c >= self.cols {
                break;
            }
            let safe_ch = if ch.is_control() { ' ' } else { ch };
            self.back[row * self.cols + c] = Cell {
                ch: safe_ch,
                fg,
                bg,
                rtl_guard: false,
            };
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
