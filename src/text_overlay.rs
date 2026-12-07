use crate::bidi;
use crate::compositor::{TextSpan, TuiWidget, WidgetKind};

#[derive(Clone, Copy, Debug)]
struct GridRect {
    c0: usize,
    r0: usize,
    c1: usize,
    r1: usize,
}

#[derive(Clone, Debug)]
pub struct TerminalLink {
    pub row: usize,
    pub col_start: usize,
    pub col_end: usize,
    pub href: String,
}

#[derive(Clone, Debug)]
struct WordToken {
    text: String,
    link_idx: Option<usize>,
}

#[derive(Clone, Debug)]
struct TextBlock {
    c0: usize,
    c1: usize,
    r0: usize,
    r1: usize,
    single_line: bool,
    align: char,
    base_rtl: bool,
    fg: Option<(u8, u8, u8)>,
    bg: Option<(u8, u8, u8)>,
    is_link_block: bool,
    paragraphs: Vec<Vec<WordToken>>,
}

pub struct TextOverlay {
    pub enabled: bool,
    pub tui_widgets: bool,
    pub spans: Vec<TextSpan>,
    pub widgets: Vec<TuiWidget>,
    pub links: Vec<TerminalLink>,
}

impl TextOverlay {
    pub fn new() -> Self {
        Self {
            enabled: false,     // Default PIX; press 't' for TUI/TXT
            tui_widgets: true,  // Press 'w' in TUI/TXT mode to toggle ASCII/Box-Drawing widgets ON/OFF live
            spans: Vec::new(),
            widgets: Vec::new(),
            links: Vec::new(),
        }
    }

    pub fn toggle(&mut self) -> bool {
        self.enabled = !self.enabled;
        if !self.enabled {
            self.spans.clear();
            self.widgets.clear();
            self.links.clear();
        }
        self.enabled
    }

    pub fn toggle_widgets(&mut self) -> bool {
        self.tui_widgets = !self.tui_widgets;
        if !self.tui_widgets {
            self.widgets.clear();
        }
        self.tui_widgets
    }

    /// Instantly shifts existing text, widgets & links vertically on scroll so everything stays in lockstep
    /// with pixels until the fresh DOM sync arrives.
    pub fn shift_vertical(&mut self, delta_rows: isize, min_row: usize, max_row: usize) {
        if delta_rows == 0 {
            return;
        }
        self.spans.retain_mut(|s| {
            let nr = s.row as isize + delta_rows;
            if nr >= min_row as isize && nr < max_row as isize {
                s.row = nr as usize;
                true
            } else {
                false
            }
        });
        self.widgets.retain_mut(|w| {
            let nr0 = w.r0 as isize + delta_rows;
            let nr1 = w.r1 as isize + delta_rows;
            if nr1 > min_row as isize && nr0 < max_row as isize {
                w.r0 = nr0.max(min_row as isize) as usize;
                w.r1 = nr1.min(max_row as isize) as usize;
                w.r1 > w.r0
            } else {
                false
            }
        });
        self.links.retain_mut(|lk| {
            let nr = lk.row as isize + delta_rows;
            if nr >= min_row as isize && nr < max_row as isize {
                lk.row = nr as usize;
                true
            } else {
                false
            }
        });
    }

    pub fn link_at(&self, col: usize, row: usize) -> Option<&str> {
        for lk in &self.links {
            if lk.row == row && col >= lk.col_start && col < lk.col_end {
                return Some(lk.href.as_str());
            }
        }
        None
    }

