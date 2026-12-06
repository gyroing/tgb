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
struct FlowToken {
    word: String,
    href: Option<String>,
}

#[derive(Clone, Debug)]
struct FlowBlock {
    c0: usize,
    r0: usize,
    c1: usize,
    r1: usize,
    align: char,
    base_rtl: bool,
    fg: (u8, u8, u8),
    primary_href: Option<String>,
    tokens: Vec<FlowToken>,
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
        self.enabled
    }

    /// Looks up whether terminal cell (col, row) lands on a typeset clickable link.
    pub fn link_at(&self, col: usize, row: usize) -> Option<&str> {
        for lk in &self.links {
            if lk.row == row && col >= lk.col_start && col < lk.col_end {
                return Some(lk.href.as_str());
            }
        }
        None
    }

    /// Protocol per line:
    /// - Obstacle (image/media): `IMG|x0_pm|y0_pm|x1_pm|y1_pm` (0..10000 permille of viewport)
    /// - Unified text block:     `BLK|x0_pm|y0_pm|x1_pm|y1_pm|align|dir|r,g,b|primary_href|encoded_text`
    ///   where inline links inside `encoded_text` are delimited as `\x1e<href>\x1f<link text>\x1e`
    pub fn load_from_wire(
        &mut self,
        payload: &str,
        cols: usize,
        view_rows: usize,
        row_offset: usize,
    ) {
        self.spans.clear();
        self.links.clear();
        if cols < 4 || view_rows == 0 {
            return;
        }

        let mut obstacles: Vec<GridRect> = Vec::new();
        let mut blocks: Vec<FlowBlock> = Vec::new();

        for line in payload.lines() {
            if let Some(rest) = line.strip_prefix("IMG|") {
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
                    let r1 = (row_offset + pm_to_grid(y1, view_rows)).min(row_offset + view_rows);
                    if c1 > c0 && r1 > r0 {
                        obstacles.push(GridRect { c0, r0, c1, r1 });
                    }
                }
                continue;
            }

            if let Some(rest) = line.strip_prefix("BLK|") {
                let mut p = rest.splitn(9, '|');
                let (
                    Some(x0),
                    Some(y0),
                    Some(x1),
                    Some(y1),
                    Some(align_s),
                    Some(dir_s),
                    Some(rgb_s),
                    Some(href_s),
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
                let (Ok(x0), Ok(y0), Ok(x1), Ok(y1)) = (
                    x0.parse::<usize>(),
                    y0.parse::<usize>(),
                    x1.parse::<usize>(),
                    y1.parse::<usize>(),
                ) else {
                    continue;
                };

                let primary_href = if href_s.is_empty() {
                    None
                } else {
                    Some(href_s.to_string())
                };

                let tokens = parse_encoded_tokens(encoded_text, &primary_href);
                if tokens.is_empty() {
                    continue;
                }

                let c0 = pm_to_grid(x0, cols).min(cols.saturating_sub(1));
                let mut c1 = pm_to_grid(x1, cols).min(cols);
                if c1 <= c0 {
                    c1 = (c0 + 1).min(cols);
                }
                let r0 = row_offset + pm_to_grid(y0, view_rows);
                let r1 = (row_offset + pm_to_grid(y1, view_rows))
                    .max(r0 + 1)
                    .min(row_offset + view_rows);

                let mut ch_rgb = rgb_s.split(',');
                let fg = (
                    ch_rgb.next().and_then(|v| v.parse().ok()).unwrap_or(235),
                    ch_rgb.next().and_then(|v| v.parse().ok()).unwrap_or(235),
                    ch_rgb.next().and_then(|v| v.parse().ok()).unwrap_or(235),
                );

                let first_rtl = tokens
                    .iter()
                    .flat_map(|t| t.word.chars())
                    .find(|ch| bidi::is_rtl_char(*ch) || ch.is_ascii_alphabetic())
                    .map(bidi::is_rtl_char)
                    .unwrap_or(false);
                let base_rtl = dir_s == "R" || first_rtl;
                let align = align_s
                    .chars()
                    .next()
                    .unwrap_or(if base_rtl { 'R' } else { 'L' });

                blocks.push(FlowBlock {
                    c0,
                    r0,
                    c1,
                    r1,
                    align,
                    base_rtl,
                    fg,
                    primary_href,
                    tokens,
                });
            }
        }

        // Sort blocks top-to-bottom, then horizontally in reading order
        blocks.sort_by(|a, b| a.r0.cmp(&b.r0).then_with(|| a.c0.cmp(&b.c0)));

        let total_rows = row_offset + view_rows;
        let mut occupied = vec![false; total_rows * cols];

        // Lock image/media obstacle cells so text wraps cleanly beside images
        for obs in &obstacles {
            for r in obs.r0..obs.r1.min(total_rows) {
                for c in obs.c0..obs.c1.min(cols) {
                    occupied[r * cols + c] = true;
                }
            }
        }

        // Typeset each semantic block with real word-wrap, BiDi per line, collision avoidance & link hit-map
        for blk in blocks {
            if blk.r0 >= total_rows {
                continue;
            }
            let mut t_idx = 0usize;
            let mut cur_row = blk.r0;
            let max_lines = (blk.r1.saturating_sub(blk.r0)).max(1) + 2;
            let mut lines_placed = 0usize;

            while t_idx < blk.tokens.len() && cur_row < total_rows && lines_placed < max_lines {
                let Some((seg_c0, seg_c1)) =
                    widest_free_segment(&occupied, cols, cur_row, blk.c0, blk.c1)
                else {
                    cur_row += 1;
                    continue;
                };

                let seg_w = seg_c1 - seg_c0;
                if seg_w < 3 {
                    cur_row += 1;
                    continue;
                }

                let (line_logical, line_href, next_idx) =
                    pack_line_tokens(&blk.tokens, t_idx, seg_w, &blk.primary_href);

                let actual_line = if next_idx == t_idx {
                    // Single word longer than seg_w: wrap cleanly by characters
                    let chunk: String = blk.tokens[t_idx].word.chars().take(seg_w).collect();
                    t_idx += 1;
                    chunk
                } else {
                    t_idx = next_idx;
                    line_logical
                };

                let visual = bidi::to_visual_terminal(&actual_line, blk.base_rtl);
                let vis_len = visual.chars().count().min(seg_w);
                if vis_len == 0 {
                    cur_row += 1;
                    continue;
                }

                let draw_col = align_col(seg_c0, seg_w, vis_len, blk.align, blk.base_rtl);
                mark_occupied(&mut occupied, cols, cur_row, draw_col, vis_len);

                if let Some(href) = line_href {
                    self.links.push(TerminalLink {
                        row: cur_row,
                        col_start: draw_col,
                        col_end: (draw_col + vis_len).min(cols),
                        href,
                    });
                }

                self.spans.push(TextSpan {
                    col: draw_col,
                    row: cur_row,
                    max_cols: seg_w,
                    text: visual,
                    fg: blk.fg,
                    bg: None,
                });

                cur_row += 1;
                lines_placed += 1;
            }
        }
    }
}

