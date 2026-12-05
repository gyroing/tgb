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

    pub fn load_from_wire(&mut self, payload: &str, row_offset: usize) {
        self.spans.clear();
        for line in payload.lines() {
            let mut parts = line.splitn(4, '|');
            let (Some(c), Some(r), Some(rgb), Some(text)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let (Ok(col), Ok(row)) = (c.parse::<usize>(), r.parse::<usize>()) else {
                continue;
            };
            let mut ch_rgb = rgb.split(',');
            let fg = (
                ch_rgb.next().and_then(|v| v.parse().ok()).unwrap_or(230),
                ch_rgb.next().and_then(|v| v.parse().ok()).unwrap_or(230),
                ch_rgb.next().and_then(|v| v.parse().ok()).unwrap_or(230),
            );
            if !text.trim().is_empty() {
                self.spans.push(TextSpan {
                    col,
                    row: row + row_offset,
                    text: text.to_string(),
                    fg,
                    bg: None,
                });
            }
        }
    }
}

/// Extracts visible words with exact terminal (col, row) and original RGB color,
/// and hides in-page pixel text when Hybrid mode is active so real UTF-8 text replaces it cleanly.
pub fn build_extract_js(hide_in_page: bool) -> String {
    let hide_flag = if hide_in_page { "true" } else { "false" };
    format!(
        r#"(() => {{
  const hide = {hide_flag};
  let st = document.getElementById('__tgb_hide_text');
  if (!st && document.head) {{
    st = document.createElement('style');
    st.id = '__tgb_hide_text';
    st.textContent = '* {{ color: transparent !important; text-shadow: none !important; }}';
    document.head.appendChild(st);
  }}
  if (st) st.disabled = true;

  const out = [];
  if (hide && document.body) {{
    const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    let node;
    while ((node = w.nextNode())) {{
      const val = node.nodeValue || '';
      if (!val.trim()) continue;
      const parent = node.parentElement;
      if (!parent) continue;
      const tag = parent.tagName;
      if (tag === 'SCRIPT' || tag === 'STYLE' || tag === 'NOSCRIPT') continue;
      const cs = getComputedStyle(parent);
      if (cs.visibility === 'hidden' || cs.display === 'none') continue;
      const m = (cs.color || '').match(/\d+/g) || [20, 20, 20];
      const rgb = `${{m[0]}},${{m[1]}},${{m[2]}}`;

      const re = /\S+/g;
      let match;
      while ((match = re.exec(val)) !== null) {{
        range.setStart(node, match.index);
        range.setEnd(node, match.index + match[0].length);
        const rect = range.getBoundingClientRect();
        if (rect.width < 1 || rect.height < 1) continue;
        if (rect.bottom < 0 || rect.top > window.innerHeight) continue;
        const col = Math.max(0, Math.floor(rect.left / 2));
        const row = Math.max(0, Math.floor(rect.top / 4));
        out.push(`${{col}}|${{row}}|${{rgb}}|${{match[0]}}`);
      }}
    }}
  }}

  if (st) st.disabled = !hide;
  return out.join('\n');
}})()"#
    )
}
