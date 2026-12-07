#!/data/data/com.termux/files/usr/bin/sh
set -eu

BIN="${TGB_BIN:-$HOME/tgb-rel/servo-termux/tgb}"
LIB_DIR="$HOME/.cache/tgb-libs"
FC_CONF="$LIB_DIR/fonts.conf"

mkdir -p "$LIB_DIR"
ln -sf "$PREFIX/lib/libc++_shared.so" "$LIB_DIR/libc++_shared.so"

# Provide universal FontConfig mapping to Android system fonts so Servo renders English & Persian cleanly
cat > "$FC_CONF" <<EOF
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "fonts.dtd">
<fontconfig>
  <dir>/system/fonts</dir>
  <dir>/product/fonts</dir>
  <dir>$PREFIX/share/fonts</dir>
  <dir>$HOME/.termux</dir>
  <cachedir>$LIB_DIR/fc-cache</cachedir>
  <match target="pattern">
    <edit name="family" mode="append" binding="weak">
      <string>Roboto</string>
      <string>Noto Naskh Arabic</string>
      <string>Noto Sans Arabic</string>
      <string>Noto Naskh Arabic UI</string>
      <string>Droid Sans</string>
    </edit>
  </match>
  <alias>
    <family>sans-serif</family>
    <prefer>
      <family>Roboto</family>
      <family>Noto Naskh Arabic</family>
      <family>Noto Sans Arabic</family>
      <family>Droid Sans</family>
    </prefer>
  </alias>
  <alias>
    <family>serif</family>
    <prefer>
      <family>Noto Serif</family>
      <family>Noto Naskh Arabic</family>
    </prefer>
  </alias>
  <alias>
    <family>monospace</family>
    <prefer>
      <family>Droid Sans Mono</family>
      <family>Roboto Mono</family>
      <family>Noto Naskh Arabic</family>
    </prefer>
  </alias>
</fontconfig>
EOF

# Isolate libc++_shared.so so Termux Mesa libEGL_mesa.so does not shadow /system/lib64/libEGL.so
exec env LD_LIBRARY_PATH="$LIB_DIR" FONTCONFIG_FILE="$FC_CONF" "$BIN" "${1:-https://example.com}"