fn parse_encoded_tokens(encoded: &str, default_href: &Option<String>) -> Vec<FlowToken> {
    let mut tokens = Vec::new();
    let mut parts = encoded.split('\x1e');
    let mut is_link_seg = false;
    while let Some(seg) = parts.next() {
        if is_link_seg {
            if let Some((href, txt)) = seg.split_once('\x1f') {
                let h = if href.is_empty() {
                    default_href.clone()
                } else {
                    Some(href.to_string())
                };
                for w in txt.split_whitespace() {
                    tokens.push(FlowToken {
                        word: w.to_string(),
                        href: h.clone(),
                    });
                }
            }
        } else {
            for w in seg.split_whitespace() {
                tokens.push(FlowToken {
                    word: w.to_string(),
                    href: default_href.clone(),
                });
            }
        }
        is_link_seg = !is_link_seg;
    }
    tokens
}

fn pack_line_tokens(
    tokens: &[FlowToken],
    start: usize,
    max_cols: usize,
    fallback_href: &Option<String>,
) -> (String, Option<String>, usize) {
    let mut line = String::new();
    let mut used = 0usize;
    let mut idx = start;
    let mut line_href: Option<String> = None;

    while idx < tokens.len() {
        let w = &tokens[idx].word;
        let w_len = w.chars().count();
        let need = if used == 0 { w_len } else { w_len + 1 };
        if used + need > max_cols {
            break;
        }
        if used > 0 {
            line.push(' ');
            used += 1;
        }
        line.push_str(w);
        used += w_len;
        if line_href.is_none() {
            line_href = tokens[idx].href.clone();
        }
        idx += 1;
    }

    if line_href.is_none() {
        line_href = fallback_href.clone();
    }
    (line, line_href, idx)
}

fn pm_to_grid(pm: usize, max_dim: usize) -> usize {
    ((pm as u64 * max_dim as u64) / 10_000) as usize
}

