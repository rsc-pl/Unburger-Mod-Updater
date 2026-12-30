#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 1 ]]; then
  echo "Usage: $0 <binary-or-apk-path> [more-paths...]" >&2
  exit 2
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCRATCH_ROOT="$REPO_ROOT/.local/tmp-leak-check"
mkdir -p "$SCRATCH_ROOT"
WORK_DIR="$(mktemp -d "$SCRATCH_ROOT/run.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

FORBIDDEN_PATTERNS=(
  "/home/"
  "C:\\Users\\"
  "/Users/"
)

if [[ -z "${GITHUB_ACTIONS:-}" ]]; then
  if [[ -n "${USER:-}" && "${#USER}" -ge 3 ]]; then
    FORBIDDEN_PATTERNS+=("$USER")
  fi

  # Dynamically derive parent directory segments above the repository root
  # so local mount points and workspace directories are never hardcoded in git.
  PARENT_PATH="$(dirname "$REPO_ROOT")"
  IFS='/' read -ra PATH_PARTS <<< "$PARENT_PATH"
  for seg in "${PATH_PARTS[@]}"; do
    if [[ "${#seg}" -ge 4 && "$seg" != "home" && "$seg" != "Users" && "$seg" != "root" && "$seg" != "workspace" ]]; then
      FORBIDDEN_PATTERNS+=("$seg")
    fi
  done
fi

if [[ -n "${EXTRA_FORBIDDEN_PATTERNS:-}" ]]; then
  IFS=',' read -ra EXTRA_PARTS <<< "$EXTRA_FORBIDDEN_PATTERNS"
  for pat in "${EXTRA_PARTS[@]}"; do
    if [[ -n "$pat" ]]; then
      FORBIDDEN_PATTERNS+=("$pat")
    fi
  done
fi

scan_file() {
  local target_file="$1"
  local display_name="$2"
  local found=0

  for pat in "${FORBIDDEN_PATTERNS[@]}"; do
    if grep -a -i -q -F "$pat" "$target_file"; then
      echo "LEAK DETECTED [$display_name]: matched forbidden string '$pat'" >&2
      found=1
    fi
  done

  return "$found"
}

status=0

for artifact in "$@"; do
  if [[ ! -f "$artifact" ]]; then
    echo "Artifact not found: $artifact" >&2
    exit 2
  fi

  case "$artifact" in
    *.apk|*.aab|*.zip)
      unpack_dir="$WORK_DIR/$(basename "$artifact").unpacked"
      mkdir -p "$unpack_dir"
      python3 -c '
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "r") as zf:
    zf.extractall(sys.argv[2])
' "$artifact" "$unpack_dir"
      while IFS= read -r -d '' f; do
        rel="${f#"$unpack_dir"/}"
        if ! scan_file "$f" "$(basename "$artifact"):$rel"; then
          status=1
        fi
      done < <(find "$unpack_dir" -type f -print0)
      ;;
    *)
      if ! scan_file "$artifact" "$(basename "$artifact")"; then
        status=1
      fi
      ;;
  esac
done

if [[ "$status" -eq 0 ]]; then
  echo "LEAK CHECK PASSED: 0 forbidden strings detected."
else
  echo "LEAK CHECK FAILED: private paths or host identifiers found in build output." >&2
fi

exit "$status"
