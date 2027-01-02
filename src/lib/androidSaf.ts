export interface SafPickResult {
  ok: boolean;
  cancelled?: boolean;
  uri?: string;
  direct?: boolean;
  name?: string;
  label?: string;
  error?: string;
}

export interface SafPermissionStatus {
  sdk_int: number;
  notifications_granted: boolean;
  all_files_granted: boolean;
  legacy_storage_granted: boolean;
  persisted_folders_count: number;
}

export interface SafPermissionRequestResult {
  ok: boolean;
  granted?: boolean;
  error?: string;
}

export interface SafSwitchInspectResult {
  ok: boolean;
  layout?: "yuzu_family" | "ryujinx_family" | "atmosphere_sd" | "direct_mod_root";
  base_subpath?: string;
  all_found_title_ids?: string[];
  matched_title_ids?: string[];
  error?: string;
}

export interface SafCheckFilesResult {
  ok: boolean;
  all_present?: boolean;
  missing?: string[];
  error?: string;
}

export interface SafSyncResult {
  ok: boolean;
  files_written?: number;
  rel_paths?: string[];
  error?: string;
}

export interface SafPullResult {
  ok: boolean;
  exists?: boolean;
  error?: string;
}

export interface SafListFilesResult {
  ok: boolean;
  files?: string[];
  error?: string;
}

export interface SafSimpleResult {
  ok: boolean;
  deleted?: boolean;
  error?: string;
}

export interface SafProgressPayload {
  current: number;
  total: number;
  detail: string;
}

export interface SafSyncScannedItem {
  id: string;
  title_id: string;
  game_name?: string;
  mod_name?: string;
  rel_path: string;
  profile_id?: string;
  size_bytes: number;
  file_count: number;
  last_modified_ms: number;
  sha256: string;
  source_root: string;
  platform?: "switch" | "retroarch" | "ppsspp" | "ps2";
  storage?: "directory" | "single_file";
  is_shared_memcard?: boolean;
}

export interface SafBundleSectionsResult {
  ok: boolean;
  base_subpath?: string;
  sections?: Array<{
    id: string;
    file_count: number;
    size_bytes: number;
    uses_portable_merge: boolean;
  }>;
  error?: string;
}

export interface SafExportBundleSectionsResult {
  ok: boolean;
  base_subpath?: string;
  files_copied?: number;
  error?: string;
}

export interface SafSyncScanProfile {
  profile_id: string;
  save_count: number;
  source_root: string;
}

export interface SafSyncScanResult {
  ok: boolean;
  layout?: string;
  default_profile?: string;
  profiles?: SafSyncScanProfile[];
  saves?: SafSyncScannedItem[];
  mods?: SafSyncScannedItem[];
  error?: string;
}

export interface SafExportDirResult {
  ok: boolean;
  exists?: boolean;
  files_copied?: number;
  error?: string;
}

export interface SafReplaceDirResult {
  ok: boolean;
  files_written?: number;
  error?: string;
}

