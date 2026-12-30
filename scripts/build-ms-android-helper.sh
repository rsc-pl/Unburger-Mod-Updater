#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="$REPO_ROOT/src-tauri/gen/android/app/src/main/jniLibs/arm64-v8a"
OUT_BIN="$OUT_DIR/libms_updater.so"

LOCAL_PREBUILT="$REPO_ROOT/.local/android-extras/libms_updater.so"
LOCAL_KEY="$REPO_ROOT/.local/secrets/ms-unburger-assets.key"
MS_REPO_DIR="$REPO_ROOT/.local/tmp/ms-repo"
MS_REPO_URL="${MS_UPDATER_REPO_URL:-https://github.com/rsc-pl/Mary-Skelter-Unburger.git}"

mkdir -p "$OUT_DIR"

if [[ -f "$LOCAL_PREBUILT" ]]; then
  cp "$LOCAL_PREBUILT" "$OUT_BIN"
  chmod 0755 "$OUT_BIN"
  echo "Bundled prebuilt Mary Skelter Android helper: $OUT_BIN"
  exit 0
fi

KEY_FILE=""
TEMP_KEY=""
cleanup() {
  if [[ -n "$TEMP_KEY" && -f "$TEMP_KEY" ]]; then
    rm -f "$TEMP_KEY"
  fi
}
trap cleanup EXIT

if [[ -f "$LOCAL_KEY" ]]; then
  KEY_FILE="$LOCAL_KEY"
elif [[ -n "${MS_UNBURGER_ASSETS_KEY_B64:-}" ]]; then
  mkdir -p "$REPO_ROOT/.local/tmp"
  TEMP_KEY="$(mktemp "$REPO_ROOT/.local/tmp/ms-key.XXXXXX")"
  printf '%s' "$MS_UNBURGER_ASSETS_KEY_B64" | base64 -d > "$TEMP_KEY"
  KEY_FILE="$TEMP_KEY"
else
  echo "Skipping optional Mary Skelter Android helper (no key configured)."
  exit 0
fi

if ! command -v go >/dev/null 2>&1; then
  echo "Go toolchain is required to build libms_updater.so." >&2
  exit 1
fi

mkdir -p "$(dirname "$MS_REPO_DIR")"
if [[ -d "$MS_REPO_DIR/.git" ]]; then
  git -C "$MS_REPO_DIR" pull --ff-only --quiet || true
else
  rm -rf "$MS_REPO_DIR"
  git clone --depth 1 --quiet "$MS_REPO_URL" "$MS_REPO_DIR"
fi

SHARES_LINE="$(python3 - "$KEY_FILE" <<'PY'
import os, secrets, sys

key = open(sys.argv[1], "rb").read()
if len(key) != 32:
    raise SystemExit(f"expected 32-byte key, got {len(key)} bytes")

s0 = secrets.token_bytes(32)
s1 = secrets.token_bytes(32)
s2 = bytes(key[i] ^ s0[i] ^ s1[i] for i in range(32))
shares = (s0, s1, s2)

perm = list(range(32))
for i in range(31, 0, -1):
    j = secrets.randbelow(i + 1)
    perm[i], perm[j] = perm[j], perm[i]

enc = [bytes(shares[s][p] for p in perm) for s in range(3)]
print(enc[0].hex(), enc[1].hex(), enc[2].hex(), bytes(perm).hex())
PY
)"

read -r SHARE_A SHARE_B SHARE_C SHARE_PERM <<< "$SHARES_LINE"
MS_VERSION="$(tr -d '[:space:]' < "$MS_REPO_DIR/version.txt" 2>/dev/null || echo "android")"

LDFLAGS="-s -w"
LDFLAGS+=" -X maryskelter-unburger/internal/updater.EmbeddedAssetKeyShareA=${SHARE_A}"
LDFLAGS+=" -X maryskelter-unburger/internal/updater.EmbeddedAssetKeyShareB=${SHARE_B}"
LDFLAGS+=" -X maryskelter-unburger/internal/updater.EmbeddedAssetKeyShareC=${SHARE_C}"
LDFLAGS+=" -X maryskelter-unburger/internal/updater.EmbeddedAssetKeyPerm=${SHARE_PERM}"
LDFLAGS+=" -X main.embeddedVersion=${MS_VERSION}"

(
  cd "$MS_REPO_DIR"
  GOOS=linux GOARCH=arm64 CGO_ENABLED=0 \
    go build -buildvcs=false -trimpath -ldflags "$LDFLAGS" -o "$OUT_BIN" ./cmd/mary-skelter-updater
)
chmod 0755 "$OUT_BIN"
"$REPO_ROOT/scripts/check-binary-leaks.sh" "$OUT_BIN"
echo "Built Mary Skelter Android helper ($MS_VERSION): $OUT_BIN"
