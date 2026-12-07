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
struct VisualLine {
    c0: usize,
    c1: usize,
    row: usize,
    max_row: usize,
    align: char,
    base_rtl: bool,
    fg: (u8, u8, u8),
    bg: Option<(u8, u8, u8)>,
    tokens: Vec<WordToken>,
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
    /// with pixels until the fresh DOM text sync arrives ~60ms later.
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
    /// - Image obstacle: `IMG|x0_pm|y0_pm|x1_pm|y1_pm`
    /// - Visual line:    `VLN|x0_pm|midy_pm|x1_pm|boty_pm|align|dir|fg_rgb|bg_rgb|encoded_text`
    ///   Inline links in `encoded_text` are wrapped as `\x1e<href>\x1f<text>\x1e`.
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
        let mut obstacles: Vec<GridRect> = Vec::new();
        let mut lines: Vec<VisualLine> = Vec::new();
        let mut href_table: Vec<String> = Vec::new();

        for raw in payload.lines() {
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
                    let c1 = pm_to_grid_ceil(x1, cols).min(cols);
                    let r0 = row_offset + pm_to_grid(y0, view_rows);
                    let r1 = (row_offset + pm_to_grid_ceil(y1, view_rows)).min(total_rows);
                    if c1 > c0 && r1 > r0 {
                        obstacles.push(GridRect { c0, r0, c1, r1 });
                    }
                }
                continue;
            }

            let Some(rest) = raw.strip_prefix("VLN|") else {
                continue;
            };
            let mut p = rest.splitn(9, '|');
            let (
                Some(x0_s),
                Some(midy_s),
                Some(x1_s),
                Some(boty_s),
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
            )
            else {
                continue;
            };

            let (Ok(x0), Ok(midy), Ok(x1), Ok(boty)) = (
                x0_s.parse::<usize>(),
                midy_s.parse::<usize>(),
                x1_s.parse::<usize>(),
                boty_s.parse::<usize>(),
            ) else {
                continue;
            };

            let tokens = parse_tokens(encoded_text, &mut href_table);
            if tokens.is_empty() {
                continue;
            }

            let c0 = pm_to_grid(x0, cols).min(cols.saturating_sub(1));
            let mut c1 = pm_to_grid_ceil(x1, cols).min(cols);
            if c1 <= c0 {
                c1 = (c0 + 1).min(cols);
            }
            let row = (row_offset + pm_to_grid(midy, view_rows)).min(total_rows.saturating_sub(1));
            let max_row = (row_offset + pm_to_grid(boty, view_rows))
                .max(row)
                .min(total_rows.saturating_sub(1));

            let fg = parse_rgb(fg_s).unwrap_or((235, 238, 245));
            let bg = if bg_s == "-" || bg_s.is_empty() {
                None
            } else {
                parse_rgb(bg_s)
            };

            let first_rtl = tokens
                .iter()
                .flat_map(|tok| tok.text.chars())
                .find(|ch| bidi::is_rtl_char(*ch) || ch.is_ascii_alphabetic())
                .map(bidi::is_rtl_char)
                .unwrap_or(false);
            let base_rtl = dir_s == "R" || first_rtl;
            let align = align_s
                .chars()
                .next()
                .unwrap_or(if base_rtl { 'R' } else { 'L' });

            lines.push(VisualLine {
                c0,
                c1,
                row,
                max_row,
                align,
                base_rtl,
                fg,
                bg,
                tokens,
            });
        }

        // Top-to-bottom, then horizontal reading order
        lines.sort_by(|a, b| {
            a.row.cmp(&b.row).then_with(|| {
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

        for ln in lines {
            if ln.row >= total_rows {
                continue;
            }
            let box_w = ln.c1.saturating_sub(ln.c0);
            if box_w == 0 {
                continue;
            }

            // Pick target row: exact `ln.row` first, or `ln.row + 1` ONLY if still inside this line's own container!
            let mut chosen_row = None;
            let try_end = (ln.row + 1).min(ln.max_row).min(total_rows.saturating_sub(1));
            for r in ln.row..=try_end {
                if let Some((s0, s1)) = widest_free_segment(&img_busy, &text_busy, cols, r, ln.c0, ln.c1) {
                    if s1 - s0 >= 2 || (box_w == 1 && s1 > s0) {
                        chosen_row = Some((r, s0, s1, false));
                        break;
                    }
                }
            }

            // If 100% of this visual line's own box is inside an image, it is a genuine overlaid caption/headline on a hero photo.
            if chosen_row.is_none() {
                for r in ln.row..=try_end {
                    if let Some((s0, s1)) = widest_free_segment(&no_img_busy, &text_busy, cols, r, ln.c0, ln.c1) {
                        if s1 - s0 >= 2 || (box_w == 1 && s1 > s0) {
                            chosen_row = Some((r, s0, s1, true));
                            break;
                        }
                    }
                }
            }

            let Some((draw_row, seg_c0, seg_c1, _is_overlay)) = chosen_row else {
                continue;
            };
            let seg_w = seg_c1 - seg_c0;
            if seg_w == 0 {
                continue;
            }

            // Fit this visual line cleanly inside `seg_w` (strictly respecting box margins!)
            let (tagged_logical, _) = pack_line_tagged(&ln.tokens, 0, seg_w);
            if tagged_logical.is_empty() {
                continue;
            }

            let visual_tagged = bidi::to_visual_tagged(&tagged_logical, ln.base_rtl);
            let vis_len = visual_tagged.len().min(seg_w);
            if vis_len == 0 {
                continue;
            }

            let draw_col = align_col(seg_c0, seg_w, vis_len, ln.align, ln.base_rtl);

            // Register exact per-word clickable link spans after visual BiDi reordering
            let mut run_link: Option<usize> = None;
            let mut run_start: usize = draw_col;
            for (offset, &(_, lk)) in visual_tagged.iter().take(vis_len).enumerate() {
                let col = draw_col + offset;
                if lk != run_link {
                    if let Some(id) = run_link {
                        if let Some(href) = href_table.get(id) {
                            self.links.push(TerminalLink {
                                row: draw_row,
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
                        row: draw_row,
                        col_start: run_start,
                        col_end: (draw_col + vis_len).min(cols),
                        href: href.clone(),
                    });
                }
            }

            mark_busy(&mut text_busy, cols, draw_row, draw_col, vis_len);
            let visual_str: String = visual_tagged
                .into_iter()
                .take(vis_len)
                .map(|(ch, _)| ch)
                .collect();

            self.spans.push(TextSpan {
                col: draw_col,
                row: draw_row,
                max_cols: seg_w,
                text: visual_str,
                fg: ln.fg,
                bg: ln.bg,
            });
        }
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

fn parse_tokens(encoded: &str, href_table: &mut Vec<String>) -> Vec<WordToken> {
    let mut tokens: Vec<WordToken> = Vec::new();
    let mut is_link_seg = false;
    for seg in encoded.split('\x1e') {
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
    tokens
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

/// Restores native Servo pixel text rendering when user toggles to PIX mode ('t').
pub fn build_restore_pixel_mode_js() -> String {
    r#"(() => {
        window.__tgb_txt_active = false;
        const st = document.getElementById('__tgb_txt_style');
        if (st) st.remove();
        if (document.body) void document.body.offsetHeight;
        return 'PIX_OK';
    })()"#
        .to_string()
}

/// Exact Per-Visual-Line DOM Extractor:
/// - Walks DOM with ancestor `clip` rect propagation (`overflow: hidden/clip/scroll/auto`)
///   so collapsed menus, `.sr-only`, and offscreen slides are pruned while `overflow: visible` floats stay alive.
/// - Measures EVERY `#text` node's exact visual lines via `Range.getClientRects()` (with binary-search
///   word splitting for multi-line wrapped text nodes) so every line sits at the EXACT rendered position!
/// - Groups inline `<span>`/`<a>`/`<b>` fragments ONLY when they share the SAME `blockId` and SAME visual line (`|dy| <= 6px`).
/// - Respects inner content-box padding (never overflows margins/buttons) and maps vertical center (`midY`).
pub fn build_extract_js(txt_mode: bool) -> String {
    let mode_flag = if txt_mode { "true" } else { "false" };
    format!(
        r#"(() => {{
  const txtMode = {mode_flag};
  let st = document.getElementById('__tgb_txt_style');
  if (!txtMode) {{
    window.__tgb_txt_active = false;
    if (st) st.remove();
    return '';
  }}
  window.__tgb_txt_active = true;
  if (st) st.remove();
  if (!document.body) return '';

  const vw = Math.max(1, window.innerWidth || document.documentElement.clientWidth || 390);
  const vh = Math.max(1, window.innerHeight || document.documentElement.clientHeight || 640);
  const pmX = (v) => Math.max(0, Math.min(10000, Math.round((v / vw) * 10000)));
  const pmY = (v) => Math.max(0, Math.min(10000, Math.round((v / vh) * 10000)));
  const clean = (s) => String(s || '').replace(/[\r\n|\x1c\x1e\x1f]+/g, ' ');

  const out = [];

  // 1. Visible image/media obstacles (exact bounds)
  for (const m of document.querySelectorAll('img, video, canvas, picture')) {{
    if (m.closest && m.closest('#__tgb_media_lightbox')) continue;
    const cs = getComputedStyle(m);
    if (cs.display === 'none' || cs.visibility === 'hidden' || parseFloat(cs.opacity || '1') < 0.05) continue;
    const r = m.getBoundingClientRect();
    if (r.width < 18 || r.height < 18) continue;
    if (r.bottom <= 0 || r.top >= vh || r.right <= 0 || r.left >= vw) continue;
    out.push(`IMG|${{pmX(r.left)}}|${{pmY(r.top)}}|${{pmX(r.right)}}|${{pmY(r.bottom)}}`);
  }}

  const SKIP = new Set(['SCRIPT','STYLE','NOSCRIPT','TEMPLATE','HEAD','META','LINK','SVG','IMG','VIDEO','AUDIO','CANVAS','IFRAME','OBJECT','OPTION']);
  const BLOCK_TAGS = new Set(['P','H1','H2','H3','H4','H5','H6','LI','TD','TH','DT','DD','BLOCKQUOTE','FIGCAPTION','PRE','SECTION','ARTICLE','MAIN','ASIDE','NAV','HEADER','FOOTER','DIV','UL','OL','DL','TABLE','TR','FORM','FIELDSET','BUTTON','SUMMARY']);

  function isLayoutBox(el) {{
    if (!el || el.nodeType !== 1) return false;
    if (BLOCK_TAGS.has(el.tagName)) return true;
    const d = getComputedStyle(el).display || '';
    return d !== 'inline' && d !== 'contents';
  }}

  function resolveBg(el) {{
    let p = el;
    while (p && p.nodeType === 1) {{
      const cs = getComputedStyle(p);
      if (cs.backgroundImage && cs.backgroundImage !== 'none') return '-';
      const m = (cs.backgroundColor || '').match(/[\d.]+/g);
      if (m && m.length >= 3) {{
        const a = m.length >= 4 ? parseFloat(m[3]) : 1;
        if (a > 0.25) return `${{Math.round(m[0])}},${{Math.round(m[1])}},${{Math.round(m[2])}}`;
      }}
      p = p.parentElement;
    }}
    return '-';
  }}

  function innerBoxOf(el) {{
    const r = el.getBoundingClientRect();
    if (r.width < 6 || r.height < 4) return null;
    const cs = getComputedStyle(el);
    const pl = parseFloat(cs.paddingLeft || '0') || 0;
    const pr = parseFloat(cs.paddingRight || '0') || 0;
    const bl = parseFloat(cs.borderLeftWidth || '0') || 0;
    const br = parseFloat(cs.borderRightWidth || '0') || 0;
    const l = r.left + pl + bl;
    const rr = r.right - pr - br;
    if (rr - l < 4) return {{ l: r.left, r: r.right, b: r.bottom }};
    return {{ l, r: rr, b: r.bottom }};
  }}

  // Extract exact visual lines from a single #text node using Range.getClientRects()
  // (binary-searches exact word boundaries when wrapped across multiple lines)
  function extractTextNodeLines(node) {{
    const raw = node.nodeValue || '';
    if (!raw.trim()) return [];
    const rg = document.createRange();
    rg.selectNodeContents(node);
    const allRects = rg.getClientRects();
    if (!allRects || allRects.length === 0) return [];

    // Fast path: single visual line
    if (allRects.length === 1) {{
      const r = allRects[0];
      if (r.width < 2 || r.height < 2) return [];
      const txt = clean(raw).replace(/\s+/g, ' ').trim();
      if (!txt) return [];
      return [{{
        left: r.left, right: r.right, top: r.top, bottom: r.bottom,
        leadSp: /^\s/.test(raw), trailSp: /\s$/.test(raw), txt
      }}];
    }}

    // Multi-line wrapped #text node: find exact word spans per visual line
    const words = [];
    const re = /\S+/g;
    let m;
    while ((m = re.exec(raw)) !== null) {{
      words.push({{ s: m.index, e: m.index + m[0].length }});
    }}
    if (words.length === 0) return [];

    const result = [];
    let wi = 0;
    while (wi < words.length && result.length < 40) {{
      const startOff = words[wi].s;
      let lo = wi;
      let hi = words.length - 1;
      let best = wi;
      while (lo <= hi) {{
        const mid = (lo + hi) >> 1;
        rg.setStart(node, startOff);
        rg.setEnd(node, words[mid].e);
        const lr = rg.getClientRects();
        if (lr.length <= 1) {{
          best = mid;
          lo = mid + 1;
        }} else {{
          hi = mid - 1;
        }}
      }}
      rg.setStart(node, startOff);
      rg.setEnd(node, words[best].e);
      const rr = rg.getBoundingClientRect();
      if (rr.width >= 2 && rr.height >= 2) {{
        const txt = clean(raw.slice(startOff, words[best].e)).replace(/\s+/g, ' ').trim();
        if (txt) {{
          result.push({{
            left: rr.left, right: rr.right, top: rr.top, bottom: rr.bottom,
            leadSp: true, trailSp: true, txt
          }});
        }}
      }}
      wi = best + 1;
    }}
    return result;
  }}

  const frags = [];
  const MAX_FRAGS = 900;
  let nextBlockId = 1;

  function walk(el, clip, blockId, blockBox, blockAlign, blockDir, activeHref) {{
    if (frags.length >= MAX_FRAGS) return;
    if (!el || el.nodeType !== 1 || SKIP.has(el.tagName)) return;
    if (el.id === '__tgb_media_lightbox') return;
    if (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT') return;

    const cs = getComputedStyle(el);
    if (cs.display === 'none' || parseFloat(cs.opacity || '1') < 0.05) return;
    if (cs.visibility === 'hidden' && el.childElementCount === 0) return;

    let nextClip = clip;
    if (el !== document.body && el !== document.documentElement) {{
      const ox = cs.overflowX || cs.overflow || 'visible';
      const oy = cs.overflowY || cs.overflow || 'visible';
      const clipsX = ox === 'hidden' || ox === 'clip' || ox === 'scroll' || ox === 'auto';
      const clipsY = oy === 'hidden' || oy === 'clip' || oy === 'scroll' || oy === 'auto';
      if (clipsX || clipsY) {{
        const r = el.getBoundingClientRect();
        const nl = clipsX ? Math.max(clip.l, r.left) : clip.l;
        const nr = clipsX ? Math.min(clip.r, r.right) : clip.r;
        const nt = clipsY ? Math.max(clip.t, r.top) : clip.t;
        const nb = clipsY ? Math.min(clip.b, r.bottom) : clip.b;
        if (nr - nl < 3 || nb - nt < 3) return;
        nextClip = {{ l: nl, t: nt, r: nr, b: nb }};
      }}
    }}

    let curBlockId = blockId;
    let curBlockBox = blockBox;
    let curAlign = blockAlign;
    let curDir = blockDir;
    if (isLayoutBox(el)) {{
      curBlockId = nextBlockId++;
      const ib = innerBoxOf(el);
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

    const elVisible = cs.visibility !== 'hidden' && parseFloat(cs.fontSize || '12') >= 1;
    let cachedFg = null;
    let cachedBg = null;

    for (const child of el.childNodes) {{
      if (frags.length >= MAX_FRAGS) break;
      if (child.nodeType === 3) {{
        if (!elVisible) continue;
        const lines = extractTextNodeLines(child);
        if (lines.length === 0) continue;
        if (cachedFg === null) {{
          const m = (cs.color || '').match(/\d+/g) || [240, 240, 240];
          cachedFg = `${{m[0]}},${{m[1]}},${{m[2]}}`;
          cachedBg = resolveBg(el);
        }}
        for (const ln of lines) {{
          const l = Math.max(nextClip.l, ln.left);
          const r = Math.min(nextClip.r, ln.right);
          const t = Math.max(nextClip.t, ln.top);
          const b = Math.min(nextClip.b, ln.bottom);
          if (r - l < 2 || b - t < 2) continue;
          if (b <= 0 || t >= vh || r <= 0 || l >= vw) continue;
          const midY = (ln.top + ln.bottom) * 0.5;
          if (midY < nextClip.t || midY > nextClip.b) continue;
          const boxL = curBlockBox ? Math.max(nextClip.l, curBlockBox.l) : nextClip.l;
          const boxR = curBlockBox ? Math.min(nextClip.r, curBlockBox.r) : nextClip.r;
          const boxB = curBlockBox ? Math.min(nextClip.b, curBlockBox.b) : nextClip.b;
          frags.push({{
            blockId: curBlockId,
            left: l,
            right: r,
            boxL,
            boxR,
            boxB,
            midY,
            align: curAlign,
            dir: curDir,
            fg: cachedFg,
            bg: cachedBg,
            href,
            leadSp: ln.leadSp,
            trailSp: ln.trailSp,
            txt: ln.txt,
          }});
        }}
      }} else if (child.nodeType === 1) {{
        walk(child, nextClip, curBlockId, curBlockBox, curAlign, curDir, href);
      }}
    }}
  }}

  walk(document.body, {{ l: 0, t: 0, r: vw, b: vh }}, 0, null, 'L', 'L', '');

  // Merge inline fragments ONLY if they belong to the SAME layout block AND sit on the SAME visual line!
  frags.sort((a, b) => (a.blockId - b.blockId) || (a.midY - b.midY) || (a.left - b.left));
  const groups = [];
  for (const f of frags) {{
    let joined = false;
    for (let i = groups.length - 1; i >= 0 && i >= groups.length - 4; i--) {{
      const g = groups[i];
      if (g.blockId !== f.blockId) break;
      if (Math.abs(g.midY - f.midY) <= 6) {{
        const gap = Math.max(f.left - g.right, g.left - f.right);
        if (gap <= 14) {{
          g.items.push(f);
          g.left = Math.min(g.left, f.left);
          g.right = Math.max(g.right, f.right);
          g.midY = (g.midY + f.midY) * 0.5;
          joined = true;
          break;
        }}
      }}
    }}
    if (!joined) {{
      groups.push({{
        blockId: f.blockId,
        left: f.left,
        right: f.right,
        boxL: f.boxL,
        boxR: f.boxR,
        boxB: f.boxB,
        midY: f.midY,
        align: f.align,
        dir: f.dir,
        fg: f.fg,
        bg: f.bg,
        items: [f],
      }});
    }}
  }}

  for (const g of groups) {{
    if (g.dir === 'R') g.items.sort((a, b) => b.right - a.right);
    else g.items.sort((a, b) => a.left - b.left);

    let encoded = '';
    for (let i = 0; i < g.items.length; i++) {{
      const cur = g.items[i];
      if (i > 0) {{
        const prev = g.items[i - 1];
        const pxGap = g.dir === 'R' ? (prev.left - cur.right) : (cur.left - prev.right);
        if (pxGap >= 2 || prev.trailSp || cur.leadSp) {{
          encoded += ' ';
        }}
      }}
      if (cur.href) encoded += `\x1e${{clean(cur.href)}}\x1f${{cur.txt}}\x1e`;
      else encoded += cur.txt;
    }}
    if (!encoded.trim()) continue;

    // Clamp horizontal box strictly within container inner content-box (respects CSS padding & margins!)
    const drawL = Math.max(g.boxL, g.left);
    const drawR = Math.min(g.boxR, Math.max(g.right, drawL + 4));
    if (drawR - drawL < 4) continue;

    out.push(`VLN|${{pmX(drawL)}}|${{pmY(g.midY)}}|${{pmX(drawR)}}|${{pmY(g.boxB)}}|${{g.align}}|${{g.dir}}|${{g.fg}}|${{g.bg}}|${{encoded}}`);
  }}

  // 2. Form inputs & textareas (vertically centered inside input box)
  const active = document.activeElement;
  for (const el of document.querySelectorAll('input, textarea')) {{
    const type = (el.type || 'text').toLowerCase();
    if (type === 'hidden' || type === 'checkbox' || type === 'radio') continue;
    const cs = getComputedStyle(el);
    if (cs.visibility === 'hidden' || cs.display === 'none') continue;
    const r = el.getBoundingClientRect();
    if (r.width < 6 || r.height < 6) continue;
    if (r.bottom <= 0 || r.top >= vh || r.right <= 0 || r.left >= vw) continue;
    const isFocused = (el === active);
    let val = type === 'password' ? '*'.repeat((el.value || '').length) : (el.value || '');
    let fgRgb = '20,20,20';
    if (!val && el.placeholder && !isFocused) {{
      val = el.placeholder;
      fgRgb = '120,120,120';
    }} else {{
      const m = (cs.color || '').match(/\d+/g) || [20, 20, 20];
      fgRgb = `${{m[0]}},${{m[1]}},${{m[2]}}`;
    }}
    if (isFocused) val = val + '█';
    if (!val) continue;
    const dir = cs.direction === 'rtl' ? 'R' : 'L';
    const bgRgb = resolveBg(el);
    const midY = (r.top + r.bottom) * 0.5;
    out.push(`VLN|${{pmX(r.left + 4)}}|${{pmY(midY)}}|${{pmX(r.right - 4)}}|${{pmY(r.bottom)}}|${{dir}}|${{dir}}|${{fgRgb}}|${{bgRgb}}|${{clean(val)}}`);
  }}

  if (window.__tgb_txt_active && document.head) {{
    const ns = document.createElement('style');
    ns.id = '__tgb_txt_style';
    ns.textContent = `*, *::before, *::after, ::placeholder {{ color: transparent !important; text-shadow: none !important; caret-color: transparent !important; }}`;
    document.head.appendChild(ns);
    if (document.body) void document.body.offsetHeight;
  }}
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
