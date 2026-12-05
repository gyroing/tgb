#!/data/data/com.termux/files/usr/bin/sh
set -eu

BIN="${TGB_BIN:-$HOME/tgb-rel/servo-termux/tgb}"
LIB_DIR="$HOME/.cache/tgb-libs"

mkdir -p "$LIB_DIR"
ln -sf "$PREFIX/lib/libc++_shared.so" "$LIB_DIR/libc++_shared.so"

# Isolate libc++_shared.so so Termux Mesa libEGL_mesa.so does not shadow /system/lib64/libEGL.so
exec env LD_LIBRARY_PATH="$LIB_DIR" "$BIN" "${1:-https://example.com}"
