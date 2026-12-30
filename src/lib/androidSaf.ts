export interface SafPickResult {
  ok: boolean;
  cancelled?: boolean;
  uri?: string;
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

interface NativeSafBridge {
  isAvailable(): boolean;
  getNativeLibDir(): string;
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
}

declare global {
  interface Window {
    UnburgerSaf?: NativeSafBridge;
    __unburgerSafResolve?: (callbackId: string, jsonPayload: string) => void;
  }
}

const pending = new Map<string, (val: unknown) => void>();
let nextId = 1;

function ensureResolver() {
  if (typeof window === "undefined") return;
  if (!window.__unburgerSafResolve) {
    window.__unburgerSafResolve = (callbackId: string, jsonPayload: string) => {
      const fn = pending.get(callbackId);
      if (!fn) return;
      pending.delete(callbackId);
      try {
        fn(JSON.parse(jsonPayload));
      } catch (e) {
        fn({ ok: false, error: String(e) });
      }
    };
  }
}

function callNative<T>(invokeFn: (bridge: NativeSafBridge, cbId: string) => void): Promise<T> {
  ensureResolver();
  const bridge = window.UnburgerSaf;
  if (!bridge) {
    return Promise.reject(new Error("Android SAF bridge is not available."));
  }
  const cbId = `saf_${nextId++}_${Date.now()}`;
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

export function safSyncStagingToTree(
  treeUri: string,
  stagingAbsPath: string,
  baseSubPath: string,
  obsoleteRelPaths: string[]
): Promise<SafSyncResult> {
  return callNative((b, id) =>
    b.syncStagingToTree(
      id,
      treeUri,
      stagingAbsPath,
      baseSubPath,
      JSON.stringify(obsoleteRelPaths)
    )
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
