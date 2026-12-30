# Adding a game to the catalog

Each game in the catalog is defined by one JSON file in `catalog/games/`. The `catalog/scripts/build_index.py` script reads those files, fetches the latest stable GitHub Release and SHA-256 checksums for each repository, and writes `catalog/public/index.json` for GitHub Pages.

## Minimal Nintendo Switch recipe

```json
{
  "schema_version": 1,
  "id": "example-game-switch",
  "title": "Example Game",
  "tags": ["switch"],
  "summary": {
    "en": "English localization fix for Nintendo Switch.",
    "pl": "Poprawka angielskiego tłumaczenia na Nintendo Switch."
  },
  "source": {
    "provider": "github_releases",
    "repo": "author/example-game-mod",
    "checksum_strategy": {
      "type": "auto",
      "asset_pattern": "SHA256SUMS*"
    }
  },
  "targets": [
    {
      "id": "switch-layeredfs",
      "target_kind": "switch_layeredfs",
      "platform_badge": "switch",
      "label": { "en": "Nintendo Switch", "pl": "Nintendo Switch" },
      "supported_hosts": ["windows", "linux", "android"],
      "asset_selector": { "any": "*switch*.zip" },
      "switch_meta": {
        "mod_folder_name": "Example-Mod",
        "title_ids": [
          { "id": "0100000000000000", "region": "EU/US", "default": true }
        ],
        "supported_game_versions": ["1.0.0"]
      },
      "android_notes": { "mode": "native", "droiddeck_hint": false },
      "pipeline": [
        { "step": "extract_to_staging" },
        { "step": "switch_layeredfs_install" }
      ]
    }
  ]
}
```

## Minimal disc / ROM patch recipe (PS1, PSP, GBA, NDS)

```json
{
  "schema_version": 1,
  "id": "example-game-psp",
  "title": "Example Game PSP",
  "tags": ["psp"],
  "summary": {
    "en": "Localization fix patch applied to an ISO or CSO disc image.",
    "pl": "Poprawka tłumaczenia nakładana na obraz ISO lub CSO."
  },
  "source": {
    "provider": "github_releases",
    "repo": "author/example-game-psp-mod",
    "checksum_strategy": { "type": "auto" }
  },
  "targets": [
    {
      "id": "psp-iso",
      "target_kind": "disc_image",
      "platform_badge": "psp",
      "label": { "en": "PSP (ISO / CSO)", "pl": "PSP (ISO / CSO)" },
      "supported_hosts": ["windows", "linux", "android"],
      "asset_selector": { "any": "*psp*.zip" },
      "disc_meta": {
        "console": "psp",
        "accepted_extensions": [".iso", ".cso"],
        "decompress_cso": true,
        "valid_dumps": [
          {
            "label": "JP Redump",
            "disc_id": "NPJH-00000",
            "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
          }
        ],
        "output_naming": "{title} [Patched {version}].iso"
      },
      "android_notes": { "mode": "native", "droiddeck_hint": false },
      "pipeline": [
        { "step": "extract_to_staging" },
        { "step": "prepare_disc_image", "decompress_cso": true },
        { "step": "verify_source_disc" },
        { "step": "apply_binary_patch", "format": "xdelta3", "patch_glob": "*.xdelta" }
      ]
    }
  ]
}
```

## Validating locally

Build the catalog index and run the validator before pushing:

```bash
python3 catalog/scripts/build_index.py
./builds/mod-cli-linux-x64 validate-catalog catalog/public/index.json
```
