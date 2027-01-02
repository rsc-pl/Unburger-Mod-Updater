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

export type SyncKind = "save" | "mod";

export type SyncPlatform = "switch" | "retroarch" | "ppsspp" | "ps2";

export type SyncItemStorage = "directory" | "single_file";

export interface EmulatorSyncRoot {
  platform: SyncPlatform;
  label: string;
  path: string;
}

export interface BundleSectionSummary {
  id: string;
  file_count: number;
  size_bytes: number;
  uses_portable_merge: boolean;
}

export interface EmulatorBackupBundleManifest {
  schema_version: number;
  platform: SyncPlatform;
  created_at: string;
  source_device: string;
  sections: BundleSectionSummary[];
}

export interface SavedBundleInfo {
  zip_path: string;
  file_name: string;
  size_bytes: number;
  manifest: EmulatorBackupBundleManifest;
}

export interface BundleRestoreResult {
  platform: SyncPlatform;
  restored_sections: string[];
  files_written: number;
  merged_configs: number;
  backup_zip?: string | null;
}

export type SyncCompareStatus =
  | "in_sync"
  | "local_newer"
  | "remote_newer"
  | "differs"
  | "only_local"
  | "only_remote";

export interface SyncItem {
  id: string;
  title_id: string;
  game_name: string;
  mod_name?: string | null;
  kind: SyncKind;
  last_modified: string;
  last_modified_ms: number;
  size_bytes: number;
  file_count: number;
  sha256: string;
  source_root: string;
  rel_path: string;
  local_path?: string | null;
  profile_id?: string | null;
  disabled?: boolean;
  platform?: SyncPlatform;
  storage?: SyncItemStorage;
  is_shared_memcard?: boolean;
}

export interface SwitchProfileInfo {
  profile_id: string;
  save_count: number;
  source_root: string;
}

export interface SyncInventory {
  device_id: string;
  device_name: string;
  os: string;
  saves: SyncItem[];
  mods: SyncItem[];
}

export interface SyncItemComparison {
  id: string;
  title_id: string;
  game_name: string;
  mod_name?: string | null;
  kind: SyncKind;
  platform?: SyncPlatform;
  storage?: SyncItemStorage;
  is_shared_memcard?: boolean;
  status: SyncCompareStatus;
  local?: SyncItem | null;
  remote?: SyncItem | null;
}

export interface DeviceIdentity {
  device_id: string;
  name: string;
  os: string;
}

export interface DiscoveredPeer {
  device_id: string;
  name: string;
  os: string;
  host: string;
  port: number;
  last_seen_ms: number;
  paired: boolean;
}

export interface PairedPeer {
  device_id: string;
  name: string;
  os: string;
  host: string;
  port: number;
  token: string;
  paired_at: string;
}

export interface SyncConflictInfo {
  kind: SyncKind;
  id: string;
  local_last_modified: string;
  local_last_modified_ms: number;
  incoming_last_modified: string;
  incoming_last_modified_ms: number;
  message: string;
}

export interface SyncTransferResult {
  ok: boolean;
  conflict?: SyncConflictInfo | null;
  backup_path?: string | null;
  target_path?: string | null;
  staged_dir?: string | null;
  staged_file?: string | null;
  is_single_file?: boolean;
  target_source_root?: string | null;
  rel_target_subpath?: string | null;
  files_written: number;
  sha256: string;
  message: string;
}

export interface SyncBackupRecord {
  id: string;
  kind: SyncKind;
  item_id: string;
  game_name: string;
  created_at: string;
  size_bytes: number;
  zip_path: string;
  target_dir?: string | null;
  source_root?: string | null;
  rel_path?: string | null;
}

export interface SyncStatusPayload {
  running: boolean;
  port: number;
  pin: string;
  local_ips: string[];
  identity: DeviceIdentity;
  paired_peers: PairedPeer[];
  discovered_peers: DiscoveredPeer[];
  custom_save_dir: string;
  custom_mod_dir: string;
  preferred_profile: string;
  configured_roots: string[];
  detected_profiles: SwitchProfileInfo[];
  backup_max_saves: number;
  backup_max_mods: number;
  batch_ignored_ids: string[];
  emulator_roots: EmulatorSyncRoot[];
}

export interface SyncPruneResult {
  removed: number;
  freed_bytes: number;
}

export interface SyncModActionResult {
  ok: boolean;
  use_saf: boolean;
  source_root?: string | null;
  old_rel_path?: string | null;
  new_rel_path?: string | null;
  disabled: boolean;
  game_name: string;
  backup_path?: string | null;
  message: string;
}

export interface UntrackedCatalogMod {
  game_id: string;
  game_title: string;
  target_id: string;
  platform_badge: PlatformBadge;
  latest_version: string;
  install_kind: string;
  install_path: string;
  title_id?: string | null;
  mod_folder_name?: string | null;
}

export interface SyncLocalInventoryPayload {
  saves: SyncItem[];
  mods: SyncItem[];
  configured_roots: string[];
  detected_profiles: SwitchProfileInfo[];
}

export interface SyncComparePayload {
  peer: PairedPeer;
  saves: SyncItemComparison[];
  mods: SyncItemComparison[];
}

export interface SyncSafBridgeRequestEvent {
  req_id: string;
  op: "export" | "replace";
  tree_uri: string;
  rel_path: string;
  local_dir: string;
}

export interface SyncTransferProgressEvent {
  kind: SyncKind;
  item_id: string;
  game_name: string;
  direction: "push" | "pull";
  phase:
    | "exporting_saf"
    | "packing"
    | "uploading"
    | "applying_remote"
    | "downloading"
    | "unpacking"
    | "writing_saf";
  bytes_done: number;
  bytes_total: number;
  files_done: number;
  files_total: number;
  percent: number;
}
