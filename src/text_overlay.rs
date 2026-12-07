use crate::bidi;
use crate::compositor::TextSpan;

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
    pub spans: Vec<TextSpan>,
    pub links: Vec<TerminalLink>,
}

impl TextOverlay {
    pub fn new() -> Self {
        Self {
            enabled: false, // Default to native PIX mode (exact-36 127-mask octant); press 't' for TXT mode
            spans: Vec::new(),
            links: Vec::new(),
        }
    }

    pub fn toggle(&mut self) -> bool {
        self.enabled = !self.enabled;
        if !self.enabled {
            self.spans.clear();
            self.links.clear();
        }
        self.enabled
    }

    /// Instantly shifts existing text & links vertically on scroll so text stays in lockstep
    /// with pixels until the fresh DOM text sync arrives.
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
    /// - Optional repaint signal: `REPAINT` (triggers fresh Servo pixel frame after CSS injection)
    /// - Image obstacle: `IMG|x0_pm|y0_pm|x1_pm|y1_pm`
    /// - Text block:     `BLK|x0_pm|y0_pm|x1_pm|y1_pm|mode|align|dir|fg_rgb|bg_rgb|encoded_text`
    ///   where `mode` is `S` (single-line, y0_pm = midY) or `M` (multi-line, y0_pm..y1_pm).
    /// Returns `true` if the payload requested a Servo pixel repaint.
    pub fn load_from_wire(
        &mut self,
        payload: &str,
        cols: usize,
        view_rows: usize,
        row_offset: usize,
    ) -> bool {
        self.spans.clear();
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

            let mut has_non_img_slot = false;
            for r in blk.r0..row_end {
                if let Some((s0, s1)) =
                    widest_free_segment(&img_busy, &text_busy, cols, r, blk.c0, blk.c1)
                {
                    if s1 - s0 >= 2 || (box_w == 1 && s1 > s0) {
                        has_non_img_slot = true;
                        break;
                    }
                }
            }
            let mask_ref = if has_non_img_slot {
                &img_busy
            } else {
                &no_img_busy
            };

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

/// Restores native Servo pixel text rendering & original CSS font sizes when switching to PIX mode ('t').
pub fn build_restore_pixel_mode_js() -> String {
    r#"(() => {
        window.__tgb_txt_active = false;
        const st1 = document.getElementById('__tgb_txt_style');
        if (st1) st1.remove();
        const st2 = document.getElementById('__tgb_txt_metrics');
        if (st2) st2.remove();
        if (document.body) void document.body.offsetHeight;
        return 'PIX_OK';
    })()"#
        .to_string()
}

