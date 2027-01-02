<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen, type UnlistenFn } from "@tauri-apps/api/event";
  import { open, save } from "@tauri-apps/plugin-dialog";
  import { onDestroy, onMount } from "svelte";
  import { cubicOut } from "svelte/easing";
  import { fade, fly } from "svelte/transition";
  import {
    isAndroidSafAvailable,
    isContentUri,
    safExportEmulatorBundleSectionsToCache,
    safPickDirectory,
    safPickFile,
    safPullDocumentToCache,
    safPushFileFromCache,
    safScanEmulatorBundleSections,
    safSetKeepScreenOn,
    safSyncStagingToTree,
  } from "../androidSaf";
  import { t, type Locale, type MessageKey } from "../i18n";
  import type {
    BundleRestoreResult,
    BundleSectionSummary,
    EmulatorBackupBundleManifest,
    EmulatorSyncRoot,
    HostInfo,
    SavedBundleInfo,
    SyncPlatform,
  } from "../types";

  let {
    locale,
    host,
    platform,
    roots,
    activePeerId,
    onOpenSettings,
    onNotice,
    onError,
    onTransferEnd,
    onRestored,
  }: {
    locale: Locale;
    host: HostInfo;
    platform: SyncPlatform;
    roots: EmulatorSyncRoot[];
    activePeerId: string | null;
    onOpenSettings: () => void;
    onNotice: (msg: string) => void;
    onError: (msg: string) => void;
    onTransferEnd?: () => void;
    onRestored: () => void;
  } = $props();

  let selectedRootIdx = $state(0);
  const rootPath = $derived(roots[selectedRootIdx]?.path ?? roots[0]?.path ?? "");

  $effect(() => {
    if (selectedRootIdx >= roots.length) {
      selectedRootIdx = 0;
    }
  });

  let availableSections = $state<BundleSectionSummary[]>([]);
  let createSelected = $state<Record<string, boolean>>({});
  let savedBundles = $state<SavedBundleInfo[]>([]);
  let scanning = $state(false);
  let busy = $state(false);
  let refreshSeq = 0;

  let restoreModal = $state<{
    zipPath: string;
    isTempCache: boolean;
    tempDir: string | null;
    manifest: EmulatorBackupBundleManifest;
    selected: Record<string, boolean>;
  } | null>(null);

  const SECTION_LABEL_KEYS: Record<string, MessageKey> = {
    cfg: "bundleSecCfg",
    core_options: "bundleSecCoreOptions",
    remaps: "bundleSecRemaps",
    overrides: "bundleSecOverrides",
    shaders: "bundleSecShaders",
    cheats: "bundleSecCheats",
    overlays: "bundleSecOverlays",
    saves: "bundleSecSaves",
    ini: "bundleSecIni",
    gamesettings: "bundleSecGamesettings",
    patches: "bundleSecPatches",
    memcards: "bundleSecMemcards",
    controls: "bundleSecControls",
    game_configs: "bundleSecGameConfigs",
  };

  function sectionLabel(id: string): string {
    const key = SECTION_LABEL_KEYS[id];
    return key ? t(locale, key) : id;
  }

  function formatBytes(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
    return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  }

  function formatDate(iso: string): string {
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return iso;
    return d.toLocaleString(locale === "pl" ? "pl-PL" : "en-US", {
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
    });
  }

  function defaultSelectedForSection(id: string): boolean {
    // Select portable config sections by default; keep heavy saves/memcards/overlays opt-in.
    return id !== "saves" && id !== "memcards" && id !== "overlays";
  }

  async function refreshPanel(resetSelection = false) {
    const seq = ++refreshSeq;
    const targetPlatform = platform;
    const targetRoot = rootPath;
    if (resetSelection) {
      availableSections = [];
      createSelected = {};
      savedBundles = [];
    }
    scanning = true;
    try {
      const bundles = await invoke<SavedBundleInfo[]>("sync_list_saved_bundles", {
        platform: targetPlatform,
      });
      if (seq !== refreshSeq) return;
      savedBundles = bundles;
      if (targetRoot) {
        let secs: BundleSectionSummary[] = [];
        if (isContentUri(targetRoot)) {
          if (
            host.is_android &&
            isAndroidSafAvailable() &&
            (targetPlatform === "retroarch" ||
              targetPlatform === "ppsspp" ||
              targetPlatform === "ps2")
          ) {
            const safRes = await safScanEmulatorBundleSections(targetRoot, targetPlatform);
            if (seq !== refreshSeq) return;
            if (!safRes.ok) {
              throw new Error(safRes.error ?? "Failed to scan Android SAF emulator sections");
            }
            secs = safRes.sections ?? [];
          }
        } else {
          secs = await invoke<BundleSectionSummary[]>("sync_scan_bundle_sections", {
            platform: targetPlatform,
            rootPath: targetRoot,
          });
          if (seq !== refreshSeq) return;
        }
        availableSections = secs;
        const nextSel: Record<string, boolean> = {};
        for (const s of secs) {
          nextSel[s.id] = resetSelection
            ? defaultSelectedForSection(s.id)
            : (createSelected[s.id] ?? defaultSelectedForSection(s.id));
        }
        createSelected = nextSel;
      } else {
        availableSections = [];
      }
    } catch (err) {
      if (seq === refreshSeq) onError(String(err));
    } finally {
      if (seq === refreshSeq) scanning = false;
    }
  }

  let unlistenInventory: UnlistenFn | null = null;

  onMount(async () => {
    unlistenInventory = await listen("sync://inventory-changed", () => {
      void refreshPanel();
    });
  });

  onDestroy(() => {
    unlistenInventory?.();
  });

  $effect(() => {
    // Re-scan and reset selection whenever active platform or root path changes.
    void platform;
    void rootPath;
    void refreshPanel(true);
  });

  const chosenCreateSections = $derived(
    availableSections.filter((s) => createSelected[s.id]).map((s) => s.id)
  );

  async function createBundle(exportToFile: boolean) {
    if (!rootPath || chosenCreateSections.length === 0) return;
    busy = true;
    safSetKeepScreenOn(true);
    let safSrcTmp: string | null = null;
    try {
      let effectiveRoot = rootPath;
      if (isContentUri(rootPath)) {
        if (
          !host.is_android ||
          !isAndroidSafAvailable() ||
          (platform !== "retroarch" && platform !== "ppsspp" && platform !== "ps2")
        ) {
          throw new Error(t(locale, "bundleDirectPathRequired"));
        }
        safSrcTmp = await invoke<string>("sync_get_temp_dir", { prefix: "bundle_saf_src" });
        const exp = await safExportEmulatorBundleSectionsToCache(
          rootPath,
          platform,
          chosenCreateSections,
          safSrcTmp
        );
        if (!exp.ok) {
          throw new Error(exp.error ?? "Failed to read emulator files from Android SAF");
        }
        effectiveRoot = safSrcTmp;
      }

      const defaultName = `${platform}-portable-backup.zip`;
      if (exportToFile && host.is_android && isAndroidSafAvailable()) {
        const picked = await safPickDirectory();
        if (!picked.ok || !picked.uri) return;
        const tmpDir = await invoke<string>("sync_get_temp_dir", { prefix: "bundle_exp" });
        try {
          const cacheZip = `${tmpDir}/${defaultName}`;
          await invoke<SavedBundleInfo>("sync_create_backup_bundle", {
            platform,
            rootPath: effectiveRoot,
            destZip: cacheZip,
            sections: chosenCreateSections,
          });
          const push = await safPushFileFromCache(picked.uri, defaultName, cacheZip);
          if (!push.ok) throw new Error(push.error ?? "Failed to write bundle ZIP to Android folder");
          onNotice(`${t(locale, "bundleCreatedNotice")} ${defaultName}`);
        } finally {
          await invoke("cleanup_local_dir", { path: tmpDir }).catch(() => {});
        }
        return;
      }

      let destZip: string | null = null;
      if (exportToFile) {
        const picked = await save({
          defaultPath: defaultName,
          filters: [{ name: "ZIP", extensions: ["zip"] }],
        });
        if (!picked) return;
        destZip = picked;
      }

      const info = await invoke<SavedBundleInfo>("sync_create_backup_bundle", {
        platform,
        rootPath: effectiveRoot,
        destZip,
        sections: chosenCreateSections,
      });
      onNotice(`${t(locale, "bundleCreatedNotice")} ${info.file_name} (${formatBytes(info.size_bytes)})`);
      await refreshPanel();
    } catch (err) {
      onError(String(err));
    } finally {
      if (safSrcTmp) {
        await invoke("cleanup_local_dir", { path: safSrcTmp }).catch(() => {});
      }
      safSetKeepScreenOn(false);
      busy = false;
    }
  }

  async function openRestoreFromFile() {
    busy = true;
    let tempDir: string | null = null;
    try {
      let localZip: string | null = null;
      if (host.is_android && isAndroidSafAvailable()) {
        const picked = await safPickFile();
        if (!picked.ok || !picked.uri) return;
        tempDir = await invoke<string>("sync_get_temp_dir", { prefix: "bundle_imp" });
        const cacheZip = `${tempDir}/bundle.zip`;
        const pulled = await safPullDocumentToCache(picked.uri, cacheZip);
        if (!pulled.ok) throw new Error(pulled.error ?? "Failed to read selected ZIP");
        localZip = cacheZip;
      } else {
        const picked = await open({
          multiple: false,
          filters: [{ name: "ZIP", extensions: ["zip"] }],
        });
        if (typeof picked !== "string") return;
        localZip = picked;
      }
      const manifest = await invoke<EmulatorBackupBundleManifest>("sync_inspect_backup_bundle", {
        zipPath: localZip,
      });
      if (manifest.platform !== platform) {
        onError(`${t(locale, "bundlePlatformMismatch")} ${manifest.platform.toUpperCase()}`);
        return;
      }
      const sel: Record<string, boolean> = {};
      for (const s of manifest.sections) {
        sel[s.id] = true;
      }
      restoreModal = {
        zipPath: localZip,
        isTempCache: Boolean(tempDir),
        tempDir,
        manifest,
        selected: sel,
      };
      tempDir = null;
    } catch (err) {
      onError(String(err));
    } finally {
      if (tempDir) {
        await invoke("cleanup_local_dir", { path: tempDir }).catch(() => {});
      }
      busy = false;
    }
  }

  function openRestoreForSaved(bundle: SavedBundleInfo) {
    const sel: Record<string, boolean> = {};
    for (const s of bundle.manifest.sections) {
      sel[s.id] = true;
    }
    restoreModal = {
      zipPath: bundle.zip_path,
      isTempCache: false,
      tempDir: null,
      manifest: bundle.manifest,
      selected: sel,
    };
  }

  async function closeRestoreModal() {
    const cur = restoreModal;
    restoreModal = null;
    if (cur?.isTempCache && cur.tempDir) {
      await invoke("cleanup_local_dir", { path: cur.tempDir }).catch(() => {});
    }
  }

  async function confirmSelectiveRestore() {
    if (!restoreModal || !rootPath) return;
    const modal = restoreModal;
    const sections = modal.manifest.sections
      .filter((s) => modal.selected[s.id])
      .map((s) => s.id);
    if (sections.length === 0) return;

    busy = true;
    safSetKeepScreenOn(true);
    let safDstTmp: string | null = null;
    try {
      let targetRoot = rootPath;
      let safBaseSubPath = "";
      const isSaf = isContentUri(rootPath);
      if (isSaf) {
        if (
          !host.is_android ||
          !isAndroidSafAvailable() ||
          (platform !== "retroarch" && platform !== "ppsspp" && platform !== "ps2")
        ) {
          throw new Error(t(locale, "bundleDirectPathRequired"));
        }
        safDstTmp = await invoke<string>("sync_get_temp_dir", { prefix: "bundle_saf_dst" });
        // Export current local files for selected sections so pre-restore backup and Portable Merge
        // preserve this Android device's paths and video/audio drivers.
        const exp = await safExportEmulatorBundleSectionsToCache(
          rootPath,
          platform,
          sections,
          safDstTmp
        );
        if (!exp.ok) {
          throw new Error(exp.error ?? "Failed to read existing emulator files from Android SAF");
        }
        safBaseSubPath = exp.base_subpath ?? "";
        targetRoot = safDstTmp;
      }

      const res = await invoke<BundleRestoreResult>("sync_restore_backup_bundle", {
        zipPath: modal.zipPath,
        targetRoot,
        selectedSections: sections,
        expectedPlatform: platform,
      });

      if (isSaf && safDstTmp) {
        const synced = await safSyncStagingToTree(rootPath, safDstTmp, safBaseSubPath, []);
        if (!synced.ok) {
          throw new Error(synced.error ?? "Failed to write restored bundle files to Android SAF");
        }
      }

      await closeRestoreModal();
      onNotice(
        `${t(locale, "bundleRestoredNotice")} ${res.restored_sections.join(", ")} (${res.files_written} ${t(locale, "syncFilesUnit")})`
      );
      await refreshPanel();
      onRestored();
    } catch (err) {
      onError(String(err));
    } finally {
      if (safDstTmp) {
        await invoke("cleanup_local_dir", { path: safDstTmp }).catch(() => {});
      }
      safSetKeepScreenOn(false);
      busy = false;
    }
  }

  async function pushBundleOverLan(bundle: SavedBundleInfo) {
    if (!activePeerId) return;
    busy = true;
    safSetKeepScreenOn(true);
    try {
      await invoke("sync_push_bundle_to_peer", {
        deviceId: activePeerId,
        zipPath: bundle.zip_path,
      });
      onNotice(`${t(locale, "bundlePushedNotice")} (${bundle.file_name})`);
    } catch (err) {
      onError(String(err));
    } finally {
      safSetKeepScreenOn(false);
      busy = false;
      onTransferEnd?.();
    }
  }

  async function deleteSavedBundle(bundle: SavedBundleInfo) {
    try {
      await invoke("sync_delete_saved_bundle", { zipPath: bundle.zip_path });
      await refreshPanel();
    } catch (err) {
      onError(String(err));
    }
  }
