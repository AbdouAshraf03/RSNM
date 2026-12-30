#!/usr/bin/env bash
set -euo pipefail

# Builds BOTH Android ARM64 deliverables for Resource Share Node Mesh (R.S.N.M):
#   1. target/aarch64-linux-android/release/rsnm-node      (standalone Termux / adb CLI node)
#   2. target/android/rsnm-android-arm64.apk               (signed NativeActivity Android APK)

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SDK_DIR="${ANDROID_HOME:-$HOME/Android/Sdk}"
NDK_DIR="${ANDROID_NDK_HOME:-$(ls -d "$SDK_DIR"/ndk/* | sort -V | tail -n1)}"
BUILD_TOOLS="$(ls -d "$SDK_DIR"/build-tools/* | sort -V | tail -n1)"
PLATFORM_JAR="$SDK_DIR/platforms/android-34/android.jar"
if [[ ! -f "$PLATFORM_JAR" ]]; then
  PLATFORM_JAR="$(ls "$SDK_DIR"/platforms/android-*/android.jar | sort -V | tail -n1)"
fi

TOOLCHAIN="$NDK_DIR/toolchains/llvm/prebuilt/linux-x86_64/bin"
export CC_aarch64_linux_android="$TOOLCHAIN/aarch64-linux-android26-clang"
export CXX_aarch64_linux_android="$TOOLCHAIN/aarch64-linux-android26-clang++"
export AR_aarch64_linux_android="$TOOLCHAIN/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$TOOLCHAIN/aarch64-linux-android26-clang"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_AR="$TOOLCHAIN/llvm-ar"

echo "==> Using Android SDK: $SDK_DIR"
echo "==> Using Android NDK: $NDK_DIR"
echo "==> Using Build-Tools: $BUILD_TOOLS"
echo "==> Using Platform:    $PLATFORM_JAR"

cd "$ROOT_DIR"

echo "==> [1/3] Building standalone ARM64 headless worker (rsnm-node)..."
cargo build --release --target aarch64-linux-android -p rsnm-node

echo "==> [2/3] Building ARM64 NativeActivity shared library (librsnm_android.so)..."
# Preserve Android NativeActivity's dlsym entrypoint under LTO & --gc-sections.
CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-u,ANativeActivity_onCreate -C link-arg=-Wl,--export-dynamic-symbol=ANativeActivity_onCreate" \
  cargo build --release --target aarch64-linux-android -p rsnm-android

SO_PATH="$ROOT_DIR/target/aarch64-linux-android/release/librsnm_android.so"
if ! "$TOOLCHAIN/llvm-readelf" --dyn-syms "$SO_PATH" | grep -q "ANativeActivity_onCreate"; then
  echo "ERROR: ANativeActivity_onCreate symbol missing from $SO_PATH!" >&2
  exit 1
fi
if ! "$TOOLCHAIN/llvm-readelf" --dyn-syms "$SO_PATH" | grep -q "android_main"; then
  echo "ERROR: android_main symbol missing from $SO_PATH!" >&2
  exit 1
fi
echo "    OK  Verified exported symbols: ANativeActivity_onCreate + android_main"

echo "==> [3/3] Packaging, aligning, and signing Android APK..."
OUT_DIR="$ROOT_DIR/target/android"
STAGE="$OUT_DIR/stage"
rm -rf "$STAGE"
mkdir -p "$STAGE/res-compiled" "$STAGE/apk/lib/arm64-v8a"

"$BUILD_TOOLS/aapt2" compile \
  --dir "$ROOT_DIR/crates/rsnm-android/res" \
  -o "$STAGE/res-compiled/resources.zip"

"$BUILD_TOOLS/aapt2" link \
  -I "$PLATFORM_JAR" \
  --manifest "$ROOT_DIR/crates/rsnm-android/AndroidManifest.xml" \
  --min-sdk-version 26 \
  --target-sdk-version 34 \
  -o "$STAGE/unaligned.apk" \
  "$STAGE/res-compiled/resources.zip"

cp "$ROOT_DIR/target/aarch64-linux-android/release/librsnm_android.so" \
   "$STAGE/apk/lib/arm64-v8a/librsnm_android.so"

# Add native .so into the APK (stored uncompressed & 4KB-aligned later by zipalign)
(cd "$STAGE/apk" && zip -r -0 "$STAGE/unaligned.apk" lib/)

"$BUILD_TOOLS/zipalign" -f -p 4 "$STAGE/unaligned.apk" "$STAGE/aligned.apk"

KEYSTORE="$OUT_DIR/debug.keystore"
if [[ ! -f "$KEYSTORE" ]]; then
  keytool -genkeypair -v \
    -keystore "$KEYSTORE" \
    -storepass android \
    -alias rsnmdebug \
    -keypass android \
    -keyalg RSA \
    -keysize 2048 \
    -validity 10000 \
    -dname "CN=RSNM Debug,O=RSNM,C=US"
fi

APK_PATH="$OUT_DIR/rsnm-android-arm64.apk"
"$BUILD_TOOLS/apksigner" sign \
  --ks "$KEYSTORE" \
  --ks-pass pass:android \
  --ks-key-alias rsnmdebug \
  --key-pass pass:android \
  --out "$APK_PATH" \
  "$STAGE/aligned.apk"

"$BUILD_TOOLS/apksigner" verify --print-certs "$APK_PATH"

echo ""
echo "=================================================================="
echo "  ANDROID ARM64 BUILD COMPLETE!"
echo "  APK:  $APK_PATH"
echo "  Node: $ROOT_DIR/target/aarch64-linux-android/release/rsnm-node"
echo "=================================================================="
