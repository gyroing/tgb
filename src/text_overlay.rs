use crate::compositor::TextSpan;

/// Holds real-text overlay spans extracted from DOM or UI chrome.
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

    pub fn set_spans(&mut self, spans: Vec<TextSpan>) {
        self.spans = spans;
    }

    /// Parses compact line protocol (`col|row|r,g,b|text`) produced by DOM text extraction.
    #[allow(dead_code)]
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
                ch_rgb.next().and_then(|v| v.parse().ok()).unwrap_or(240),
                ch_rgb.next().and_then(|v| v.parse().ok()).unwrap_or(240),
                ch_rgb.next().and_then(|v| v.parse().ok()).unwrap_or(240),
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

/// DOM walker script to extract visible text bounding boxes mapped to terminal cells (2x4 px per cell).
#[allow(dead_code)]
pub const EXTRACT_TEXT_JS: &str = r#"
(() => {
  const out = [];
  const w = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT);
  let node;
  while ((node = w.nextNode())) {
    const txt = node.nodeValue.replace(/\s+/g, ' ').trim();
    if (!txt) continue;
    const range = document.createRange();
    range.selectNodeContents(node);
    const rect = range.getBoundingClientRect();
    if (rect.width < 1 || rect.height < 1 || rect.bottom < 0 || rect.top > window.innerHeight) continue;
    const cs = getComputedStyle(node.parentElement);
    const m = (cs.color || '').match(/\d+/g) || [240, 240, 240];
    const col = Math.max(0, Math.floor(rect.left / 2));
    const row = Math.max(0, Math.floor(rect.top / 4));
    out.push(`${col}|${row}|${m[0]},${m[1]},${m[2]}|${txt}`);
  }
  return out.join('\n');
})()
"#;
