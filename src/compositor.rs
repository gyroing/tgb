use std::io::{self, Write};
use crate::render;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: (u8, u8, u8),
    pub bg: (u8, u8, u8),
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: (255, 255, 255),
            bg: (0, 0, 0),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TextSpan {
    pub col: usize,
    pub row: usize,
    pub text: String,
    pub fg: (u8, u8, u8),
    pub bg: Option<(u8, u8, u8)>,
}

pub struct HybridCompositor {
    pub cols: usize,
    pub rows: usize,
    front: Vec<Cell>,
    back: Vec<Cell>,
    out: Vec<u8>,
    force_full: bool,
}

impl HybridCompositor {
    pub fn new(cols: usize, rows: usize) -> Self {
        let len = cols * rows;
        Self {
            cols,
            rows,
            front: vec![Cell::default(); len],
            back: vec![Cell::default(); len],
            out: Vec::with_capacity(len * 24),
            force_full: true,
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        let len = cols * rows;
        self.front.resize(len, Cell::default());
        self.back.resize(len, Cell::default());
        self.force_full = true;
    }

    pub fn invalidate(&mut self) {
        self.force_full = true;
    }

    /// Graphics & Video layer: converts RGBA pixels (cols*2 x rows*4) into 2x4 Octant TrueColor cells.
    pub fn draw_rgba_octant(&mut self, rgba: &[u8], width: usize, height: usize, row_offset: usize) {
        let cols = (width / 2).min(self.cols);
        let avail_rows = self.rows.saturating_sub(row_offset);
        let rows = (height / 4).min(avail_rows);

        for row in 0..rows {
            let dst_row = row + row_offset;
            for col in 0..cols {
                let mut block = [[0u8; 3]; 8];
                for dy in 0..4 {
                    for dx in 0..2 {
                        let px = col * 2 + dx;
                        let py = row * 4 + dy;
                        let idx = (py * width + px) * 4;
                        if idx + 2 < rgba.len() {
                            block[dy * 2 + dx] = [rgba[idx], rgba[idx + 1], rgba[idx + 2]];
                        }
                    }
                }
                let (mask, fg, bg) = render::cluster_octant_fast(&block);
                let ch = char::from_u32(render::mask_to_octant(mask)).unwrap_or(' ');
                self.back[dst_row * self.cols + col] = Cell { ch, fg, bg };
            }
        }
    }

    /// Real-Text layer: places crisp UTF-8 characters onto terminal cells while preserving page background.
    pub fn overlay_text(&mut self, spans: &[TextSpan]) {
        for span in spans {
            if span.row >= self.rows {
                continue;
            }
            let mut c = span.col;
            for ch in span.text.chars() {
                if c >= self.cols || ch == '\n' || ch == '\r' {
                    break;
                }
                let idx = span.row * self.cols + c;
                let bg = span.bg.unwrap_or(self.back[idx].bg);
                self.back[idx] = Cell {
                    ch,
                    fg: span.fg,
                    bg,
                };
                c += 1;
            }
        }
    }

    /// Draws a clean top or bottom status bar using real terminal text.
    pub fn draw_bar(&mut self, row: usize, text: &str, fg: (u8, u8, u8), bg: (u8, u8, u8)) {
        if row >= self.rows {
            return;
        }
        for col in 0..self.cols {
            self.back[row * self.cols + col] = Cell { ch: ' ', fg, bg };
        }
        let mut c = 0;
        for ch in text.chars() {
            if c >= self.cols {
                break;
            }
            self.back[row * self.cols + c] = Cell { ch, fg, bg };
            c += 1;
        }
    }

    /// Differential ANSI TrueColor flush — fast and flicker-free for live video and scrolling.
    pub fn flush(&mut self) -> io::Result<()> {
        self.out.clear();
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
                if last_fg != Some(cell.fg) {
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
                let _ = write!(self.out, "{}", cell.ch);
                self.front[idx] = cell;
                cursor = Some((col + 1, row));
            }
        }

        self.force_full = false;
        if !self.out.is_empty() {
            self.out.extend_from_slice(b"\x1b[0m");
            let mut stdout = io::stdout().lock();
            stdout.write_all(&self.out)?;
            stdout.flush()?;
        }
        Ok(())
    }
}
