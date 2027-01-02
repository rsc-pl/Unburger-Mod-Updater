<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import {
    isPermissionGranted,
    requestPermission,
    sendNotification,
  } from "@tauri-apps/plugin-notification";
  import { onMount, tick } from "svelte";
  import { cubicOut } from "svelte/easing";
  import { fly } from "svelte/transition";
  import GameCard from "./lib/components/GameCard.svelte";
  import InstallPanel from "./lib/components/InstallPanel.svelte";
  import SettingsModal from "./lib/components/SettingsModal.svelte";
  import AndroidPermissionsModal from "./lib/components/AndroidPermissionsModal.svelte";
  import SyncPanel from "./lib/components/SyncPanel.svelte";
  import {
    isAndroidSafAvailable,
    isContentUri,
    safConfigureBackgroundChecks,
    safExportTreeSubdirToCache,
    safGetNativeLibDir,
    safInspectSwitchTree,
    safInstallApk,
    safOpenExternalUrl,
    safPushFileFromCache,
    safReplaceTreeSubdirFromStaging,
    safSetKeepScreenOn,
    safSyncStagingToTree,
  } from "./lib/androidSaf";
  import { DEFAULT_CATALOG_URL } from "./lib/config";
  import { detectInitialLocale, formatUpdatesBanner, t, type Locale } from "./lib/i18n";
  import type {
    CatalogIndex,
    CatalogSyncPayload,
    DetectedLocation,
    GameEntry,
    HostInfo,
    InstallationRecord,
    PlatformBadge,
    SwitchProfileInfo,
    SyncSafBridgeRequestEvent,
    SyncStatusPayload,
    TargetEntry,
    UntrackedCatalogMod,
    UpdateSummary,
  } from "./lib/types";

  let host = $state<HostInfo>({
    os: "linux",
    arch: "x86_64",
    host_key: "linux-x64",
    app_version: "0.4.0",
    is_android: false,
  });

  let locale = $state<Locale>(detectInitialLocale());
  let theme = $state<"dark" | "light">("dark");
  let catalogUrl = $state(DEFAULT_CATALOG_URL);
  let notificationsEnabled = $state(true);
  let wineCommand = $state("");
  let switch1Dirs = $state<string[]>([]);
  let separateSwitch2 = $state(false);
  let switch2Dirs = $state<string[]>([]);
  let preferredProfile = $state("");
  let detectedProfiles = $state<SwitchProfileInfo[]>([]);
  let syncPort = $state(39445);

  function parseDirList(jsonStr: string | undefined, legacySingle: string | undefined): string[] {
    const out: string[] = [];
    if (jsonStr) {
      try {
        const arr = JSON.parse(jsonStr);
        if (Array.isArray(arr)) {
          for (const item of arr) {
            if (typeof item === "string" && item.trim() && !out.includes(item.trim())) {
              out.push(item.trim());
            }
          }
        }
      } catch {
        // Ignore malformed saved JSON.
      }
    }
    const single = (legacySingle ?? "").trim();
    if (single && !out.includes(single)) {
      out.unshift(single);
    }
    return out;
  }

  let catalog = $state<CatalogIndex | null>(null);
  let installations = $state<InstallationRecord[]>([]);
  let updates = $state<UpdateSummary>({ items: [], available_count: 0, app_update: null });
  let detectedSwitchEmus = $state<DetectedLocation[]>([]);

  let syncState = $state<"idle" | "fresh" | "cached" | "offline">("idle");
  let syncError = $state<string | null>(null);
  let syncing = $state(false);

  let platformFilter = $state<"all" | PlatformBadge>("all");
  let navFilter = $state<"all" | "updates" | "installed">("all");
  let sortMode = $state<"newest" | "name">("newest");
  let query = $state("");
  let selectedGameId = $state<string | null>(null);
  let savedScrollY = $state(0);
  let settingsVersion = $state(0);
  let showSettings = $state(false);
  let showSync = $state(false);
  let showAndroidOnboarding = $state(false);

  let appUpdating = $state(false);
  let appUpdatePct = $state<number | null>(null);
  let appUpdateNotice = $state<string | null>(null);
  let appUpdateError = $state<string | null>(null);

  async function selectGame(id: string) {
    savedScrollY = typeof window !== "undefined" ? window.scrollY : 0;
    selectedGameId = id;
    await tick();
    if (typeof window !== "undefined") {
      window.scrollTo({ top: 0, behavior: "smooth" });
    }
  }

  async function closeGameView() {
    selectedGameId = null;
    await tick();
    if (typeof window !== "undefined") {
      window.scrollTo({ top: savedScrollY, behavior: "instant" as ScrollBehavior });
    }
  }

  const SUPPORT_URL = "https://okuribito-shop.fourthwall.com/";

  async function openSupportLink() {
    if (isAndroidSafAvailable()) {
      const res = safOpenExternalUrl(SUPPORT_URL);
      if (res.ok) return;
    }
    try {
      await invoke("open_external_url", { url: SUPPORT_URL });
    } catch {
      if (typeof window !== "undefined") {
        window.open(SUPPORT_URL, "_blank", "noopener,noreferrer");
      }
    }
  }

  function handleWindowKeydown(ev: KeyboardEvent) {
    if (ev.key === "Escape" && selectedGameId && !showSettings && !showAndroidOnboarding) {
      closeGameView();
    }
  }

  async function startAppSelfUpdate() {
    const upd = updates.app_update;
    if (!upd) return;
    const asset = upd.assets?.[host.host_key];
    if (!asset) {
      if (typeof window !== "undefined" && upd.release_url) {
        window.open(upd.release_url, "_blank", "noopener,noreferrer");
      }
      return;
    }

    appUpdating = true;
    appUpdatePct = 0;
    appUpdateError = null;
    appUpdateNotice = t(locale, "appUpdateDownloading");
    let unlisten: (() => void) | null = null;
    try {
      unlisten = await listen<{ downloaded_bytes: number; total_bytes?: number }>(
        "mod://app-update-progress",
        (ev) => {
          if (ev.payload.total_bytes && ev.payload.total_bytes > 0) {
            appUpdatePct = Math.min(
              100,
              Math.round((ev.payload.downloaded_bytes / ev.payload.total_bytes) * 100)
            );
          }
        }
      );
      const res = await invoke<{ mode: string; path: string }>("download_and_apply_app_update", {
        asset,
      });
      appUpdatePct = 100;
      if (res.mode === "android_apk") {
        const inst = safInstallApk(res.path);
        if (!inst.ok) {
          throw new Error(inst.error ?? "Failed to open Android APK installer");
        }
        appUpdateNotice = t(locale, "appUpdateAndroidPrompt");
      } else if (res.mode === "replaced_restart") {
        appUpdateNotice = t(locale, "appUpdateRestartHint");
      } else {
        appUpdateNotice = `${t(locale, "appUpdateDownloadedTo")}: ${res.path}`;
      }
    } catch (err) {
      appUpdateError = String(err);
      appUpdateNotice = null;
    } finally {
      appUpdating = false;
      unlisten?.();
    }
  }

  const filteredGames = $derived.by(() => {
    if (!catalog) return [];
    const list = catalog.games.filter((g) => {
      if (platformFilter !== "all" && !g.targets.some((x) => x.platform_badge === platformFilter)) {
        return false;
      }
      if (navFilter === "updates") {
        const hasUpd = updates.items.some(
          (u) => u.game_id === g.id && u.kind === "update_available"
        );
        if (!hasUpd) return false;
      }
      if (navFilter === "installed") {
        if (!installations.some((i) => i.game_id === g.id)) return false;
      }
      if (query.trim()) {
        const q = query.toLowerCase();
        if (!g.title.toLowerCase().includes(q) && !g.id.toLowerCase().includes(q)) return false;
      }
      return true;
    });
    return [...list].sort((a, b) => {
      if (sortMode === "newest") {
        const ta = Date.parse(a.latest_release.published_at || "") || 0;
        const tb = Date.parse(b.latest_release.published_at || "") || 0;
        if (tb !== ta) return tb - ta;
      }
      return (a.sort_title ?? a.title).localeCompare(b.sort_title ?? b.title);
    });
  });

  const interruptedInstalls = $derived(
    installations.filter((i) => i.status === "rollback_needed")
  );

  async function toggleQuickLocale() {
    locale = locale === "pl" ? "en" : "pl";
    try {
      await invoke("set_setting", { key: "locale", value: locale });
    } catch {
      // Ignore outside Tauri runtime.
    }
  }

  async function handleRecover(id: number) {
    try {
      await invoke("recover_interrupted", { installationId: id });
      await syncNow(false);
    } catch (err) {
      syncError = String(err);
    }
  }

  const selectedGame = $derived(
    selectedGameId && catalog
      ? catalog.games.find((g) => g.id === selectedGameId) ?? null
      : null
  );

  async function notifyStartupUpdates(count: number) {
    if (!notificationsEnabled || count <= 0) return;
    try {
      let granted = await isPermissionGranted();
      if (!granted) {
        const permission = await requestPermission();
        granted = permission === "granted";
      }
      if (granted) {
        sendNotification({
          title: t(locale, "appUpdateNotificationTitle"),
          body: formatUpdatesBanner(locale, count),
        });
      }
    } catch {
      // System notifications may be unavailable in headless or restricted sessions.
    }
  }

  const RESUME_RECHECK_MS = 5 * 60 * 1000;
  let lastSyncAtMs = 0;

  let untrackedMods = $state<UntrackedCatalogMod[]>([]);
  let untrackedDismissed = $state(false);
  let showBatchUpdateModal = $state(false);
  let batchUpdating = $state(false);
  let batchUpdateProgress = $state<{
    done: number;
    total: number;
    currentTitle: string;
    errors: string[];
  } | null>(null);
  let batchUpdateNotice = $state<string | null>(null);

  interface BatchModUpdateEntry {
    game: GameEntry;
    target: TargetEntry;
    installation: InstallationRecord;
    latestVersion: string;
  }

  const batchModUpdatePlan = $derived.by((): BatchModUpdateEntry[] => {
    if (!catalog) return [];
    const list: BatchModUpdateEntry[] = [];
    for (const u of updates.items) {
      if (u.kind !== "update_available") continue;
      const game = catalog.games.find((g) => g.id === u.game_id);
      const inst = installations.find(
        (i) => i.game_id === u.game_id && i.target_id === u.target_id && i.status === "installed"
      );
      if (!game || !inst || !inst.install_path || inst.install_path.startsWith("external://")) {
        continue;
      }
      const target = game.targets.find((t) => t.id === inst.target_id);
      if (!target) continue;
      if (target.target_kind !== "switch_layeredfs" && target.target_kind !== "pc_dir") {
        continue;
      }
      list.push({
        game,
        target,
        installation: inst,
        latestVersion: u.latest_version ?? game.latest_release.version,
      });
    }
    return list;
  });

  async function scanUntrackedMods(index: CatalogIndex | null) {
    if (!index || host.is_android) {
      untrackedMods = [];
      return;
    }
    try {
      const extra = [...switch1Dirs, ...switch2Dirs].filter((d) => d && !isContentUri(d));
      untrackedMods = await invoke<UntrackedCatalogMod[]>("detect_untracked_mods", {
        catalog: index,
        extraSwitchDirs: extra,
      });
    } catch {
      untrackedMods = [];
    }
  }

  async function adoptUntrackedMod(item: UntrackedCatalogMod) {
    const game = catalog?.games.find((g) => g.id === item.game_id);
    const tag = game?.latest_release.tag ?? `v${item.latest_version}`;
    try {
      await invoke("adopt_detected_mod", {
        input: {
          game_id: item.game_id,
          target_id: item.target_id,
          install_path: item.install_path,
          install_kind: item.install_kind,
          tag,
          version: item.latest_version,
          title_id: item.title_id ?? null,
          mod_folder_name: item.mod_folder_name ?? null,
        },
      });
      untrackedMods = untrackedMods.filter(
        (u) => !(u.game_id === item.game_id && u.target_id === item.target_id)
      );
      await syncNow(false);
    } catch (err) {
      syncError = String(err);
    }
  }

  async function runBatchModUpdates() {
    const queue = [...batchModUpdatePlan];
    if (queue.length === 0 || batchUpdating) return;
    batchUpdating = true;
    batchUpdateNotice = null;
    batchUpdateProgress = {
      done: 0,
      total: queue.length,
      currentTitle: queue[0].game.title,
      errors: [],
    };
    safSetKeepScreenOn(true);
    let succeeded = 0;
    const errors: string[] = [];
    try {
      for (let idx = 0; idx < queue.length; idx++) {
        const entry = queue[idx];
        batchUpdateProgress = {
          done: idx,
          total: queue.length,
          currentTitle: entry.game.title,
          errors: [...errors],
        };
        try {
          if (
            isAndroidSafAvailable() &&
            isContentUri(entry.installation.install_path)
          ) {
            const prep = await invoke<{
              payload: {
                payload_dir: string;
                dest_subdir?: string | null;
                mod_folder_name?: string | null;
                previous_rel_paths: string[];
              };
              asset_name: string;
              asset_sha256: string;
            }>("prepare_android_saf_install", {
              game: entry.game,
              target: entry.target,
              treeUri: entry.installation.install_path,
            });
            try {
              let baseSubPath = "";
              let chosenTid: string | null = entry.installation.title_id ?? null;
              let installKind = "pc_dir_saf";
              if (entry.target.target_kind === "switch_layeredfs") {
                const insp = await safInspectSwitchTree(
                  entry.installation.install_path,
                  entry.target.switch_meta?.title_ids.map((x) => x.id) ?? []
                );
                const defTid =
                  entry.target.switch_meta?.title_ids.find((x) => x.default)?.id ??
                  entry.target.switch_meta?.title_ids[0]?.id ??
                  "";
                chosenTid = (chosenTid || defTid).toUpperCase();
                const modFolder =
                  prep.payload.mod_folder_name ??
                  entry.target.switch_meta?.mod_folder_name ??
                  entry.game.id;
                const prefix = insp.base_subpath ? `${insp.base_subpath}/` : "";
                baseSubPath =
                  insp.layout === "atmosphere_sd"
                    ? `${prefix}${chosenTid}`
                    : `${prefix}${chosenTid}/${modFolder}`;
                installKind = "switch_saf";
              } else if (prep.payload.dest_subdir) {
                baseSubPath = prep.payload.dest_subdir.replace(/^\/+|\/+$/g, "");
              }
              const syncRes = await safSyncStagingToTree(
                entry.installation.install_path,
                prep.payload.payload_dir,
                baseSubPath,
                prep.payload.previous_rel_paths
              );
              if (!syncRes.ok) {
                throw new Error(syncRes.error ?? "SAF copy failed");
              }
              await invoke("record_android_saf_install", {
                input: {
                  game_id: entry.game.id,
                  target_id: entry.target.id,
                  tree_uri: entry.installation.install_path,
                  install_kind: installKind,
                  tag: entry.game.latest_release.tag,
                  version: entry.game.latest_release.version,
                  asset_name: prep.asset_name,
                  asset_sha256: prep.asset_sha256,
                  title_id: chosenTid,
                  mod_folder_name: prep.payload.mod_folder_name ?? null,
                  installed_rel_paths: syncRes.rel_paths ?? [],
                },
              });
            } finally {
              await invoke("cleanup_local_dir", { path: prep.payload.payload_dir }).catch(() => {});
            }
          } else {
            const defaultCliArgs: string[] = [];
            for (const opt of entry.target.cli_options ?? []) {
              const chosen = opt.default_enabled ? opt.args_when_enabled : opt.args_when_disabled;
              if (chosen && chosen.length > 0) {
                defaultCliArgs.push(...chosen);
              }
            }
            await invoke("install_or_update_mod", {
              input: {
                game: entry.game,
                target: entry.target,
                target_dir: entry.installation.install_path,
                source_disc_path: null,
                output_disc_dir: null,
                explicit_title_id: entry.installation.title_id ?? null,
                bundled_bin_dir: isAndroidSafAvailable() ? safGetNativeLibDir() || null : null,
                extra_cli_args: defaultCliArgs,
              },
            });
          }
          succeeded += 1;
        } catch (err) {
          errors.push(`${entry.game.title}: ${String(err)}`);
        }
      }
      batchUpdateProgress = {
        done: queue.length,
        total: queue.length,
        currentTitle: "",
        errors: [...errors],
      };
      await syncNow(false);
      batchUpdateNotice = `${t(locale, "updateAllDoneSummary")} ${succeeded}/${queue.length}`;
      if (errors.length === 0) {
        showBatchUpdateModal = false;
      }
    } finally {
      safSetKeepScreenOn(false);
      batchUpdating = false;
    }
  }

  async function syncNow(notifyOnUpdates = false) {
    if (!catalogUrl.trim() || syncing) return;
    syncing = true;
    syncError = null;
    try {
      const payload = await invoke<CatalogSyncPayload>("sync_catalog", {
        catalogUrl: catalogUrl.trim(),
      });
      catalog = payload.index;
      installations = payload.installations;
      updates = payload.updates;
      syncState = payload.offline ? "offline" : payload.from_cache ? "cached" : "fresh";
      lastSyncAtMs = Date.now();
      void scanUntrackedMods(payload.index);
      if (notifyOnUpdates && payload.updates.available_count > 0) {
        await notifyStartupUpdates(payload.updates.available_count);
      }
    } catch (err) {
      syncError = String(err);
    } finally {
      syncing = false;
    }
  }

  function handleResumeOrOnline() {
    if (!catalogUrl.trim() || syncing) return;
    const isOfflineBefore = syncState === "offline";
    if (isOfflineBefore || Date.now() - lastSyncAtMs >= RESUME_RECHECK_MS) {
      void syncNow(false);
    }
  }

  function handleVisibilityChange() {
    if (document.visibilityState === "visible") {
      handleResumeOrOnline();
    }
  }

  async function saveSettings(vals: {
    locale: Locale;
    theme: "dark" | "light";
    catalogUrl: string;
    notificationsEnabled: boolean;
    wineCommand: string;
    switch1Dirs: string[];
    separateSwitch2: boolean;
    switch2Dirs: string[];
    preferredProfile: string;
    syncPort: number;
  }) {
    locale = vals.locale;
    theme = vals.theme;
    catalogUrl = vals.catalogUrl;
    notificationsEnabled = vals.notificationsEnabled;
    wineCommand = vals.wineCommand;
    switch1Dirs = vals.switch1Dirs;
    separateSwitch2 = vals.separateSwitch2;
    switch2Dirs = vals.switch2Dirs;
    preferredProfile = vals.preferredProfile;
    syncPort = vals.syncPort;
    document.documentElement.dataset.theme = theme;

    try {
      await Promise.all([
        invoke("set_setting", { key: "locale", value: locale }),
        invoke("set_setting", { key: "theme", value: theme }),
        invoke("set_setting", { key: "catalog_url", value: catalogUrl }),
        invoke("set_setting", {
          key: "startup_notifications",
          value: notificationsEnabled ? "true" : "false",
        }),
        invoke("set_setting", { key: "wine_command", value: wineCommand }),
        invoke("set_setting", { key: "default_switch1_dir", value: switch1Dirs[0] ?? "" }),
        invoke("set_setting", { key: "switch1_dirs_json", value: JSON.stringify(switch1Dirs) }),
        invoke("set_setting", {
          key: "separate_switch2_emu",
          value: separateSwitch2 ? "true" : "false",
        }),
        invoke("set_setting", { key: "default_switch2_dir", value: switch2Dirs[0] ?? "" }),
        invoke("set_setting", { key: "switch2_dirs_json", value: JSON.stringify(switch2Dirs) }),
        invoke("sync_set_preferred_profile", { profileId: preferredProfile }),
        invoke("sync_set_port", { port: syncPort }),
      ]);
    } catch {
      // Ignore persistence errors outside Tauri runtime.
    }

    if (host.is_android && isAndroidSafAvailable()) {
      safConfigureBackgroundChecks(notificationsEnabled, catalogUrl, host.db_path ?? "", locale);
    }

    if (catalogUrl) {
      await syncNow(false);
    }
    settingsVersion += 1;
  }

  async function completeAndroidOnboarding() {
    showAndroidOnboarding = false;
    try {
      await invoke("set_setting", { key: "android_onboarding_done", value: "true" });
    } catch {
      // Ignore outside Tauri runtime.
    }
    if (host.is_android && isAndroidSafAvailable()) {
      safConfigureBackgroundChecks(notificationsEnabled, catalogUrl, host.db_path ?? "", locale);
    }
  }

  async function savePickedSwitch1FromOnboarding(uri: string) {
    const clean = uri.trim();
    if (!clean) return;
    switch1Dirs = [clean, ...switch1Dirs.filter((d) => d !== clean)];
    try {
      await Promise.all([
        invoke("set_setting", { key: "default_switch1_dir", value: clean }),
        invoke("set_setting", { key: "switch1_dirs_json", value: JSON.stringify(switch1Dirs) }),
      ]);
    } catch {
      // Ignore outside Tauri runtime.
    }
  }

  onMount(async () => {
    document.documentElement.dataset.theme = theme;
    try {
      host = await invoke<HostInfo>("get_host_info");
      detectedSwitchEmus = await invoke<DetectedLocation[]>("detect_switch_locations");
      const saved = await invoke<Record<string, string>>("get_settings_map", {
        keys: [
          "locale",
          "theme",
          "catalog_url",
          "startup_notifications",
          "wine_command",
          "default_switch1_dir",
          "switch1_dirs_json",
          "separate_switch2_emu",
          "default_switch2_dir",
          "switch2_dirs_json",
          "sync_preferred_profile",
          "sync_port",
          "android_onboarding_done",
        ],
      });
      if (saved.locale === "pl" || saved.locale === "en") locale = saved.locale;
      if (saved.theme === "dark" || saved.theme === "light") {
        theme = saved.theme;
        document.documentElement.dataset.theme = theme;
      }
      const savedUrl = (saved.catalog_url ?? "").trim();
      const isStaleLocalUrl =
        savedUrl.startsWith("http://127.0.0.1") || savedUrl.startsWith("http://localhost");
      if (savedUrl && !(isStaleLocalUrl && DEFAULT_CATALOG_URL)) {
        catalogUrl = savedUrl;
      } else if (DEFAULT_CATALOG_URL) {
        catalogUrl = DEFAULT_CATALOG_URL;
        if (isStaleLocalUrl) {
          await invoke("set_setting", { key: "catalog_url", value: DEFAULT_CATALOG_URL });
        }
      }
      if (saved.startup_notifications) {
        notificationsEnabled = saved.startup_notifications !== "false";
      }
      if (saved.wine_command) wineCommand = saved.wine_command;
      switch1Dirs = parseDirList(saved.switch1_dirs_json, saved.default_switch1_dir);
      if (saved.separate_switch2_emu) separateSwitch2 = saved.separate_switch2_emu === "true";
      switch2Dirs = parseDirList(saved.switch2_dirs_json, saved.default_switch2_dir);
      if (saved.sync_preferred_profile) preferredProfile = saved.sync_preferred_profile;
      if (saved.sync_port) {
        const p = Number.parseInt(saved.sync_port, 10);
        if (Number.isInteger(p) && p >= 1024 && p <= 65535) syncPort = p;
      }

      try {
        const st = await invoke<SyncStatusPayload>("sync_get_status");
        detectedProfiles = st.detected_profiles;
      } catch {
        // Ignore if sync status is unavailable.
      }

      if (host.is_android && isAndroidSafAvailable()) {
        listen<SyncSafBridgeRequestEvent>("sync://saf-bridge-request", async (ev) => {
          const req = ev.payload;
          try {
            if (req.op === "export") {
              const res = await safExportTreeSubdirToCache(
                req.tree_uri,
                req.rel_path,
                req.local_dir
              );
              await invoke("sync_complete_saf_bridge_request", {
                reqId: req.req_id,
                ok: res.ok && Boolean(res.exists),
                error: res.error ?? (res.exists ? null : "SAF folder not found"),
              });
            } else if (req.op === "replace") {
              const res = await safReplaceTreeSubdirFromStaging(
                req.tree_uri,
                req.rel_path,
                req.local_dir
              );
              await invoke("sync_complete_saf_bridge_request", {
                reqId: req.req_id,
                ok: res.ok,
                error: res.error ?? null,
              });
            } else if (req.op === "push_file") {
              const res = await safPushFileFromCache(
                req.tree_uri,
                req.rel_path,
                req.local_dir
              );
              await invoke("sync_complete_saf_bridge_request", {
                reqId: req.req_id,
                ok: res.ok,
                error: res.error ?? null,
              });
            } else {
              await invoke("sync_complete_saf_bridge_request", {
                reqId: req.req_id,
                ok: false,
                error: `Unsupported SAF bridge op: ${req.op}`,
              });
            }
          } catch (err) {
            await invoke("sync_complete_saf_bridge_request", {
              reqId: req.req_id,
              ok: false,
              error: String(err),
            }).catch(() => {});
          }
        }).catch(() => {});
      }

      if (host.is_android && isAndroidSafAvailable()) {
        safConfigureBackgroundChecks(notificationsEnabled, catalogUrl, host.db_path ?? "", locale);
        if (saved.android_onboarding_done !== "true") {
          showAndroidOnboarding = true;
        }
      }

      if (catalogUrl) {
        await syncNow(true);
      } else {
        installations = await invoke<InstallationRecord[]>("list_installations");
      }
    } catch {
      // Running outside Tauri shell.
    }
  });
