#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

CARGO_HOME_PATH="${CARGO_HOME:-$HOME/.cargo}"
RUSTUP_HOME_PATH="${RUSTUP_HOME:-$HOME/.rustup}"

REMAP_FLAGS=""
REMAP_FLAGS+=" --remap-path-prefix=${REPO_ROOT}=/src"
REMAP_FLAGS+=" --remap-path-prefix=${CARGO_HOME_PATH}=/cargo"
REMAP_FLAGS+=" --remap-path-prefix=${RUSTUP_HOME_PATH}=/rust"

export RUSTFLAGS="${RUSTFLAGS:-}${REMAP_FLAGS}"
export CARGO_PROFILE_RELEASE_STRIP="true"
export CARGO_PROFILE_RELEASE_DEBUG="false"

OUT_DIR="$REPO_ROOT/builds"
mkdir -p "$OUT_DIR"

install_artifact() {
  local src="$1"
  local dst="$2"
  cp "$src" "${dst}.tmp"
  mv -f "${dst}.tmp" "$dst"
}

MODE="${1:-desktop}"

case "$MODE" in
  cli)
    cargo build --release -p mod-cli
    ./scripts/check-binary-leaks.sh target/release/mod-cli
    install_artifact target/release/mod-cli "$OUT_DIR/mod-cli-linux-x64"
    echo "Output ready: $OUT_DIR/mod-cli-linux-x64"
    ;;
  desktop-bin)
    npm run build
    cargo build --release --manifest-path src-tauri/Cargo.toml --features tauri/custom-protocol
    ./scripts/check-binary-leaks.sh target/release/unburger-mod-updater dist/index.html dist/assets/*
    install_artifact target/release/unburger-mod-updater "$OUT_DIR/unburger-mod-updater-linux-x64"
    echo "Output ready: $OUT_DIR/unburger-mod-updater-linux-x64"
    ;;
  desktop)
    npm run build
    npx tauri build
    if [[ -f target/release/unburger-mod-updater ]]; then
      ./scripts/check-binary-leaks.sh target/release/unburger-mod-updater dist/index.html dist/assets/*
      install_artifact target/release/unburger-mod-updater "$OUT_DIR/unburger-mod-updater-linux-x64"
      echo "Output ready: $OUT_DIR/unburger-mod-updater-linux-x64"
    fi
    ;;
  android)
    if [[ -z "${ANDROID_HOME:-}" && -d "$REPO_ROOT/.local/android-sdk" ]]; then
      export ANDROID_HOME="$REPO_ROOT/.local/android-sdk"
    fi
    if [[ -z "${NDK_HOME:-}" && -n "${ANDROID_HOME:-}" && -d "$ANDROID_HOME/ndk" ]]; then
      export NDK_HOME="$(find "$ANDROID_HOME/ndk" -maxdepth 1 -mindepth 1 -type d | sort -V | tail -n 1)"
    fi
    if [[ -z "${JAVA_HOME:-}" && -d "$REPO_ROOT/.local/jdk21" ]]; then
      export JAVA_HOME="$REPO_ROOT/.local/jdk21"
      export PATH="$JAVA_HOME/bin:$PATH"
    elif [[ -z "${JAVA_HOME:-}" && -d "$REPO_ROOT/.local/jdk17" ]]; then
      export JAVA_HOME="$REPO_ROOT/.local/jdk17"
      export PATH="$JAVA_HOME/bin:$PATH"
    fi
    export GRADLE_USER_HOME="$REPO_ROOT/.local/gradle-home"
    npm run build
    python3 scripts/patch-android-gradle.py
    ./scripts/build-ms-android-helper.sh
    npx tauri android build --apk --target aarch64
    APK_PATH="$(find src-tauri/gen/android/app/build/outputs/apk -name '*-release*.apk' | head -n 1)"
    if [[ -z "$APK_PATH" ]]; then
      echo "Release APK not found after build." >&2
      exit 1
    fi
    ./scripts/check-binary-leaks.sh "$APK_PATH"
    install_artifact "$APK_PATH" "$OUT_DIR/unburger-mod-updater-android-arm64.apk"
    echo "Output ready: $OUT_DIR/unburger-mod-updater-android-arm64.apk"
    ;;
  *)
    echo "Usage: $0 [cli|desktop|android]" >&2
    exit 2
    ;;
esac
