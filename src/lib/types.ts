export type LocalizedText = Record<string, string>;

export type TargetKind = "switch_layeredfs" | "disc_image" | "rom_file" | "pc_dir";
export type PlatformBadge =
  | "switch"
  | "switch2"
  | "psp"
  | "ps1"
  | "ps2"
  | "pc"
  | "gba"
  | "nds"
  | "3ds"
  | "other";
export type HostOs = "windows" | "linux" | "android";
export type AndroidMode = "native" | "download_and_droiddeck" | "download_only";

export interface HostInfo {
  os: string;
  arch: string;
  host_key: string;
  app_version: string;
  is_android: boolean;
  db_path?: string;
}

export interface AppLatest {
  version: string;
  tag: string;
  release_url: string;
  assets?: Record<string, ResolvedAsset>;
}

export interface ReleaseInfo {
  tag: string;
  version: string;
  published_at: string;
  release_url: string;
  changelog: LocalizedText;
}

export interface ResolvedAsset {
  name: string;
  url: string;
  size_bytes: number;
  sha256: string;
}

export interface SwitchTitleId {
  id: string;
  region: string;
  default: boolean;
}

export interface SwitchMeta {
  mod_folder_name: string;
  title_ids: SwitchTitleId[];
  supported_game_versions: string[];
}

export interface ValidDump {
  label: string;
  disc_id?: string | null;
  sha256?: string | null;
  md5?: string | null;
  crc32?: string | null;
}

export interface DiscMeta {
  console: string;
  accepted_extensions: string[];
  decompress_cso: boolean;
  cue_mode?: "single_track" | "multi_track" | null;
  patch_track_index?: number | null;
  valid_dumps: ValidDump[];
  output_naming: string;
  expected_output_sha256?: string | null;
}

export interface PcMeta {
  steam_app_ids: number[];
  marker_files: string[];
}

export interface AndroidNotes {
  mode: AndroidMode;
  droiddeck_hint: boolean;
}

export interface OptionalPatchSpec {
  id: string;
  label: LocalizedText;
  description?: LocalizedText;
  target_file: string;
  backup_suffix?: string | null;
  variants: unknown[];
}

export interface OptionalPatchStatus {
  id: string;
  target_file: string;
  state: "missing_target" | "clean" | "applied" | "legacy" | "unknown";
  edition?: string | null;
  file_sha256?: string | null;
  backup_present: boolean;
  needs_archive: boolean;
}

export interface CliOptionSpec {
  id: string;
  label: LocalizedText;
  description?: LocalizedText;
  default_enabled: boolean;
  args_when_enabled: string[];
  args_when_disabled: string[];
}

export interface TargetEntry {
  id: string;
  target_kind: TargetKind;
  platform_badge: PlatformBadge;
  label: LocalizedText;
  supported_hosts: HostOs[];
  resolved_assets: Record<string, ResolvedAsset>;
  switch_meta?: SwitchMeta | null;
  disc_meta?: DiscMeta | null;
  pc_meta?: PcMeta | null;
  android_notes?: AndroidNotes | null;
  optional_patches?: OptionalPatchSpec[];
  cli_options?: CliOptionSpec[];
  pipeline: Array<Record<string, unknown>>;
}

export interface GameEntry {
  id: string;
  title: string;
  sort_title?: string | null;
  cover_url?: string | null;
  tags: string[];
  summary: LocalizedText;
  description: LocalizedText;
  homepage_url?: string | null;
  latest_release: ReleaseInfo;
  targets: TargetEntry[];
}

export interface CatalogIndex {
  schema_version: number;
  generated_at: string;
  app_latest?: AppLatest | null;
  games: GameEntry[];
}

export interface InstallationRecord {
  id: number;
  game_id: string;
  target_id: string;
  install_path: string;
  install_kind: string;
  status: string;
  installed_tag: string;
  installed_version: string;
  installed_asset?: string | null;
  installed_sha256?: string | null;
  title_id?: string | null;
  mod_folder_name?: string | null;
  source_disc_path?: string | null;
  output_disc_path?: string | null;
  ignored_update_tag?: string | null;
  installed_at: string;
  updated_at: string;
}

export type UpdateKind = "up_to_date" | "update_available" | "ignored" | "orphaned";

export interface UpdateCheckItem {
  installation_id: number;
  game_id: string;
  target_id: string;
  install_path: string;
  installed_tag: string;
  latest_tag?: string | null;
  latest_version?: string | null;
  kind: UpdateKind;
}

export interface UpdateSummary {
  items: UpdateCheckItem[];
  available_count: number;
  app_update?: AppLatest | null;
}

export interface CatalogSyncPayload {
  index: CatalogIndex;
  from_cache: boolean;
  offline: boolean;
  updates: UpdateSummary;
  installations: InstallationRecord[];
}

export interface DetectedLocation {
  kind: string;
  label: string;
  path: string;
}

export interface SwitchInspection {
  normalized_root: string;
  layout: "yuzu_family" | "ryujinx_family" | "atmosphere_sd" | "direct_mod_root";
  matched_title_ids: SwitchTitleId[];
  all_found_title_ids: string[];
}

export interface DiscHashes {
  size_bytes: number;
  sha256: string;
  md5: string;
  crc32: string;
  detected_disc_id?: string | null;
}

export interface InstallResult {
  installation_id: number;
  install_path: string;
  output_disc_path?: string | null;
  title_id?: string | null;
  files_written: number;
  logs: string[];
}

export interface SavedLocation {
  id: number;
  kind: string;
  label: string;
  path_or_uri: string;
  last_used_at: string;
}
