use crate::bidi;
use crate::compositor::TextSpan;

#[derive(Clone, Debug)]
pub struct TerminalLink {
    pub row: usize,
    pub col_start: usize,
    pub col_end: usize,
    pub href: String,
}

#[derive(Clone, Debug)]
struct VisualLine {
    c0: usize,
    c1: usize,
    row: usize,
    align: char,
    base_rtl: bool,
    fg: (u8, u8, u8),
    href: Option<String>,
    text: String,
}

pub struct TextOverlay {
    pub enabled: bool,
    pub spans: Vec<TextSpan>,
    pub links: Vec<TerminalLink>,
}

impl TextOverlay {
    pub fn new() -> Self {
        Self {
            enabled: true,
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

    pub fn link_at(&self, col: usize, row: usize) -> Option<&str> {
        for lk in &self.links {
            if lk.row == row && col >= lk.col_start && col < lk.col_end {
                return Some(lk.href.as_str());
            }
        }
        None
    }

    /// Protocol per line:
    /// `LN|x0_pm|y_pm|x1_pm|align|dir|r,g,b|href|text`
    pub fn load_from_wire(
        &mut self,
        payload: &str,
        cols: usize,
        view_rows: usize,
        row_offset: usize,
    ) {
        self.spans.clear();
        self.links.clear();
        if !self.enabled || cols < 4 || view_rows == 0 {
            return;
        }

        let total_rows = row_offset + view_rows;
        let mut lines: Vec<VisualLine> = Vec::new();

        for raw in payload.lines() {
            let Some(rest) = raw.strip_prefix("LN|") else {
                continue;
            };
            let mut p = rest.splitn(8, '|');
            let (
                Some(x0_s),
                Some(y_s),
                Some(x1_s),
                Some(align_s),
                Some(dir_s),
                Some(rgb_s),
                Some(href_s),
                Some(text_s),
            ) = (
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

            let (Ok(x0_pm), Ok(y_pm), Ok(x1_pm)) = (
                x0_s.parse::<usize>(),
                y_s.parse::<usize>(),
                x1_s.parse::<usize>(),
            ) else {
                continue;
            };

            let trimmed = text_s.trim();
            if trimmed.is_empty() {
                continue;
            }

            let c0 = pm_to_grid(x0_pm, cols).min(cols.saturating_sub(1));
            let mut c1 = pm_to_grid(x1_pm, cols).min(cols);
            if c1 <= c0 {
                c1 = (c0 + 1).min(cols);
            }
            let row = (row_offset + pm_to_grid(y_pm, view_rows)).min(total_rows.saturating_sub(1));

            let mut ch_rgb = rgb_s.split(',');
            let fg = (
                ch_rgb.next().and_then(|v| v.parse().ok()).unwrap_or(235),
                ch_rgb.next().and_then(|v| v.parse().ok()).unwrap_or(235),
                ch_rgb.next().and_then(|v| v.parse().ok()).unwrap_or(235),
            );

            let first_rtl = trimmed
                .chars()
                .find(|ch| bidi::is_rtl_char(*ch) || ch.is_ascii_alphabetic())
                .map(bidi::is_rtl_char)
                .unwrap_or(false);
            let base_rtl = dir_s == "R" || first_rtl;
            let align = align_s
                .chars()
                .next()
                .unwrap_or(if base_rtl { 'R' } else { 'L' });

            let href = if href_s.is_empty() {
                None
            } else {
                Some(href_s.to_string())
            };

            lines.push(VisualLine {
                c0,
                c1,
                row,
                align,
                base_rtl,
                fg,
                href,
                text: trimmed.to_string(),
            });
        }

        lines.sort_by(|a, b| a.row.cmp(&b.row).then_with(|| a.c0.cmp(&b.c0)));

        let mut occupied = vec![false; total_rows * cols];

        for ln in lines {
            if ln.row >= total_rows {
                continue;
            }
            let box_w = (ln.c1.saturating_sub(ln.c0)).max(1);
            let words: Vec<&str> = ln.text.split_whitespace().collect();
            if words.is_empty() {
                continue;
            }

            let mut w_idx = 0usize;
            let mut cur_row = ln.row;
            let mut wrapped = 0usize;

            while w_idx < words.len() && cur_row < total_rows && wrapped < 3 {
                let (chunk_logical, next_idx) = pack_words(&words, w_idx, box_w);
                let logical_str = if next_idx == w_idx {
                    let s: String = words[w_idx].chars().take(box_w).collect();
                    w_idx += 1;
                    s
                } else {
                    w_idx = next_idx;
                    chunk_logical
                };

                let visual = bidi::to_visual_terminal(&logical_str, ln.base_rtl);
                let vis_len = visual.chars().count().min(box_w);
                if vis_len == 0 {
                    break;
                }

                let draw_col = align_col(ln.c0, box_w, vis_len, ln.align, ln.base_rtl);
                if is_row_range_busy(&occupied, cols, cur_row, draw_col, vis_len) {
                    cur_row += 1;
                    wrapped += 1;
                    continue;
                }

                mark_busy(&mut occupied, cols, cur_row, draw_col, vis_len);

                if let Some(ref href) = ln.href {
                    self.links.push(TerminalLink {
                        row: cur_row,
                        col_start: draw_col,
                        col_end: (draw_col + vis_len).min(cols),
                        href: href.clone(),
                    });
                }

                self.spans.push(TextSpan {
                    col: draw_col,
                    row: cur_row,
                    max_cols: box_w,
                    text: visual,
                    fg: ln.fg,
                    bg: None,
                });

                cur_row += 1;
                wrapped += 1;
            }
        }
    }
}

fn pm_to_grid(pm: usize, max_dim: usize) -> usize {
    ((pm as u64 * max_dim as u64) / 10_000) as usize
}

fn pack_words(words: &[&str], start: usize, max_cols: usize) -> (String, usize) {
    let mut out = String::new();
    let mut used = 0usize;
    let mut idx = start;
    while idx < words.len() {
        let w = words[idx];
        let wl = w.chars().count();
        let need = if used == 0 { wl } else { wl + 1 };
        if used + need > max_cols {
            break;
        }
        if used > 0 {
            out.push(' ');
            used += 1;
        }
        out.push_str(w);
        used += wl;
        idx += 1;
    }
    (out, idx)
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

fn is_row_range_busy(occupied: &[bool], cols: usize, row: usize, col: usize, len: usize) -> bool {
    let base = row * cols;
    let end = (col + len).min(cols);
    for c in col..end {
        if occupied[base + c] {
            return true;
        }
    }
    false
}

fn mark_busy(occupied: &mut [bool], cols: usize, row: usize, col: usize, len: usize) {
    let base = row * cols;
    let end = (col + len).min(cols);
    for c in col..end {
        occupied[base + c] = true;
    }
}

/// Explicitly restores native Servo pixel text rendering when user toggles to PIX mode ('t').
pub fn build_restore_pixel_text_js() -> String {
    r#"(() => {
        const st = document.getElementById('__tgb_hide_text');
        if (st) st.disabled = true;
    })()"#
        .to_string()
}

/// Visual-Line DOM Extractor:
/// - Collects visible text nodes with their exact Range bounding boxes
/// - Groups fragments on the SAME visual line (|dy| <= 6px and same block/column) and merges them
///   in true reading order (RTL right-to-left, LTR left-to-right), eliminating span/div fragmentation
/// - Places every line at its exact viewport-normalized (x, y) coordinate
pub fn build_extract_js(hide_in_page: bool) -> String {
    let hide_flag = if hide_in_page { "true" } else { "false" };
    format!(
        r#"(() => {{
  const hide = {hide_flag};
  let st = document.getElementById('__tgb_hide_text');
  if (!st && document.head) {{
    st = document.createElement('style');
    st.id = '__tgb_hide_text';
    st.textContent = '* {{ color: transparent !important; text-shadow: none !important; caret-color: transparent !important; }}';
    document.head.appendChild(st);
  }}
  if (st) st.disabled = true;
  if (!hide || !document.body) return '';

  const vw = Math.max(1, window.innerWidth || document.documentElement.clientWidth || 360);
  const vh = Math.max(1, window.innerHeight || document.documentElement.clientHeight || 240);
  const pmX = (v) => Math.max(0, Math.min(10000, Math.round((v / vw) * 10000)));
  const pmY = (v) => Math.max(0, Math.min(10000, Math.round((v / vh) * 10000)));
  const cleanPipe = (s) => String(s || '').replace(/[\r\n|]+/g, ' ');

  const frags = [];
  const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  let node;
  while ((node = w.nextNode())) {{
    const txt = cleanPipe(node.nodeValue).replace(/\s+/g, ' ').trim();
    if (!txt) continue;
    const parent = node.parentElement;
    if (!parent) continue;
    if (parent.closest && parent.closest('#__tgb_media_lightbox')) continue;
    const tag = parent.tagName;
    if (tag === 'SCRIPT' || tag === 'STYLE' || tag === 'NOSCRIPT' || tag === 'TEXTAREA' || tag === 'OPTION') continue;
    const cs = getComputedStyle(parent);
    if (cs.visibility === 'hidden' || cs.display === 'none' || cs.opacity === '0') continue;

    let rect = null;
    try {{
      const rg = document.createRange();
      rg.selectNodeContents(node);
      const r = rg.getBoundingClientRect();
      if (r.width >= 2 && r.height >= 2) rect = r;
    }} catch (_) {{}}
    if (!rect) rect = parent.getBoundingClientRect();
    if (!rect || rect.width < 2 || rect.height < 2) continue;
    if (rect.bottom <= 0 || rect.top >= vh || rect.right <= 0 || rect.left >= vw) continue;

    const m = (cs.color || '').match(/\d+/g) || [240, 240, 240];
    const rgb = `${{m[0]}},${{m[1]}},${{m[2]}}`;
    const ta = cs.textAlign || '';
    const dir = cs.direction === 'rtl' ? 'R' : 'L';
    const align = ta === 'center' ? 'C' : (ta === 'right' || ta === 'end' ? 'R' : (dir === 'R' ? 'R' : 'L'));
    const aEl = parent.closest ? parent.closest('a[href]') : null;
    const href = (aEl && aEl.href && !(aEl.getAttribute('href') || '').trim().startsWith('#')) ? cleanPipe(aEl.href) : '';

    frags.push({{
      left: Math.max(0, rect.left),
      right: Math.min(vw, rect.right),
      top: Math.max(0, rect.top),
      midY: rect.top + rect.height * 0.5,
      align,
      dir,
      rgb,
      href,
      txt,
    }});
  }}

  // Group fragments on the same visual line (|midY diff| <= 6px and close horizontally)
  frags.sort((a, b) => (a.midY - b.midY) || (a.left - b.left));
  const merged = [];
  for (const f of frags) {{
    let joined = false;
    for (let i = merged.length - 1; i >= 0 && i >= merged.length - 6; i--) {{
      const g = merged[i];
      if (Math.abs(g.midY - f.midY) <= 6) {{
        const gap = Math.max(f.left - g.right, g.left - f.right);
        if (gap <= 28) {{
          g.items.push(f);
          g.left = Math.min(g.left, f.left);
          g.right = Math.max(g.right, f.right);
          g.top = Math.min(g.top, f.top);
          if (!g.href && f.href) g.href = f.href;
          joined = true;
          break;
        }}
      }}
    }}
    if (!joined) {{
      merged.push({{
        left: f.left,
        right: f.right,
        top: f.top,
        midY: f.midY,
        align: f.align,
        dir: f.dir,
        rgb: f.rgb,
        href: f.href,
        items: [f],
      }});
    }}
  }}

  const out = [];
  for (const g of merged) {{
    // Order fragments in true reading order: RTL right-to-left, LTR left-to-right
    if (g.dir === 'R') {{
      g.items.sort((a, b) => b.right - a.right);
    }} else {{
      g.items.sort((a, b) => a.left - b.left);
    }}
    const text = g.items.map((it) => it.txt).join(' ').replace(/\s+/g, ' ').trim();
    if (!text) continue;
    out.push(`LN|${{pmX(g.left)}}|${{pmY(g.top)}}|${{pmX(g.right)}}|${{g.align}}|${{g.dir}}|${{g.rgb}}|${{g.href}}|${{text}}`);
  }}

  // Form inputs & textareas
  const inputs = document.querySelectorAll('input, textarea');
  const active = document.activeElement;
  for (const el of inputs) {{
    const type = (el.type || 'text').toLowerCase();
    if (type === 'hidden' || type === 'checkbox' || type === 'radio') continue;
    const cs = getComputedStyle(el);
    if (cs.visibility === 'hidden' || cs.display === 'none') continue;
    const r = el.getBoundingClientRect();
    if (r.width < 6 || r.height < 6) continue;
    if (r.bottom <= 0 || r.top >= vh || r.right <= 0 || r.left >= vw) continue;
    const isFocused = (el === active);
    let val = type === 'password' ? '*'.repeat((el.value || '').length) : (el.value || '');
    let rgb = '20,20,20';
    if (!val && el.placeholder && !isFocused) {{
      val = el.placeholder;
      rgb = '128,128,128';
    }} else {{
      const m = (cs.color || '').match(/\d+/g) || [20, 20, 20];
      rgb = `${{m[0]}},${{m[1]}},${{m[2]}}`;
    }}
    if (isFocused) val = val + '█';
    if (!val) continue;
    const dir = cs.direction === 'rtl' ? 'R' : 'L';
    out.push(`LN|${{pmX(r.left + 4)}}|${{pmY(r.top + 4)}}|${{pmX(r.right - 4)}}|${{dir}}|${{dir}}|${{rgb}}||${{cleanPipe(val)}}`);
  }}

  if (st) st.disabled = !hide;
  return out.join('\n');
}})()"#
    )
}