/// Terminal-Metrics-Matched Element-Box DOM Extractor:
/// - Syncs Servo's `font-size` and `line-height` to the terminal's actual `(cols, view_rows)` cell size
///   via `#__tgb_txt_metrics` (injected ONCE per grid size, NEVER touches `html` so `rem` stays intact)
///   so paragraphs and headlines fit tightly with ZERO wasted vertical blank voids!
/// - Injects `#__tgb_txt_style` (transparent PIX text) ONCE and emits `REPAINT` so Servo immediately
///   repaints a clean text-free pixel background (zero double PIX+TXT ghosting on article navigation!).
/// - Vertically centers all single-line buttons/tabs/suggestions (`plainLen <= boxCols`) inside their box!
pub fn build_extract_js(txt_mode: bool, cols: usize, view_rows: usize) -> String {
    let mode_flag = if txt_mode { "true" } else { "false" };
    let t_cols = cols.max(10);
    let t_rows = view_rows.max(4);
    format!(
        r#"(() => {{
  const txtMode = {mode_flag};
  let stHide = document.getElementById('__tgb_txt_style');
  let stMet = document.getElementById('__tgb_txt_metrics');
  if (!txtMode) {{
    window.__tgb_txt_active = false;
    if (stHide) stHide.remove();
    if (stMet) stMet.remove();
    return '';
  }}
  window.__tgb_txt_active = true;
  if (!document.body) return '';

  const vw = Math.max(1, window.innerWidth || document.documentElement.clientWidth || 390);
  const vh = Math.max(1, window.innerHeight || document.documentElement.clientHeight || 640);
  const tCols = {t_cols};
  const tRows = {t_rows};
  const cellW = vw / tCols;
  const cellH = vh / tRows;

  // Match Servo's text box metrics to actual terminal character grid so paragraphs & headings
  // do NOT leave giant empty vertical voids!
  const fontPx = Math.max(4.6, Math.min(20, cellW / 0.48)).toFixed(2);
  const linePx = Math.max(5.6, Math.min(26, cellH * 1.08)).toFixed(2);
  const gridKey = `${{tCols}}x${{tRows}}_${{Math.round(vw)}}x${{Math.round(vh)}}`;
  let needsRepaint = false;

  if (document.head && (!stMet || stMet.getAttribute('data-g') !== gridKey)) {{
    if (!stMet) {{
      stMet = document.createElement('style');
      stMet.id = '__tgb_txt_metrics';
      document.head.appendChild(stMet);
    }}
    stMet.setAttribute('data-g', gridKey);
    stMet.textContent = `
      body, p, div, span, a, li, td, th, h1, h2, h3, h4, h5, h6, article, section, blockquote, figcaption, dd, dt, pre, code, label, strong, b, em, small, time {{
        font-size: ${{fontPx}}px !important;
        line-height: ${{linePx}}px !important;
      }}
    `;
    void document.body.offsetHeight;
    needsRepaint = true;
  }}

  const t0 = performance.now();
  const BUDGET_MS = 32;
  let timedOut = false;
  let visited = 0;

  const pmX = (v) => Math.max(0, Math.min(10000, Math.round((v / vw) * 10000)));
  const pmY = (v) => Math.max(0, Math.min(10000, Math.round((v / vh) * 10000)));
  const clean = (s) => String(s || '').replace(/[\r\n|\x1c\x1e\x1f]+/g, ' ');

  const out = [];

  // 1. Visible image/media obstacles (check rect FIRST before getComputedStyle!)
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

  const SKIP = new Set(['SCRIPT','STYLE','NOSCRIPT','TEMPLATE','HEAD','META','LINK','SVG','IMG','VIDEO','AUDIO','CANVAS','IFRAME','OBJECT','OPTION']);
  const BLOCK_TAGS = new Set(['P','H1','H2','H3','H4','H5','H6','LI','TD','TH','DT','DD','BLOCKQUOTE','FIGCAPTION','PRE','SECTION','ARTICLE','MAIN','ASIDE','NAV','HEADER','FOOTER','DIV','UL','OL','DL','TABLE','TR','FORM','FIELDSET','BUTTON','SUMMARY']);

  function hasDirectText(el) {{
    if (!el) return false;
    for (let n = el.firstChild; n; n = n.nextSibling) {{
      if (n.nodeType === 3 && n.nodeValue && n.nodeValue.trim()) return true;
    }}
    return false;
  }}

  function isOwnBox(el, cs) {{
    if (BLOCK_TAGS.has(el.tagName)) return true;
    const d = cs.display || '';
    if (d !== 'inline' && d !== 'contents') return true;
    const par = el.parentElement;
    // Keep sole-child inline <span> inside its parent <a>/<button>/<li> so it inherits the parent's full height for vertical centering!
    if (el.tagName === 'SPAN' && par && par.childElementCount === 1 && !hasDirectText(par)) return false;
    if ((el.tagName === 'A' || el.tagName === 'SPAN') && !hasDirectText(par)) return true;
    return false;
  }}

  function resolveBg(el) {{
    let p = el;
    let steps = 0;
    while (p && p.nodeType === 1 && steps < 6) {{
      const cs = getComputedStyle(p);
      if (cs.backgroundImage && cs.backgroundImage !== 'none') return '-';
      const m = (cs.backgroundColor || '').match(/[\d.]+/g);
      if (m && m.length >= 3) {{
        const a = m.length >= 4 ? parseFloat(m[3]) : 1;
        if (a > 0.25) return `${{Math.round(m[0])}},${{Math.round(m[1])}},${{Math.round(m[2])}}`;
      }}
      p = p.parentElement;
      steps++;
    }}
    return '-';
  }}

  function resolveFg(el, cs) {{
    if (el.__tgb_c) return el.__tgb_c;
    const m = (cs.color || '').match(/[\d.]+/g);
    if (m && m.length >= 3) {{
      const a = m.length >= 4 ? parseFloat(m[3]) : 1;
      if (a > 0.15) {{
        const rgb = `${{Math.round(m[0])}},${{Math.round(m[1])}},${{Math.round(m[2])}}`;
        el.__tgb_c = rgb;
        return rgb;
      }}
    }}
    return '-';
  }}

  function innerBoxOf(r, cs) {{
    if (r.width < 4 || r.height < 4) return null;
    const pl = parseFloat(cs.paddingLeft || '0') || 0;
    const pr = parseFloat(cs.paddingRight || '0') || 0;
    const bl = parseFloat(cs.borderLeftWidth || '0') || 0;
    const br = parseFloat(cs.borderRightWidth || '0') || 0;
    const l = r.left + pl + bl;
    const rr = r.right - pr - br;
    if (rr - l < 4) return {{ l: r.left, r: r.right, t: r.top, b: r.bottom }};
    return {{ l, r: rr, t: r.top, b: r.bottom }};
  }}

  function isOccludedByOverlay(el, cx, cy) {{
    if (cx < 0 || cx >= vw || cy < 0 || cy >= vh) return true;
    const hit = document.elementFromPoint(cx, cy);
    if (!hit || hit === el || el.contains(hit) || hit.contains(el)) return false;
    let p = hit;
    let steps = 0;
    while (p && p.nodeType === 1 && steps < 6) {{
      if (p.contains(el)) return false;
      const pcs = getComputedStyle(p);
      if (pcs.backgroundImage && pcs.backgroundImage !== 'none') return true;
      const m = (pcs.backgroundColor || '').match(/[\d.]+/g);
      if (m && m.length >= 3) {{
        const a = m.length >= 4 ? parseFloat(m[3]) : 1;
        if (a > 0.5) return true;
      }}
      p = p.parentElement;
      steps++;
    }}
    return false;
  }}

  const blocks = new Map();
  let blockCount = 0;
  const MAX_BLOCKS = 350;
  let nextBlockId = 1;

  function ensureBlock(id, ownerEl, box, align, dir, fg, bg) {{
    let b = blocks.get(id);
    if (!b) {{
      if (blockCount >= MAX_BLOCKS) return null;
      blockCount++;
      b = {{
        el: ownerEl, box, align, dir, fg, bg,
        minL: Infinity, maxR: -Infinity, minT: Infinity, maxB: -Infinity,
        text: ''
      }};
      blocks.set(id, b);
    }}
    return b;
  }}

  function walk(el, clip, blockId, blockEl, blockBox, blockAlign, blockDir, activeHref) {{
    if (timedOut || blockCount >= MAX_BLOCKS) return;
    if (!el || el.nodeType !== 1 || SKIP.has(el.tagName)) return;
    if (el.id === '__tgb_media_lightbox') return;
    if (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT') return;

    if ((++visited & 31) === 0 && (performance.now() - t0) > BUDGET_MS) {{
      timedOut = true;
      return;
    }}

    const isRoot = (el === document.body || el === document.documentElement);
    const r = isRoot ? null : el.getBoundingClientRect();

    if (r && r.height >= 2 && r.width >= 2) {{
      if (r.bottom < -30 || r.top > vh + 30 || r.right < -30 || r.left > vw + 30) {{
        const pos = el.style && el.style.position;
        if (pos !== 'fixed' && pos !== 'sticky') return;
      }}
    }}

    const cs = getComputedStyle(el);
    if (cs.display === 'none' || parseFloat(cs.opacity || '1') < 0.05) return;
    if (cs.visibility === 'hidden' && el.childElementCount === 0) return;

    let nextClip = clip;
    if (r) {{
      const ox = cs.overflowX || cs.overflow || 'visible';
      const oy = cs.overflowY || cs.overflow || 'visible';
      const clipsX = ox === 'hidden' || ox === 'clip' || ox === 'scroll' || ox === 'auto';
      const clipsY = oy === 'hidden' || oy === 'clip' || oy === 'scroll' || oy === 'auto';
      if (clipsX || clipsY) {{
        const nl = clipsX ? Math.max(clip.l, r.left) : clip.l;
        const nr = clipsX ? Math.min(clip.r, r.right) : clip.r;
        const nt = clipsY ? Math.max(clip.t, r.top) : clip.t;
        const nb = clipsY ? Math.min(clip.b, r.bottom) : clip.b;
        if (nr - nl < 3 || nb - nt < 3) return;
        if (nb <= 0 || nt >= vh || nr <= 0 || nl >= vw) return;
        nextClip = {{ l: nl, t: nt, r: nr, b: nb }};
      }}
    }}

    let curBlockId = blockId;
    let curBlockEl = blockEl;
    let curBlockBox = blockBox;
    let curAlign = blockAlign;
    let curDir = blockDir;
    if (!isRoot && isOwnBox(el, cs)) {{
      curBlockId = nextBlockId++;
      curBlockEl = el;
      const ib = r ? innerBoxOf(r, cs) : null;
      if (ib) curBlockBox = ib;
      curDir = cs.direction === 'rtl' ? 'R' : 'L';
      const ta = cs.textAlign || '';
      curAlign = ta === 'center' ? 'C' : (ta === 'right' || ta === 'end' ? 'R' : (curDir === 'R' ? 'R' : 'L'));
    }}

    let href = activeHref;
    if (el.tagName === 'A' && el.href) {{
      const rawH = (el.getAttribute('href') || '').trim();
      if (rawH && !rawH.startsWith('#') && !rawH.toLowerCase().startsWith('javascript:')) {{
        href = el.href;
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

        let tTop = r.top;
        if (isFinite(lastImgBottom) && lastImgBottom > tTop && lastImgBottom < r.bottom - 4) {{
          tTop = lastImgBottom;
        }}
        const l = Math.max(nextClip.l, r.left);
        const rr = Math.min(nextClip.r, r.right);
        const t = Math.max(nextClip.t, tTop);
        const b = Math.min(nextClip.b, r.bottom);
        if (rr - l < 2 || b - t < 2) continue;
        if (b <= 0 || t >= vh || rr <= 0 || l >= vw) continue;

        if (cachedFg === null) {{
          cachedFg = resolveFg(el, cs);
          cachedBg = resolveBg(el);
        }}

        const boxClip = curBlockBox ? {{
          l: Math.max(nextClip.l, curBlockBox.l),
          r: Math.min(nextClip.r, curBlockBox.r),
          t: Math.max(nextClip.t, curBlockBox.t),
          b: Math.min(nextClip.b, curBlockBox.b)
        }} : nextClip;

        const blk = ensureBlock(curBlockId, curBlockEl || el, boxClip, curAlign, curDir, cachedFg, cachedBg);
        if (!blk) break;
        if (l < blk.minL) blk.minL = l;
        if (rr > blk.maxR) blk.maxR = rr;
        if (t < blk.minT) blk.minT = t;
        if (b > blk.maxB) blk.maxB = b;
        if (href && txt.trim()) blk.text += `\x1e${{clean(href)}}\x1f${{txt}}\x1e`;
        else blk.text += txt;
      }} else if (child.nodeType === 1) {{
        if (child.tagName === 'BR') {{
          const blk = blocks.get(curBlockId);
          if (blk && blk.text) blk.text += '\x1c';
        }} else if (child.tagName === 'IMG' || child.tagName === 'PICTURE') {{
          const ir = child.getBoundingClientRect();
          if (ir.height >= 16 && ir.bottom > lastImgBottom) lastImgBottom = ir.bottom;
        }} else {{
          walk(child, nextClip, curBlockId, curBlockEl, curBlockBox, curAlign, curDir, href);
        }}
      }}
    }}
  }}

  walk(document.body, {{ l: 0, t: 0, r: vw, b: vh }}, 0, document.body, null, 'L', 'L', '');

  for (const blk of blocks.values()) {{
    const plain = blk.text.replace(/\x1e[^\x1f]*\x1f/g, '').replace(/[\x1e\x1c]/g, ' ').trim();
    if (!plain || !isFinite(blk.minL)) continue;
    const hasBox = blk.box && (blk.box.r - blk.box.l) >= 4;
    const drawL = hasBox ? Math.max(blk.box.l, blk.minL) : blk.minL;
    const drawR = hasBox ? Math.min(blk.box.r, Math.max(blk.maxR, drawL + 4)) : blk.maxR;
    if (drawR - drawL < 4) continue;

    // For sole-child inline spans inside a taller tab/button/row box, use the owner box's vertical span!
    const boxT = (hasBox && blk.box.t <= blk.minT + 4) ? blk.box.t : blk.minT;
    const boxB = (hasBox && blk.box.b >= blk.maxB - 4) ? blk.box.b : blk.maxB;
    const boxH = boxB - boxT;
    const boxCols = Math.max(1, Math.round((drawR - drawL) / cellW));
    const fitsOneLine = !blk.text.includes('\x1c') && plain.length <= boxCols;

    const cx = (drawL + drawR) * 0.5;
    const cy = (fitsOneLine && boxH <= Math.max(cellH * 8, 76))
      ? (boxT + boxB) * 0.5
      : (blk.minT + blk.maxB) * 0.5;
    if (blk.el && isOccludedByOverlay(blk.el, cx, cy)) continue;

    if (fitsOneLine && boxH <= Math.max(cellH * 8, 76)) {{
      out.push(`BLK|${{pmX(drawL)}}|${{pmY(cy)}}|${{pmX(drawR)}}|${{pmY(boxB)}}|S|${{blk.align}}|${{blk.dir}}|${{blk.fg}}|${{blk.bg}}|${{blk.text}}`);
    }} else {{
      out.push(`BLK|${{pmX(drawL)}}|${{pmY(blk.minT)}}|${{pmX(drawR)}}|${{pmY(blk.maxB)}}|M|${{blk.align}}|${{blk.dir}}|${{blk.fg}}|${{blk.bg}}|${{blk.text}}`);
    }}
  }}

  // 2. Form inputs & textareas (vertically centered inside input box)
  const active = document.activeElement;
  const inputs = document.querySelectorAll('input, textarea');
  for (let i = 0; i < inputs.length && i < 60; i++) {{
    const el = inputs[i];
    const type = (el.type || 'text').toLowerCase();
    if (type === 'hidden' || type === 'checkbox' || type === 'radio') continue;
    const r = el.getBoundingClientRect();
    if (r.width < 6 || r.height < 6) continue;
    if (r.bottom <= 0 || r.top >= vh || r.right <= 0 || r.left >= vw) continue;
    const cs = getComputedStyle(el);
    if (cs.visibility === 'hidden' || cs.display === 'none') continue;
    const cx = (r.left + r.right) * 0.5;
    const cy = (r.top + r.bottom) * 0.5;
    if (isOccludedByOverlay(el, cx, cy)) continue;
    const isFocused = (el === active);
    let val = type === 'password' ? '*'.repeat((el.value || '').length) : (el.value || '');
    let fgRgb = '-';
    if (!val && el.placeholder && !isFocused) {{
      val = el.placeholder;
      fgRgb = '120,120,120';
    }} else {{
      fgRgb = resolveFg(el, cs);
    }}
    if (isFocused) val = val + '█';
    if (!val) continue;
    const dir = cs.direction === 'rtl' ? 'R' : 'L';
    const bgRgb = resolveBg(el);
    out.push(`BLK|${{pmX(r.left + 4)}}|${{pmY(cy)}}|${{pmX(r.right - 4)}}|${{pmY(r.bottom)}}|S|${{dir}}|${{dir}}|${{fgRgb}}|${{bgRgb}}|${{clean(val)}}`);
  }}

  // Inject transparent-text CSS ONCE (NEVER remove/re-insert during scrolling -> ZERO reflows!)
  if (window.__tgb_txt_active && !stHide && document.head) {{
    const ns = document.createElement('style');
    ns.id = '__tgb_txt_style';
    ns.textContent = `*, *::before, *::after, ::placeholder {{ color: transparent !important; text-shadow: none !important; caret-color: transparent !important; }}`;
    document.head.appendChild(ns);
    void document.body.offsetHeight;
    needsRepaint = true;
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
