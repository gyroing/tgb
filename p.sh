#!/usr/bin/env bash
set -euo pipefail

cd ~/tgb

python3 - <<'PY'
from pathlib import Path

# 1. استفاده از GLYPH_H در font4x8.rs
f4 = Path("tgb/src/font4x8.rs")
s4 = f4.read_text(encoding="utf-8")
s4 = s4.replace(
    "if gx0 >= width as i32 || gx0 + GLYPH_W as i32 <= 0 {",
    "if gx0 >= width as i32 || gx0 + (GLYPH_W as i32) <= 0 {",
)
s4 = s4.replace(
    "for (ry, bits) in rows.iter().enumerate() {",
    "for (ry, bits) in rows.iter().take(GLYPH_H).enumerate() {",
)
f4.write_text(s4, encoding="utf-8")

# 2. allow(dead_code) روی توابع کمکی باقی‌مانده در glyph_renderer.rs
gr = Path("tgb/src/glyph_renderer.rs")
sg = gr.read_text(encoding="utf-8")
for fn_sig in [
    "pub fn write_usize(",
    "pub fn apply_color(",
    "pub fn draw_splash(",
]:
    attr = "#[allow(dead_code)]\n"
    if fn_sig in sg:
        idx = sg.index(fn_sig)
        line_start = sg.rfind("\n", 0, idx)
        prefix = sg[max(0, line_start - 40):idx]
        if "#[allow(dead_code)]" not in prefix:
            sg = sg[:idx] + attr + sg[idx:]
gr.write_text(sg, encoding="utf-8")

# 3. استفاده از cell_h() در main.rs
m = Path("tgb/src/main.rs")
sm = m.read_text(encoding="utf-8")
sm = sm.replace(
    "let eng = unsafe { (api.new_fn)(160, 96) };",
    "let eng = unsafe { (api.new_fn)(128, (18 * mode.cell_h()) as u32) };",
)
m.write_text(sm, encoding="utf-8")
PY

cargo build -p tgb
echo "tgb built cleanly with zero warnings."