interface NativeSafBridge {
  isAvailable(): boolean;
  getNativeLibDir(): string;
  openExternalUrl(url: string): string;
  installApk(apkAbsPath: string): string;
  getPermissionStatus(): string;
  requestAllFilesPermission(callbackId: string): void;
  requestNotificationPermission(callbackId: string): void;
  requestLegacyStoragePermission(callbackId: string): void;
  configureBackgroundChecks(
    enabled: boolean,
    catalogUrl: string,
    dbPath: string,
    locale: string
  ): void;
  pickDirectory(callbackId: string): void;
  pickFile(callbackId: string): void;
  pullDocumentUriToCache(callbackId: string, docUri: string, destAbsPath: string): void;
  inspectSwitchTree(callbackId: string, treeUri: string, expectedTitleIdsJson: string): void;
  checkExpectedFiles(callbackId: string, treeUri: string, requiredFilesJson: string): void;
  syncStagingToTree(
    callbackId: string,
    treeUri: string,
    stagingAbsPath: string,
    baseSubPath: string,
    obsoleteRelPathsJson: string
  ): void;
  pullFileToCache(
    callbackId: string,
    treeUri: string,
    relPath: string,
    destAbsPath: string
  ): void;
  pushFileFromCache(
    callbackId: string,
    treeUri: string,
    relPath: string,
    srcAbsPath: string
  ): void;
  listDiscFiles(callbackId: string, treeUri: string, extensionsJson: string): void;
  deleteRelPath(callbackId: string, treeUri: string, relPath: string): void;
  setKeepScreenOn(enabled: boolean): void;
  setLanDiscoveryLock(enabled: boolean): void;
  scanSwitchSyncTree(callbackId: string, treeUri: string, preferredProfile: string): void;
  scanEmulatorSyncTree(callbackId: string, treeUri: string, platform: string): void;
  scanEmulatorBundleSections(callbackId: string, treeUri: string, platform: string): void;
  exportEmulatorBundleSectionsToCache(
    callbackId: string,
    treeUri: string,
    platform: string,
    sectionsJson: string,
    destAbsDir: string
  ): void;
  exportTreeSubdirToCache(
    callbackId: string,
    treeUri: string,
    relSubPath: string,
    destAbsDir: string
  ): void;
  replaceTreeSubdirFromStaging(
    callbackId: string,
    treeUri: string,
    relSubPath: string,
    stagingAbsDir: string
  ): void;
}

declare global {
  interface Window {
    UnburgerSaf?: NativeSafBridge;
    __unburgerSafResolve?: (callbackId: string, jsonPayload: string) => void;
    __unburgerSafProgress?: (callbackId: string, jsonPayload: string) => void;
  }
}

const pending = new Map<string, (val: unknown) => void>();
const progressHandlers = new Map<string, (p: SafProgressPayload) => void>();
let nextId = 1;

function ensureResolver() {
  if (typeof window === "undefined") return;
  if (!window.__unburgerSafResolve) {
    window.__unburgerSafResolve = (callbackId: string, jsonPayload: string) => {
      const fn = pending.get(callbackId);
      progressHandlers.delete(callbackId);
      if (!fn) return;
      pending.delete(callbackId);
      try {
        fn(JSON.parse(jsonPayload));
      } catch (e) {
        fn({ ok: false, error: String(e) });
      }
    };
  }
  if (!window.__unburgerSafProgress) {
    window.__unburgerSafProgress = (callbackId: string, jsonPayload: string) => {
      const fn = progressHandlers.get(callbackId);
      if (!fn) return;
      try {
        fn(JSON.parse(jsonPayload) as SafProgressPayload);
      } catch {
        // Ignore malformed progress payload.
      }
    };
  }
}

function callNative<T>(
  invokeFn: (bridge: NativeSafBridge, cbId: string) => void,
  onProgress?: (p: SafProgressPayload) => void
): Promise<T> {
  ensureResolver();
  const bridge = window.UnburgerSaf;
  if (!bridge) {
    return Promise.reject(new Error("Android SAF bridge is not available."));
  }
  const cbId = `saf_${nextId++}_${Date.now()}`;
  if (onProgress) {
    progressHandlers.set(cbId, onProgress);
  }
  return new Promise<T>((resolve) => {
    pending.set(cbId, (val) => resolve(val as T));
    invokeFn(bridge, cbId);
  });
}

export function isAndroidSafAvailable(): boolean {
  return typeof window !== "undefined" && Boolean(window.UnburgerSaf?.isAvailable?.());
}

export function safGetNativeLibDir(): string {
  const bridge = typeof window !== "undefined" ? window.UnburgerSaf : undefined;
  if (!bridge?.getNativeLibDir) return "";
  try {
    return bridge.getNativeLibDir() || "";
  } catch {
    return "";
  }
}

export function isContentUri(path: string): boolean {
  return path.trim().startsWith("content://");
}

/**
 * Convert an Android ExternalStorage SAF tree URI
 * (`content://com.android.externalstorage.documents/tree/primary%3ARetroArch`)
 * into a direct filesystem path (`/storage/emulated/0/RetroArch`) usable via All Files Access.
 */
