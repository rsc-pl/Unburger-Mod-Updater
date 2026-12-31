#!/usr/bin/env python3
import fnmatch
import json
import os
import pathlib
import sys
import urllib.request
from datetime import datetime, timezone

TOKEN = os.environ.get("GITHUB_TOKEN", "")
SCRIPT_DIR = pathlib.Path(__file__).resolve().parent
CATALOG_DIR = SCRIPT_DIR.parent


def gh_get_json(url: str):
    headers = {
        "Accept": "application/vnd.github+json",
        "User-Agent": "UnburgerModCatalogBuilder/1.0",
    }
    if TOKEN:
        headers["Authorization"] = f"Bearer {TOKEN}"
    req = urllib.request.Request(url, headers=headers)
    with urllib.request.urlopen(req, timeout=30) as resp:
        return json.loads(resp.read().decode("utf-8"))


def gh_get_text(url: str) -> str:
    headers = {"User-Agent": "UnburgerModCatalogBuilder/1.0"}
    if TOKEN:
        headers["Authorization"] = f"Bearer {TOKEN}"
    req = urllib.request.Request(url, headers=headers)
    with urllib.request.urlopen(req, timeout=30) as resp:
        return resp.read().decode("utf-8")


def parse_sha256sums(text: str) -> dict[str, str]:
    sums: dict[str, str] = {}
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split(None, 1)
        if len(parts) != 2:
            continue
        digest, fname = parts[0].strip().lower(), parts[1].strip().lstrip("*").strip()
        if len(digest) == 64 and all(c in "0123456789abcdef" for c in digest):
            sums[fname] = digest
    return sums


def resolve_checksums(release: dict, strategy: dict) -> dict[str, str]:
    sums: dict[str, str] = {}
    stype = strategy.get("type", "auto")
    pattern = strategy.get("asset_pattern", "SHA256SUMS*")

    if stype in ("checksum_file", "auto"):
        for asset in release.get("assets", []):
            if fnmatch.fnmatch(asset["name"], pattern):
                sums.update(parse_sha256sums(gh_get_text(asset["browser_download_url"])))

    if stype in ("github_digest", "auto"):
        for asset in release.get("assets", []):
            digest = asset.get("digest") or ""
            if digest.startswith("sha256:") and asset["name"] not in sums:
                h = digest.split(":", 1)[1].strip().lower()
                if len(h) == 64:
                    sums[asset["name"]] = h

    return sums


def match_asset_in_releases(releases: list[dict], strategy: dict, glob_pat: str) -> dict | None:
    for rel in releases:
        if rel.get("draft") or rel.get("prerelease"):
            continue
        matched = [a for a in rel.get("assets", []) if fnmatch.fnmatch(a["name"], glob_pat)]
        if not matched:
            continue
        chosen = matched[0]
        sums = resolve_checksums(rel, strategy)
        sha = sums.get(chosen["name"])
        if not sha:
            raise RuntimeError(
                f"missing SHA-256 for '{chosen['name']}' in release '{rel.get('tag_name')}'"
            )
        return {
            "name": chosen["name"],
            "url": chosen["browser_download_url"],
            "size_bytes": chosen["size"],
            "sha256": sha,
        }
    return None


