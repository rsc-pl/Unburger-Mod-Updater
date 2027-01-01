#!/usr/bin/env python3
"""Fetch and pack the offline Nintendo Switch TitleID -> game name table.

Reads official US, EU (GB), and JP Switch TitleDB JSON snapshots, extracts base
application TitleIDs (ending in 000), strips trademark glyphs, and writes a
compact gzip-compressed TSV to crates/mod-core/data/switch_titles.tsv.gz.
"""

from __future__ import annotations

import gzip
import json
import pathlib
import urllib.request

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
OUTPUT_PATH = REPO_ROOT / "crates" / "mod-core" / "data" / "switch_titles.tsv.gz"

SOURCES = [
    "https://raw.githubusercontent.com/blawar/titledb/master/US.en.json",
    "https://raw.githubusercontent.com/blawar/titledb/master/GB.en.json",
    "https://raw.githubusercontent.com/blawar/titledb/master/JP.en.json",
    "https://raw.githubusercontent.com/blawar/titledb/master/JP.ja.json",
]

# Explicit title overrides that take priority over upstream TitleDB naming.
OVERRIDES = {
    "0100FF500E34A000": "Xenoblade: Definitive Edition",
    "0100E95004038000": "Xenoblade 2",
    "0100C9F009F7A000": "Xenoblade 2: Torna - The Golden Country",
    "010074F013262000": "Xenoblade 3",
    "0100453019AA8000": "Xenoblade X: Definitive Edition",
    "010065301A2E0000": "Star Ocean: The Second Story R",
}


def fetch_json(url: str) -> dict:
    req = urllib.request.Request(url, headers={"User-Agent": "UnburgerTitleDBBuilder/1.0"})
    with urllib.request.urlopen(req, timeout=30) as resp:
        return json.loads(resp.read().decode("utf-8"))


def clean_title(raw: str) -> str:
    if not raw:
        return ""
    cleaned = (
        raw.replace("\u2122", "")
        .replace("\u00ae", "")
        .replace("\u00a9", "")
        .replace("\u2013", "-")
        .replace("\u2014", "-")
        .replace("\t", " ")
    )
    return " ".join(cleaned.split()).strip()


def main() -> None:
    merged: dict[str, str] = dict(OVERRIDES)
    for url in SOURCES:
        try:
            data = fetch_json(url)
        except Exception as exc:
            print(f"Skipping {url}: {exc}")
            continue
        added = 0
        for entry in data.values():
            if not isinstance(entry, dict):
                continue
            tid = (entry.get("id") or "").strip().upper()
            title = clean_title(entry.get("name") or "")
            if len(tid) != 16 or not all(c in "0123456789ABCDEF" for c in tid):
                continue
            if not tid.endswith("000") or not title:
                continue
            if tid not in merged:
                merged[tid] = title
                added += 1
        print(f"{url.rsplit('/', 1)[-1]}: +{added} titles (total={len(merged)})")

    tsv_bytes = ("\n".join(f"{tid}\t{title}" for tid, title in sorted(merged.items())) + "\n").encode("utf-8")
    OUTPUT_PATH.parent.mkdir(parents=True, exist_ok=True)
    compressed = gzip.compress(tsv_bytes, compresslevel=9, mtime=0)
    OUTPUT_PATH.write_bytes(compressed)
    print(f"Wrote {OUTPUT_PATH} ({len(merged)} titles, {len(tsv_bytes):,} raw -> {len(compressed):,} bytes gz)")


if __name__ == "__main__":
    main()