    /// Protocol per line:
    /// - `REPAINT`: requests fresh Servo pixel frame after CSS injection
    /// - `IMG|x0|y0|x1|y1`: visible photo/video/canvas obstacle (never touched!)
    /// - `WGT|kind|x0|y0|x1|y1|active|dir|fg|bg|bfg|href|label`: Unicode TUI widget
    /// - `BLK|x0|y0|x1|y1|mode|align|dir|fg|bg|encoded_text`: semantic text block
    pub fn load_from_wire(
        &mut self,
        payload: &str,
        cols: usize,
        view_rows: usize,
        row_offset: usize,
    ) -> bool {
        self.spans.clear();
        self.widgets.clear();
        self.links.clear();
        if !self.enabled || cols < 4 || view_rows == 0 {
            return false;
        }

        let mut want_repaint = false;
        let total_rows = row_offset + view_rows;
        let mut obstacles: Vec<GridRect> = Vec::new();
        let mut blocks: Vec<TextBlock> = Vec::new();
        let mut href_table: Vec<String> = Vec::new();

        for raw in payload.lines() {
            if raw == "REPAINT" {
                want_repaint = true;
                continue;
            }
            if let Some(rest) = raw.strip_prefix("IMG|") {
                let mut p = rest.split('|');
                let (Some(x0), Some(y0), Some(x1), Some(y1)) =
                    (p.next(), p.next(), p.next(), p.next())
                else {
                    continue;
                };
                if let (Ok(x0), Ok(y0), Ok(x1), Ok(y1)) = (
                    x0.parse::<usize>(),
                    y0.parse::<usize>(),
                    x1.parse::<usize>(),
                    y1.parse::<usize>(),
                ) {
                    let c0 = pm_to_grid(x0, cols);
                    let c1 = pm_to_grid(x1, cols).min(cols);
                    let r0 = row_offset + pm_to_grid(y0, view_rows);
                    let r1 = (row_offset + pm_to_grid(y1, view_rows)).min(total_rows);
                    if c1 > c0 && r1 > r0 {
                        obstacles.push(GridRect { c0, r0, c1, r1 });
                    }
                }
                continue;
            }

            if let Some(rest) = raw.strip_prefix("WGT|") {
                if !self.tui_widgets {
                    continue;
                }
                let mut p = rest.splitn(12, '|');
                let (
                    Some(kind_s),
                    Some(x0_s),
                    Some(y0_s),
                    Some(x1_s),
                    Some(y1_s),
                    Some(act_s),
                    Some(dir_s),
                    Some(fg_s),
                    Some(bg_s),
                    Some(bfg_s),
                    Some(href_s),
                    Some(label_raw),
                ) = (
                    p.next(), p.next(), p.next(), p.next(), p.next(), p.next(),
                    p.next(), p.next(), p.next(), p.next(), p.next(), p.next(),
                )
                else {
                    continue;
                };
                let kind = match kind_s {
                    "BTN" => WidgetKind::Button,
                    "CBO" => WidgetKind::ComboBox,
                    "INP" => WidgetKind::Input,
                    "CHK" => WidgetKind::Checkbox,
                    "RAD" => WidgetKind::Radio,
                    "SWI" => WidgetKind::Switch,
                    "TAB" => WidgetKind::Tab,
                    "HR" => WidgetKind::Hr,
                    "BQ" => WidgetKind::Blockquote,
                    _ => continue,
                };
                let (Ok(x0), Ok(y0), Ok(x1), Ok(y1)) = (
                    x0_s.parse::<usize>(),
                    y0_s.parse::<usize>(),
                    x1_s.parse::<usize>(),
                    y1_s.parse::<usize>(),
                ) else {
                    continue;
                };
                let c0 = pm_to_grid(x0, cols).min(cols.saturating_sub(1));
                let mut c1 = pm_to_grid_ceil(x1, cols).min(cols);
                if c1 <= c0 {
                    c1 = (c0 + 1).min(cols);
                }
                let r0 = (row_offset + pm_to_grid(y0, view_rows)).min(total_rows.saturating_sub(1));
                let r1 = (row_offset + pm_to_grid_ceil(y1, view_rows))
                    .max(r0 + 1)
                    .min(total_rows);

                let base_rtl = dir_s == "R" || label_raw.chars().any(bidi::is_rtl_char);
                let visual_label = if label_raw.is_empty() {
                    String::new()
                } else {
                    bidi::to_visual_terminal(label_raw.trim(), base_rtl)
                };
                let bg = if bg_s == "-" || bg_s.is_empty() { None } else { parse_rgb(bg_s) };
                let fg = parse_rgb(fg_s).unwrap_or_else(|| {
                    if let Some((br, bg_g, bb)) = bg {
                        let lum = (br as i32 * 3 + bg_g as i32 * 6 + bb as i32) / 10;
                        if lum < 128 { (242, 245, 250) } else { (22, 24, 30) }
                    } else {
                        (128, 128, 128)
                    }
                });
                let border_fg = parse_rgb(bfg_s).unwrap_or((110, 130, 155));

                if !href_s.is_empty() && href_s != "-" {
                    let mid_r = r0 + (r1 - r0) / 2;
                    self.links.push(TerminalLink {
                        row: mid_r,
                        col_start: c0,
                        col_end: c1,
                        href: href_s.to_string(),
                    });
                }

                self.widgets.push(TuiWidget {
                    kind,
                    c0,
                    r0,
                    c1,
                    r1,
                    active: act_s == "1",
                    base_rtl,
                    fg,
                    bg,
                    border_fg,
                    label: visual_label,
                });
                continue;
            }

            let Some(rest) = raw.strip_prefix("BLK|") else {
                continue;
            };
            let mut p = rest.splitn(10, '|');
            let (
                Some(x0_s),
                Some(y0_s),
                Some(x1_s),
                Some(y1_s),
                Some(mode_s),
                Some(align_s),
                Some(dir_s),
                Some(fg_s),
                Some(bg_s),
                Some(encoded_text),
            ) = (
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
                p.next(),
            )
            else {
                continue;
            };

            let (Ok(x0), Ok(y0), Ok(x1), Ok(y1)) = (
                x0_s.parse::<usize>(),
                y0_s.parse::<usize>(),
                x1_s.parse::<usize>(),
                y1_s.parse::<usize>(),
            ) else {
                continue;
            };

            let paragraphs = parse_paragraphs(encoded_text, &mut href_table);
            if paragraphs.is_empty() {
                continue;
            }

            let single_line = mode_s == "S";
            let c0 = pm_to_grid(x0, cols).min(cols.saturating_sub(1));
            let mut c1 = pm_to_grid_ceil(x1, cols).min(cols);
            if c1 <= c0 {
                c1 = (c0 + 1).min(cols);
            }
            let r0 = (row_offset + pm_to_grid(y0, view_rows)).min(total_rows.saturating_sub(1));
            let r1 = if single_line {
                (r0 + 1).min(total_rows)
            } else {
                (row_offset + pm_to_grid_ceil(y1, view_rows))
                    .max(r0 + 1)
                    .min(total_rows)
            };

            let fg = if fg_s == "-" || fg_s.is_empty() {
                None
            } else {
                parse_rgb(fg_s)
            };
            let bg = if bg_s == "-" || bg_s.is_empty() {
                None
            } else {
                parse_rgb(bg_s)
            };
            let is_link_block = paragraphs
                .iter()
                .flat_map(|par| par.iter())
                .all(|tok| tok.link_idx.is_some());

            let first_rtl = paragraphs
                .iter()
                .flat_map(|par| par.iter())
                .flat_map(|tok| tok.text.chars())
                .find(|ch| bidi::is_rtl_char(*ch) || ch.is_ascii_alphabetic())
                .map(bidi::is_rtl_char)
                .unwrap_or(false);
            let base_rtl = dir_s == "R" || first_rtl;
            let align = align_s
                .chars()
                .next()
                .unwrap_or(if base_rtl { 'R' } else { 'L' });

            blocks.push(TextBlock {
                c0,
                c1,
                r0,
                r1,
                single_line,
                align,
                base_rtl,
                fg,
                bg,
                is_link_block,
                paragraphs,
            });
        }

        // Top-to-bottom, then horizontal reading order
        blocks.sort_by(|a, b| {
            a.r0.cmp(&b.r0).then_with(|| {
                if a.base_rtl && b.base_rtl {
                    b.c1.cmp(&a.c1)
                } else {
                    a.c0.cmp(&b.c0)
                }
            })
        });

        let mut img_busy = vec![false; total_rows * cols];
        for obs in &obstacles {
            for r in obs.r0..obs.r1.min(total_rows) {
                for c in obs.c0..obs.c1.min(cols) {
                    img_busy[r * cols + c] = true;
                }
            }
        }
        let no_img_busy = vec![false; total_rows * cols];
        let mut text_busy = vec![false; total_rows * cols];

        // Reserve space occupied by self-contained TUI widgets so text blocks never overwrite them
        for w in &self.widgets {
            if matches!(
                w.kind,
                WidgetKind::Button
                    | WidgetKind::ComboBox
                    | WidgetKind::Input
                    | WidgetKind::Checkbox
                    | WidgetKind::Radio
                    | WidgetKind::Switch
                    | WidgetKind::Tab
            ) {
                for r in w.r0..w.r1.min(total_rows) {
                    for c in w.c0..w.c1.min(cols) {
                        text_busy[r * cols + c] = true;
                    }
                }
            }
        }

        for blk in blocks {
            if blk.r0 >= total_rows {
                continue;
            }
            let box_w = blk.c1.saturating_sub(blk.c0);
            if box_w == 0 {
                continue;
            }

            let row_end = if blk.single_line {
                (blk.r0 + 1).min(total_rows)
            } else {
                (blk.r1 + 1).min(total_rows)
            };

            // Require at least 1/3 of block width outside images to wrap beside an image;
            // prevents hero headlines overlaid on wide photos from being crushed into a 2-col sliver!
            let mut best_non_img_w = 0usize;
            for r in blk.r0..row_end {
                if let Some((s0, s1)) =
                    widest_free_segment(&img_busy, &text_busy, cols, r, blk.c0, blk.c1)
                {
                    let sw = s1 - s0;
                    if sw > best_non_img_w {
                        best_non_img_w = sw;
                    }
                }
            }
            let use_img_mask = best_non_img_w >= 2 && best_non_img_w * 3 >= box_w;
            let mask_ref = if use_img_mask { &img_busy } else { &no_img_busy };

            let resolved_fg = match blk.fg {
                Some(c) => c,
                None => {
                    if let Some((br, bg_g, bb)) = blk.bg {
                        let lum = (br as i32 * 3 + bg_g as i32 * 6 + bb as i32) / 10;
                        if blk.is_link_block {
                            if lum < 128 { (138, 180, 248) } else { (26, 75, 168) }
                        } else if lum < 128 {
                            (242, 245, 250)
                        } else {
                            (22, 24, 30)
                        }
                    } else {
                        (128, 128, 128)
                    }
                }
            };

            let mut cur_row = blk.r0;
            for para in &blk.paragraphs {
                let mut t_idx = 0usize;
                while t_idx < para.len() && cur_row < row_end {
                    let Some((seg_c0, seg_c1)) =
                        widest_free_segment(mask_ref, &text_busy, cols, cur_row, blk.c0, blk.c1)
                    else {
                        cur_row += 1;
                        continue;
                    };

                    let seg_w = seg_c1 - seg_c0;
                    if seg_w == 0 || (seg_w < 2 && box_w > 1) {
                        cur_row += 1;
                        continue;
                    }

                    let (tagged_logical, next_idx) = pack_line_tagged(para, t_idx, seg_w);
                    t_idx = next_idx;
                    if tagged_logical.is_empty() {
                        break;
                    }

                    let visual_tagged = bidi::to_visual_tagged(&tagged_logical, blk.base_rtl);
                    let vis_len = visual_tagged.len().min(seg_w);
                    if vis_len == 0 {
                        cur_row += 1;
                        continue;
                    }

                    let draw_col = align_col(seg_c0, seg_w, vis_len, blk.align, blk.base_rtl);

                    let mut run_link: Option<usize> = None;
                    let mut run_start: usize = draw_col;
                    for (offset, &(_, lk)) in visual_tagged.iter().take(vis_len).enumerate() {
                        let col = draw_col + offset;
                        if lk != run_link {
                            if let Some(id) = run_link {
                                if let Some(href) = href_table.get(id) {
                                    self.links.push(TerminalLink {
                                        row: cur_row,
                                        col_start: run_start,
                                        col_end: col,
                                        href: href.clone(),
                                    });
                                }
                            }
                            run_link = lk;
                            run_start = col;
                        }
                    }
                    if let Some(id) = run_link {
                        if let Some(href) = href_table.get(id) {
                            self.links.push(TerminalLink {
                                row: cur_row,
                                col_start: run_start,
                                col_end: (draw_col + vis_len).min(cols),
                                href: href.clone(),
                            });
                        }
                    }

                    mark_busy(&mut text_busy, cols, cur_row, draw_col, vis_len);
                    let visual_str: String = visual_tagged
                        .into_iter()
                        .take(vis_len)
                        .map(|(ch, _)| ch)
                        .collect();

                    self.spans.push(TextSpan {
                        col: draw_col,
                        row: cur_row,
                        max_cols: seg_w,
                        text: visual_str,
                        fg: resolved_fg,
                        bg: blk.bg,
                    });

                    cur_row += 1;
                }
            }
        }
        want_repaint
    }
}