</script>

<svelte:window onkeydown={handleWindowKeydown} ononline={handleResumeOrOnline} />
<svelte:document onvisibilitychange={handleVisibilityChange} />

<div class="min-h-screen flex flex-col pb-16 sm:pb-6">
  <div class="max-w-6xl w-full mx-auto p-3 sm:p-5 flex flex-col gap-4 flex-1">
    <header class="neo-header-enter neo-accent px-4 py-3 flex items-center justify-between gap-3 flex-wrap bg-[var(--accent-yellow)]">
      <div class="flex items-center gap-3">
        <span class="bg-[#111318] text-[var(--accent-yellow)] px-2.5 py-1 font-black text-base">UMU</span>
        <div>
          <h1 class="font-black uppercase text-base sm:text-lg leading-none text-[#111318]">{t(locale, "appTitle")}</h1>
          <span class="text-[11px] font-mono font-bold text-[#111318]/80">v{host.app_version} • {host.os}</span>
        </div>
      </div>

      <div class="flex items-center gap-2 flex-wrap">
        {#if syncState !== "idle"}
          <span class="bg-[#111318] text-[#f3efe6] px-2.5 py-1 text-[11px] font-mono font-bold uppercase">
            {syncState === "offline"
              ? t(locale, "syncOffline")
              : syncState === "cached"
                ? t(locale, "syncCached")
                : t(locale, "syncFresh")}
          </span>
        {/if}
        <button
          type="button"
          onclick={openSupportLink}
          title={t(locale, "supportUs")}
          class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--accent-coral)] text-[#111318] inline-flex items-center gap-1.5"
        >
          <svg
            viewBox="0 0 24 24"
            class="w-3.5 h-3.5 fill-current shrink-0"
            aria-hidden="true"
          >
            <path
              d="M12 21.35l-1.45-1.32C5.4 15.36 2 12.28 2 8.5 2 5.42 4.42 3 7.5 3c1.74 0 3.41.81 4.5 2.09C13.09 3.81 14.76 3 16.5 3 19.58 3 22 5.42 22 8.5c0 3.78-3.4 6.86-8.55 11.54L12 21.35z"
            />
          </svg>
          <span>{t(locale, "supportUs")}</span>
        </button>
        <button
          type="button"
          onclick={toggleQuickLocale}
          class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--surface)] text-[var(--ink)]"
        >
          {locale.toUpperCase()}
        </button>
        <button
          type="button"
          onclick={() => syncNow(false)}
          disabled={syncing || !catalogUrl}
          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--surface)] text-[var(--ink)] disabled:opacity-50 inline-flex items-center gap-1.5"
        >
          {#if syncing}
            <span class="neo-spinner" aria-hidden="true"></span>
          {/if}
          <span>{t(locale, "refresh")}</span>
        </button>
        <button
          type="button"
          onclick={() => (showSettings = true)}
          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--surface)] text-[var(--ink)]"
        >
          {t(locale, "settings")}
        </button>
        <button
          type="button"
          onclick={() => (showSync = !showSync)}
          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs {showSync ? 'bg-[var(--accent-mint)] text-[#111318]' : 'bg-[var(--surface)] text-[var(--ink)]'}"
        >
          {t(locale, "syncTab")}
        </button>
      </div>
    </header>

    {#if interruptedInstalls.length > 0}
      <div class="neo-accent px-4 py-3 bg-[var(--accent-coral)] flex items-center justify-between gap-3 flex-wrap">
        <div class="text-xs font-black uppercase">
          {t(locale, "rollbackTitle")}: {interruptedInstalls.map((x) => x.game_id).join(", ")}
        </div>
        <div class="flex gap-2">
          {#each interruptedInstalls as broken (broken.id)}
            <button
              type="button"
              onclick={() => handleRecover(broken.id)}
              class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318]"
            >
              {t(locale, "rollbackAction")} ({broken.game_id})
            </button>
          {/each}
        </div>
      </div>
    {/if}

    {#if updates.app_update}
      <div
        transition:fly={{ y: -8, duration: 190, easing: cubicOut }}
        class="neo-accent px-4 py-3 bg-[var(--accent-sky)] flex flex-col gap-2 text-xs font-black"
      >
        <div class="flex items-center justify-between gap-3 flex-wrap">
          <div class="flex flex-col gap-0.5 min-w-0">
            <span class="uppercase">
              {t(locale, "appUpdateBanner")}: v{host.app_version} → {updates.app_update.tag}
            </span>
            {#if appUpdateNotice}
              <span class="text-[11px] font-bold normal-case">{appUpdateNotice}</span>
            {/if}
            {#if appUpdateError}
              <span class="text-[11px] font-bold normal-case text-[#7f1d1d] break-all">{appUpdateError}</span>
            {/if}
          </div>
          <button
            type="button"
            disabled={appUpdating}
            onclick={startAppSelfUpdate}
            class="neo-btn neo-btn-dark-border px-3.5 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318] disabled:opacity-50 inline-flex items-center gap-1.5 w-full sm:w-auto justify-center"
          >
            {#if appUpdating}
              <span class="neo-spinner" aria-hidden="true"></span>
            {/if}
            <span>{t(locale, "appUpdateInstallBtn")}</span>
          </button>
        </div>
        {#if appUpdating && appUpdatePct !== null}
          <div class="neo-progress-track">
            <div
              class="neo-progress-fill bg-[var(--accent-yellow)]"
              style="transform: scaleX({Math.max(0, Math.min(1, appUpdatePct / 100))})"
            >
              <div class="neo-progress-stripes"></div>
            </div>
          </div>
        {/if}
      </div>
    {/if}

    {#if updates.available_count > 0}
      <div class="neo-accent px-4 py-3 bg-[var(--accent-coral)] flex items-center justify-between gap-3 flex-wrap">
        <strong class="text-sm font-black uppercase">
          {formatUpdatesBanner(locale, updates.available_count)}
        </strong>
        <div class="flex items-center gap-2 flex-wrap">
          {#if batchModUpdatePlan.length > 0}
            <button
              type="button"
              disabled={batchUpdating}
              onclick={() => {
                batchUpdateProgress = null;
                showBatchUpdateModal = true;
              }}
              class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318] disabled:opacity-50"
            >
              {t(locale, "updateAllBtn")} ({batchModUpdatePlan.length})
            </button>
          {/if}
          <button
            type="button"
            onclick={() => (navFilter = navFilter === "updates" ? "all" : "updates")}
            class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318]"
          >
            {navFilter === "updates" ? t(locale, "showAll") : t(locale, "showUpdates")}
          </button>
        </div>
      </div>
    {/if}

    {#if batchUpdateNotice}
      <div class="neo-accent px-4 py-2.5 bg-[var(--accent-mint)] text-xs font-black flex items-center justify-between gap-2">
        <span>{batchUpdateNotice}</span>
        <button
          type="button"
          onclick={() => (batchUpdateNotice = null)}
          class="px-1.5 py-0.5 border border-[#111318] text-[10px] font-black uppercase"
        >
          ✕
        </button>
      </div>
    {/if}

    {#if !showSync && !selectedGame && !untrackedDismissed && untrackedMods.length > 0}
      <section class="neo-box p-3.5 bg-[var(--surface-alt)] flex flex-col gap-2.5">
        <div class="flex items-start justify-between gap-2 flex-wrap">
          <div class="flex flex-col gap-0.5">
            <strong class="text-xs font-black uppercase text-[var(--ink)]">
              {t(locale, "untrackedBannerTitle")} ({untrackedMods.length})
            </strong>
            <span class="text-[11px] text-[var(--muted)]">
              {t(locale, "untrackedBannerDesc")}
            </span>
          </div>
          <button
            type="button"
            onclick={() => (untrackedDismissed = true)}
            class="neo-btn px-2.5 py-1 text-[11px] bg-[var(--surface)] text-[var(--ink)]"
          >
            {t(locale, "untrackedDismissBtn")}
          </button>
        </div>
        <div class="flex flex-col gap-1.5">
          {#each untrackedMods as item (`${item.game_id}:${item.target_id}`)}
            <div class="bg-[var(--bg)] border-2 border-[var(--frame)] px-3 py-2 flex items-center justify-between gap-2 flex-wrap">
              <div class="min-w-0">
                <div class="text-xs font-black text-[var(--ink)]">{item.game_title}</div>
                <div class="text-[11px] font-mono text-[var(--muted)] truncate">
                  {item.platform_badge.toUpperCase()} • {item.install_path}
                </div>
              </div>
              <button
                type="button"
                onclick={() => adoptUntrackedMod(item)}
                class="neo-btn neo-btn-dark-border px-2.5 py-1 text-[11px] bg-[var(--accent-sky)] text-[#111318]"
              >
                {t(locale, "untrackedTrackBtn")}
              </button>
            </div>
          {/each}
        </div>
      </section>
    {/if}

    {#if syncError}
      <div class="neo-accent px-4 py-3 bg-[var(--accent-coral)] text-xs font-mono font-bold">
        {syncError}
      </div>
    {/if}

    {#if showSync}
      <SyncPanel
        {locale}
        {host}
        {switch1Dirs}
        {switch2Dirs}
        {preferredProfile}
        {syncPort}
        {settingsVersion}
        onOpenSettings={() => (showSettings = true)}
        onBackToMods={() => (showSync = false)}
        onProfilesUpdated={(profs) => (detectedProfiles = profs)}
      />
    {:else if !catalogUrl}
      <section class="neo-box p-6 flex flex-col items-start gap-3">
        <p class="text-sm font-bold text-[var(--ink)]">{t(locale, "catalogNotConfigured")}</p>
        <button
          type="button"
          onclick={() => (showSettings = true)}
          class="neo-btn neo-btn-dark-border px-4 py-2 text-xs bg-[var(--accent-yellow)] text-[#111318]"
        >
          {t(locale, "configureNow")}
        </button>
      </section>
    {:else if selectedGame}
      {#key selectedGame.id}
        <div class="neo-detail-enter flex flex-col gap-3">
          <div class="neo-topbar-enter flex items-center justify-between gap-2 flex-wrap">
            <button
              type="button"
              onclick={closeGameView}
              class="neo-btn neo-btn-dark-border px-3.5 py-2 text-xs bg-[var(--accent-yellow)] text-[#111318]"
            >
              {t(locale, "backToList")}
            </button>
            <span class="text-xs font-mono font-bold text-[var(--muted)] truncate">
              {selectedGame.title} • {selectedGame.latest_release.tag}
            </span>
          </div>
          <InstallPanel
            game={selectedGame}
            {host}
            {locale}
            {installations}
            updateItems={updates.items}
            {detectedSwitchEmus}
            defaultSwitch1Dir={switch1Dirs[0] ?? ""}
            {switch1Dirs}
            {separateSwitch2}
            defaultSwitch2Dir={switch2Dirs[0] ?? ""}
            {switch2Dirs}
            onStateChanged={() => syncNow(false)}
          />
        </div>
      {/key}
    {:else}
      <div class="flex items-center justify-between gap-3 flex-wrap">
        <div class="flex items-center gap-2 flex-wrap">
          <div class="hidden sm:flex items-center gap-1.5 mr-2 pr-3 border-r-2 border-[var(--frame)]">
            <button
              type="button"
              onclick={() => (navFilter = "all")}
              class="neo-btn px-2.5 py-1.5 text-xs {navFilter === 'all'
                ? 'neo-btn-dark-border bg-[var(--accent-mint)] text-[#111318]'
                : 'bg-[var(--surface)] text-[var(--ink)]'}"
            >
              {t(locale, "all")}
            </button>
            <button
              type="button"
              onclick={() => (navFilter = "updates")}
              class="neo-btn px-2.5 py-1.5 text-xs {navFilter === 'updates'
                ? 'neo-btn-dark-border bg-[var(--accent-coral)] text-[#111318]'
                : 'bg-[var(--surface)] text-[var(--ink)]'}"
            >
              {t(locale, "updates")} ({updates.available_count})
            </button>
            <button
              type="button"
              onclick={() => (navFilter = "installed")}
              class="neo-btn px-2.5 py-1.5 text-xs {navFilter === 'installed'
                ? 'neo-btn-dark-border bg-[var(--accent-sky)] text-[#111318]'
                : 'bg-[var(--surface)] text-[var(--ink)]'}"
            >
              {t(locale, "installed")} ({installations.length})
            </button>
          </div>
          {#each ["all", "switch", "switch2", "pc", "ps1", "psp", "gba", "nds"] as plat}
            <button
              type="button"
              onclick={() => (platformFilter = plat as "all" | PlatformBadge)}
              class="neo-btn px-3 py-1.5 text-xs {platformFilter === plat
                ? 'neo-btn-dark-border bg-[var(--accent-yellow)] text-[#111318]'
                : 'bg-[var(--surface)] text-[var(--ink)]'}"
            >
              {plat === "all" ? t(locale, "all") : plat === "switch2" ? "SWITCH 2" : plat.toUpperCase()}
            </button>
          {/each}
        </div>

        <div class="flex items-center gap-2 w-full sm:w-auto">
          <button
            type="button"
            onclick={() => (sortMode = sortMode === "newest" ? "name" : "newest")}
            class="neo-btn shrink-0 px-2.5 py-1.5 text-xs bg-[var(--surface)] text-[var(--ink)]"
          >
            {sortMode === "newest" ? t(locale, "sortNewest") : t(locale, "sortName")}
          </button>
          <input
            type="search"
            bind:value={query}
            placeholder={t(locale, "searchPlaceholder")}
            class="bg-[var(--surface)] border-2 border-[var(--frame)] px-3 py-1.5 text-xs font-bold text-[var(--ink)] placeholder:text-[var(--muted)] flex-1 sm:w-52 min-w-0"
          />
        </div>
      </div>

      {#if filteredGames.length === 0}
        <div class="neo-box p-5 text-sm text-[var(--muted)] font-bold">
          {t(locale, "noGamesMatch")}
        </div>
      {:else}
        <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-4 items-stretch">
          {#each filteredGames as game, idx (game.id)}
            <div class="neo-card-enter h-full flex" style="animation-delay: {Math.min(idx * 18, 200)}ms">
              <GameCard
                {game}
                {locale}
                selected={false}
                installation={installations.find((i) => i.game_id === game.id)}
                updateItem={updates.items.find((u) => u.game_id === game.id)}
                onSelect={() => selectGame(game.id)}
              />
            </div>
          {/each}
        </div>
      {/if}
    {/if}
  </div>

  <nav class="sm:hidden fixed bottom-0 left-0 right-0 h-14 bg-[var(--accent-yellow)] text-[#111] border-t-[3px] border-[#111] grid grid-cols-4 z-40">
    <button
      type="button"
      onclick={() => {
        showSync = false;
        selectedGameId = null;
        navFilter = "all";
      }}
      class="font-black uppercase text-xs border-r-2 border-[#111] {!showSync && navFilter === 'all' && !selectedGameId ? 'bg-[#111] text-[var(--accent-yellow)]' : ''}"
    >
      {t(locale, "all")}
    </button>
    <button
      type="button"
      onclick={() => {
        showSync = false;
        selectedGameId = null;
        navFilter = "updates";
      }}
      class="font-black uppercase text-xs border-r-2 border-[#111] {!showSync && navFilter === 'updates' && !selectedGameId ? 'bg-[#111] text-[var(--accent-yellow)]' : ''}"
    >
      {t(locale, "updates")} ({updates.available_count})
    </button>
    <button
      type="button"
      onclick={() => {
        showSync = false;
        selectedGameId = null;
        navFilter = "installed";
      }}
      class="font-black uppercase text-xs border-r-2 border-[#111] {!showSync && navFilter === 'installed' && !selectedGameId ? 'bg-[#111] text-[var(--accent-yellow)]' : ''}"
    >
      {t(locale, "installed")}
    </button>
    <button
      type="button"
      onclick={() => {
        selectedGameId = null;
        showSync = true;
      }}
      class="font-black uppercase text-xs {showSync ? 'bg-[#111] text-[var(--accent-yellow)]' : ''}"
    >
      {t(locale, "syncTab")}
    </button>
  </nav>

  {#if showSettings}
    <SettingsModal
      {locale}
      {theme}
      {catalogUrl}
      {notificationsEnabled}
      {wineCommand}
      {switch1Dirs}
      {separateSwitch2}
      {switch2Dirs}
      {preferredProfile}
      {detectedProfiles}
      {syncPort}
      showWine={host.os === "linux"}
      isAndroid={host.is_android}
      onOpenPermissions={() => {
        showSettings = false;
        showAndroidOnboarding = true;
      }}
      onSave={saveSettings}
      onClose={() => (showSettings = false)}
    />
  {/if}

  {#if showAndroidOnboarding}
    <AndroidPermissionsModal
      {locale}
      switch1Dir={switch1Dirs[0] ?? ""}
      onPickedDefaultFolder={savePickedSwitch1FromOnboarding}
      onComplete={completeAndroidOnboarding}
    />
  {/if}

  {#if showBatchUpdateModal}
    <div
      role="presentation"
      onclick={(ev) => {
        if (ev.target === ev.currentTarget && !batchUpdating) showBatchUpdateModal = false;
      }}
      class="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-2 sm:p-4"
    >
      <div
        role="dialog"
        aria-modal="true"
        class="neo-box w-full max-w-lg max-h-[85vh] flex flex-col overflow-hidden"
      >
        <div class="border-b-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] font-black uppercase text-sm">
          {t(locale, "updateAllModalTitle")}
        </div>
        <div class="p-4 flex flex-col gap-3 overflow-y-auto text-xs">
          <p class="font-bold text-[var(--ink)]">{t(locale, "updateAllModalBody")}</p>
          <div class="flex flex-col gap-1.5">
            {#each batchModUpdatePlan as entry (`${entry.game.id}:${entry.target.id}`)}
              <div class="bg-[var(--bg)] border-2 border-[var(--frame)] px-3 py-2 flex items-center justify-between gap-2">
                <span class="font-black text-[var(--ink)] truncate">{entry.game.title}</span>
                <span class="font-mono text-[11px] text-[var(--accent-mint)] shrink-0">
                  {entry.installation.installed_version} → {entry.latestVersion}
                </span>
              </div>
            {/each}
          </div>
          {#if updates.available_count > batchModUpdatePlan.length}
            <p class="text-[11px] text-[var(--muted)]">{t(locale, "updateAllSkippedManual")}</p>
          {/if}
          {#if batchUpdateProgress}
            <div class="flex flex-col gap-1.5 border-2 border-[var(--frame)] bg-[var(--surface-alt)] p-3">
              <div class="flex items-center justify-between font-black">
                <span>
                  {batchUpdating
                    ? `${t(locale, "updateAllRunning")}: ${batchUpdateProgress.currentTitle}`
                    : `${t(locale, "updateAllDoneSummary")} ${batchUpdateProgress.done}/${batchUpdateProgress.total}`}
                </span>
                <span class="font-mono">
                  {batchUpdateProgress.done}/{batchUpdateProgress.total}
                </span>
              </div>
              <div class="w-full h-2.5 border-2 border-[var(--frame)] bg-[var(--bg)] overflow-hidden">
                <div
                  class="h-full bg-[var(--accent-mint)] transition-[width] duration-150"
                  style="width: {batchUpdateProgress.total > 0
                    ? Math.round((batchUpdateProgress.done * 100) / batchUpdateProgress.total)
                    : 0}%;"
                ></div>
              </div>
              {#if batchUpdateProgress.errors.length > 0}
                <div class="text-[11px] font-mono text-[var(--accent-coral)] flex flex-col gap-1">
                  {#each batchUpdateProgress.errors as errLine}
                    <div>{errLine}</div>
                  {/each}
                </div>
              {/if}
            </div>
          {/if}
        </div>
        <div class="border-t-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] flex justify-end gap-2">
          <button
            type="button"
            disabled={batchUpdating}
            onclick={() => (showBatchUpdateModal = false)}
            class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)] disabled:opacity-40"
          >
            {t(locale, "close")}
          </button>
          <button
            type="button"
            disabled={batchUpdating || batchModUpdatePlan.length === 0}
            onclick={runBatchModUpdates}
            class="neo-btn neo-btn-dark-border px-4 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318] disabled:opacity-40 inline-flex items-center gap-1.5"
          >
            {#if batchUpdating}
              <span class="neo-spinner" aria-hidden="true"></span>
            {/if}
            <span>{t(locale, "updateAllStartBtn")}</span>
          </button>
        </div>
      </div>
    </div>
  {/if}
</div>
