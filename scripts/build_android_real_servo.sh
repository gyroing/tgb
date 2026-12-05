#!/usr/bin/env bash
set -euo pipefail

# این اسکریپت برای اجرا روی ماشین بیلد/CI (نه روی گوشی) جهت تولید libtgb_servo.so
# با فیچر `real-servo` برای هدف Termux (aarch64-linux-android با NDK API 26+) طراحی شده است.

ANDROID_NDK_ROOT="${ANDROID_NDK_ROOT:-${ANDROID_HOME:-}/ndk-bundle}"
API_LEVEL="${ANDROID_API_LEVEL:-26}"
TARGET="aarch64-linux-android"

if [ ! -d "$ANDROID_NDK_ROOT" ]; then
    echo "ANDROID_NDK_ROOT در دسترس نیست؛ مسیر NDK را تنظیم کن." >&2
    exit 1
fi

HOST_TAG="linux-x86_64"
TOOLCHAIN="$ANDROID_NDK_ROOT/toolchains/llvm/prebuilt/$HOST_TAG/bin"
export CC_aarch64_linux_android="$TOOLCHAIN/${TARGET}${API_LEVEL}-clang"
export CXX_aarch64_linux_android="$TOOLCHAIN/${TARGET}${API_LEVEL}-clang++"
export AR_aarch64_linux_android="$TOOLCHAIN/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"

rustup target add "$TARGET"
cargo build --release \
    --manifest-path tgb-servo/Cargo.toml \
    --target "$TARGET" \
    --features real-servo

echo "Built: tgb-servo/target/${TARGET}/release/libtgb_servo.so"