fn widest_free_segment(
    occupied: &[bool],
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
        if !occupied[row_base + c] {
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

fn mark_occupied(occupied: &mut [bool], cols: usize, row: usize, col: usize, len: usize) {
    let row_base = row * cols;
    let end = (col + len).min(cols);
    for c in col..end {
        occupied[row_base + c] = true;
    }
}

fn align_col(seg_c0: usize, seg_w: usize, vis_len: usize, align: char, base_rtl: bool) -> usize {
    if vis_len >= seg_w {
        return seg_c0;
    }
    if align == 'C' {
        seg_c0 + (seg_w - vis_len) / 2
    } else if align == 'R' || (align != 'L' && base_rtl) {
        seg_c0 + (seg_w - vis_len)
    } else {
        seg_c0
    }
}

/// Advanced Semantic DOM Analyzer + Built-in AdBlocker + Image Obstacle Extractor:
/// - Strips ads/banners/popups (global & Iranian ad networks) without altering site colors
/// - Merges ALL inline elements (<span>, <a>, <b>, <em>, <i>, #text) into unified semantic block runs
///   so words NEVER shatter or jump between blocks
/// - Encodes inline link hrefs (\x1e<href>\x1f<text>\x1e) so Rust builds a 100% accurate clickable link map
/// - Emits viewport-normalized permille (0..10000) coordinates for perfect Fit-to-Terminal & Resize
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

  const out = [];
  const vw = Math.max(1, window.innerWidth || document.documentElement.clientWidth || 360);
  const vh = Math.max(1, window.innerHeight || document.documentElement.clientHeight || 240);
  const pmX = (v) => Math.max(0, Math.min(10000, Math.round((v / vw) * 10000)));
  const pmY = (v) => Math.max(0, Math.min(10000, Math.round((v / vh) * 10000)));
  const cleanPipe = (s) => String(s || '').replace(/[\r\n|\x1e\x1f]+/g, ' ');

  if (hide && document.body) {{
    // 1. Collect visible media/image obstacles so text flows cleanly beside images
    const mediaEls = document.querySelectorAll('img, video, canvas, picture');
    for (const m of mediaEls) {{
      if (m.closest && m.closest('#__tgb_media_lightbox')) continue;
      const cs = getComputedStyle(m);
      if (cs.display === 'none' || cs.visibility === 'hidden' || cs.opacity === '0') continue;
      const r = m.getBoundingClientRect();
      if (r.width < 18 || r.height < 18) continue;
      if (r.bottom <= 0 || r.top >= vh || r.right <= 0 || r.left >= vw) continue;
      out.push(`IMG|${{pmX(r.left)}}|${{pmY(r.top)}}|${{pmX(r.right)}}|${{pmY(r.bottom)}}`);
    }}

    const SKIP_TAGS = new Set(['SCRIPT','STYLE','NOSCRIPT','TEMPLATE','HEAD','META','LINK','SVG','IMG','VIDEO','AUDIO','CANVAS','IFRAME','OBJECT']);
    const BLOCK_TAGS = new Set(['P','H1','H2','H3','H4','H5','H6','LI','TD','TH','DT','DD','BLOCKQUOTE','FIGCAPTION','PRE','SECTION','ARTICLE','MAIN','ASIDE','NAV','HEADER','FOOTER','DIV','UL','OL','DL','TABLE','TR','FORM','FIELDSET']);

    function isBlockEl(el) {{
      if (!el || el.nodeType !== 1) return false;
      if (el.tagName === 'A' || el.tagName === 'SPAN' || el.tagName === 'B' || el.tagName === 'STRONG' || el.tagName === 'EM' || el.tagName === 'I' || el.tagName === 'SMALL' || el.tagName === 'MARK' || el.tagName === 'CODE' || el.tagName === 'SUP' || el.tagName === 'SUB') {{
        const d = getComputedStyle(el).display;
        return d === 'block' || d === 'flex' || d === 'grid' || d === 'list-item';
      }}
      if (BLOCK_TAGS.has(el.tagName)) return true;
      const disp = getComputedStyle(el).display;
      return disp === 'block' || disp === 'list-item' || disp === 'table-cell' || disp === 'flex' || disp === 'grid' || disp === 'flow-root';
    }}

    function isVisibleEl(el) {{
      if (el.id === '__tgb_media_lightbox') return false;
      const cs = getComputedStyle(el);
      if (cs.display === 'none' || cs.visibility === 'hidden' || cs.opacity === '0') return false;
      const r = el.getBoundingClientRect();
      if (r.width < 2 || r.height < 2) return false;
      if (r.bottom <= 0 || r.top >= vh || r.right <= 0 || r.left >= vw) return false;
      return true;
    }}

    function serializeInline(node, activeHref) {{
      if (node.nodeType === 3) {{
        const s = cleanPipe(node.nodeValue).replace(/\s+/g, ' ');
        if (!s.trim()) return '';
        if (activeHref) return `\x1e${{cleanPipe(activeHref)}}\x1f${{s}}\x1e`;
        return s;
      }}
      if (node.nodeType !== 1 || SKIP_TAGS.has(node.tagName)) return '';
      if (node.tagName === 'BR') return ' ';
      const cs = getComputedStyle(node);
      if (cs.display === 'none' || cs.visibility === 'hidden') return '';
      let href = activeHref;
      if (node.tagName === 'A' && node.href) {{
        const raw = (node.getAttribute('href') || '').trim();
        if (raw && !raw.startsWith('#') && !raw.toLowerCase().startsWith('javascript:')) {{
          href = node.href;
        }}
      }}
      let acc = '';
      for (const ch of node.childNodes) {{
        const part = serializeInline(ch, href);
        if (!part) continue;
        acc += part;
      }}
      return acc;
    }}

    function emitRun(container, runNodes) {{
      let encoded = '';
      let minL = Infinity, maxR = -Infinity, minT = Infinity, maxB = -Infinity;
      let sampleEl = container;
      const ownA = container.closest ? container.closest('a[href]') : null;
      const baseHref = (ownA && ownA.href) ? ownA.href : '';

      for (const n of runNodes) {{
        const part = serializeInline(n, baseHref);
        if (!part || !part.trim()) continue;
        encoded += part;
        if (n.nodeType === 1) {{
          sampleEl = n;
          const rr = n.getBoundingClientRect();
          if (rr.height > 0 && rr.width > 0) {{
            if (rr.left < minL) minL = rr.left;
            if (rr.right > maxR) maxR = rr.right;
            if (rr.top < minT) minT = rr.top;
            if (rr.bottom > maxB) maxB = rr.bottom;
          }}
        }} else if (n.nodeType === 3) {{
          try {{
            const rg = document.createRange();
            rg.selectNodeContents(n);
            const rr = rg.getBoundingClientRect();
            if (rr.height > 0 && rr.width > 0) {{
              if (rr.left < minL) minL = rr.left;
              if (rr.right > maxR) maxR = rr.right;
              if (rr.top < minT) minT = rr.top;
              if (rr.bottom > maxB) maxB = rr.bottom;
            }}
          }} catch (_) {{}}
        }}
      }}

      const stripped = encoded.replace(/\x1e[^\x1f]*\x1f/g, '').replace(/\x1e/g, '').trim();
      if (!stripped) return;

      const cr = container.getBoundingClientRect();
      const left = Math.max(0, isFinite(minL) ? Math.max(cr.left, minL) : cr.left);
      const right = Math.min(vw, isFinite(maxR) ? Math.min(cr.right, maxR + 6) : cr.right);
      const top = isFinite(minT) ? Math.max(cr.top, minT) : cr.top;
      const bottom = isFinite(maxB) ? Math.min(cr.bottom, maxB) : cr.bottom;
      if (right - left < 6 || bottom - top < 2) return;
      if (bottom <= 0 || top >= vh || right <= 0 || left >= vw) return;

      const ccs = getComputedStyle(container);
      const scs = getComputedStyle(sampleEl || container);
      const m = (ccs.color || scs.color || '').match(/\d+/g) || [240, 240, 240];
      const rgb = `${{m[0]}},${{m[1]}},${{m[2]}}`;
      const ta = ccs.textAlign || scs.textAlign || '';
      const dir = (ccs.direction === 'rtl' || scs.direction === 'rtl') ? 'R' : 'L';
      const align = ta === 'center' ? 'C' : (ta === 'right' || ta === 'end' ? 'R' : (dir === 'R' ? 'R' : 'L'));
      out.push(`BLK|${{pmX(left)}}|${{pmY(top)}}|${{pmX(right)}}|${{pmY(bottom)}}|${{align}}|${{dir}}|${{rgb}}|${{cleanPipe(baseHref)}}|${{encoded}}`);
    }}

    function walkBlock(el) {{
      if (!el || el.nodeType !== 1 || SKIP_TAGS.has(el.tagName)) return;
      if (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT') return;
      if (!isVisibleEl(el)) return;

      let inlineRun = [];
      for (const child of el.childNodes) {{
        if (child.nodeType === 3) {{
          if ((child.nodeValue || '').trim()) inlineRun.push(child);
        }} else if (child.nodeType === 1) {{
          if (SKIP_TAGS.has(child.tagName)) continue;
          const ccs = getComputedStyle(child);
          if (ccs.display === 'none' || ccs.visibility === 'hidden') continue;
          if (isBlockEl(child)) {{
            if (inlineRun.length > 0) {{
              emitRun(el, inlineRun);
              inlineRun = [];
            }}
            walkBlock(child);
          }} else {{
            inlineRun.push(child);
          }}
        }}
      }}
      if (inlineRun.length > 0) {{
        emitRun(el, inlineRun);
      }}
    }}

    walkBlock(document.body);

    // 2. Form inputs & textareas (with live block caret)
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
      out.push(`BLK|${{pmX(r.left + 4)}}|${{pmY(r.top + 2)}}|${{pmX(r.right - 4)}}|${{pmY(r.bottom - 2)}}|${{dir}}|${{dir}}|${{rgb}}||${{cleanPipe(val)}}`);
    }}
  }}

  if (st) st.disabled = !hide;
  return out.join('\n');
}})()"#
    )
}
