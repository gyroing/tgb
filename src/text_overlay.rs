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
struct SemanticBlock {
    c0: usize,
    r0: usize,
    c1: usize,
    r1: usize,
    align: char,
    base_rtl: bool,
    fg: (u8, u8, u8),
    bg: Option<(u8, u8, u8)>,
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
    /// - Semantic block: `BLK|x0_pm|y0_pm|x1_pm|y1_pm|align|dir|fg_rgb|bg_rgb|encoded_text`
    ///   Inline links in `encoded_text` are wrapped as `\x1e<href>\x1f<text>\x1e`; explicit `<br>` is `\x1c`.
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
        let mut blocks: Vec<SemanticBlock> = Vec::new();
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
            let mut p = rest.splitn(9, '|');
            let (
                Some(x0_s),
                Some(y0_s),
                Some(x1_s),
                Some(y1_s),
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

            let c0 = pm_to_grid(x0, cols).min(cols.saturating_sub(1));
            let mut c1 = pm_to_grid(x1, cols).min(cols);
            if c1 <= c0 {
                c1 = (c0 + 1).min(cols);
            }
            let r0 = (row_offset + pm_to_grid(y0, view_rows)).min(total_rows.saturating_sub(1));
            let r1 = (row_offset + pm_to_grid(y1, view_rows))
                .max(r0 + 1)
                .min(total_rows);

            let fg = parse_rgb(fg_s).unwrap_or((235, 238, 245));
            let bg = if bg_s == "-" || bg_s.is_empty() {
                None
            } else {
                parse_rgb(bg_s)
            };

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

            blocks.push(SemanticBlock {
                c0,
                r0,
                c1,
                r1,
                align,
                base_rtl,
                fg,
                bg,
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
            // Keep each block strictly inside its own vertical box (at most +1 row for narrow wrapping)
            // so NO block can ever slide down the page or glue onto other blocks!
            let row_end = (blk.r1 + 1).min(total_rows);

            // Check if this text block has free space beside images; if 100% covered by an image,
            // it is an intentional caption/headline overlaid ON TOP of a hero photo/card, so allow drawing it there.
            let mut has_non_img_slot = false;
            for r in blk.r0..blk.r1.min(total_rows) {
                if let Some((s0, s1)) =
                    widest_free_segment(&img_busy, &text_busy, cols, r, blk.c0, blk.c1)
                {
                    if s1 - s0 >= 2 {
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
                    if seg_w < 2 {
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
                        fg: blk.fg,
                        bg: blk.bg,
                    });

                    cur_row += 1;
                }
            }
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

/// Exact Clip-Propagating Semantic Block & Image-Obstacle DOM Extractor:
/// - Propagates ancestor `clip` rects from `overflow: hidden/clip/scroll/auto`:
///   * Prunes collapsed dropdowns, `.sr-only` (1x1px), and off-screen carousel slides 100% accurately!
///   * Keeps `overflow: visible` zero-height float wrappers (e.g. entekhab.ir) alive!
/// - Clips every emitted text block to its exact visible intersection with `clip`
/// - Preserves exact layout positions without ever mutating DOM geometry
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
  let blockCount = 0;
  const MAX_BLOCKS = 600;

  // 1. Visible image/media obstacles (text beside them wraps cleanly; overlaid headlines still draw via fallback)
  for (const m of document.querySelectorAll('img, video, canvas, picture')) {{
    if (m.closest && m.closest('#__tgb_media_lightbox')) continue;
    const cs = getComputedStyle(m);
    if (cs.display === 'none' || cs.visibility === 'hidden' || parseFloat(cs.opacity || '1') < 0.05) continue;
    const r = m.getBoundingClientRect();
    if (r.width < 22 || r.height < 22) continue;
    if (r.bottom <= 0 || r.top >= vh || r.right <= 0 || r.left >= vw) continue;
    out.push(`IMG|${{pmX(r.left)}}|${{pmY(r.top)}}|${{pmX(r.right)}}|${{pmY(r.bottom)}}`);
  }}

  const SKIP = new Set(['SCRIPT','STYLE','NOSCRIPT','TEMPLATE','HEAD','META','LINK','SVG','IMG','VIDEO','AUDIO','CANVAS','IFRAME','OBJECT','OPTION']);
  const BLOCK_TAGS = new Set(['P','H1','H2','H3','H4','H5','H6','LI','TD','TH','DT','DD','BLOCKQUOTE','FIGCAPTION','PRE','SECTION','ARTICLE','MAIN','ASIDE','NAV','HEADER','FOOTER','DIV','UL','OL','DL','TABLE','TR','FORM','FIELDSET','BUTTON','SUMMARY']);
  const INLINE_TAGS = new Set(['A','SPAN','B','STRONG','EM','I','SMALL','MARK','CODE','SUP','SUB','ABBR','TIME','CITE','Q','S','U','DEL','INS','LABEL','FONT']);

  function isBlockEl(el) {{
    if (!el || el.nodeType !== 1) return false;
    const d = getComputedStyle(el).display || '';
    if (INLINE_TAGS.has(el.tagName)) {{
      return d === 'block' || d === 'flex' || d === 'grid' || d === 'list-item';
    }}
    if (BLOCK_TAGS.has(el.tagName)) return true;
    return d === 'block' || d === 'list-item' || d === 'table-cell' || d === 'flex' || d === 'grid' || d === 'flow-root';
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

  function serializeInline(node, activeHref) {{
    if (node.nodeType === 3) {{
      const s = clean(node.nodeValue).replace(/\s+/g, ' ');
      if (!s) return '';
      if (activeHref && s.trim()) return `\x1e${{clean(activeHref)}}\x1f${{s}}\x1e`;
      return s;
    }}
    if (node.nodeType !== 1 || SKIP.has(node.tagName)) return '';
    if (node.tagName === 'BR') return '\x1c';
    const cs = getComputedStyle(node);
    if (cs.display === 'none' || cs.visibility === 'hidden' || parseFloat(cs.opacity || '1') < 0.05) return '';
    let href = activeHref;
    if (node.tagName === 'A' && node.href) {{
      const raw = (node.getAttribute('href') || '').trim();
      if (raw && !raw.startsWith('#') && !raw.toLowerCase().startsWith('javascript:')) {{
        href = node.href;
      }}
    }}
    let acc = '';
    for (const ch of node.childNodes) {{
      acc += serializeInline(ch, href);
    }}
    return acc;
  }}

  function emitRun(container, runNodes, clip) {{
    const ccs = getComputedStyle(container);
    if (ccs.visibility === 'hidden' || parseFloat(ccs.fontSize || '12') < 1) return;

    const ownA = container.closest ? container.closest('a[href]') : null;
    const baseHref = (ownA && ownA.href && !(ownA.getAttribute('href') || '').trim().startsWith('#')) ? ownA.href : '';

    let encoded = '';
    let minL = Infinity, maxR = -Infinity, minT = Infinity, maxB = -Infinity;
    let sampleEl = container;
    let lineCountEst = 1;

    for (const n of runNodes) {{
      const part = serializeInline(n, baseHref);
      if (!part) continue;
      encoded += part;
      if (n.nodeType === 1) {{
        sampleEl = n;
        const rr = n.getBoundingClientRect();
        if (rr.width > 0 && rr.height > 0) {{
          if (rr.left < minL) minL = rr.left;
          if (rr.right > maxR) maxR = rr.right;
          if (rr.top < minT) minT = rr.top;
          if (rr.bottom > maxB) maxB = rr.bottom;
        }}
      }} else if (n.nodeType === 3 && (n.nodeValue || '').trim()) {{
        try {{
          const rg = document.createRange();
          rg.selectNodeContents(n);
          const rects = rg.getClientRects();
          if (rects.length > lineCountEst) lineCountEst = rects.length;
          const rr = rg.getBoundingClientRect();
          if (rr.width > 0 && rr.height > 0) {{
            if (rr.left < minL) minL = rr.left;
            if (rr.right > maxR) maxR = rr.right;
            if (rr.top < minT) minT = rr.top;
            if (rr.bottom > maxB) maxB = rr.bottom;
          }}
        }} catch (_) {{}}
      }}
    }}

    const plain = encoded.replace(/\x1e[^\x1f]*\x1f/g, '').replace(/[\x1e\x1c]/g, ' ').trim();
    if (!plain) return;

    const cr = container.getBoundingClientRect();
    const hasBox = cr.width >= 6 && cr.height >= 4;
    const isMultiLine = lineCountEst > 1 || encoded.includes('\x1c') || plain.length > 26;
    const rawL = (isMultiLine && hasBox)
      ? cr.left
      : (isFinite(minL) ? (hasBox ? Math.max(cr.left, minL) : minL) : cr.left);
    const rawR = (isMultiLine && hasBox)
      ? cr.right
      : (isFinite(maxR) ? (hasBox ? Math.min(cr.right, maxR + 8) : maxR + 8) : cr.right);
    const rawT = isFinite(minT) ? minT : cr.top;
    const rawB = isFinite(maxB) ? maxB : cr.bottom;

    // Intersect strictly with ancestor clip rect (blocks hidden menus, .sr-only & offscreen carousel text!)
    const left = Math.max(clip.l, rawL);
    const right = Math.min(clip.r, rawR);
    const top = Math.max(clip.t, rawT);
    const bottom = Math.min(clip.b, rawB);
    if (right - left < 6 || bottom - top < 2) return;
    if (bottom <= 0 || top >= vh || right <= 0 || left >= vw) return;

    const scs = getComputedStyle(sampleEl || container);
    const m = (ccs.color || scs.color || '').match(/\d+/g) || [240, 240, 240];
    const fgRgb = `${{m[0]}},${{m[1]}},${{m[2]}}`;
    const bgRgb = resolveBg(container);
    const ta = ccs.textAlign || scs.textAlign || '';
    const dir = (ccs.direction === 'rtl' || scs.direction === 'rtl') ? 'R' : 'L';
    const align = ta === 'center' ? 'C' : (ta === 'right' || ta === 'end' ? 'R' : (dir === 'R' ? 'R' : 'L'));

    blockCount++;
    out.push(`BLK|${{pmX(left)}}|${{pmY(top)}}|${{pmX(right)}}|${{pmY(bottom)}}|${{align}}|${{dir}}|${{fgRgb}}|${{bgRgb}}|${{encoded}}`);
  }}

  function walkBlock(el, clip) {{
    if (blockCount >= MAX_BLOCKS) return;
    if (!el || el.nodeType !== 1 || SKIP.has(el.tagName)) return;
    if (el.id === '__tgb_media_lightbox') return;
    if (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT') return;

    const cs = getComputedStyle(el);
    if (cs.display === 'none' || parseFloat(cs.opacity || '1') < 0.05) return;
    if (cs.visibility === 'hidden' && el.childElementCount === 0) return;

    // Propagate clip rect ONLY when element actually clips its children (overflow hidden/clip/scroll/auto)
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

    let run = [];
    for (const child of el.childNodes) {{
      if (child.nodeType === 3) {{
        if ((child.nodeValue || '').trim() || run.length > 0) run.push(child);
      }} else if (child.nodeType === 1) {{
        if (SKIP.has(child.tagName)) continue;
        const ccs = getComputedStyle(child);
        if (ccs.display === 'none' || parseFloat(ccs.opacity || '1') < 0.05) continue;
        if (isBlockEl(child)) {{
          if (run.length > 0) {{
            emitRun(el, run, nextClip);
            run = [];
          }}
          walkBlock(child, nextClip);
        }} else {{
          if (ccs.visibility !== 'hidden') run.push(child);
        }}
      }}
    }}
    if (run.length > 0) {{
      emitRun(el, run, nextClip);
    }}
  }}

  walkBlock(document.body, {{ l: 0, t: 0, r: vw, b: vh }});

  // 2. Form inputs & textareas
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
    out.push(`BLK|${{pmX(r.left + 4)}}|${{pmY(r.top + 2)}}|${{pmX(r.right - 4)}}|${{pmY(r.bottom - 2)}}|${{dir}}|${{dir}}|${{fgRgb}}|${{bgRgb}}|${{clean(val)}}`);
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
