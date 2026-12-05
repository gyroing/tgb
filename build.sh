#!/bin/sh
set -e

echo "=== Building wlrun v0.2.0 (opt-level=3, lto=thin) ==="
CARGO_BUILD_JOBS=1 CARGO_PROFILE_RELEASE_OPT_LEVEL=3 CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
  cargo build --release --manifest-path Cargo.toml --target-dir target -j 1

BIN="$(pwd)/target/release/wlrun"
if [ -n "$PREFIX" ] && [ -d "$PREFIX/bin" ]; then
  ln -sf "$BIN" "$PREFIX/bin/wlrun"
  echo "OK: linked -> $PREFIX/bin/wlrun"
elif [ -d "$HOME/.local/bin" ]; then
  ln -sf "$BIN" "$HOME/.local/bin/wlrun"
  echo "OK: linked -> $HOME/.local/bin/wlrun"
else
  echo "OK: binary built at $BIN"
fi