def build_game(recipe_path: pathlib.Path, repo_cache: dict[str, list[dict]]) -> dict:
    recipe = json.loads(recipe_path.read_text(encoding="utf-8"))
    repo = recipe["source"]["repo"]
    strategy = recipe["source"].get("checksum_strategy", {})

    if repo not in repo_cache:
        rels = gh_get_json(f"https://api.github.com/repos/{repo}/releases?per_page=10")
        stable = [r for r in rels if not r.get("draft") and not r.get("prerelease")]
        if not stable:
            raise RuntimeError(f"{repo}: no stable releases found")
        repo_cache[repo] = stable

    stable_releases = repo_cache[repo]
    latest = stable_releases[0]

    targets_out = []
    for target in recipe["targets"]:
        allow_fallback = bool(target.get("fallback_older_releases", False))
        search_pool = stable_releases if allow_fallback else [latest]
        resolved_assets = {}
        for host_key, glob_pat in target["asset_selector"].items():
            resolved = match_asset_in_releases(search_pool, strategy, glob_pat)
            if not resolved:
                raise RuntimeError(
                    f"{recipe['id']}/{target['id']}: no release asset matched '{glob_pat}'"
                )
            resolved_assets[host_key] = resolved

        target_entry = {
            "id": target["id"],
            "target_kind": target["target_kind"],
            "platform_badge": target["platform_badge"],
            "label": target["label"],
            "supported_hosts": target["supported_hosts"],
            "resolved_assets": resolved_assets,
            "pipeline": target["pipeline"],
        }
        for optional_key in (
            "switch_meta",
            "disc_meta",
            "pc_meta",
            "android_notes",
            "optional_patches",
            "cli_options",
        ):
            if optional_key in target:
                target_entry[optional_key] = target[optional_key]
        targets_out.append(target_entry)

    tag = latest["tag_name"]
    version = tag.lstrip("vV")
    body = (latest.get("body") or "").strip()

    return {
        "id": recipe["id"],
        "title": recipe["title"],
        "sort_title": recipe.get("sort_title"),
        "cover_url": recipe.get("cover_url"),
        "tags": recipe.get("tags", []),
        "summary": recipe["summary"],
        "description": recipe.get("description", {}),
        "homepage_url": recipe.get("homepage_url", f"https://github.com/{repo}"),
        "latest_release": {
            "tag": tag,
            "version": version,
            "published_at": latest.get("published_at", ""),
            "release_url": latest["html_url"],
            "changelog": {"pl": body, "en": body},
        },
        "targets": targets_out,
    }


def fetch_app_latest(app_repo: str) -> dict | None:
    try:
        rels = gh_get_json(f"https://api.github.com/repos/{app_repo}/releases?per_page=5")
    except Exception:
        return None
    stable = [r for r in rels if not r.get("draft") and not r.get("prerelease")]
    if not stable:
        return None
    latest = stable[0]
    sums = resolve_checksums(latest, {"type": "auto", "asset_pattern": "SHA256SUMS*"})
    patterns = {
        "windows-x64": "*windows-x64*.exe",
        "linux-x64": "*linux-x64*",
        "android-arm64": "*android-arm64*.apk",
    }
    assets_out = {}
    for host_key, pat in patterns.items():
        for a in latest.get("assets", []):
            name = a["name"]
            if name.endswith(".txt") or name.endswith(".sha256"):
                continue
            if fnmatch.fnmatch(name, pat):
                sha = sums.get(name)
                if sha:
                    assets_out[host_key] = {
                        "name": name,
                        "url": a["browser_download_url"],
                        "size_bytes": a["size"],
                        "sha256": sha,
                    }
                    break
    if not assets_out:
        return None
    tag = latest["tag_name"]
    return {
        "version": tag.lstrip("vV"),
        "tag": tag,
        "release_url": latest["html_url"],
        "assets": assets_out,
    }


def main() -> int:
    games_dir = CATALOG_DIR / "games"
    out_dir = pathlib.Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else (CATALOG_DIR / "public")
    repo_cache: dict[str, list[dict]] = {}

    games = []
    for path in sorted(games_dir.glob("*.json")):
        games.append(build_game(path, repo_cache))
    games.sort(key=lambda g: g["latest_release"].get("published_at", ""), reverse=True)

    app_repo = os.environ.get("APP_RELEASE_REPO", "rsc-pl/Unburger-Mod-Updater")
    app_latest = fetch_app_latest(app_repo)

    generated_at = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    index = {
        "schema_version": 1,
        "generated_at": generated_at,
        "games": games,
    }
    if app_latest is not None:
        index["app_latest"] = app_latest

    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "index.json").write_text(
        json.dumps(index, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
    )
    (out_dir / "index.html").write_text(
        f"<!doctype html><meta charset='utf-8'><title>Unburger Mod Catalog</title>"
        f"<body style='font-family:monospace;background:#13151b;color:#f4f5f7;padding:24px'>"
        f"<h1>Unburger Mod Catalog</h1>"
        f"<p>Games indexed: {len(games)} | Generated: {generated_at}</p>"
        f"<p><a style='color:#ffdd33' href='index.json'>index.json</a></p></body>\n",
        encoding="utf-8",
    )
    print(f"Generated {out_dir / 'index.json'} with {len(games)} games.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