fn parse_rgb(s: &str) -> Option<(u8, u8, u8)> {
    let mut it = s.split(',');
    let r = it.next()?.parse().ok()?;
    let g = it.next()?.parse().ok()?;
    let b = it.next()?.parse().ok()?;
    Some((r, g, b))
}

fn intern_href(table: &mut Vec<String>, href: &str) -> Option<usize> {
    if href.is_empty() {
        return None;
    }
    if let Some(pos) = table.iter().position(|h| h == href) {
        return Some(pos);
    }
    let idx = table.len();
    table.push(href.to_string());
    Some(idx)
}

fn parse_paragraphs(encoded: &str, href_table: &mut Vec<String>) -> Vec<Vec<WordToken>> {
    let mut paragraphs: Vec<Vec<WordToken>> = Vec::new();
    for para_str in encoded.split('\x1c') {
        let mut tokens: Vec<WordToken> = Vec::new();
        let mut is_link_seg = false;
        for seg in para_str.split('\x1e') {
            if is_link_seg {
                if let Some((href, txt)) = seg.split_once('\x1f') {
                    let link_idx = intern_href(href_table, href);
                    for w in txt.split_whitespace() {
                        tokens.push(WordToken {
                            text: w.to_string(),
                            link_idx,
                        });
                    }
                }
            } else {
                for w in seg.split_whitespace() {
                    tokens.push(WordToken {
                        text: w.to_string(),
                        link_idx: None,
                    });
                }
            }
            is_link_seg = !is_link_seg;
        }
        if !tokens.is_empty() {
            paragraphs.push(tokens);
        }
    }
    paragraphs
}

fn pack_line_tagged(
    tokens: &[WordToken],
    start: usize,
    max_cols: usize,
) -> (Vec<(char, Option<usize>)>, usize) {
    let mut out: Vec<(char, Option<usize>)> = Vec::new();
    let mut used = 0usize;
    let mut idx = start;

    while idx < tokens.len() {
        let tok = &tokens[idx];
        let wl = tok.text.chars().count();
        let need = if used == 0 { wl } else { wl + 1 };
        if used + need > max_cols {
            if used == 0 {
                for ch in tok.text.chars().take(max_cols) {
                    out.push((ch, tok.link_idx));
                }
                return (out, idx + 1);
            }
            break;
        }
        if used > 0 {
            let sp_link = if tokens[idx - 1].link_idx == tok.link_idx {
                tok.link_idx
            } else {
                None
            };
            out.push((' ', sp_link));
            used += 1;
        }
        for ch in tok.text.chars() {
            out.push((ch, tok.link_idx));
        }
        used += wl;
        idx += 1;
    }
    (out, idx)
}

fn pm_to_grid(pm: usize, max_dim: usize) -> usize {
    ((pm as u64 * max_dim as u64) / 10_000) as usize
}

fn pm_to_grid_ceil(pm: usize, max_dim: usize) -> usize {
    (((pm as u64 * max_dim as u64) + 9_999) / 10_000) as usize
}

fn widest_free_segment(
    img_busy: &[bool],
    text_busy: &[bool],
    cols: usize,
    row: usize,
    c0: usize,
    c1: usize,
) -> Option<(usize, usize)> {
    let start = c0.min(cols);
    let end = c1.min(cols);
    if end <= start {
        return None;
    }
    let row_base = row * cols;
    let mut best: Option<(usize, usize)> = None;
    let mut cur_start: Option<usize> = None;

    for c in start..end {
        let free = !img_busy[row_base + c] && !text_busy[row_base + c];
        if free {
            if cur_start.is_none() {
                cur_start = Some(c);
            }
        } else if let Some(s) = cur_start.take() {
            if best.map(|(bs, be)| c - s > be - bs).unwrap_or(true) {
                best = Some((s, c));
            }
        }
    }
    if let Some(s) = cur_start {
        if best.map(|(bs, be)| end - s > be - bs).unwrap_or(true) {
            best = Some((s, end));
        }
    }
    best
}

fn mark_busy(busy: &mut [bool], cols: usize, row: usize, col: usize, len: usize) {
    let base = row * cols;
    let end = (col + len).min(cols);
    for c in col..end {
        busy[base + c] = true;
    }
}

/// Restores native Servo pixel text rendering, original CSS font sizes & widget borders
/// across main document, Shadow DOMs, and same-origin iframes when switching to PIX mode ('t').
pub fn build_restore_pixel_mode_js() -> String {
    r#"(() => {
        window.__tgb_txt_active = false;
        window.__tgb_tui_active = false;
        function cleanRoot(root) {
            if (!root) return;
            for (const id of ['__tgb_txt_style', '__tgb_txt_metrics', '__tgb_tui_style']) {
                try {
                    const s = root.getElementById ? root.getElementById(id) : root.querySelector('#' + id);
                    if (s) s.remove();
                } catch (_) {}
            }
            try {
                for (const el of root.querySelectorAll('[data-tgb-w]')) {
                    el.removeAttribute('data-tgb-w');
                }
            } catch (_) {}
        }
        cleanRoot(document);
        if (window.__tgb_extra_roots) {
            for (const r of window.__tgb_extra_roots) cleanRoot(r);
            window.__tgb_extra_roots = [];
        }
        if (window.__tgb_imp_els) {
            for (const el of window.__tgb_imp_els) {
                try {
                    if (el.__tgb_orig_color !== undefined) {
                        el.style.setProperty('color', el.__tgb_orig_color, 'important');
                        delete el.__tgb_orig_color;
                    }
                } catch (_) {}
            }
            window.__tgb_imp_els = [];
        }
        if (document.body) void document.body.offsetHeight;
        return 'PIX_OK';
    })()"#
        .to_string()
}