export function androidTreeUriToFilePath(uri: string): string {
  const trimmed = uri.trim();
  const prefix = "content://com.android.externalstorage.documents/tree/";
  if (!trimmed.startsWith(prefix)) return trimmed;
  const segment = trimmed.slice(prefix.length).split("/document/")[0];
  let decoded: string;
  try {
    decoded = decodeURIComponent(segment);
  } catch {
    return trimmed;
  }
  const colonIdx = decoded.indexOf(":");
  if (colonIdx <= 0) return trimmed;
  const vol = decoded.slice(0, colonIdx);
  const rel = decoded.slice(colonIdx + 1).replace(/^\/+/, "");
  if (vol.toLowerCase() === "primary") {
    return rel ? `/storage/emulated/0/${rel}` : "/storage/emulated/0";
  }
  if (!vol.includes("/") && !vol.includes("..")) {
    return rel ? `/storage/${vol}/${rel}` : `/storage/${vol}`;
  }
  return trimmed;
}

export function safGetPermissionStatus(): SafPermissionStatus | null {
  const bridge = typeof window !== "undefined" ? window.UnburgerSaf : undefined;
  if (!bridge?.getPermissionStatus) return null;
  try {
    return JSON.parse(bridge.getPermissionStatus()) as SafPermissionStatus;
  } catch {
    return null;
  }
}

export function safRequestAllFilesPermission(): Promise<SafPermissionRequestResult> {
  return callNative((b, id) => b.requestAllFilesPermission(id));
}

export function safRequestNotificationPermission(): Promise<SafPermissionRequestResult> {
  return callNative((b, id) => b.requestNotificationPermission(id));
}

export function safRequestLegacyStoragePermission(): Promise<SafPermissionRequestResult> {
  return callNative((b, id) => b.requestLegacyStoragePermission(id));
}

export function safConfigureBackgroundChecks(
  enabled: boolean,
  catalogUrl: string,
  dbPath: string,
  locale: string
): void {
  const bridge = typeof window !== "undefined" ? window.UnburgerSaf : undefined;
  if (!bridge?.configureBackgroundChecks) return;
  try {
    bridge.configureBackgroundChecks(enabled, catalogUrl, dbPath, locale);
  } catch {
    // Ignore outside Android runtime.
  }
}

export function safPickDirectory(): Promise<SafPickResult> {
  return callNative((b, id) => b.pickDirectory(id));
}

export function safPickFile(): Promise<SafPickResult> {
  return callNative((b, id) => b.pickFile(id));
}

export function safPullDocumentToCache(
  docUri: string,
  destAbsPath: string
): Promise<SafPullResult> {
  return callNative((b, id) => b.pullDocumentUriToCache(id, docUri, destAbsPath));
}

export function safInspectSwitchTree(
  treeUri: string,
  expectedTitleIds: string[]
): Promise<SafSwitchInspectResult> {
  return callNative((b, id) =>
    b.inspectSwitchTree(id, treeUri, JSON.stringify(expectedTitleIds))
  );
}

export function safCheckExpectedFiles(
  treeUri: string,
  requiredFiles: string[]
): Promise<SafCheckFilesResult> {
  return callNative((b, id) =>
    b.checkExpectedFiles(id, treeUri, JSON.stringify(requiredFiles))
  );
}

export function safOpenExternalUrl(url: string): SafSimpleResult {
  const bridge = typeof window !== "undefined" ? window.UnburgerSaf : undefined;
  if (!bridge?.openExternalUrl) {
    return { ok: false, error: "Android external URL bridge unavailable." };
  }
  try {
    return JSON.parse(bridge.openExternalUrl(url)) as SafSimpleResult;
  } catch (e) {
    return { ok: false, error: String(e) };
  }
}

export function safInstallApk(apkAbsPath: string): SafSimpleResult {
  const bridge = typeof window !== "undefined" ? window.UnburgerSaf : undefined;
  if (!bridge?.installApk) {
    return { ok: false, error: "Android APK installer bridge unavailable." };
  }
  try {
    return JSON.parse(bridge.installApk(apkAbsPath)) as SafSimpleResult;
  } catch (e) {
    return { ok: false, error: String(e) };
  }
}

