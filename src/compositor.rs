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

    /// Exact 1:1 Direct Octant Renderer + Area Box-Filter Downscaler (exact-36 127-step clustering).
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
        let dst_w = (cols * 2).max(1);
        let dst_h = (avail_rows * 4).max(1);
        let is_exact_1to1 = width == dst_w && height == dst_h;

        if is_exact_1to1 {
            for row in 0..avail_rows {
                let dst_row = row + row_offset;
                let row_cell_base = dst_row * cols;
                let by = row * 4;
                for col in 0..cols {
                    let bx = col * 2;
                    let mut block = [[0u8; 3]; 8];
                    for dy in 0..4 {
                        let rbase = (by + dy) * width + bx;
                        let i0 = rbase * 4;
                        let i1 = (rbase + 1) * 4;
                        if i1 + 2 < rgba.len() {
                            block[dy * 2] = [rgba[i0], rgba[i0 + 1], rgba[i0 + 2]];
                            block[dy * 2 + 1] = [rgba[i1], rgba[i1 + 1], rgba[i1 + 2]];
                        }
                    }
                    let (mask, fg, bg) = render::cluster_octant_exact(&block);
                    let ch = if mask == 0 {
                        ' '
                    } else {
                        char::from_u32(render::mask_to_octant(mask)).unwrap_or(' ')
                    };
                    self.back[row_cell_base + col] = Cell { ch, fg, bg };
                }
            }
            self.base_cells.copy_from_slice(&self.back);
            return;
        }

        let dst_w64 = dst_w as u64;
        let dst_h64 = dst_h as u64;
        let w64 = width as u64;
        let h64 = height as u64;

        let mut x_ranges = Vec::with_capacity(dst_w);
        for cx in 0..dst_w {
            let x0 = ((cx as u64 * w64) / dst_w64).min(w64 - 1) as usize;
            let x1 = (((cx as u64 + 1) * w64) / dst_w64).clamp(x0 as u64 + 1, w64) as usize;
            x_ranges.push((x0, x1));
        }

        for row in 0..avail_rows {
            let dst_row = row + row_offset;
            let row_cell_base = dst_row * cols;
            let mut y_ranges = [(0usize, 1usize); 4];
            for dy in 0..4 {
                let cy = (row * 4 + dy) as u64;
                let y0 = ((cy * h64) / dst_h64).min(h64 - 1) as usize;
                let y1 = (((cy + 1) * h64) / dst_h64).clamp(y0 as u64 + 1, h64) as usize;
                y_ranges[dy] = (y0, y1);
            }

            for col in 0..cols {
                let mut block = [[0u8; 3]; 8];
                for dy in 0..4 {
                    let (y0, y1) = y_ranges[dy];
                    let y_step = ((y1 - y0) / 3).max(1);
                    for dx in 0..2 {
                        let (x0, x1) = x_ranges[col * 2 + dx];
                        let x_step = ((x1 - x0) / 3).max(1);
                        let (mut sr, mut sg, mut sb, mut cnt) = (0u32, 0u32, 0u32, 0u32);
                        let mut sy = y0;
                        while sy < y1 {
                            let row_off = sy * width;
                            let mut sx = x0;
                            while sx < x1 {
                                let idx = (row_off + sx) * 4;
                                if idx + 2 < rgba.len() {
                                    sr += rgba[idx] as u32;
                                    sg += rgba[idx + 1] as u32;
                                    sb += rgba[idx + 2] as u32;
                                    cnt += 1;
                                }
                                sx += x_step;
                            }
                            sy += y_step;
                        }
                        block[dy * 2 + dx] = if cnt > 0 {
                            [(sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8]
                        } else {
                            [0, 0, 0]
                        };
                    }
                }

                let (mask, fg, bg) = render::cluster_octant_exact(&block);
                let ch = if mask == 0 {
                    ' '
                } else {
                    char::from_u32(render::mask_to_octant(mask)).unwrap_or(' ')
                };
                self.back[row_cell_base + col] = Cell { ch, fg, bg };
            }
        }
        self.base_cells.copy_from_slice(&self.back);
    }

    pub fn restore_base_cells(&mut self) {
        if self.base_cells.len() == self.back.len() {
            self.back.copy_from_slice(&self.base_cells);
        }
    }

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
            let safe_ch = if ch.is_control() { ' ' } else { ch };
            self.back[row * self.cols + c] = Cell { ch: safe_ch, fg, bg };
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
                };
                c += 1;
            }
        }
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.out.clear();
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
                if cell.ch != ' ' && last_fg != Some(cell.fg) {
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
        if !self.out.is_empty() {
            self.out.extend_from_slice(b"\x1b[0m");
            let mut stdout = io::stdout().lock();
            stdout.write_all(&self.out)?;
            stdout.flush()?;
        }
        Ok(())
    }
}