</script>

<section class="flex flex-col gap-3">
  {#if !rootPath}
    <div class="neo-box p-4 flex items-center justify-between gap-3 flex-wrap bg-[var(--surface-alt)]">
      <p class="text-xs font-bold text-[var(--ink)]">
        {t(locale, "bundleNoRootHint")}
      </p>
      <button
        type="button"
        onclick={onOpenSettings}
        class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318]"
      >
        {t(locale, "settings")}
      </button>
    </div>
  {:else}
    <!-- Create Portable Bundle -->
    <div class="neo-box p-4 flex flex-col gap-3">
      <div class="flex flex-col gap-1">
        <h4 class="text-xs font-black uppercase text-[var(--ink)]">{t(locale, "bundleCreateTitle")}</h4>
        <p class="text-[11px] text-[var(--muted)]">{t(locale, "bundleCreateHint")}</p>
        {#if roots.length > 1}
          <select
            bind:value={selectedRootIdx}
            class="bg-[var(--bg)] border-2 border-[var(--frame)] px-2 py-1.5 text-[11px] font-mono text-[var(--ink)]"
          >
            {#each roots as r, idx (`${r.platform}:${r.path}`)}
              <option value={idx}>{r.label} ({r.path})</option>
            {/each}
          </select>
        {:else}
          <div class="text-[11px] font-mono text-[var(--muted)] break-all">{rootPath}</div>
        {/if}
      </div>

      {#if scanning}
        <div class="text-xs font-bold text-[var(--muted)]">{t(locale, "syncScanning")}</div>
      {:else if availableSections.length > 0}
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-2">
          {#each availableSections as sec (sec.id)}
            <label class="bg-[var(--bg)] border-2 border-[var(--frame)] p-2.5 flex items-start gap-2.5 cursor-pointer text-xs">
              <input
                type="checkbox"
                checked={Boolean(createSelected[sec.id])}
                onchange={(ev) => {
                  createSelected = {
                    ...createSelected,
                    [sec.id]: (ev.currentTarget as HTMLInputElement).checked,
                  };
                }}
                class="mt-0.5 w-4 h-4 accent-[var(--accent-yellow)]"
              />
              <div class="min-w-0 flex-1 flex flex-col gap-0.5">
                <div class="font-bold text-[var(--ink)] flex items-center gap-1.5 flex-wrap">
                  <span>{sectionLabel(sec.id)}</span>
                  {#if sec.uses_portable_merge}
                    <span class="px-1.5 py-0.5 text-[10px] font-black uppercase bg-[var(--accent-mint)] text-[#111318]">
                      {t(locale, "bundlePortableMergeTag")}
                    </span>
                  {/if}
                </div>
                <div class="text-[11px] font-mono text-[var(--muted)]">
                  {sec.file_count} {t(locale, "syncFilesUnit")} • {formatBytes(sec.size_bytes)}
                </div>
              </div>
            </label>
          {/each}
        </div>
      {/if}

      <div class="flex flex-wrap items-center gap-2">
        <button
          type="button"
          disabled={busy || chosenCreateSections.length === 0}
          onclick={() => createBundle(false)}
          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318] disabled:opacity-40"
        >
          {t(locale, "bundleCreateSaveBtn")}
        </button>
        <button
          type="button"
          disabled={busy || chosenCreateSections.length === 0}
          onclick={() => createBundle(true)}
          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-sky)] text-[#111318] disabled:opacity-40"
        >
          {t(locale, "bundleCreateExportBtn")}
        </button>
        <button
          type="button"
          disabled={busy}
          onclick={openRestoreFromFile}
          class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)] disabled:opacity-40"
        >
          {t(locale, "bundleRestoreFileBtn")}
        </button>
      </div>
    </div>
  {/if}

  <!-- Saved & LAN-received Bundles -->
  <div class="neo-box p-4 flex flex-col gap-2.5">
    <div class="text-xs font-black uppercase text-[var(--ink)]">
      {t(locale, "bundleSavedTitle")} ({savedBundles.length})
    </div>

    {#if savedBundles.length === 0}
      <p class="text-xs text-[var(--muted)]">{t(locale, "bundleSavedEmpty")}</p>
    {:else}
      <div class="flex flex-col gap-2">
        {#each savedBundles as bundle (bundle.zip_path)}
          <div class="bg-[var(--bg)] border-2 border-[var(--frame)] p-3 flex flex-col sm:flex-row sm:items-center justify-between gap-2.5">
            <div class="min-w-0 flex flex-col gap-1">
              <div class="text-xs font-black text-[var(--ink)] break-all">
                {bundle.manifest.source_device} • {formatDate(bundle.manifest.created_at)}
              </div>
              <div class="text-[11px] font-mono text-[var(--muted)] break-all">
                {bundle.file_name} • {formatBytes(bundle.size_bytes)} • {bundle.manifest.sections.map((s) => s.id).join(", ")}
              </div>
            </div>
            <div class="flex flex-wrap items-center gap-1.5">
              {#if rootPath}
                <button
                  type="button"
                  disabled={busy}
                  onclick={() => openRestoreForSaved(bundle)}
                  class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318] disabled:opacity-40"
                >
                  {t(locale, "bundleRestoreBtn")}
                </button>
              {/if}
              {#if activePeerId}
                <button
                  type="button"
                  disabled={busy}
                  onclick={() => pushBundleOverLan(bundle)}
                  class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--accent-sky)] text-[#111318] disabled:opacity-40"
                >
                  {t(locale, "bundlePushLanBtn")}
                </button>
              {/if}
              <button
                type="button"
                disabled={busy}
                onclick={() => deleteSavedBundle(bundle)}
                class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--accent-coral)] text-[#111318] disabled:opacity-40"
              >
                {t(locale, "syncDeleteBackupBtn")}
              </button>
            </div>
          </div>
        {/each}
      </div>
    {/if}
  </div>
</section>

<!-- Selective Restore Modal -->
{#if restoreModal}
  <div
    role="presentation"
    transition:fade={{ duration: 150 }}
    onclick={(ev) => {
      if (ev.target === ev.currentTarget && !busy) void closeRestoreModal();
    }}
    class="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-2 sm:p-4"
  >
    <div
      role="dialog"
      aria-modal="true"
      transition:fly={{ y: 18, duration: 190, easing: cubicOut }}
      class="neo-box w-full max-w-lg max-h-[85vh] flex flex-col overflow-hidden"
    >
      <div class="border-b-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] font-black uppercase text-sm">
        {t(locale, "bundleRestoreModalTitle")}
      </div>
      <div class="p-4 flex flex-col gap-3 overflow-y-auto text-xs">
        <p class="font-bold text-[var(--muted)]">{t(locale, "bundleRestoreModalNote")}</p>
        <div class="text-[11px] font-mono text-[var(--muted)]">
          {restoreModal.manifest.source_device} • {formatDate(restoreModal.manifest.created_at)}
        </div>
        <div class="flex flex-col gap-2">
          {#each restoreModal.manifest.sections as sec (sec.id)}
            <label class="bg-[var(--bg)] border-2 border-[var(--frame)] p-2.5 flex items-start gap-2.5 cursor-pointer">
              <input
                type="checkbox"
                checked={Boolean(restoreModal.selected[sec.id])}
                onchange={(ev) => {
                  if (!restoreModal) return;
                  restoreModal = {
                    ...restoreModal,
                    selected: {
                      ...restoreModal.selected,
                      [sec.id]: (ev.currentTarget as HTMLInputElement).checked,
                    },
                  };
                }}
                class="mt-0.5 w-4 h-4 accent-[var(--accent-yellow)]"
              />
              <div class="min-w-0 flex-1 flex flex-col gap-0.5">
                <div class="font-bold text-[var(--ink)] flex items-center gap-1.5 flex-wrap">
                  <span>{sectionLabel(sec.id)}</span>
                  {#if sec.uses_portable_merge}
                    <span class="px-1.5 py-0.5 text-[10px] font-black uppercase bg-[var(--accent-mint)] text-[#111318]">
                      {t(locale, "bundlePortableMergeTag")}
                    </span>
                  {/if}
                </div>
                <div class="text-[11px] font-mono text-[var(--muted)]">
                  {sec.file_count} {t(locale, "syncFilesUnit")} • {formatBytes(sec.size_bytes)}
                </div>
              </div>
            </label>
          {/each}
        </div>
      </div>
      <div class="border-t-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] flex justify-end gap-2">
        <button
          type="button"
          disabled={busy}
          onclick={() => void closeRestoreModal()}
          class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
        >
          {t(locale, "syncCancel")}
        </button>
        <button
          type="button"
          disabled={busy || !restoreModal.manifest.sections.some((s) => restoreModal?.selected[s.id])}
          onclick={confirmSelectiveRestore}
          class="neo-btn neo-btn-dark-border px-4 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318] disabled:opacity-40"
        >
          {t(locale, "bundleRestoreConfirmBtn")}
        </button>
      </div>
    </div>
  </div>
{/if}
