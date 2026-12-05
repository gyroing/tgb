use crate::bidi;
use crate::compositor::TextSpan;

pub struct TextOverlay {
    pub enabled: bool,
    pub spans: Vec<TextSpan>,
}

impl TextOverlay {
    pub fn new() -> Self {
        Self {
            enabled: true,
            spans: Vec::new(),
        }
    }

    pub fn toggle(&mut self) -> bool {
        self.enabled = !self.enabled;
        self.enabled
    }

    /// Protocol per line: `col|row|width_cols|align|dir|r,g,b|text`
    pub fn load_from_wire(&mut self, payload: &str, row_offset: usize) {
        self.spans.clear();
        for line in payload.lines() {
            let mut parts = line.splitn(7, '|');
            let (Some(c), Some(r), Some(w), Some(align), Some(dir), Some(rgb), Some(raw_text)) = (
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
            ) else {
                continue;
            };
            let (Ok(mut col), Ok(row), Ok(width_cols)) =
                (c.parse::<usize>(), r.parse::<usize>(), w.parse::<usize>())
            else {
                continue;
            };
            let trimmed = raw_text.trim();
            if trimmed.is_empty() || width_cols == 0 {
                continue;
            }

            let mut ch_rgb = rgb.split(',');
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
            let base_rtl = dir == "R" || first_rtl;

            let visual = bidi::to_visual_terminal(trimmed, base_rtl);
            let vis_len = visual.chars().count();
            let mut max_cols = width_cols;

            if align == "C" && width_cols > vis_len {
                let pad = (width_cols - vis_len) / 2;
                col += pad;
                max_cols = width_cols - pad;
            } else if (align == "R" || base_rtl) && width_cols > vis_len {
                let pad = width_cols - vis_len;
                col += pad;
                max_cols = width_cols - pad;
            }

            self.spans.push(TextSpan {
                col,
                row: row + row_offset,
                max_cols,
                text: visual,
                fg,
                bg: None,
            });
        }
    }
}

/// Extracts visible text nodes + <input>/<textarea> values with strict bounding-box widths
/// so layout never breaks regardless of terminal font size.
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
  const vh = window.innerHeight;
  const vw = window.innerWidth;

  if (hide && document.body) {{
    // 1) Normal visible text nodes
    const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = w.nextNode())) {{
      const txt = (node.nodeValue || '').replace(/\s+/g, ' ').trim();
      if (!txt) continue;
      const parent = node.parentElement;
      if (!parent) continue;
      const tag = parent.tagName;
      if (tag === 'SCRIPT' || tag === 'STYLE' || tag === 'NOSCRIPT' || tag === 'TEXTAREA') continue;
      const cs = getComputedStyle(parent);
      if (cs.visibility === 'hidden' || cs.display === 'none' || cs.opacity === '0') continue;
      const rect = parent.getBoundingClientRect();
      if (rect.width < 2 || rect.height < 2) continue;
      if (rect.bottom < 0 || rect.top > vh || rect.right < 0 || rect.left > vw) continue;

      const m = (cs.color || '').match(/\d+/g) || [240, 240, 240];
      const rgb = `${{m[0]}},${{m[1]}},${{m[2]}}`;
      const col = Math.max(0, Math.floor(rect.left / 2));
      const row = Math.max(0, Math.floor((rect.top + Math.min(rect.height * 0.35, 10)) / 4));
      const wcols = Math.max(1, Math.floor(rect.width / 2));
      const ta = cs.textAlign || '';
      const align = ta === 'center' ? 'C' : (ta === 'right' || ta === 'end' ? 'R' : 'L');
      const dir = cs.direction === 'rtl' ? 'R' : 'L';
      out.push(`${{col}}|${{row}}|${{wcols}}|${{align}}|${{dir}}|${{rgb}}|${{txt.replace(/\|/g, ' ')}}`);
    }}

    // 2) Form inputs & textareas (shows typed text + live cursor when focused)
    const inputs = document.querySelectorAll('input, textarea');
    const active = document.activeElement;
    for (const el of inputs) {{
      const type = (el.type || 'text').toLowerCase();
      if (type === 'hidden' || type === 'checkbox' || type === 'radio') continue;
      const cs = getComputedStyle(el);
      if (cs.visibility === 'hidden' || cs.display === 'none') continue;
      const rect = el.getBoundingClientRect();
      if (rect.width < 4 || rect.height < 4) continue;
      if (rect.bottom < 0 || rect.top > vh) continue;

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
      if (isFocused) val = val + '|';
      if (!val) continue;

      const col = Math.max(0, Math.floor((rect.left + 4) / 2));
      const row = Math.max(0, Math.floor((rect.top + rect.height * 0.4) / 4));
      const wcols = Math.max(1, Math.floor((rect.width - 8) / 2));
      const dir = cs.direction === 'rtl' ? 'R' : 'L';
      out.push(`${{col}}|${{row}}|${{wcols}}|L|${{dir}}|${{rgb}}|${{val.replace(/[\r\n|]/g, ' ')}}`);
    }}
  }}

  if (st) st.disabled = !hide;
  return out.join('\n');
}})()"#
    )
}