export function safSyncStagingToTree(
  treeUri: string,
  stagingAbsPath: string,
  baseSubPath: string,
  obsoleteRelPaths: string[],
  onProgress?: (p: SafProgressPayload) => void
): Promise<SafSyncResult> {
  return callNative(
    (b, id) =>
      b.syncStagingToTree(
        id,
        treeUri,
        stagingAbsPath,
        baseSubPath,
        JSON.stringify(obsoleteRelPaths)
      ),
    onProgress
  );
}

export function safPullFileToCache(
  treeUri: string,
  relPath: string,
  destAbsPath: string
): Promise<SafPullResult> {
  return callNative((b, id) => b.pullFileToCache(id, treeUri, relPath, destAbsPath));
}

export function safPushFileFromCache(
  treeUri: string,
  relPath: string,
  srcAbsPath: string
): Promise<SafSimpleResult> {
  return callNative((b, id) => b.pushFileFromCache(id, treeUri, relPath, srcAbsPath));
}

export function safListDiscFiles(
  treeUri: string,
  extensions: string[]
): Promise<SafListFilesResult> {
  return callNative((b, id) => b.listDiscFiles(id, treeUri, JSON.stringify(extensions)));
}

export function safDeleteRelPath(treeUri: string, relPath: string): Promise<SafSimpleResult> {
  return callNative((b, id) => b.deleteRelPath(id, treeUri, relPath));
}

export function safSetKeepScreenOn(enabled: boolean): void {
  const bridge = typeof window !== "undefined" ? window.UnburgerSaf : undefined;
  if (!bridge?.setKeepScreenOn) return;
  try {
    bridge.setKeepScreenOn(enabled);
  } catch {
    // Ignore outside Android runtime.
  }
}

export function safSetLanDiscoveryLock(enabled: boolean): void {
  const bridge = typeof window !== "undefined" ? window.UnburgerSaf : undefined;
  if (!bridge?.setLanDiscoveryLock) return;
  try {
    bridge.setLanDiscoveryLock(enabled);
  } catch {
    // Ignore outside Android runtime.
  }
}

export function safScanSwitchSyncTree(
  treeUri: string,
  preferredProfile = "",
  onProgress?: (p: SafProgressPayload) => void
): Promise<SafSyncScanResult> {
  return callNative(
    (b, id) => b.scanSwitchSyncTree(id, treeUri, preferredProfile),
    onProgress
  );
}

export function safScanEmulatorSyncTree(
  treeUri: string,
  platform: "retroarch" | "ppsspp" | "ps2",
  onProgress?: (p: SafProgressPayload) => void
): Promise<SafSyncScanResult> {
  return callNative(
    (b, id) => b.scanEmulatorSyncTree(id, treeUri, platform),
    onProgress
  );
}

export function safScanEmulatorBundleSections(
  treeUri: string,
  platform: "retroarch" | "ppsspp" | "ps2"
): Promise<SafBundleSectionsResult> {
  return callNative((b, id) => b.scanEmulatorBundleSections(id, treeUri, platform));
}

export function safExportEmulatorBundleSectionsToCache(
  treeUri: string,
  platform: "retroarch" | "ppsspp" | "ps2",
  sections: string[],
  destAbsDir: string,
  onProgress?: (p: SafProgressPayload) => void
): Promise<SafExportBundleSectionsResult> {
  return callNative(
    (b, id) =>
      b.exportEmulatorBundleSectionsToCache(
        id,
        treeUri,
        platform,
        JSON.stringify(sections),
        destAbsDir
      ),
    onProgress
  );
}

export function safExportTreeSubdirToCache(
  treeUri: string,
  relSubPath: string,
  destAbsDir: string,
  onProgress?: (p: SafProgressPayload) => void
): Promise<SafExportDirResult> {
  return callNative(
    (b, id) => b.exportTreeSubdirToCache(id, treeUri, relSubPath, destAbsDir),
    onProgress
  );
}

export function safReplaceTreeSubdirFromStaging(
  treeUri: string,
  relSubPath: string,
  stagingAbsDir: string,
  onProgress?: (p: SafProgressPayload) => void
): Promise<SafReplaceDirResult> {
  return callNative(
    (b, id) => b.replaceTreeSubdirFromStaging(id, treeUri, relSubPath, stagingAbsDir),
    onProgress
  );
}