/// v6.1 Top-Layer Priority + Shadow DOM + Same-Origin Iframe + HTML/React/Vue TUI Extractor:
/// - Walks `<dialog open>`, `[role="dialog"]`, `[aria-modal="true"]`, CMP cookie banners, and high-z
///   `position: fixed` overlays FIRST so cookie modals NEVER starve behind `MAX_BLOCKS` / `BUDGET_MS`.
/// - Recursively descends into open `shadowRoot`s AND same-origin `iframe.contentDocument`s with
///   exact `(ox, oy)` coordinate offsets and injects transparent/metrics styles into them too!
/// - Strips all ASCII control chars (including `\x07` BEL) so webpages can never vibrate Termux.
pub fn build_extract_js(txt_mode: bool, tui_widgets: bool, cols: usize, view_rows: usize) -> String {
    let mode_flag = if txt_mode { "true" } else { "false" };
    let tui_flag = if tui_widgets { "true" } else { "false" };
    let t_cols = cols.max(10);
    let t_rows = view_rows.max(4);
    format!(
        r#"(() => {{
  const txtMode = {mode_flag};
  const tuiMode = {tui_flag};
  if (!txtMode) {{
    window.__tgb_txt_active = false;
    window.__tgb_tui_active = false;
    for (const id of ['__tgb_txt_style', '__tgb_txt_metrics', '__tgb_tui_style']) {{
      const s = document.getElementById(id);
      if (s) s.remove();
    }}
    return '';
  }}
  window.__tgb_txt_active = true;
  window.__tgb_tui_active = tuiMode;
  if (!document.body) return '';
  if (!window.__tgb_extra_roots) window.__tgb_extra_roots = [];

  const vw = Math.max(1, window.innerWidth || document.documentElement.clientWidth || 390);
  const vh = Math.max(1, window.innerHeight || document.documentElement.clientHeight || 640);
  const tCols = {t_cols};
  const tRows = {t_rows};
  const cellW = vw / tCols;
  const cellH = vh / tRows;

  const fontPx = Math.max(4.6, Math.min(20, cellW / 0.48)).toFixed(2);
  const linePx = Math.max(5.6, Math.min(26, cellH * 1.08)).toFixed(2);
  const gridKey = `${{tCols}}x${{tRows}}_${{Math.round(vw)}}x${{Math.round(vh)}}`;
  let needsRepaint = false;

  const METRICS_CSS = `
    body, p, div, span, a, li, td, th, h1, h2, h3, h4, h5, h6, article, section, blockquote, figcaption, dd, dt, pre, code, label, strong, b, em, small, time {{
      font-size: ${{fontPx}}px !important;
      line-height: ${{linePx}}px !important;
    }}
  `;
  const DOC_METRICS_CSS = `
    html:not(#_a):not(#_b):not(#_c) body,
    html:not(#_a):not(#_b):not(#_c) p,
    html:not(#_a):not(#_b):not(#_c) div,
    html:not(#_a):not(#_b):not(#_c) span,
    html:not(#_a):not(#_b):not(#_c) a,
    html:not(#_a):not(#_b):not(#_c) li,
    html:not(#_a):not(#_b):not(#_c) td,
    html:not(#_a):not(#_b):not(#_c) th,
    html:not(#_a):not(#_b):not(#_c) h1,
    html:not(#_a):not(#_b):not(#_c) h2,
    html:not(#_a):not(#_b):not(#_c) h3,
    html:not(#_a):not(#_b):not(#_c) h4,
    html:not(#_a):not(#_b):not(#_c) h5,
    html:not(#_a):not(#_b):not(#_c) h6,
    html:not(#_a):not(#_b):not(#_c) article,
    html:not(#_a):not(#_b):not(#_c) section,
    html:not(#_a):not(#_b):not(#_c) blockquote,
    html:not(#_a):not(#_b):not(#_c) figcaption,
    html:not(#_a):not(#_b):not(#_c) dd,
    html:not(#_a):not(#_b):not(#_c) dt,
    html:not(#_a):not(#_b):not(#_c) pre,
    html:not(#_a):not(#_b):not(#_c) code,
    html:not(#_a):not(#_b):not(#_c) label,
    html:not(#_a):not(#_b):not(#_c) strong,
    html:not(#_a):not(#_b):not(#_c) b,
    html:not(#_a):not(#_b):not(#_c) em,
    html:not(#_a):not(#_b):not(#_c) small,
    html:not(#_a):not(#_b):not(#_c) time {{
      font-size: ${{fontPx}}px !important;
      line-height: ${{linePx}}px !important;
    }}
  `;
  const HIDE_CSS_DOC = `
    html:not(#_a):not(#_b):not(#_c) *,
    html:not(#_a):not(#_b):not(#_c) *::before,
    html:not(#_a):not(#_b):not(#_c) *::after,
    html:not(#_a):not(#_b):not(#_c) ::placeholder {{
      color: transparent !important;
      -webkit-text-fill-color: transparent !important;
      -webkit-text-stroke-color: transparent !important;
      text-shadow: none !important;
      text-decoration: none !important;
      text-decoration-color: transparent !important;
      caret-color: transparent !important;
    }}
    html:not(#_a):not(#_b):not(#_c) ul,
    html:not(#_a):not(#_b):not(#_c) ol,
    html:not(#_a):not(#_b):not(#_c) li {{
      list-style-type: none !important;
      list-style-image: none !important;
    }}
  `;
  const HIDE_CSS_SHADOW = `
    :host, *, *::before, *::after, ::placeholder {{
      color: transparent !important;
      -webkit-text-fill-color: transparent !important;
      -webkit-text-stroke-color: transparent !important;
      text-shadow: none !important;
      text-decoration: none !important;
      text-decoration-color: transparent !important;
      caret-color: transparent !important;
    }}
    ul, ol, li {{ list-style-type: none !important; list-style-image: none !important; }}
  `;
  const TUI_CSS_DOC = `
    html:not(#_a):not(#_b):not(#_c) [data-tgb-w="1"] {{
      border-color: transparent !important;
      box-shadow: none !important;
      outline: none !important;
      background-image: none !important;
    }}
    html:not(#_a):not(#_b):not(#_c) hr,
    html:not(#_a):not(#_b):not(#_c) [role="separator"] {{
      border-color: transparent !important;
      background: transparent !important;
    }}
  `;
  const TUI_CSS_SHADOW = `
    [data-tgb-w="1"] {{ border-color: transparent !important; box-shadow: none !important; outline: none !important; background-image: none !important; }}
    hr, [role="separator"] {{ border-color: transparent !important; background: transparent !important; }}
  `;

  function ensureStylesInRoot(root, ownerDoc, isShadow, injectHideNow) {{
    if (!root || !ownerDoc) return;
    const container = isShadow ? root : (ownerDoc.head || ownerDoc.documentElement);
    if (!container) return;
    const find = (id) => isShadow ? root.querySelector('#' + id) : ownerDoc.getElementById(id);
    if (isShadow || ownerDoc !== document) {{
      if (!window.__tgb_extra_roots.includes(root)) window.__tgb_extra_roots.push(root);
    }}
    let sm = find('__tgb_txt_metrics');
    if (!sm || sm.getAttribute('data-g') !== gridKey) {{
      if (!sm) {{
        sm = ownerDoc.createElement('style');
        sm.id = '__tgb_txt_metrics';
        container.appendChild(sm);
      }}
      sm.setAttribute('data-g', gridKey);
      sm.textContent = isShadow ? METRICS_CSS : DOC_METRICS_CSS;
      if (!isShadow && ownerDoc.body) void ownerDoc.body.offsetHeight;
      needsRepaint = true;
    }}
    let st = find('__tgb_tui_style');
    if (tuiMode) {{
      if (!st) {{
        st = ownerDoc.createElement('style');
        st.id = '__tgb_tui_style';
        st.textContent = isShadow ? TUI_CSS_SHADOW : TUI_CSS_DOC;
        container.appendChild(st);
        needsRepaint = true;
      }}
    }} else if (st) {{
      st.remove();
      try {{ for (const el of root.querySelectorAll('[data-tgb-w]')) el.removeAttribute('data-tgb-w'); }} catch(_) {{}}
      needsRepaint = true;
    }}
    if (injectHideNow) {{
      let sh = find('__tgb_txt_style');
      if (!sh) {{
        sh = ownerDoc.createElement('style');
        sh.id = '__tgb_txt_style';
        sh.textContent = isShadow ? HIDE_CSS_SHADOW : HIDE_CSS_DOC;
        container.appendChild(sh);
        if (!isShadow && ownerDoc.body) void ownerDoc.body.offsetHeight;
        needsRepaint = true;
      }}
    }}
  }}

  ensureStylesInRoot(document, document, false, false);
  const pendingHideRoots = [[document, document, false]];

  const t0 = performance.now();
  const BUDGET_MS = 42;
  let timedOut = false;
  let visited = 0;

  const pmX = (v) => Math.max(0, Math.min(10000, Math.round((v / vw) * 10000)));
  const pmY = (v) => Math.max(0, Math.min(10000, Math.round((v / vh) * 10000)));
  const clean = (s) => String(s || '').replace(/[\x00-\x1f\x7f|]+/g, ' ');

  const out = [];

  // 1. Visible image/video/canvas obstacles in main document — ALWAYS rendered natively in Octant!
  const imgs = document.querySelectorAll('img, video, canvas, picture');
  for (let i = 0; i < imgs.length && i < 120; i++) {{
    const m = imgs[i];
    if (m.id === '__tgb_media_lightbox') continue;
    const r = m.getBoundingClientRect();
    if (r.width < 18 || r.height < 18) continue;
    if (r.bottom <= 0 || r.top >= vh || r.right <= 0 || r.left >= vw) continue;
    const cs = getComputedStyle(m);
    if (cs.display === 'none' || cs.visibility === 'hidden' || parseFloat(cs.opacity || '1') < 0.05) continue;
    out.push(`IMG|${{pmX(r.left)}}|${{pmY(r.top)}}|${{pmX(r.right)}}|${{pmY(r.bottom)}}`);
  }}

  const SKIP = new Set(['SCRIPT','STYLE','NOSCRIPT','TEMPLATE','HEAD','META','LINK','SVG','IMG','VIDEO','AUDIO','CANVAS','OBJECT','OPTION']);
  const BLOCK_TAGS = new Set(['P','H1','H2','H3','H4','H5','H6','LI','TD','TH','DT','DD','BLOCKQUOTE','FIGCAPTION','PRE','SECTION','ARTICLE','MAIN','ASIDE','NAV','HEADER','FOOTER','DIV','UL','OL','DL','TABLE','TR','FORM','FIELDSET','BUTTON','SUMMARY','DIALOG']);

  function hasDirectText(el) {{
    if (!el) return false;
    for (let n = el.firstChild; n; n = n.nextSibling) {{
      if (n.nodeType === 3 && n.nodeValue && n.nodeValue.trim()) return true;
    }}
    return false;
  }}

  function hasMediaChild(el) {{
    return !!(el.querySelector && el.querySelector('img, video, canvas, picture, svg'));
  }}

  function isOwnBox(el, cs) {{
    if (BLOCK_TAGS.has(el.tagName)) return true;
    const d = cs.display || '';
    if (d !== 'inline' && d !== 'contents') return true;
    const par = el.parentElement;
    if (el.tagName === 'SPAN' && par && par.childElementCount === 1 && !hasDirectText(par)) return false;
    if ((el.tagName === 'A' || el.tagName === 'SPAN') && !hasDirectText(par)) return true;
    return false;
  }}

  function parseCssRgb(val) {{
    const m = (val || '').match(/[\d.]+/g);
    if (m && m.length >= 3) {{
      const a = m.length >= 4 ? parseFloat(m[3]) : 1;
      if (a > 0.25) return `${{Math.round(m[0])}},${{Math.round(m[1])}},${{Math.round(m[2])}}`;
    }}
    return '-';
  }}

  function resolveBg(el, win) {{
    let p = el;
    let steps = 0;
    while (p && p.nodeType === 1 && steps < 6) {{
      const cs = win.getComputedStyle(p);
      if (cs.backgroundImage && cs.backgroundImage.includes('url(')) return '-';
      const c = parseCssRgb(cs.backgroundColor);
      if (c !== '-') return c;
      p = p.parentElement || (p.getRootNode && p.getRootNode().host) || null;
      steps++;
    }}
    return '-';
  }}

  function resolveFg(el, cs) {{
    if (el.__tgb_c) return el.__tgb_c;
    if (el.style && el.style.getPropertyPriority && el.style.getPropertyPriority('color') === 'important') {{
      const rawC = el.style.getPropertyValue('color');
      if (rawC && rawC !== 'transparent') {{
        el.__tgb_orig_color = rawC;
        if (!window.__tgb_imp_els) window.__tgb_imp_els = [];
        window.__tgb_imp_els.push(el);
        el.style.setProperty('color', 'transparent', 'important');
        needsRepaint = true;
      }}
    }}
    const c = parseCssRgb(cs.color);
    if (c !== '-') {{
      el.__tgb_c = c;
      return c;
    }}
    return '-';
  }}

  function innerBoxOf(r, ox, oy, cs) {{
    if (r.width < 4 || r.height < 4) return null;
    const pl = parseFloat(cs.paddingLeft || '0') || 0;
    const pr = parseFloat(cs.paddingRight || '0') || 0;
    const bl = parseFloat(cs.borderLeftWidth || '0') || 0;
    const br = parseFloat(cs.borderRightWidth || '0') || 0;
    const l = r.left + ox + pl + bl;
    const rr = r.right + ox - pr - br;
    const t = r.top + oy;
    const b = r.bottom + oy;
    if (rr - l < 4) return {{ l: r.left + ox, r: r.right + ox, t, b }};
    return {{ l, r: rr, t, b }};
  }}

  function isOccludedByOverlay(el, doc, win, ox, oy, gx, gy, inPriorityModal) {{
    if (gx < 0 || gx >= vw || gy < 0 || gy >= vh) return true;
    // Top-layer priority modals & same-origin iframes are checked only within their own doc/root
    const lx = gx - ox;
    const ly = gy - oy;
    let hit = null;
    try {{
      const rootNode = el.getRootNode ? el.getRootNode() : doc;
      if (rootNode && typeof rootNode.elementFromPoint === 'function') {{
        hit = rootNode.elementFromPoint(lx, ly);
      }} else {{
        hit = doc.elementFromPoint(lx, ly);
      }}
    }} catch (_) {{ return false; }}
    if (!hit || hit === el || el.contains(hit) || hit.contains(el)) return false;
    if (inPriorityModal) {{
      // Never drop modal text just because another non-opaque element sits over it inside the same modal
      let q = hit;
      let s = 0;
      while (q && q.nodeType === 1 && s < 4) {{
        if (q.contains(el)) return false;
        const qcs = win.getComputedStyle(q);
        const m = (qcs.backgroundColor || '').match(/[\d.]+/g);
        if (m && m.length >= 3) {{
          const a = m.length >= 4 ? parseFloat(m[3]) : 1;
          if (a > 0.85) return true;
        }}
        q = q.parentElement;
        s++;
      }}
      return false;
    }}
    let p = hit;
    let steps = 0;
    while (p && p.nodeType === 1 && steps < 6) {{
      if (p.contains(el)) return false;
      const pcs = win.getComputedStyle(p);
      if (pcs.backgroundImage && pcs.backgroundImage.includes('url(')) return true;
      const m = (pcs.backgroundColor || '').match(/[\d.]+/g);
      if (m && m.length >= 3) {{
        const a = m.length >= 4 ? parseFloat(m[3]) : 1;
        if (a > 0.72) return true;
      }}
      p = p.parentElement;
      steps++;
    }}
    return false;
  }}

  function markWidgetEl(el) {{
    if (el.getAttribute('data-tgb-w') !== '1') {{
      el.setAttribute('data-tgb-w', '1');
      needsRepaint = true;
    }}
  }}

  function emitWidget(kind, el, r, ox, oy, doc, win, clip, active, cs, href, label, inModal) {{
    const l = Math.max(clip.l, r.left + ox);
    const rr = Math.min(clip.r, r.right + ox);
    const t = Math.max(clip.t, r.top + oy);
    const b = Math.min(clip.b, r.bottom + oy);
    if (rr - l < 4 || b - t < 2) return false;
    if (b <= 0 || t >= vh || rr <= 0 || l >= vw) return false;
    const cx = (l + rr) * 0.5;
    const cy = (t + b) * 0.5;
    if (kind !== 'HR' && kind !== 'BQ' && isOccludedByOverlay(el, doc, win, ox, oy, cx, cy, inModal)) return false;
    const dir = cs.direction === 'rtl' ? 'R' : 'L';
    const fg = resolveFg(el, cs);
    const bg = resolveBg(el, win);
    const bfg = parseCssRgb(cs.borderTopColor);
    const safeHref = href ? clean(href) : '-';
    const safeLbl = clean(label).replace(/\s+/g, ' ').trim();
    if (kind !== 'HR' && kind !== 'BQ') markWidgetEl(el);
    out.push(`WGT|${{kind}}|${{pmX(l)}}|${{pmY(t)}}|${{pmX(rr)}}|${{pmY(b)}}|${{active ? '1' : '0'}}|${{dir}}|${{fg}}|${{bg}}|${{bfg}}|${{safeHref}}|${{safeLbl}}`);
    return true;
  }}

  function tryConvertTuiWidget(el, r, ox, oy, doc, win, clip, cs, activeHref, inModal) {{
    if (!tuiMode || !r) return false;
    const tag = el.tagName;
    const role = (el.getAttribute('role') || '').toLowerCase();

    if (tag === 'HR' || role === 'separator') {{
      if (r.width >= 20) emitWidget('HR', el, r, ox, oy, doc, win, clip, false, cs, '', '', inModal);
      return true;
    }}
    if (tag === 'BLOCKQUOTE') {{
      emitWidget('BQ', el, r, ox, oy, doc, win, clip, false, cs, '', '', inModal);
      return false;
    }}
    if (role === 'switch') {{
      const on = el.getAttribute('aria-checked') === 'true' || el.getAttribute('data-state') === 'checked';
      emitWidget('SWI', el, r, ox, oy, doc, win, clip, on, cs, '', '', inModal);
      return true;
    }}
    if (role === 'checkbox' || (tag === 'INPUT' && (el.type || '').toLowerCase() === 'checkbox')) {{
      const chk = tag === 'INPUT' ? !!el.checked : el.getAttribute('aria-checked') === 'true';
      emitWidget('CHK', el, r, ox, oy, doc, win, clip, chk, cs, '', '', inModal);
      return true;
    }}
    if (role === 'radio' || (tag === 'INPUT' && (el.type || '').toLowerCase() === 'radio')) {{
      const chk = tag === 'INPUT' ? !!el.checked : el.getAttribute('aria-checked') === 'true';
      emitWidget('RAD', el, r, ox, oy, doc, win, clip, chk, cs, '', '', inModal);
      return true;
    }}
    if (tag === 'SELECT' || role === 'combobox' || el.getAttribute('aria-haspopup') === 'listbox') {{
      if (hasMediaChild(el) && !(el.innerText || '').trim()) return false;
      let lbl = '';
      if (tag === 'SELECT') {{
        const opt = el.options && el.selectedIndex >= 0 ? el.options[el.selectedIndex] : null;
        lbl = opt ? (opt.textContent || '') : '';
      }} else {{
        lbl = el.value || el.innerText || el.textContent || el.getAttribute('aria-label') || '';
      }}
      if (emitWidget('CBO', el, r, ox, oy, doc, win, clip, el === doc.activeElement, cs, '', lbl, inModal)) return true;
      return false;
    }}
    if (role === 'tab' && !hasMediaChild(el)) {{
      const lbl = (el.innerText || el.textContent || '').trim();
      if (lbl && lbl.length <= 40) {{
        const sel = el.getAttribute('aria-selected') === 'true' || el.getAttribute('data-state') === 'active';
        const href = (tag === 'A' && el.href) ? el.href : activeHref;
        if (emitWidget('TAB', el, r, ox, oy, doc, win, clip, sel, cs, href, lbl, inModal)) return true;
      }}
    }}

    const inpType = tag === 'INPUT' ? (el.type || 'text').toLowerCase() : '';
    const isNativeBtn = tag === 'BUTTON' || (tag === 'INPUT' && (inpType === 'submit' || inpType === 'button' || inpType === 'reset'));
    const isAriaBtn = role === 'button';
    let isStyledLinkBtn = false;
    if (tag === 'A' && !hasMediaChild(el) && r.height >= 20 && r.height <= 64 && r.width >= 36 && r.width <= vw * 0.72) {{
      const bw = (parseFloat(cs.borderTopWidth || '0') || 0) + (parseFloat(cs.borderBottomWidth || '0') || 0);
      const hasOwnBg = parseCssRgb(cs.backgroundColor) !== '-';
      const hasRad = (parseFloat(cs.borderRadius || '0') || 0) >= 3;
      if ((bw >= 1.5 && hasRad) || (hasOwnBg && (bw >= 1 || hasRad))) {{
        isStyledLinkBtn = true;
      }}
    }}
    if (isNativeBtn || isAriaBtn || isStyledLinkBtn) {{
      if (hasMediaChild(el)) return false;
      const lbl = (tag === 'INPUT' ? (el.value || 'OK') : (el.innerText || el.textContent || '')).trim();
      if (!lbl || lbl.length > 48 || r.height > 76) return false;
      const href = (tag === 'A' && el.href) ? el.href : activeHref;
      if (emitWidget('BTN', el, r, ox, oy, doc, win, clip, el === doc.activeElement, cs, href, lbl, inModal)) return true;
    }}

    return false;
  }}

  const blocks = new Map();
  let blockCount = 0;
  const MAX_BLOCKS = 420;
  let nextBlockId = 1;
  const walkedPriority = new WeakSet();
  const collectedInputs = [];

  function ensureBlock(id, ownerEl, doc, win, ox, oy, box, align, dir, fg, bg, inModal) {{
    let b = blocks.get(id);
    if (!b) {{
      if (blockCount >= MAX_BLOCKS) return null;
      blockCount++;
      b = {{
        el: ownerEl, doc, win, ox, oy, box, align, dir, fg, bg, inModal,
        minL: Infinity, maxR: -Infinity, minT: Infinity, maxB: -Infinity,
        text: ''
      }};
      blocks.set(id, b);
    }}
    return b;
  }}

  function walk(el, doc, win, ox, oy, clip, blockId, blockEl, blockBox, blockAlign, blockDir, activeHref, bulletPrefix, inModal, depth) {{
    if (timedOut || blockCount >= MAX_BLOCKS || depth > 40) return;
    if (!el || el.nodeType !== 1 || SKIP.has(el.tagName)) return;
    if (el.id === '__tgb_media_lightbox') return;
    if (!inModal && walkedPriority.has(el)) return;

    if ((++visited & 31) === 0 && (performance.now() - t0) > BUDGET_MS) {{
      timedOut = true;
      return;
    }}

    const isRoot = (el === doc.body || el === doc.documentElement);
    const r = isRoot ? null : el.getBoundingClientRect();

    // Handle <iframe>: descend into same-origin iframe, or emit IMG obstacle for cross-origin iframe
    if (el.tagName === 'IFRAME') {{
      if (!r || r.width < 20 || r.height < 20) return;
      const il = Math.max(clip.l, r.left + ox);
      const ir = Math.min(clip.r, r.right + ox);
      const it = Math.max(clip.t, r.top + oy);
      const ib = Math.min(clip.b, r.bottom + oy);
      if (ir - il < 16 || ib - it < 16) return;
      if (ib <= 0 || it >= vh || ir <= 0 || il >= vw) return;
      const ics = win.getComputedStyle(el);
      if (ics.display === 'none' || ics.visibility === 'hidden' || parseFloat(ics.opacity || '1') < 0.05) return;
      try {{
        const idoc = el.contentDocument;
        const iwin = el.contentWindow;
        if (idoc && iwin && idoc.body) {{
          ensureStylesInRoot(idoc, idoc, false, false);
          pendingHideRoots.push([idoc, idoc, false]);
          walk(idoc.body, idoc, iwin, r.left + ox, r.top + oy, {{ l: il, t: it, r: ir, b: ib }}, nextBlockId++, idoc.body, {{ l: il, t: it, r: ir, b: ib }}, 'L', 'L', '', '', inModal, depth + 1);
          return;
        }}
      }} catch (_) {{}}
      // Cross-origin iframe: mark as media obstacle so underlying page text never bleeds over it!
      out.push(`IMG|${{pmX(il)}}|${{pmY(it)}}|${{pmX(ir)}}|${{pmY(ib)}}`);
      return;
    }}

    const cs = win.getComputedStyle(el);
    if (cs.display === 'none' || parseFloat(cs.opacity || '1') < 0.05) return;
    if (cs.visibility === 'hidden' && el.childElementCount === 0 && !el.shadowRoot) return;

    // Safe viewport culling using computed `position` (never drops CSS-class `position: fixed` modals!)
    if (r && r.height >= 2 && r.width >= 2) {{
      const gT = r.top + oy;
      const gB = r.bottom + oy;
      const gL = r.left + ox;
      const gR = r.right + ox;
      if (gB < -30 || gT > vh + 30 || gR < -30 || gL > vw + 30) {{
        if (cs.position !== 'fixed' && cs.position !== 'sticky' && !el.shadowRoot) return;
      }}
    }}

    // Form inputs & selects
    if (el.tagName === 'INPUT') {{
      const t = (el.type || 'text').toLowerCase();
      if (t === 'checkbox' || t === 'radio' || t === 'submit' || t === 'button' || t === 'reset') {{
        tryConvertTuiWidget(el, r, ox, oy, doc, win, clip, cs, activeHref, inModal);
      }} else if (t !== 'hidden') {{
        collectedInputs.push({{ el, doc, win, ox, oy, clip, inModal }});
      }}
      return;
    }}
    if (el.tagName === 'TEXTAREA') {{
      collectedInputs.push({{ el, doc, win, ox, oy, clip, inModal }});
      return;
    }}
    if (el.tagName === 'SELECT') {{
      tryConvertTuiWidget(el, r, ox, oy, doc, win, clip, cs, activeHref, inModal);
      return;
    }}
    const roleLower = (el.getAttribute('role') || '').toLowerCase();
    if (roleLower === 'textbox' || roleLower === 'searchbox') {{
      collectedInputs.push({{ el, doc, win, ox, oy, clip, inModal }});
      return;
    }}

    let nextClip = clip;
    if (r) {{
      const oxFlow = cs.overflowX || cs.overflow || 'visible';
      const oyFlow = cs.overflowY || cs.overflow || 'visible';
      const clipsX = oxFlow === 'hidden' || oxFlow === 'clip' || oxFlow === 'scroll' || oxFlow === 'auto';
      const clipsY = oyFlow === 'hidden' || oyFlow === 'clip' || oyFlow === 'scroll' || oyFlow === 'auto';
      if (clipsX || clipsY) {{
        const nl = clipsX ? Math.max(clip.l, r.left + ox) : clip.l;
        const nr = clipsX ? Math.min(clip.r, r.right + ox) : clip.r;
        const nt = clipsY ? Math.max(clip.t, r.top + oy) : clip.t;
        const nb = clipsY ? Math.min(clip.b, r.bottom + oy) : clip.b;
        if (nr - nl < 3 || nb - nt < 3) return;
        if (nb <= 0 || nt >= vh || nr <= 0 || nl >= vw) return;
        nextClip = {{ l: nl, t: nt, r: nr, b: nb }};
      }}
    }}

    // Convert HTML / React / Vue interactive UI controls to crisp Unicode TUI widgets
    if (!isRoot && tryConvertTuiWidget(el, r, ox, oy, doc, win, nextClip, cs, activeHref, inModal)) {{
      return;
    }}

    let curBlockId = blockId;
    let curBlockEl = blockEl;
    let curBlockBox = blockBox;
    let curAlign = blockAlign;
    let curDir = blockDir;
    let pendingBullet = bulletPrefix;

    if (!isRoot && isOwnBox(el, cs)) {{
      curBlockId = nextBlockId++;
      curBlockEl = el;
      const ib = r ? innerBoxOf(r, ox, oy, cs) : null;
      if (ib) curBlockBox = ib;
      curDir = cs.direction === 'rtl' ? 'R' : 'L';
      const ta = cs.textAlign || '';
      curAlign = ta === 'center' ? 'C' : (ta === 'right' || ta === 'end' ? 'R' : (curDir === 'R' ? 'R' : 'L'));

      if (el.tagName === 'LI' && el.parentElement) {{
        const pTag = el.parentElement.tagName;
        const inNav = !!(el.closest && el.closest('nav, header, [role="tablist"], [role="menubar"]'));
        if (!inNav && (pTag === 'UL' || pTag === 'OL')) {{
          if (pTag === 'OL') {{
            let idx = 1;
            let sib = el.previousElementSibling;
            while (sib) {{ if (sib.tagName === 'LI') idx++; sib = sib.previousElementSibling; }}
            pendingBullet = `${{idx}}. `;
          }} else {{
            pendingBullet = '• ';
          }}
        }}
      }}
    }}

    let href = activeHref;
    if (el.tagName === 'A' && el.href) {{
      const rawH = (el.getAttribute('href') || '').trim();
      if (rawH && !rawH.startsWith('#') && !rawH.toLowerCase().startsWith('javascript:')) {{
        href = el.href;
      }}
    }}

    // Descend into open Shadow DOM (e.g. Usercentrics / CookieYes / Web Components)
    if (el.shadowRoot) {{
      ensureStylesInRoot(el.shadowRoot, doc, true, false);
      pendingHideRoots.push([el.shadowRoot, doc, true]);
      for (let sc = el.shadowRoot.firstChild; sc; sc = sc.nextSibling) {{
        if (timedOut || blockCount >= MAX_BLOCKS) break;
        if (sc.nodeType === 1) {{
          walk(sc, doc, win, ox, oy, nextClip, curBlockId, curBlockEl, curBlockBox, curAlign, curDir, href, pendingBullet, inModal, depth + 1);
          pendingBullet = '';
        }}
      }}
    }}

    const elVisible = cs.visibility !== 'hidden';
    let cachedFg = null;
    let cachedBg = null;
    let lastImgBottom = -Infinity;

    for (let child = el.firstChild; child; child = child.nextSibling) {{
      if (timedOut || blockCount >= MAX_BLOCKS) break;
      if (child.nodeType === 3) {{
        if (!elVisible) continue;
        const txt = clean(child.nodeValue).replace(/\s+/g, ' ');
        if (!txt.trim()) continue;
        if (!r || r.width < 2 || r.height < 2) continue;

        let tTop = r.top + oy;
        if (isFinite(lastImgBottom) && lastImgBottom > tTop && lastImgBottom < (r.bottom + oy) - 4) {{
          tTop = lastImgBottom;
        }}
        const l = Math.max(nextClip.l, r.left + ox);
        const rr = Math.min(nextClip.r, r.right + ox);
        const t = Math.max(nextClip.t, tTop);
        const b = Math.min(nextClip.b, r.bottom + oy);
        if (rr - l < 2 || b - t < 2) continue;
        if (b <= 0 || t >= vh || rr <= 0 || l >= vw) continue;

        if (cachedFg === null) {{
          cachedFg = resolveFg(el, cs);
          cachedBg = resolveBg(el, win);
        }}

        const boxClip = curBlockBox ? {{
          l: Math.max(nextClip.l, curBlockBox.l),
          r: Math.min(nextClip.r, curBlockBox.r),
          t: Math.max(nextClip.t, curBlockBox.t),
          b: Math.min(nextClip.b, curBlockBox.b)
        }} : nextClip;

        const blk = ensureBlock(curBlockId, curBlockEl || el, doc, win, ox, oy, boxClip, curAlign, curDir, cachedFg, cachedBg, inModal);
        if (!blk) break;
        if (l < blk.minL) blk.minL = l;
        if (rr > blk.maxR) blk.maxR = rr;
        if (t < blk.minT) blk.minT = t;
        if (b > blk.maxB) blk.maxB = b;
        if (pendingBullet) {{
          blk.text += pendingBullet;
          pendingBullet = '';
        }}
        if (href && txt.trim()) blk.text += `\x1e${{clean(href)}}\x1f${{txt}}\x1e`;
        else blk.text += txt;
      }} else if (child.nodeType === 1) {{
        if (child.tagName === 'BR') {{
          const blk = blocks.get(curBlockId);
          if (blk && blk.text) blk.text += '\x1c';
        }} else if (child.tagName === 'IMG' || child.tagName === 'PICTURE') {{
          const ir = child.getBoundingClientRect();
          if (ir.height >= 16 && (ir.bottom + oy) > lastImgBottom) lastImgBottom = ir.bottom + oy;
        }} else {{
          walk(child, doc, win, ox, oy, nextClip, curBlockId, curBlockEl, curBlockBox, curAlign, curDir, href, pendingBullet, inModal, depth + 1);
          pendingBullet = '';
        }}
      }}
    }}
  }}

  const vpClip = {{ l: 0, t: 0, r: vw, b: vh }};

  // PASS 1 (PRIORITY): Walk visible Top-Layer dialogs, cookie consent CMPs, and high-z fixed overlays FIRST!
  const priorityRoots = [];
  const seenPrio = new Set();
  function addPriority(el) {{
    if (!el || el.nodeType !== 1 || el === document.body || el === document.documentElement || seenPrio.has(el)) return;
    if (el.id === '__tgb_media_lightbox') return;
    const cs = getComputedStyle(el);
    if (cs.display === 'none' || parseFloat(cs.opacity || '1') < 0.05) return;
    const r = el.getBoundingClientRect();
    if (r.width < 20 || r.height < 20) return;
    if (r.bottom <= 0 || r.top >= vh || r.right <= 0 || r.left >= vw) return;
    seenPrio.add(el);
    priorityRoots.push(el);
  }}
  for (const el of document.querySelectorAll('dialog[open], [role="dialog"], [role="alertdialog"], [aria-modal="true"], #onetrust-consent-sdk, #CybotCookiebotDialog, #didomi-host, #usercentrics-root, #qc-cmp2-container, [id*="cookie" i], [id*="consent" i]')) {{
    addPriority(el);
  }}
  for (let ch = document.body.firstElementChild; ch; ch = ch.nextElementSibling) {{
    if (seenPrio.has(ch) || ch.id === '__tgb_media_lightbox') continue;
    const cs = getComputedStyle(ch);
    const zi = parseInt(cs.zIndex || '0', 10) || 0;
    if ((cs.position === 'fixed' && zi >= 20) || ch.shadowRoot) {{
      addPriority(ch);
    }}
  }}
  for (const pr of priorityRoots) {{
    walkedPriority.add(pr);
    walk(pr, document, window, 0, 0, vpClip, nextBlockId++, pr, null, 'L', 'L', '', '', true, 0);
  }}

  // PASS 2: Walk main document body (skips already-walked priority modals via `walkedPriority`)
  walk(document.body, document, window, 0, 0, vpClip, 0, document.body, null, 'L', 'L', '', '', false, 0);

  for (const blk of blocks.values()) {{
    const plain = blk.text.replace(/\x1e[^\x1f]*\x1f/g, '').replace(/[\x1e\x1c]/g, ' ').trim();
    if (!plain || !isFinite(blk.minL)) continue;
    const hasBox = blk.box && (blk.box.r - blk.box.l) >= 4;
    const drawL = hasBox ? Math.max(blk.box.l, blk.minL) : blk.minL;
    const drawR = hasBox ? Math.min(blk.box.r, Math.max(blk.maxR, drawL + 4)) : blk.maxR;
    if (drawR - drawL < 4) continue;

    const boxT = (hasBox && blk.box.t <= blk.minT + 4) ? blk.box.t : blk.minT;
    const boxB = (hasBox && blk.box.b >= blk.maxB - 4) ? blk.box.b : blk.maxB;
    const boxH = boxB - boxT;
    const boxCols = Math.max(1, Math.round((drawR - drawL) / cellW));
    const fitsOneLine = !blk.text.includes('\x1c') && plain.length <= boxCols;

    const cx = (drawL + drawR) * 0.5;
    const cy = (fitsOneLine && boxH <= Math.max(cellH * 8, 76))
      ? (boxT + boxB) * 0.5
      : (blk.minT + blk.maxB) * 0.5;
    if (blk.el && isOccludedByOverlay(blk.el, blk.doc, blk.win, blk.ox, blk.oy, cx, cy, blk.inModal)) continue;

    if (fitsOneLine && boxH <= Math.max(cellH * 8, 76)) {{
      out.push(`BLK|${{pmX(drawL)}}|${{pmY(cy)}}|${{pmX(drawR)}}|${{pmY(boxB)}}|S|${{blk.align}}|${{blk.dir}}|${{blk.fg}}|${{blk.bg}}|${{blk.text}}`);
    }} else {{
      out.push(`BLK|${{pmX(drawL)}}|${{pmY(blk.minT)}}|${{pmX(drawR)}}|${{pmY(blk.maxB)}}|M|${{blk.align}}|${{blk.dir}}|${{blk.fg}}|${{blk.bg}}|${{blk.text}}`);
    }}
  }}

  // 2. Emit collected form text inputs & textareas (from main doc, modals, Shadow DOMs, and same-origin iframes)
  for (let i = 0; i < collectedInputs.length && i < 60; i++) {{
    const item = collectedInputs[i];
    const el = item.el;
    const doc = item.doc;
    const win = item.win;
    const ox = item.ox;
    const oy = item.oy;
    const clip = item.clip;
    const type = (el.type || 'text').toLowerCase();
    const r = el.getBoundingClientRect();
    if (r.width < 10 || r.height < 8) continue;
    const l = Math.max(clip.l, r.left + ox);
    const rr = Math.min(clip.r, r.right + ox);
    const t = Math.max(clip.t, r.top + oy);
    const b = Math.min(clip.b, r.bottom + oy);
    if (rr - l < 8 || b - t < 6) continue;
    if (b <= 0 || t >= vh || rr <= 0 || l >= vw) continue;
    const cs = win.getComputedStyle(el);
    if (cs.visibility === 'hidden' || cs.display === 'none') continue;
    const cx = (l + rr) * 0.5;
    const cy = (t + b) * 0.5;
    if (isOccludedByOverlay(el, doc, win, ox, oy, cx, cy, item.inModal)) continue;
    const isFocused = (el === doc.activeElement);
    let rawVal = (typeof el.value === 'string') ? el.value : (el.innerText || '');
    let val = type === 'password' ? '*'.repeat(rawVal.length) : rawVal;
    let fgRgb = '-';
    if (!val && el.placeholder && !isFocused) {{
      val = el.placeholder;
      fgRgb = '120,120,120';
    }} else {{
      fgRgb = resolveFg(el, cs);
    }}
    if (isFocused) val = val + '█';
    if (tuiMode) {{
      const dir = cs.direction === 'rtl' ? 'R' : 'L';
      const bgRgb = resolveBg(el, win);
      const bfg = parseCssRgb(cs.borderTopColor);
      markWidgetEl(el);
      out.push(`WGT|INP|${{pmX(l)}}|${{pmY(t)}}|${{pmX(rr)}}|${{pmY(b)}}|${{isFocused ? '1' : '0'}}|${{dir}}|${{fgRgb}}|${{bgRgb}}|${{bfg}}|-|${{clean(val)}}`);
    }} else if (val) {{
      const dir = cs.direction === 'rtl' ? 'R' : 'L';
      const bgRgb = resolveBg(el, win);
      out.push(`BLK|${{pmX(l + 4)}}|${{pmY(cy)}}|${{pmX(rr - 4)}}|${{pmY(b)}}|S|${{dir}}|${{dir}}|${{fgRgb}}|${{bgRgb}}|${{clean(val)}}`);
    }}
  }}

  // Ensure high-specificity transparent-text CSS is injected into main doc + all visited Shadow DOMs & same-origin iframes!
  if (window.__tgb_txt_active) {{
    for (const [rt, od, isSh] of pendingHideRoots) {{
      ensureStylesInRoot(rt, od, isSh, true);
    }}
  }}
  if (needsRepaint) out.unshift('REPAINT');
  return out.join('\n');
}})()"#
    )
}

fn align_col(c0: usize, box_w: usize, vis_len: usize, align: char, base_rtl: bool) -> usize {
    if vis_len >= box_w {
        return c0;
    }
    if align == 'C' {
        c0 + (box_w - vis_len) / 2
    } else if align == 'R' || (align != 'L' && base_rtl) {
        c0 + (box_w - vis_len)
    } else {
        c0
    }
}
