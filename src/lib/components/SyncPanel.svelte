<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { open, save } from "@tauri-apps/plugin-dialog";
  import { onDestroy, onMount } from "svelte";
  import { cubicOut } from "svelte/easing";
  import { fade, fly, slide } from "svelte/transition";
  import {
    isAndroidSafAvailable,
    isContentUri,
    safDeleteRelPath,
    safExportTreeSubdirToCache,
    safPickDirectory,
    safPickFile,
    safPullDocumentToCache,
    safPushFileFromCache,
    safReplaceTreeSubdirFromStaging,
    safScanEmulatorSyncTree,
    safScanSwitchSyncTree,
    safSetKeepScreenOn,
    safSetLanDiscoveryLock,
    type SafSyncScannedItem,
  } from "../androidSaf";
  import { t, type Locale } from "../i18n";
  import EmulatorBundlePanel from "./EmulatorBundlePanel.svelte";
  import type {
    DiscoveredPeer,
    HostInfo,
    PairedPeer,
    SwitchProfileInfo,
    SyncBackupRecord,
    SyncComparePayload,
    SyncCompareStatus,
    SyncItem,
    SyncItemComparison,
    SyncKind,
    SyncLocalInventoryPayload,
    SyncModActionResult,
    SyncPlatform,
    SyncPruneResult,
    SyncStatusPayload,
    SyncTransferProgressEvent,
    SyncTransferResult,
  } from "../types";

  let {
    locale,
    host,
    switch1Dirs,
    switch2Dirs,
    preferredProfile,
    syncPort = 39445,
    settingsVersion = 0,
    onOpenSettings,
    onBackToMods,
    onProfilesUpdated,
  }: {
    locale: Locale;
    host: HostInfo;
    switch1Dirs: string[];
    switch2Dirs: string[];
    preferredProfile: string;
    syncPort?: number;
    settingsVersion?: number;
    onOpenSettings: () => void;
    onBackToMods: () => void;
    onProfilesUpdated?: (profiles: SwitchProfileInfo[]) => void;
  } = $props();

  type SubTab = "saves" | "mods" | "config" | "backups";
  type StatusFilter = "all" | "diff" | "only_local" | "only_remote";

  interface PendingTransfer {
    direction: "push" | "pull";
    item: SyncItemComparison;
    isOverwritingNewer: boolean;
    force: boolean;
  }

  interface BatchEntry {
    direction: "push" | "pull";
    item: SyncItemComparison;
  }

  interface ModGameGroup {
    title_id: string;
    game_name: string;
    mods: SyncItemComparison[];
    localCount: number;
    remoteCount: number;
    inSyncCount: number;
    diffCount: number;
    latestMs: number;
    autoExpand: boolean;
  }

  let status = $state<SyncStatusPayload | null>(null);
  let localSaves = $state<SyncItem[]>([]);
  let localMods = $state<SyncItem[]>([]);
  let configuredRoots = $state<string[]>([]);
  let backups = $state<SyncBackupRecord[]>([]);
  let expandedModGames = $state<Record<string, boolean>>({});

  let activePeerId = $state<string | null>(null);
  let comparison = $state<SyncComparePayload | null>(null);
  let autoConnectedOnce = false;
  let transferModalError = $state<string | null>(null);
  let transferProgress = $state<SyncTransferProgressEvent | null>(null);
  let scanProgress = $state<{ current: number; total: number; detail: string } | null>(null);
  let scanInFlight = false;
  const scanPct = $derived(
    scanProgress && scanProgress.total > 0
      ? Math.min(100, Math.round((scanProgress.current * 100) / scanProgress.total))
      : null
  );

  const hasConfiguredEmulator = $derived(
    configuredRoots.length > 0 ||
      (status?.configured_roots?.length ?? 0) > 0 ||
      (status?.emulator_roots?.length ?? 0) > 0 ||
      switch1Dirs.length > 0 ||
      switch2Dirs.length > 0 ||
      Boolean(status?.custom_save_dir) ||
      Boolean(status?.custom_mod_dir) ||
      localSaves.length > 0 ||
      localMods.length > 0
  );

  let activePlatform = $state<SyncPlatform>("switch");
  let subTab = $state<SubTab>("saves");
  let statusFilter = $state<StatusFilter>("all");
  let searchQuery = $state("");

  const availablePlatforms = $derived.by((): SyncPlatform[] => {
    const set = new Set<SyncPlatform>(["switch"]);
    for (const r of status?.emulator_roots ?? []) {
      set.add(r.platform);
    }
    for (const s of localSaves) {
      if (s.platform) set.add(s.platform);
    }
    for (const m of localMods) {
      if (m.platform) set.add(m.platform);
    }
    if (comparison) {
      for (const s of comparison.saves) {
        if (s.platform) set.add(s.platform);
      }
      for (const m of comparison.mods) {
        if (m.platform) set.add(m.platform);
      }
    }
    const order: SyncPlatform[] = ["switch", "retroarch", "ppsspp", "ps2"];
    return order.filter((p) => set.has(p));
  });

  const activePlatformRoots = $derived(
    (status?.emulator_roots ?? []).filter((r) => r.platform === activePlatform)
  );

  function platformTabLabel(p: SyncPlatform): string {
    if (p === "retroarch") return t(locale, "syncEmuRetroarch");
    if (p === "ppsspp") return t(locale, "syncEmuPpsspp");
    if (p === "ps2") return t(locale, "syncEmuPs2");
    return t(locale, "syncEmuSwitch");
  }

  function itemPlatform(row: { platform?: SyncPlatform; local?: SyncItem | null; remote?: SyncItem | null }): SyncPlatform {
    return row.platform ?? row.local?.platform ?? row.remote?.platform ?? "switch";
  }

  function selectPlatformTab(p: SyncPlatform) {
    activePlatform = p;
    if (p === "retroarch" && subTab === "mods") {
      subTab = "saves";
    }
    if (p === "switch" && subTab === "config") {
      subTab = "saves";
    }
  }

  $effect(() => {
    if (!availablePlatforms.includes(activePlatform)) {
      selectPlatformTab("switch");
    }
  });

  let deviceNameDraft = $state("");
  let editingName = $state(false);

  let pairingTarget = $state<{ host: string; port: number; name: string } | null>(null);
  let pairingPin = $state("");
  let showManualPair = $state(false);
  let manualHost = $state("");
  let manualPort = $state("39445");
  let manualPin = $state("");

  let loading = $state(false);
  let busyMessage = $state<string | null>(null);
  let noticeMessage = $state<string | null>(null);
  let errorMessage = $state<string | null>(null);

  let pendingTransfer = $state<PendingTransfer | null>(null);
  let showBatchPreview = $state(false);
  let pendingRestore = $state<SyncBackupRecord | null>(null);
  let pendingDeleteMod = $state<SyncItemComparison | null>(null);
  let pendingImportSave = $state<{ zipPath: string; titleId: string; isSafUri: boolean } | null>(
    null
  );

  const batchIgnoredSet = $derived(
    new Set((status?.batch_ignored_ids ?? []).map((x) => x.toUpperCase()))
  );
  const totalBackupsBytes = $derived(backups.reduce((acc, b) => acc + (b.size_bytes || 0), 0));

  function batchIgnoreKey(row: SyncItemComparison): string {
    return `${row.kind.toUpperCase()}:${row.id.toUpperCase()}`;
  }

  function isBatchIgnored(row: SyncItemComparison): boolean {
    return batchIgnoredSet.has(batchIgnoreKey(row));
  }

  const unpairedDiscovered = $derived(
    (status?.discovered_peers ?? []).filter((d) => !d.paired)
  );

  const pairedPeerViews = $derived.by(() => {
    const discovered = status?.discovered_peers ?? [];
    return (status?.paired_peers ?? []).map((peer) => {
      const live = discovered.find((d) => d.device_id === peer.device_id) ?? null;
      return { peer, live };
    });
  });

  let pollTimer: ReturnType<typeof setInterval> | null = null;
  let unlistenPeers: (() => void) | null = null;
  let unlistenInv: (() => void) | null = null;
  let unlistenProgress: (() => void) | null = null;
  let mountedOnce = false;
  let lastConfigSig = "";

  $effect(() => {
    const sig = `${switch1Dirs.join("|")}::${switch2Dirs.join("|")}::${preferredProfile}::${syncPort}::${settingsVersion}`;
    if (!mountedOnce) {
      lastConfigSig = sig;
      return;
    }
    if (sig !== lastConfigSig) {
      lastConfigSig = sig;
      refreshAll(Boolean(activePeerId), true);
    }
  });

  function formatDate(ms: number | undefined | null, iso?: string | null): string {
    if (ms && ms > 0) {
      const d = new Date(ms);
      if (!Number.isNaN(d.getTime())) {
        return d.toLocaleString(locale === "pl" ? "pl-PL" : "en-US", {
          year: "numeric",
          month: "2-digit",
          day: "2-digit",
          hour: "2-digit",
          minute: "2-digit",
          second: "2-digit",
        });
      }
    }
    if (iso) {
      const d = new Date(iso);
      if (!Number.isNaN(d.getTime())) {
        return d.toLocaleString(locale === "pl" ? "pl-PL" : "en-US", {
          year: "numeric",
          month: "2-digit",
          day: "2-digit",
          hour: "2-digit",
          minute: "2-digit",
          second: "2-digit",
        });
      }
    }
    return "-";
  }

  function formatBytes(bytes: number | undefined | null): string {
    const val = bytes ?? 0;
    if (val < 1024) return `${val} B`;
    if (val < 1024 * 1024) return `${(val / 1024).toFixed(1)} KB`;
    if (val < 1024 * 1024 * 1024) return `${(val / (1024 * 1024)).toFixed(1)} MB`;
    return `${(val / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  }

  function phaseLabel(phase: SyncTransferProgressEvent["phase"]): string {
    switch (phase) {
      case "exporting_saf":
        return t(locale, "syncPhaseExportingSaf");
      case "packing":
        return t(locale, "syncPhasePacking");
      case "uploading":
        return t(locale, "syncPhaseUploading");
      case "applying_remote":
        return t(locale, "syncPhaseApplyingRemote");
      case "downloading":
        return t(locale, "syncPhaseDownloading");
      case "unpacking":
        return t(locale, "syncPhaseUnpacking");
      case "writing_saf":
        return t(locale, "syncPhaseWritingSaf");
    }
  }

  function statusLabel(st: SyncCompareStatus): string {
    switch (st) {
      case "in_sync":
        return t(locale, "syncStatusInSync");
      case "local_newer":
        return t(locale, "syncStatusLocalNewer");
      case "remote_newer":
        return t(locale, "syncStatusRemoteNewer");
      case "differs":
        return t(locale, "syncStatusDiffers");
      case "only_local":
        return t(locale, "syncStatusOnlyLocal");
      case "only_remote":
        return t(locale, "syncStatusOnlyRemote");
    }
  }

  function statusBadgeClass(st: SyncCompareStatus): string {
    switch (st) {
      case "in_sync":
        return "bg-[var(--accent-mint)] text-[#111318]";
      case "local_newer":
        return "bg-[var(--accent-sky)] text-[#111318]";
      case "remote_newer":
        return "bg-[var(--accent-yellow)] text-[#111318]";
      case "differs":
        return "bg-[var(--accent-coral)] text-[#111318]";
      case "only_local":
        return "bg-[var(--accent-lilac)] text-[#111318]";
      case "only_remote":
        return "bg-[var(--accent-yellow)] text-[#111318]";
    }
  }

  const activeRows = $derived.by((): SyncItemComparison[] => {
    const kind: SyncKind = subTab === "mods" ? "mod" : "save";
    let list: SyncItemComparison[];
    if (comparison) {
      list = kind === "save" ? comparison.saves : comparison.mods;
    } else {
      const localList = kind === "save" ? localSaves : localMods;
      list = localList.map((item) => ({
        id: item.id,
        title_id: item.title_id,
        game_name: item.game_name,
        mod_name: item.mod_name,
        kind: item.kind,
        platform: item.platform ?? "switch",
        storage: item.storage ?? "directory",
        is_shared_memcard: item.is_shared_memcard ?? false,
        status: "only_local" as SyncCompareStatus,
        local: item,
        remote: null,
      }));
    }

    const q = searchQuery.trim().toLowerCase();
    return list.filter((row) => {
      if (itemPlatform(row) !== activePlatform) return false;
      if (comparison) {
        if (statusFilter === "diff" && row.status === "in_sync") return false;
        if (statusFilter === "only_local" && row.status !== "only_local") return false;
        if (statusFilter === "only_remote" && row.status !== "only_remote") return false;
      }
      if (q) {
        const hitName = row.game_name.toLowerCase().includes(q);
        const hitTid = row.title_id.toLowerCase().includes(q);
        const hitMod = (row.mod_name ?? "").toLowerCase().includes(q);
        if (!hitName && !hitTid && !hitMod) return false;
      }
      return true;
    });
  });

  const batchNewerPlan = $derived.by((): BatchEntry[] => {
    if (!comparison) return [];
    const list = subTab === "mods" ? comparison.mods : comparison.saves;
    const plan: BatchEntry[] = [];
    for (const row of list) {
      if (itemPlatform(row) !== activePlatform) continue;
      if (row.is_shared_memcard) continue;
      if (isBatchIgnored(row)) continue;
      if (row.status === "local_newer" || row.status === "only_local") {
        plan.push({ direction: "push", item: row });
      } else if (row.status === "remote_newer" || row.status === "only_remote") {
        plan.push({ direction: "pull", item: row });
      }
    }
    return plan;
  });

  const savesTotalCount = $derived(
    (comparison ? comparison.saves : localSaves).filter(
      (x) => (x.platform ?? "switch") === activePlatform
    ).length
  );
  const modsTotalCount = $derived(
    (comparison ? comparison.mods : localMods).filter(
      (x) => (x.platform ?? "switch") === activePlatform
    ).length
  );

  const modGameGroups = $derived.by((): ModGameGroup[] => {
    if (subTab !== "mods") return [];
    const q = searchQuery.trim().toLowerCase();
    const byTid = new Map<string, ModGameGroup>();
    for (const row of activeRows) {
      const tid = row.title_id.toUpperCase();
      let grp = byTid.get(tid);
      if (!grp) {
        grp = {
          title_id: tid,
          game_name: row.game_name,
          mods: [],
          localCount: 0,
          remoteCount: 0,
          inSyncCount: 0,
          diffCount: 0,
          latestMs: 0,
          autoExpand: false,
        };
        byTid.set(tid, grp);
      }
      if (grp.game_name.startsWith("Switch Title ") && !row.game_name.startsWith("Switch Title ")) {
        grp.game_name = row.game_name;
      }
      grp.mods.push(row);
      if (row.local) grp.localCount += 1;
      if (row.remote) grp.remoteCount += 1;
      if (comparison) {
        if (row.status === "in_sync") {
          grp.inSyncCount += 1;
        } else {
          grp.diffCount += 1;
        }
      }
      const rowMs = Math.max(row.local?.last_modified_ms ?? 0, row.remote?.last_modified_ms ?? 0);
      if (rowMs > grp.latestMs) grp.latestMs = rowMs;
      if (q && (row.mod_name ?? "").toLowerCase().includes(q)) {
        grp.autoExpand = true;
      }
    }

    const groups = Array.from(byTid.values());
    for (const grp of groups) {
      grp.mods.sort((a, b) => {
        const aDiff = a.status === "in_sync" ? 1 : 0;
        const bDiff = b.status === "in_sync" ? 1 : 0;
        if (aDiff !== bDiff) return aDiff - bDiff;
        return (a.mod_name ?? a.id).localeCompare(b.mod_name ?? b.id);
      });
    }
    groups.sort((a, b) => b.latestMs - a.latestMs || a.game_name.localeCompare(b.game_name));
    return groups;
  });

  function toggleModGame(titleId: string) {
    expandedModGames = {
      ...expandedModGames,
      [titleId]: !expandedModGames[titleId],
    };
  }

  function isModGameExpanded(group: ModGameGroup): boolean {
    return Boolean(expandedModGames[group.title_id]) || group.autoExpand;
  }

  async function scanAndroidSafRootsIfAvailable() {
    if (!host.is_android || !isAndroidSafAvailable()) return;
    const candidateRoots = new Set<string>();
    for (const d of switch1Dirs) if (isContentUri(d)) candidateRoots.add(d);
    for (const d of switch2Dirs) if (isContentUri(d)) candidateRoots.add(d);
    if (status?.custom_save_dir && isContentUri(status.custom_save_dir)) {
      candidateRoots.add(status.custom_save_dir);
    }
    if (status?.custom_mod_dir && isContentUri(status.custom_mod_dir)) {
      candidateRoots.add(status.custom_mod_dir);
    }

    const allSaves: SafSyncScannedItem[] = [];
    const allMods: SafSyncScannedItem[] = [];
    const allProfiles: SwitchProfileInfo[] = [];
    let defaultTree: string | null = null;
    let defaultProfile: string | null = null;
    let defaultLayout: string | null = null;

    for (const uri of candidateRoots) {
      if (!defaultTree) defaultTree = uri;
      const res = await safScanSwitchSyncTree(uri, preferredProfile || "", (p) => {
        scanProgress = p;
      });
      if (!res.ok) continue;
      if (!defaultLayout && res.layout) defaultLayout = res.layout;
      if (!defaultProfile && res.default_profile) defaultProfile = res.default_profile;
      for (const p of res.profiles ?? []) {
        if (!allProfiles.some((x) => x.profile_id.toLowerCase() === p.profile_id.toLowerCase())) {
          allProfiles.push(p);
        }
      }
      for (const s of res.saves ?? []) {
        if (!allSaves.some((x) => x.id.toLowerCase() === s.id.toLowerCase())) {
          allSaves.push(s);
        }
      }
      for (const m of res.mods ?? []) {
        if (!allMods.some((x) => x.id.toLowerCase() === m.id.toLowerCase())) {
          allMods.push(m);
        }
      }
    }

    // Also scan configured extra emulator SAF roots (e.g. RetroArch RetroDocumentsProvider).
    const emuRoots = status?.emulator_roots ?? [];
    for (const root of emuRoots) {
      if (!isContentUri(root.path)) continue;
      if (root.platform !== "retroarch" && root.platform !== "ppsspp" && root.platform !== "ps2") {
        continue;
      }
      const res = await safScanEmulatorSyncTree(root.path, root.platform, (p) => {
        scanProgress = p;
      });
      if (!res.ok) continue;
      for (const s of res.saves ?? []) {
        if (!allSaves.some((x) => x.id.toLowerCase() === s.id.toLowerCase())) {
          allSaves.push(s);
        }
      }
      for (const m of res.mods ?? []) {
        if (!allMods.some((x) => x.id.toLowerCase() === m.id.toLowerCase())) {
          allMods.push(m);
        }
      }
    }

    const payload = await invoke<SyncLocalInventoryPayload>("sync_set_android_saf_inventory", {
      input: {
        saves: allSaves,
        mods: allMods,
        profiles: allProfiles,
        default_tree_uri: defaultTree,
        default_profile: defaultProfile,
        default_layout: defaultLayout,
      },
    });
    localSaves = payload.saves;
    localMods = payload.mods;
    configuredRoots = payload.configured_roots;
    onProfilesUpdated?.(payload.detected_profiles);
  }

  async function refreshStatusOnly() {
    try {
      const st = await invoke<SyncStatusPayload>("sync_get_status");
      status = st;
      configuredRoots = st.configured_roots;
      if (!editingName) {
        deviceNameDraft = st.identity.name;
      }
      onProfilesUpdated?.(st.detected_profiles);

      // Auto-connect (read-only comparison) when an already-paired peer is online on LAN.
      if (!activePeerId && !autoConnectedOnce && st.discovered_peers.length > 0) {
        const onlinePaired = st.discovered_peers.find((d) => d.paired);
        if (onlinePaired) {
          const matched = st.paired_peers.find((p) => p.device_id === onlinePaired.device_id);
          if (matched) {
            autoConnectedOnce = true;
            void connectToPeer({ ...matched, host: onlinePaired.host, port: onlinePaired.port });
          }
        }
      }
    } catch {
      // Ignore transient poll errors.
    }
  }

  /** Fast refresh using cached local inventory (zero full disk/SAF rescan). */
  async function refreshFromCache() {
    try {
      const inv = await invoke<SyncLocalInventoryPayload>("sync_list_local_inventory", {
        forceRefresh: false,
      });
      localSaves = inv.saves;
      localMods = inv.mods;
      configuredRoots = inv.configured_roots;
      onProfilesUpdated?.(inv.detected_profiles);
      backups = await invoke<SyncBackupRecord[]>("sync_list_backups");

      if (activePeerId) {
        comparison = await invoke<SyncComparePayload>("sync_fetch_peer_comparison", {
          deviceId: activePeerId,
        });
      }
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function refreshAll(alsoCompare = true, forceRescan = false) {
    if (scanInFlight && !forceRescan) return;
    scanInFlight = true;
    loading = true;
    scanProgress = null;
    errorMessage = null;
    try {
      const st = await invoke<SyncStatusPayload>("sync_get_status");
      status = st;
      configuredRoots = st.configured_roots;
      if (!editingName) {
        deviceNameDraft = st.identity.name;
      }

      if (host.is_android && isAndroidSafAvailable()) {
        await scanAndroidSafRootsIfAvailable();
      } else {
        const inv = await invoke<SyncLocalInventoryPayload>("sync_list_local_inventory", {
          forceRefresh: forceRescan,
        });
        localSaves = inv.saves;
        localMods = inv.mods;
        configuredRoots = inv.configured_roots;
        onProfilesUpdated?.(inv.detected_profiles);
      }

      backups = await invoke<SyncBackupRecord[]>("sync_list_backups");

      // Re-run comparison whenever a peer is active (including peers auto-connected mid-scan).
      if ((alsoCompare || activePeerId) && activePeerId) {
        try {
          comparison = await invoke<SyncComparePayload>("sync_fetch_peer_comparison", {
            deviceId: activePeerId,
          });
        } catch (err) {
          errorMessage = String(err);
        }
      }
    } catch (err) {
      errorMessage = String(err);
    } finally {
      loading = false;
      scanProgress = null;
      scanInFlight = false;
    }
  }

  async function startServer() {
    errorMessage = null;
    try {
      if (host.is_android && isAndroidSafAvailable()) {
        safSetLanDiscoveryLock(true);
      }
      status = await invoke<SyncStatusPayload>("sync_start_server");
      configuredRoots = status.configured_roots;
      if (!editingName) {
        deviceNameDraft = status.identity.name;
      }
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function stopServer() {
    errorMessage = null;
    try {
      status = await invoke<SyncStatusPayload>("sync_stop_server");
      if (host.is_android && isAndroidSafAvailable()) {
        safSetLanDiscoveryLock(false);
      }
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function rerollName() {
    try {
      const id = await invoke<{ name: string }>("sync_reroll_device_name");
      deviceNameDraft = id.name;
      editingName = false;
      await refreshStatusOnly();
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function saveDeviceName() {
    const clean = deviceNameDraft.trim();
    if (!clean) return;
    try {
      await invoke("sync_set_device_name", { name: clean });
      editingName = false;
      await refreshStatusOnly();
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function submitPair(hostStr: string, portNum: number, pinStr: string) {
    const cleanHost = hostStr.trim();
    const cleanPin = pinStr.trim();
    if (!cleanHost || !cleanPin) return;
    busyMessage = t(locale, "syncTransferring");
    errorMessage = null;
    noticeMessage = null;
    try {
      const paired = await invoke<PairedPeer>("sync_pair_peer", {
        host: cleanHost,
        port: portNum,
        pin: cleanPin,
      });
      pairingTarget = null;
      pairingPin = "";
      showManualPair = false;
      manualPin = "";
      activePeerId = paired.device_id;
      await refreshAll(true);
    } catch (err) {
      errorMessage = String(err);
    } finally {
      busyMessage = null;
    }
  }

  async function unpairPeer(deviceId: string) {
    try {
      await invoke("sync_unpair_peer", { deviceId });
      if (activePeerId === deviceId) {
        activePeerId = null;
        comparison = null;
      }
      await refreshStatusOnly();
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function connectToPeer(peer: PairedPeer) {
    activePeerId = peer.device_id;
    loading = true;
    errorMessage = null;
    noticeMessage = null;
    try {
      comparison = await invoke<SyncComparePayload>("sync_fetch_peer_comparison", {
        deviceId: peer.device_id,
      });
    } catch (err) {
      errorMessage = String(err);
      comparison = null;
    } finally {
      loading = false;
    }
  }

  async function pickCustomDir(kind: SyncKind) {
    let picked: string | null = null;
    if (isAndroidSafAvailable()) {
      const res = await safPickDirectory();
      if (res.ok && res.uri) picked = res.uri;
    } else {
      const p = await open({ directory: true, multiple: false });
      if (typeof p === "string") picked = p;
    }
    if (!picked) return;
    try {
      await invoke("sync_set_custom_dir", { kind, path: picked });
      await refreshAll(Boolean(activePeerId));
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function clearCustomDir(kind: SyncKind) {
    try {
      await invoke("sync_set_custom_dir", { kind, path: "" });
      await refreshAll(Boolean(activePeerId));
    } catch (err) {
      errorMessage = String(err);
    }
  }

  function requestTransfer(direction: "push" | "pull", row: SyncItemComparison) {
    transferModalError = null;
    const overwritingNewer =
      (direction === "push" && row.status === "remote_newer") ||
      (direction === "pull" && row.status === "local_newer");
    pendingTransfer = {
      direction,
      item: row,
      isOverwritingNewer: overwritingNewer,
      force: overwritingNewer,
    };
  }

  async function executeSingleTransfer(
    direction: "push" | "pull",
    row: SyncItemComparison,
    force: boolean
  ): Promise<SyncTransferResult> {
    if (!activePeerId) {
      throw new Error("No peer selected");
    }

    if (direction === "push") {
      const localItem = row.local;
      if (!localItem) throw new Error("Local item missing");

      let preparedLocalDir: string | null = null;
      if (isContentUri(localItem.source_root) && isAndroidSafAvailable()) {
        const tmpDir = await invoke<string>("sync_get_temp_dir", { prefix: "saf_push" });
        transferProgress = {
          kind: row.kind,
          item_id: row.id,
          game_name: row.game_name,
          direction: "push",
          phase: "exporting_saf",
          bytes_done: 0,
          bytes_total: 0,
          files_done: 0,
          files_total: localItem.file_count,
          percent: 0,
        };
        const exp = await safExportTreeSubdirToCache(
          localItem.source_root,
          localItem.rel_path,
          tmpDir,
          (p) => {
            const pct = p.total > 0 ? Math.min(100, Math.round((p.current * 100) / p.total)) : 0;
            transferProgress = {
              kind: row.kind,
              item_id: row.id,
              game_name: row.game_name,
              direction: "push",
              phase: "exporting_saf",
              bytes_done: 0,
              bytes_total: 0,
              files_done: p.current,
              files_total: p.total,
              percent: pct,
            };
          }
        );
        if (!exp.ok || !exp.exists) {
          throw new Error(exp.error ?? "Failed to export SAF folder for upload");
        }
        preparedLocalDir = tmpDir;
      }

      try {
        return await invoke<SyncTransferResult>("sync_push_item", {
          deviceId: activePeerId,
          kind: row.kind,
          itemId: row.id,
          force,
          preparedLocalDir,
        });
      } finally {
        if (preparedLocalDir) {
          await invoke("cleanup_local_dir", { path: preparedLocalDir }).catch(() => {});
        }
      }
    } else {
      const safMode = host.is_android && isAndroidSafAvailable();
      transferProgress = {
        kind: row.kind,
        item_id: row.id,
        game_name: row.game_name,
        direction: "pull",
        phase: "downloading",
        bytes_done: 0,
        bytes_total: row.remote?.size_bytes ?? 0,
        files_done: 0,
        files_total: row.remote?.file_count ?? 0,
        percent: 0,
      };
      const res = await invoke<SyncTransferResult>("sync_pull_item", {
        deviceId: activePeerId,
        kind: row.kind,
        itemId: row.id,
        force,
        safMode,
      });

      if (res.ok && res.staged_dir && res.target_source_root && res.rel_target_subpath) {
        // Backup existing SAF folder before overwriting (non-fatal if backup export fails).
        if (row.local && isContentUri(row.local.source_root)) {
          try {
            const bkpTmp = await invoke<string>("sync_get_temp_dir", { prefix: "saf_bkp" });
            try {
              const exp = await safExportTreeSubdirToCache(
                row.local.source_root,
                row.local.rel_path,
                bkpTmp
              );
              if (exp.ok && exp.exists) {
                await invoke("sync_create_backup_from_dir", {
                  kind: row.kind,
                  itemId: row.id,
                  gameName: row.game_name,
                  dirPath: bkpTmp,
                  sourceRoot: row.local.source_root,
                  relPath: row.local.rel_path,
                });
              }
            } finally {
              await invoke("cleanup_local_dir", { path: bkpTmp }).catch(() => {});
            }
          } catch {
            // Backup export failure must not prevent applying the synced save/mod.
          }
        }

        try {
          transferProgress = {
            kind: row.kind,
            item_id: row.id,
            game_name: row.game_name,
            direction: "pull",
            phase: "writing_saf",
            bytes_done: 0,
            bytes_total: 0,
            files_done: 0,
            files_total: res.files_written,
            percent: 0,
          };
          if (res.is_single_file && res.staged_file) {
            const pushed = await safPushFileFromCache(
              res.target_source_root,
              res.rel_target_subpath,
              res.staged_file
            );
            if (!pushed.ok) {
              throw new Error(pushed.error ?? "Failed to write received file to Android SAF");
            }
          } else {
            const rep = await safReplaceTreeSubdirFromStaging(
              res.target_source_root,
              res.rel_target_subpath,
              res.staged_dir,
              (p) => {
                const pct = p.total > 0 ? Math.min(100, Math.round((p.current * 100) / p.total)) : 0;
                transferProgress = {
                  kind: row.kind,
                  item_id: row.id,
                  game_name: row.game_name,
                  direction: "pull",
                  phase: "writing_saf",
                  bytes_done: 0,
                  bytes_total: 0,
                  files_done: p.current,
                  files_total: p.total,
                  percent: pct,
                };
              }
            );
            if (!rep.ok) {
              throw new Error(rep.error ?? "Failed to write received files to Android SAF");
            }
          }
          await invoke("sync_record_saf_applied_item", {
            kind: row.kind,
            itemId: row.id,
            sourceRoot: res.target_source_root,
            relPath: res.rel_target_subpath,
            stagedDir: res.staged_dir,
          });
        } finally {
          await invoke("cleanup_local_dir", { path: res.staged_dir }).catch(() => {});
        }
      }
      return res;
    }
  }

  async function confirmPendingTransfer() {
    if (!pendingTransfer) return;
    const req = pendingTransfer;
    busyMessage = `${t(locale, "syncTransferring")} (${req.item.game_name})`;
    transferModalError = null;
    transferProgress = null;
    errorMessage = null;
    noticeMessage = null;
    safSetKeepScreenOn(true);
    try {
      const res = await executeSingleTransfer(req.direction, req.item, req.force);
      if (res.conflict) {
        // Backend detected a newer timestamp on destination; escalate warning for explicit confirm.
        pendingTransfer = {
          direction: req.direction,
          item: req.item,
          isOverwritingNewer: true,
          force: true,
        };
        return;
      }
      pendingTransfer = null;
      const filesSuffix =
        res.files_written > 0 ? `, ${res.files_written} ${t(locale, "syncFilesUnit")}` : "";
      noticeMessage = `${t(locale, "syncTransferDone")} (${req.item.game_name}${filesSuffix})`;
      await refreshFromCache();
    } catch (err) {
      const msg = String(err);
      transferModalError = msg;
      errorMessage = msg;
    } finally {
      safSetKeepScreenOn(false);
      busyMessage = null;
      transferProgress = null;
    }
  }

  async function runBatchNewer() {
    if (batchNewerPlan.length === 0) {
      showBatchPreview = false;
      return;
    }
    const items = [...batchNewerPlan];
    showBatchPreview = false;
    errorMessage = null;
    noticeMessage = null;
    transferProgress = null;
    let done = 0;
    safSetKeepScreenOn(true);
    try {
      for (const entry of items) {
        busyMessage = `${t(locale, "syncTransferring")} (${done + 1}/${items.length}): ${entry.item.game_name}`;
        const res = await executeSingleTransfer(entry.direction, entry.item, false);
        if (!res.ok) {
          throw new Error(res.conflict?.message ?? res.message);
        }
        done += 1;
      }
      noticeMessage = `${t(locale, "syncTransferDone")} (${done}/${items.length})`;
      await refreshFromCache();
    } catch (err) {
      errorMessage = String(err);
    } finally {
      safSetKeepScreenOn(false);
      busyMessage = null;
      transferProgress = null;
    }
  }

  async function confirmRestoreBackup() {
    if (!pendingRestore) return;
    const bkp = pendingRestore;
    pendingRestore = null;
    busyMessage = `${t(locale, "syncRestoreBtn")} (${bkp.game_name})`;
    errorMessage = null;
    noticeMessage = null;
    safSetKeepScreenOn(true);
    try {
      const safMode = host.is_android && isAndroidSafAvailable();
      const res = await invoke<{
        ok: boolean;
        staged_dir?: string | null;
        staged_file?: string | null;
        is_single_file?: boolean;
        source_root?: string | null;
        rel_path?: string | null;
      }>("sync_restore_backup", {
        zipPath: bkp.zip_path,
        safMode,
      });
      if (res.staged_dir && res.source_root && res.rel_path && isAndroidSafAvailable()) {
        try {
          if (res.is_single_file && res.staged_file) {
            const pushed = await safPushFileFromCache(
              res.source_root,
              res.rel_path,
              res.staged_file
            );
            if (!pushed.ok) {
              throw new Error(pushed.error ?? "Failed to restore single-file backup into Android SAF");
            }
          } else {
            const rep = await safReplaceTreeSubdirFromStaging(
              res.source_root,
              res.rel_path,
              res.staged_dir
            );
            if (!rep.ok) {
              throw new Error(rep.error ?? "Failed to restore backup into Android SAF");
            }
          }
          await invoke("sync_record_saf_applied_item", {
            kind: bkp.kind,
            itemId: bkp.item_id,
            sourceRoot: res.source_root,
            relPath: res.rel_path,
            stagedDir: res.staged_dir,
          });
        } finally {
          await invoke("cleanup_local_dir", { path: res.staged_dir }).catch(() => {});
        }
      }
      noticeMessage = `${t(locale, "syncBackupRestored")} (${bkp.game_name})`;
      await refreshFromCache();
    } catch (err) {
      errorMessage = String(err);
    } finally {
      safSetKeepScreenOn(false);
      busyMessage = null;
    }
  }

  async function removeBackup(bkp: SyncBackupRecord) {
    try {
      await invoke("sync_delete_backup", { zipPath: bkp.zip_path });
      backups = await invoke<SyncBackupRecord[]>("sync_list_backups");
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function pruneOlderBackups() {
    errorMessage = null;
    noticeMessage = null;
    try {
      const res = await invoke<SyncPruneResult>("sync_prune_backups");
      backups = await invoke<SyncBackupRecord[]>("sync_list_backups");
      if (res.removed > 0) {
        noticeMessage = `${t(locale, "syncPrunedSummary")} ${res.removed} (${formatBytes(res.freed_bytes)})`;
      } else {
        noticeMessage = t(locale, "syncPruneNothing");
      }
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function toggleBatchIgnore(row: SyncItemComparison) {
    errorMessage = null;
    try {
      const nextIgnored = !isBatchIgnored(row);
      const updated = await invoke<string[]>("sync_toggle_batch_ignore", {
        itemKey: batchIgnoreKey(row),
        ignored: nextIgnored,
      });
      if (status) {
        status = { ...status, batch_ignored_ids: updated };
      }
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function openFolder(path: string | null | undefined) {
    if (!path || host.is_android) return;
    errorMessage = null;
    try {
      await invoke("open_path_in_file_manager", { path });
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function exportSaveZip(row: SyncItemComparison) {
    if (!row.local) return;
    errorMessage = null;
    noticeMessage = null;
    const rawSlugSource =
      row.platform && row.platform !== "switch" ? row.game_name : row.title_id;
    const safeSlug =
      rawSlugSource.replace(/[^a-zA-Z0-9._-]+/g, "_").replace(/^_+|_+$/g, "") || "save";
    const defaultFilename = `${safeSlug}_save.zip`;
    safSetKeepScreenOn(true);
    try {
      if (host.is_android && isAndroidSafAvailable()) {
        const picked = await safPickDirectory();
        if (!picked.ok || !picked.uri) return;
        busyMessage = `${t(locale, "syncExportZipBtn")} (${row.game_name})`;
        const tmpDir = await invoke<string>("sync_get_temp_dir", { prefix: "save_exp" });
        const tmpZipDir = await invoke<string>("sync_get_temp_dir", { prefix: "save_zip" });
        try {
          let preparedDir: string | null = null;
          if (isContentUri(row.local.source_root)) {
            const exp = await safExportTreeSubdirToCache(
              row.local.source_root,
              row.local.rel_path,
              tmpDir
            );
            if (!exp.ok || !exp.exists) {
              throw new Error(exp.error ?? "Failed to read Android SAF save");
            }
            preparedDir = tmpDir;
          }
          const zipCachePath = `${tmpZipDir}/${defaultFilename}`;
          await invoke<string>("sync_export_save_zip", {
            itemId: row.id,
            destZipPath: zipCachePath,
            preparedLocalDir: preparedDir,
          });
          const push = await safPushFileFromCache(picked.uri, defaultFilename, zipCachePath);
          if (!push.ok) {
            throw new Error(push.error ?? "Failed to save ZIP into chosen Android folder");
          }
          noticeMessage = `${t(locale, "syncExportedSummary")} ${defaultFilename}`;
        } finally {
          await invoke("cleanup_local_dir", { path: tmpDir }).catch(() => {});
          await invoke("cleanup_local_dir", { path: tmpZipDir }).catch(() => {});
        }
      } else {
        const dest = await save({
          defaultPath: defaultFilename,
          filters: [{ name: "ZIP", extensions: ["zip"] }],
        });
        if (!dest) return;
        busyMessage = `${t(locale, "syncExportZipBtn")} (${row.game_name})`;
        const out = await invoke<string>("sync_export_save_zip", {
          itemId: row.id,
          destZipPath: dest,
          preparedLocalDir: null,
        });
        noticeMessage = `${t(locale, "syncExportedSummary")} ${out}`;
      }
    } catch (err) {
      errorMessage = String(err);
    } finally {
      safSetKeepScreenOn(false);
      busyMessage = null;
    }
  }

  async function startImportSaveZip() {
    errorMessage = null;
    noticeMessage = null;
    let pickedPath: string | null = null;
    let isSafUri = false;
    if (host.is_android && isAndroidSafAvailable()) {
      const res = await safPickFile();
      if (!res.ok || !res.uri) return;
      pickedPath = res.uri;
      isSafUri = true;
    } else {
      const res = await open({
        multiple: false,
        filters: [{ name: "ZIP", extensions: ["zip"] }],
      });
      if (typeof res !== "string") return;
      pickedPath = res;
    }
    const baseName = decodeURIComponent(pickedPath).split(/[\\/]/).pop() ?? "";
    const tidMatch = baseName.match(/(0[14][0-9a-fA-F]{14})/);
    pendingImportSave = {
      zipPath: pickedPath,
      titleId: tidMatch ? tidMatch[1].toUpperCase() : "",
      isSafUri,
    };
  }

  async function confirmImportSaveZip() {
    if (!pendingImportSave) return;
    const req = pendingImportSave;
    const tid = req.titleId.trim().toUpperCase();
    if (!/^[0-9A-F]{16}$/.test(tid)) {
      errorMessage = "Switch TitleID must be 16 hex characters (e.g. 010074F013262000).";
      return;
    }
    pendingImportSave = null;
    busyMessage = `${t(locale, "syncImportZipBtn")} (${tid})`;
    errorMessage = null;
    noticeMessage = null;
    safSetKeepScreenOn(true);
    let tmpZipDir: string | null = null;
    try {
      let zipLocalPath = req.zipPath;
      if (req.isSafUri && isAndroidSafAvailable()) {
        tmpZipDir = await invoke<string>("sync_get_temp_dir", { prefix: "save_imp" });
        const cacheZip = `${tmpZipDir}/import.zip`;
        const pulled = await safPullDocumentToCache(req.zipPath, cacheZip);
        if (!pulled.ok) {
          throw new Error(pulled.error ?? "Failed to read selected ZIP file");
        }
        zipLocalPath = cacheZip;
      }
      const safMode = host.is_android && isAndroidSafAvailable();
      const res = await invoke<SyncTransferResult>("sync_import_save_zip", {
        titleId: tid,
        zipPath: zipLocalPath,
        safMode,
      });
      if (res.staged_dir && res.target_source_root && res.rel_target_subpath && isAndroidSafAvailable()) {
        // Backup existing SAF save before replacing it with the imported ZIP.
        const existingSafSave = localSaves.find(
          (s) => s.title_id.toUpperCase() === tid && isContentUri(s.source_root)
        );
        if (existingSafSave) {
          try {
            const bkpTmp = await invoke<string>("sync_get_temp_dir", { prefix: "save_imp_bkp" });
            try {
              const exp = await safExportTreeSubdirToCache(
                existingSafSave.source_root,
                existingSafSave.rel_path,
                bkpTmp
              );
              if (exp.ok && exp.exists) {
                await invoke("sync_create_backup_from_dir", {
                  kind: "save",
                  itemId: tid,
                  gameName: existingSafSave.game_name,
                  dirPath: bkpTmp,
                  sourceRoot: existingSafSave.source_root,
                  relPath: existingSafSave.rel_path,
                });
              }
            } finally {
              await invoke("cleanup_local_dir", { path: bkpTmp }).catch(() => {});
            }
          } catch {
            // Backup export failure must not block importing the chosen save ZIP.
          }
        }
        try {
          const rep = await safReplaceTreeSubdirFromStaging(
            res.target_source_root,
            res.rel_target_subpath,
            res.staged_dir
          );
          if (!rep.ok) {
            throw new Error(rep.error ?? "Failed to write imported save into Android SAF");
          }
          await invoke("sync_record_saf_applied_item", {
            kind: "save",
            itemId: tid,
            sourceRoot: res.target_source_root,
            relPath: res.rel_target_subpath,
            stagedDir: res.staged_dir,
          });
        } finally {
          await invoke("cleanup_local_dir", { path: res.staged_dir }).catch(() => {});
        }
      }
      noticeMessage = `${t(locale, "syncImportedSummary")} (${tid})`;
      await refreshFromCache();
    } catch (err) {
      errorMessage = String(err);
    } finally {
      if (tmpZipDir) {
        await invoke("cleanup_local_dir", { path: tmpZipDir }).catch(() => {});
      }
      safSetKeepScreenOn(false);
      busyMessage = null;
    }
  }

  async function toggleModDisabled(row: SyncItemComparison) {
    if (!row.local) return;
    errorMessage = null;
    noticeMessage = null;
    busyMessage = `${row.local.disabled ? t(locale, "syncEnableModBtn") : t(locale, "syncDisableModBtn")} (${row.mod_name ?? row.id})`;
    safSetKeepScreenOn(true);
    try {
      const res = await invoke<SyncModActionResult>("sync_toggle_mod_disabled", {
        itemId: row.id,
      });
      if (res.use_saf && res.source_root && res.old_rel_path && res.new_rel_path && isAndroidSafAvailable()) {
        const tmpDir = await invoke<string>("sync_get_temp_dir", { prefix: "mod_toggle" });
        try {
          const exp = await safExportTreeSubdirToCache(res.source_root, res.old_rel_path, tmpDir);
          if (!exp.ok || !exp.exists) {
            throw new Error(exp.error ?? "Failed to read mod from Android SAF");
          }
          const rep = await safReplaceTreeSubdirFromStaging(res.source_root, res.new_rel_path, tmpDir);
          if (!rep.ok) {
            throw new Error(rep.error ?? "Failed to move mod in Android SAF");
          }
          await safDeleteRelPath(res.source_root, res.old_rel_path);
          await invoke("sync_record_saf_applied_item", {
            kind: "mod",
            itemId: row.id,
            sourceRoot: res.source_root,
            relPath: res.new_rel_path,
            stagedDir: tmpDir,
            disabled: res.disabled,
          });
        } finally {
          await invoke("cleanup_local_dir", { path: tmpDir }).catch(() => {});
        }
      }
      await refreshFromCache();
    } catch (err) {
      errorMessage = String(err);
    } finally {
      safSetKeepScreenOn(false);
      busyMessage = null;
    }
  }

  async function confirmDeleteMod() {
    if (!pendingDeleteMod) return;
    const row = pendingDeleteMod;
    pendingDeleteMod = null;
    errorMessage = null;
    noticeMessage = null;
    busyMessage = `${t(locale, "syncDeleteModBtn")} (${row.mod_name ?? row.id})`;
    safSetKeepScreenOn(true);
    try {
      const res = await invoke<SyncModActionResult>("sync_delete_mod", {
        itemId: row.id,
      });
      if (res.use_saf && res.source_root && res.old_rel_path && isAndroidSafAvailable()) {
        const bkpTmp = await invoke<string>("sync_get_temp_dir", { prefix: "mod_del_bkp" });
        try {
          const exp = await safExportTreeSubdirToCache(res.source_root, res.old_rel_path, bkpTmp);
          if (exp.ok && exp.exists) {
            await invoke("sync_create_backup_from_dir", {
              kind: "mod",
              itemId: row.id,
              gameName: res.game_name,
              dirPath: bkpTmp,
              sourceRoot: res.source_root,
              relPath: res.old_rel_path,
            });
          }
        } finally {
          await invoke("cleanup_local_dir", { path: bkpTmp }).catch(() => {});
        }
        const del = await safDeleteRelPath(res.source_root, res.old_rel_path);
        if (!del.ok) {
          throw new Error(del.error ?? "Failed to delete mod from Android SAF");
        }
        await invoke("sync_remove_saf_item", { kind: "mod", itemId: row.id });
      }
      await refreshFromCache();
    } catch (err) {
      errorMessage = String(err);
    } finally {
      safSetKeepScreenOn(false);
      busyMessage = null;
    }
  }

  function startPairForDiscovered(peer: DiscoveredPeer) {
    if (peer.paired) {
      const matched = status?.paired_peers.find((p) => p.device_id === peer.device_id);
      if (matched) {
        connectToPeer({ ...matched, host: peer.host, port: peer.port });
        return;
      }
    }
    pairingTarget = { host: peer.host, port: peer.port, name: peer.name };
    pairingPin = "";
  }

  onMount(async () => {
    try {
      unlistenPeers = await listen("sync://peers-changed", () => {
        refreshStatusOnly();
      });
      unlistenInv = await listen("sync://inventory-changed", () => {
        void refreshFromCache();
      });
      unlistenProgress = await listen<SyncTransferProgressEvent>(
        "sync://transfer-progress",
        (ev) => {
          transferProgress = ev.payload;
        }
      );
    } catch {
      // Ignore outside Tauri runtime.
    }
    await startServer();
    mountedOnce = true;
    pollTimer = setInterval(refreshStatusOnly, 3000);
    // Run local save/mod scan in parallel with live LAN peer discovery, then refresh comparison.
    void refreshAll(true, false);
  });

  onDestroy(() => {
    if (pollTimer) clearInterval(pollTimer);
    unlistenPeers?.();
    unlistenInv?.();
    unlistenProgress?.();
    if (host.is_android && isAndroidSafAvailable()) {
      safSetLanDiscoveryLock(false);
    }
  });
</script>

<div class="neo-panel-enter flex flex-col gap-4">
  <!-- Top bar -->
  <div class="flex items-center justify-between gap-2 flex-wrap">
    <div class="flex items-center gap-2 flex-wrap">
      <button
        type="button"
        onclick={onBackToMods}
        class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318]"
      >
        {t(locale, "syncBackToMods")}
      </button>
      <h2 class="font-black uppercase text-base sm:text-lg text-[var(--ink)]">
        {t(locale, "syncTitle")}
      </h2>
    </div>
    <button
      type="button"
      onclick={() => refreshAll(Boolean(activePeerId), true)}
      disabled={loading || Boolean(busyMessage)}
      class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface)] text-[var(--ink)] disabled:opacity-50 inline-flex items-center gap-1.5"
    >
      {#if loading}
        <span class="neo-spinner" aria-hidden="true"></span>
      {/if}
      <span>{t(locale, "refresh")}</span>
    </button>
  </div>

  <!-- Device identity & LAN server status -->
  <section class="grid grid-cols-1 lg:grid-cols-2 gap-3">
    <div class="neo-box p-3.5 flex flex-col gap-2.5">
      <div class="flex items-center justify-between gap-2 flex-wrap">
        <span class="text-[11px] font-black uppercase text-[var(--muted)]">
          {t(locale, "syncDeviceLabel")}
        </span>
        <span class="px-2 py-0.5 text-[10px] font-mono font-bold uppercase border border-[var(--frame)] bg-[var(--surface-alt)]">
          {host.os}
        </span>
      </div>
      {#if editingName}
        <div class="flex items-center gap-2 flex-wrap">
          <label for="sync-device-name-input" class="sr-only">{t(locale, "syncDeviceLabel")}</label>
          <input
            id="sync-device-name-input"
            type="text"
            bind:value={deviceNameDraft}
            onkeydown={(e) => {
              if (e.key === "Enter") saveDeviceName();
              if (e.key === "Escape") editingName = false;
            }}
            class="flex-1 min-w-0 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-sm font-bold text-[var(--ink)]"
          />
          <button
            type="button"
            onclick={saveDeviceName}
            class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318]"
          >
            {t(locale, "syncSaveName")}
          </button>
          <button
            type="button"
            onclick={() => (editingName = false)}
            class="neo-btn px-2.5 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
          >
            {t(locale, "syncCancel")}
          </button>
        </div>
      {:else}
        <div class="flex items-center justify-between gap-2 flex-wrap">
          <button
            type="button"
            onclick={() => {
              deviceNameDraft = status?.identity.name ?? "";
              editingName = true;
            }}
            class="text-left text-base font-black text-[var(--accent-yellow)] hover:underline break-words"
          >
            {status?.identity.name ?? "..."}
          </button>
          <button
            type="button"
            onclick={rerollName}
            class="neo-btn px-2.5 py-1 text-[11px] bg-[var(--surface-alt)] text-[var(--ink)]"
          >
            {t(locale, "syncRerollName")}
          </button>
        </div>
      {/if}
    </div>

    <div class="neo-box p-3.5 flex flex-col gap-2.5">
      <div class="flex items-center justify-between gap-2 flex-wrap">
        <span
          class="px-2 py-0.5 text-[11px] font-black uppercase {status?.running
            ? 'bg-[var(--accent-mint)] text-[#111318]'
            : 'bg-[var(--surface-alt)] text-[var(--muted)] border border-[var(--frame)]'}"
        >
          {status?.running ? t(locale, "syncServerRunning") : t(locale, "syncServerStopped")}
        </span>
        {#if status?.running}
          <button
            type="button"
            onclick={stopServer}
            class="neo-btn neo-btn-dark-border px-2.5 py-1 text-[11px] bg-[var(--accent-coral)] text-[#111318]"
          >
            {t(locale, "syncStopServer")}
          </button>
        {:else}
          <button
            type="button"
            onclick={startServer}
            class="neo-btn neo-btn-dark-border px-2.5 py-1 text-[11px] bg-[var(--accent-mint)] text-[#111318]"
          >
            {t(locale, "syncStartServer")}
          </button>
        {/if}
      </div>

      {#if status?.running}
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-2 text-xs">
          <div class="bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5">
            <div class="text-[10px] font-bold uppercase text-[var(--muted)]">
              {t(locale, "syncLanAddressLabel")}
            </div>
            <div class="font-mono font-bold text-[var(--ink)] break-all">
              {status.local_ips.length > 0
                ? status.local_ips.map((ip) => `${ip}:${status?.port}`).join(" • ")
                : `0.0.0.0:${status.port}`}
            </div>
          </div>
          <div class="bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5">
            <div class="text-[10px] font-bold uppercase text-[var(--muted)]">
              {t(locale, "syncPinLabel")}
            </div>
            <div class="font-mono font-black text-lg tracking-widest text-[var(--accent-yellow)]">
              {status.pin}
            </div>
          </div>
        </div>
      {/if}
    </div>
  </section>

  <!-- Peers & pairing -->
  <section class="neo-box p-3.5 flex flex-col gap-3">
    <div class="flex items-center justify-between gap-2 flex-wrap">
      <h3 class="text-xs font-black uppercase text-[var(--accent-sky)]">
        {t(locale, "syncPeersSection")}
      </h3>
      <button
        type="button"
        onclick={() => (showManualPair = !showManualPair)}
        class="neo-btn px-2.5 py-1 text-[11px] bg-[var(--surface-alt)] text-[var(--ink)]"
      >
        {t(locale, "syncManualConnect")}
      </button>
    </div>

    {#if showManualPair}
      <div class="border-2 border-[var(--frame)] bg-[var(--bg)] p-3 flex flex-col sm:flex-row gap-2 sm:items-end">
        <div class="flex flex-col gap-1 flex-1 min-w-0">
          <label for="sync-manual-host" class="text-[10px] font-black uppercase text-[var(--muted)]">
            {t(locale, "syncManualHost")}
          </label>
          <input
            id="sync-manual-host"
            type="text"
            bind:value={manualHost}
            placeholder="192.168.1.50"
            class="bg-[var(--surface)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
          />
        </div>
        <div class="flex flex-col gap-1 w-full sm:w-24">
          <label for="sync-manual-port" class="text-[10px] font-black uppercase text-[var(--muted)]">
            {t(locale, "syncManualPort")}
          </label>
          <input
            id="sync-manual-port"
            type="number"
            bind:value={manualPort}
            class="bg-[var(--surface)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
          />
        </div>
        <div class="flex flex-col gap-1 w-full sm:w-32">
          <label for="sync-manual-pin" class="text-[10px] font-black uppercase text-[var(--muted)]">
            {t(locale, "syncPinLabel")}
          </label>
          <input
            id="sync-manual-pin"
            type="text"
            inputmode="numeric"
            maxlength="6"
            bind:value={manualPin}
            placeholder={t(locale, "syncPinPlaceholder")}
            class="bg-[var(--surface)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
          />
        </div>
        <button
          type="button"
          onclick={() => submitPair(manualHost, Number(manualPort) || 39445, manualPin)}
          disabled={Boolean(busyMessage)}
          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318] w-full sm:w-auto"
        >
          {t(locale, "syncConfirmPair")}
        </button>
      </div>
    {/if}

    <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
      <!-- Discovered LAN peers (unpaired devices only; paired devices appear on the right) -->
      <div class="flex flex-col gap-2">
        <div class="text-[11px] font-black uppercase text-[var(--muted)]">
          {t(locale, "syncDiscoveredTitle")}
        </div>
        {#if unpairedDiscovered.length === 0}
          <p class="text-xs text-[var(--muted)] bg-[var(--bg)] border border-[var(--frame)] p-2.5">
            {t(locale, "syncNoDiscovered")}
          </p>
        {:else}
          <div class="flex flex-col gap-2">
            {#each unpairedDiscovered as peer (peer.device_id)}
              <div class="bg-[var(--bg)] border-2 border-[var(--frame)] p-2.5 flex items-center justify-between gap-2 flex-wrap">
                <div class="min-w-0">
                  <div class="text-xs font-black text-[var(--ink)] truncate">{peer.name}</div>
                  <div class="text-[11px] font-mono text-[var(--muted)] break-all">
                    {peer.os} • {peer.host}:{peer.port}
                  </div>
                </div>
                <button
                  type="button"
                  onclick={() => startPairForDiscovered(peer)}
                  class="neo-btn neo-btn-dark-border px-2.5 py-1 text-[11px] bg-[var(--accent-yellow)] text-[#111318]"
                >
                  {t(locale, "syncPairBtn")}
                </button>
              </div>
            {/each}
          </div>
        {/if}

        {#if pairingTarget}
          <div class="border-2 border-[var(--accent-yellow)] bg-[var(--surface-alt)] p-2.5 flex flex-col gap-2">
            <div class="text-xs font-black text-[var(--ink)]">
              {t(locale, "syncPairBtn")}: {pairingTarget.name} ({pairingTarget.host}:{pairingTarget.port})
            </div>
            <div class="flex items-center gap-2 flex-wrap">
              <label for="sync-inline-pin" class="sr-only">{t(locale, "syncPinLabel")}</label>
              <input
                id="sync-inline-pin"
                type="text"
                inputmode="numeric"
                maxlength="6"
                bind:value={pairingPin}
                placeholder={t(locale, "syncPinPlaceholder")}
                onkeydown={(e) => {
                  if (e.key === "Enter" && pairingTarget) {
                    submitPair(pairingTarget.host, pairingTarget.port, pairingPin);
                  }
                }}
                class="flex-1 min-w-0 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
              />
              <button
                type="button"
                onclick={() =>
                  pairingTarget && submitPair(pairingTarget.host, pairingTarget.port, pairingPin)
                }
                disabled={Boolean(busyMessage)}
                class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318]"
              >
                {t(locale, "syncConfirmPair")}
              </button>
              <button
                type="button"
                onclick={() => (pairingTarget = null)}
                class="neo-btn px-2.5 py-1.5 text-xs bg-[var(--surface)] text-[var(--ink)]"
              >
                {t(locale, "syncCancel")}
              </button>
            </div>
          </div>
        {/if}
      </div>

      <!-- Paired peers -->
      <div class="flex flex-col gap-2">
        <div class="text-[11px] font-black uppercase text-[var(--muted)]">
          {t(locale, "syncPairedTitle")}
        </div>
        {#if pairedPeerViews.length === 0}
          <p class="text-xs text-[var(--muted)] bg-[var(--bg)] border border-[var(--frame)] p-2.5">
            {t(locale, "syncNoPaired")}
          </p>
        {:else}
          <div class="flex flex-col gap-2">
            {#each pairedPeerViews as { peer, live } (peer.device_id)}
              <div
                class="bg-[var(--bg)] border-2 p-2.5 flex items-center justify-between gap-2 flex-wrap {activePeerId === peer.device_id
                  ? 'border-[var(--accent-mint)]'
                  : 'border-[var(--frame)]'}"
              >
                <div class="min-w-0">
                  <div class="text-xs font-black text-[var(--ink)] flex items-center gap-1.5 flex-wrap">
                    <span class="truncate">{live?.name ?? peer.name}</span>
                    {#if activePeerId === peer.device_id && comparison}
                      <span class="px-1.5 py-0.5 text-[10px] font-black uppercase bg-[var(--accent-mint)] text-[#111318]">
                        {t(locale, "syncConnectedBadge")}
                      </span>
                    {:else if live}
                      <span class="px-1.5 py-0.5 text-[10px] font-black uppercase bg-[var(--accent-sky)] text-[#111318]">
                        {t(locale, "syncOnlineBadge")}
                      </span>
                    {/if}
                  </div>
                  <div class="text-[11px] font-mono text-[var(--muted)] break-all">
                    {peer.os} • {live ? `${live.host}:${live.port}` : `${peer.host}:${peer.port}`}
                  </div>
                </div>
                <div class="flex items-center gap-1.5">
                  <button
                    type="button"
                    onclick={() =>
                      connectToPeer(
                        live
                          ? { ...peer, host: live.host, port: live.port, name: live.name }
                          : peer
                      )
                    }
                    class="neo-btn neo-btn-dark-border px-2.5 py-1 text-[11px] bg-[var(--accent-sky)] text-[#111318]"
                  >
                    {t(locale, "syncConnectBtn")}
                  </button>
                  <button
                    type="button"
                    onclick={() => unpairPeer(peer.device_id)}
                    class="neo-btn neo-btn-dark-border px-2 py-1 text-[11px] bg-[var(--accent-coral)] text-[#111318]"
                  >
                    {t(locale, "syncUnpairBtn")}
                  </button>
                </div>
              </div>
            {/each}
          </div>
        {/if}
      </div>
    </div>
  </section>

  <!-- Floating Status / Error / Busy & Live Progress toasts (always visible regardless of scroll) -->
  {#if busyMessage || noticeMessage || errorMessage}
    <div class="fixed bottom-16 sm:bottom-4 left-3 right-3 sm:left-auto sm:w-[28rem] z-40 flex flex-col gap-2 pointer-events-none">
      {#if busyMessage}
        <div class="pointer-events-auto neo-accent px-4 py-3 bg-[var(--accent-yellow)] text-xs font-black flex flex-col gap-2">
          <div class="flex items-center justify-between gap-2">
            <div class="flex items-center gap-2 min-w-0">
              <span class="neo-spinner shrink-0" aria-hidden="true"></span>
              <span class="truncate">
                {transferProgress ? phaseLabel(transferProgress.phase) : busyMessage}
              </span>
            </div>
            {#if transferProgress && transferProgress.phase !== "applying_remote"}
              <span class="font-mono text-[11px] shrink-0">{transferProgress.percent}%</span>
            {/if}
          </div>
          {#if transferProgress}
            <div class="text-[11px] font-bold truncate opacity-90">
              {transferProgress.game_name}
            </div>
            <div class="w-full h-3 border-2 border-[#111318] bg-[#111318]/20 overflow-hidden">
              <div
                class="h-full bg-[#111318] transition-[width] duration-100"
                style="width: {transferProgress.phase === 'applying_remote' ? 100 : transferProgress.percent}%;"
              ></div>
            </div>
            <div class="flex items-center justify-between text-[10px] font-mono opacity-90">
              {#if transferProgress.bytes_total > 0}
                <span>
                  {formatBytes(transferProgress.bytes_done)} / {formatBytes(transferProgress.bytes_total)}
                </span>
              {:else if transferProgress.files_total > 0}
                <span>
                  {transferProgress.files_done} / {transferProgress.files_total} {t(locale, "syncFilesUnit")}
                </span>
              {:else}
                <span>{busyMessage}</span>
              {/if}
              <span>{transferProgress.direction === "push" ? "↑" : "↓"}</span>
            </div>
          {/if}
        </div>
      {/if}
      {#if noticeMessage}
        <div class="pointer-events-auto neo-accent px-4 py-2.5 bg-[var(--accent-mint)] text-xs font-black flex items-center justify-between gap-2">
          <span class="break-words">✓ {noticeMessage}</span>
          <button type="button" onclick={() => (noticeMessage = null)} class="text-xs font-black px-1">✕</button>
        </div>
      {/if}
      {#if errorMessage}
        <div class="pointer-events-auto neo-accent px-4 py-2.5 bg-[var(--accent-coral)] text-xs font-bold font-mono flex items-center justify-between gap-2">
          <span class="break-all">{errorMessage}</span>
          <button type="button" onclick={() => (errorMessage = null)} class="text-xs font-black px-1">✕</button>
        </div>
      {/if}
    </div>
  {/if}

  <!-- No emulator configured banner (only shown when genuinely nothing is configured) -->
  {#if status !== null && !loading && !hasConfiguredEmulator}
    <section class="neo-box p-4 flex flex-col sm:flex-row items-start sm:items-center justify-between gap-3">
      <div class="text-xs font-bold text-[var(--ink)]">{t(locale, "syncNoEmuConfigured")}</div>
      <div class="flex items-center gap-2 flex-wrap w-full sm:w-auto">
        <button
          type="button"
          onclick={onOpenSettings}
          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318] w-full sm:w-auto"
        >
          {t(locale, "syncConfigureInSettings")}
        </button>
        <button
          type="button"
          onclick={() => pickCustomDir(subTab === "mods" ? "mod" : "save")}
          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-sky)] text-[#111318] w-full sm:w-auto"
        >
          + {t(locale, "syncPickCustomFolder")}
        </button>
      </div>
    </section>
  {/if}

  <!-- Dedicated per-emulator tabs (shown when >1 emulator is configured or detected on peer) -->
  {#if availablePlatforms.length > 1}
    <div class="flex items-center gap-2 flex-wrap border-b-2 border-[var(--frame)] pb-2.5">
      {#each availablePlatforms as plat (plat)}
        <button
          type="button"
          onclick={() => selectPlatformTab(plat)}
          class="neo-btn px-3.5 py-2 text-xs font-black uppercase {activePlatform === plat
            ? 'neo-btn-dark-border bg-[var(--accent-yellow)] text-[#111318]'
            : 'bg-[var(--surface)] text-[var(--ink)]'}"
        >
          {platformTabLabel(plat)}
        </button>
      {/each}
    </div>
  {/if}

  <!-- Sub-tabs: Saves / Mods / Settings & Backup / Backups -->
  <div class="flex items-center justify-between gap-2 flex-wrap">
    <div class="flex items-center gap-2 flex-wrap">
      <button
        type="button"
        onclick={() => (subTab = "saves")}
        class="neo-btn px-3.5 py-2 text-xs {subTab === 'saves'
          ? 'neo-btn-dark-border bg-[var(--accent-mint)] text-[#111318]'
          : 'bg-[var(--surface)] text-[var(--ink)]'}"
      >
        {t(locale, "savesTab")} ({savesTotalCount})
      </button>
      {#if activePlatform !== "retroarch"}
        <button
          type="button"
          onclick={() => (subTab = "mods")}
          class="neo-btn px-3.5 py-2 text-xs {subTab === 'mods'
            ? 'neo-btn-dark-border bg-[var(--accent-sky)] text-[#111318]'
            : 'bg-[var(--surface)] text-[var(--ink)]'}"
        >
          {t(locale, "modsTab")} ({modsTotalCount})
        </button>
      {/if}
      {#if activePlatform !== "switch"}
        <button
          type="button"
          onclick={() => (subTab = "config")}
          class="neo-btn px-3.5 py-2 text-xs {subTab === 'config'
            ? 'neo-btn-dark-border bg-[var(--accent-yellow)] text-[#111318]'
            : 'bg-[var(--surface)] text-[var(--ink)]'}"
        >
          {t(locale, "syncConfigTab")}
        </button>
      {/if}
      <button
        type="button"
        onclick={() => (subTab = "backups")}
        class="neo-btn px-3.5 py-2 text-xs {subTab === 'backups'
          ? 'neo-btn-dark-border bg-[var(--accent-lilac)] text-[#111318]'
          : 'bg-[var(--surface)] text-[var(--ink)]'}"
      >
        {t(locale, "backupsTab")} ({backups.length})
      </button>
    </div>

    {#if activePlatform === "switch" && subTab !== "backups"}
      <div class="flex items-center gap-2 flex-wrap">
        <button
          type="button"
          onclick={() => pickCustomDir(subTab === "mods" ? "mod" : "save")}
          class="neo-btn px-2.5 py-1.5 text-[11px] bg-[var(--surface)] text-[var(--ink)]"
        >
          + {t(locale, "syncPickCustomFolder")}
        </button>
        {#if (subTab === "saves" && status?.custom_save_dir) || (subTab === "mods" && status?.custom_mod_dir)}
          <button
            type="button"
            onclick={() => clearCustomDir(subTab === "mods" ? "mod" : "save")}
            class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-[11px] bg-[var(--accent-coral)] text-[#111318]"
          >
            {t(locale, "syncClearCustomFolder")}
          </button>
        {/if}
      </div>
    {/if}
  </div>

  {#if subTab === "config" && activePlatform !== "switch"}
    <EmulatorBundlePanel
      {locale}
      {host}
      platform={activePlatform}
      roots={activePlatformRoots}
      {activePeerId}
      {onOpenSettings}
      onNotice={(msg) => (noticeMessage = msg)}
      onError={(msg) => (errorMessage = msg)}
      onTransferEnd={() => (transferProgress = null)}
      onRestored={() => void refreshAll(Boolean(activePeerId), true)}
    />
  {:else if subTab === "backups"}
    <!-- Backups list with total size, retention prune, and 1-click Restore -->
    <section class="flex flex-col gap-2.5">
      {#if backups.length > 0}
        <div class="neo-box p-3 flex items-center justify-between gap-2 flex-wrap bg-[var(--surface-alt)]">
          <div class="text-xs font-mono font-bold text-[var(--ink)]">
            {t(locale, "syncBackupsTotalSize")}: {backups.length} • {formatBytes(totalBackupsBytes)}
          </div>
          <button
            type="button"
            onclick={pruneOlderBackups}
            disabled={Boolean(busyMessage)}
            class="neo-btn px-3 py-1 text-xs bg-[var(--surface)] text-[var(--ink)]"
          >
            {t(locale, "syncPruneBackupsBtn")}
          </button>
        </div>
      {/if}
      {#if backups.length === 0}
        <div class="neo-box p-5 text-xs font-bold text-[var(--muted)]">
          {t(locale, "syncBackupsEmpty")}
        </div>
      {:else}
        {#each backups as bkp (bkp.id)}
          <div class="neo-box p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-3">
            <div class="min-w-0 flex flex-col gap-1">
              <div class="flex items-center gap-2 flex-wrap">
                <span
                  class="px-1.5 py-0.5 text-[10px] font-black uppercase {bkp.kind === 'save'
                    ? 'bg-[var(--accent-mint)]'
                    : 'bg-[var(--accent-sky)]'} text-[#111318]"
                >
                  {bkp.kind === "save" ? t(locale, "savesTab") : t(locale, "modsTab")}
                </span>
                <span class="text-sm font-black text-[var(--ink)] break-words">{bkp.game_name}</span>
              </div>
              <div class="text-[11px] font-mono text-[var(--muted)] break-all">
                {bkp.item_id} • {formatDate(0, bkp.created_at)} • {formatBytes(bkp.size_bytes)}
              </div>
            </div>
            <div class="flex items-center gap-2 flex-wrap w-full sm:w-auto">
              {#if !host.is_android}
                <button
                  type="button"
                  onclick={() => openFolder(bkp.zip_path)}
                  class="neo-btn px-2.5 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
                >
                  {t(locale, "syncOpenFolderBtn")}
                </button>
              {/if}
              <button
                type="button"
                onclick={() => (pendingRestore = bkp)}
                disabled={Boolean(busyMessage)}
                class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318] flex-1 sm:flex-none"
              >
                {t(locale, "syncRestoreBtn")}
              </button>
              <button
                type="button"
                onclick={() => removeBackup(bkp)}
                disabled={Boolean(busyMessage)}
                class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--accent-coral)] text-[#111318]"
              >
                {t(locale, "syncDeleteBackupBtn")}
              </button>
            </div>
          </div>
        {/each}
      {/if}
    </section>
  {:else}
    <!-- Filter + search + batch sync bar -->
    <div class="flex items-center justify-between gap-2 flex-wrap">
      <div class="flex items-center gap-1.5 flex-wrap">
        {#if comparison}
          <button
            type="button"
            onclick={() => (statusFilter = "all")}
            class="neo-btn px-2.5 py-1 text-[11px] {statusFilter === 'all'
              ? 'neo-btn-dark-border bg-[var(--accent-yellow)] text-[#111318]'
              : 'bg-[var(--surface)] text-[var(--ink)]'}"
          >
            {t(locale, "syncFilterAll")}
          </button>
          <button
            type="button"
            onclick={() => (statusFilter = "diff")}
            class="neo-btn px-2.5 py-1 text-[11px] {statusFilter === 'diff'
              ? 'neo-btn-dark-border bg-[var(--accent-coral)] text-[#111318]'
              : 'bg-[var(--surface)] text-[var(--ink)]'}"
          >
            {t(locale, "syncFilterDiff")}
          </button>
          <button
            type="button"
            onclick={() => (statusFilter = "only_local")}
            class="neo-btn px-2.5 py-1 text-[11px] {statusFilter === 'only_local'
              ? 'neo-btn-dark-border bg-[var(--accent-lilac)] text-[#111318]'
              : 'bg-[var(--surface)] text-[var(--ink)]'}"
          >
            {t(locale, "syncFilterOnlyLocal")}
          </button>
          <button
            type="button"
            onclick={() => (statusFilter = "only_remote")}
            class="neo-btn px-2.5 py-1 text-[11px] {statusFilter === 'only_remote'
              ? 'neo-btn-dark-border bg-[var(--accent-sky)] text-[#111318]'
              : 'bg-[var(--surface)] text-[var(--ink)]'}"
          >
            {t(locale, "syncFilterOnlyRemote")}
          </button>
        {:else}
          <span class="text-xs font-bold text-[var(--muted)]">{t(locale, "syncConnectPeerHint")}</span>
        {/if}
      </div>

      <div class="flex items-center gap-2 w-full sm:w-auto flex-wrap">
        {#if subTab === "saves" && activePlatform === "switch"}
          <button
            type="button"
            onclick={startImportSaveZip}
            disabled={Boolean(busyMessage)}
            class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)] w-full sm:w-auto"
          >
            {t(locale, "syncImportZipBtn")}
          </button>
        {/if}
        {#if comparison && batchNewerPlan.length > 0}
          <button
            type="button"
            onclick={() => (showBatchPreview = true)}
            disabled={Boolean(busyMessage)}
            class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318] w-full sm:w-auto"
          >
            {t(locale, "syncAllNewerBtn")} ({batchNewerPlan.length})
          </button>
        {/if}
        <label for="sync-search-input" class="sr-only">{t(locale, "syncSearchPlaceholder")}</label>
        <input
          id="sync-search-input"
          type="search"
          bind:value={searchQuery}
          placeholder={t(locale, "syncSearchPlaceholder")}
          class="bg-[var(--surface)] border-2 border-[var(--frame)] px-3 py-1.5 text-xs font-bold text-[var(--ink)] placeholder:text-[var(--muted)] flex-1 sm:w-56 min-w-0"
        />
      </div>
    </div>

    <!-- Live scanning progress bar directly above the Saves / Mods list -->
    {#if loading}
      <div class="neo-accent px-4 py-2.5 bg-[var(--accent-sky)] text-xs font-black flex flex-col gap-1.5">
        <div class="flex items-center justify-between gap-2">
          <div class="flex items-center gap-2 min-w-0">
            <span class="neo-spinner shrink-0" aria-hidden="true"></span>
            <span class="truncate">{t(locale, "syncScanning")}</span>
          </div>
          {#if scanPct !== null && scanProgress}
            <span class="font-mono text-[11px] shrink-0">
              {scanProgress.current}/{scanProgress.total} ({scanPct}%)
            </span>
          {/if}
        </div>
        <div class="w-full h-2.5 border-2 border-[#111318] bg-[#111318]/20 overflow-hidden">
          {#if scanPct !== null}
            <div
              class="h-full bg-[#111318] transition-[width] duration-100"
              style="width: {scanPct}%;"
            ></div>
          {:else}
            <div class="h-full w-1/3 bg-[#111318] animate-pulse"></div>
          {/if}
        </div>
        {#if scanProgress?.detail}
          <div class="text-[10px] font-mono truncate opacity-90">
            {scanProgress.detail}
          </div>
        {/if}
      </div>
    {/if}

    <!-- Items list -->
    {#if activeRows.length === 0}
      <div class="neo-box p-5 text-xs font-bold text-[var(--muted)]">
        {loading ? t(locale, "syncScanning") : t(locale, "syncNoItems")}
      </div>
    {:else if subTab === "mods"}
      <div class="flex flex-col gap-3">
        {#each modGameGroups as group (group.title_id)}
          <article class="neo-box overflow-hidden flex flex-col">
            <button
              type="button"
              aria-expanded={isModGameExpanded(group)}
              onclick={() => toggleModGame(group.title_id)}
              class="w-full text-left p-3.5 bg-[var(--surface)] hover:bg-[var(--surface-alt)] transition-colors flex items-center justify-between gap-3 cursor-pointer"
            >
              <div class="flex items-center gap-2.5 min-w-0">
                <span
                  aria-hidden="true"
                  class="neo-chevron text-xs font-black text-[var(--accent-yellow)] shrink-0"
                  style="transform: rotate({isModGameExpanded(group) ? 90 : 0}deg);"
                >
                  ▶
                </span>
                <div class="min-w-0 flex flex-col gap-0.5">
                  <span class="text-sm font-black text-[var(--ink)] break-words">
                    {group.game_name}
                  </span>
                  <span class="text-[11px] font-mono text-[var(--muted)]">
                    {group.title_id}
                  </span>
                </div>
              </div>

              <div class="flex items-center gap-1.5 flex-wrap justify-end shrink-0">
                <span class="px-2 py-0.5 text-[10px] font-mono font-black uppercase border border-[var(--frame)] bg-[var(--bg)] text-[var(--ink)]">
                  {#if comparison}
                    {group.localCount} / {group.remoteCount} {t(locale, "syncModsUnit")}
                  {:else}
                    {group.mods.length} {t(locale, "syncModsUnit")}
                  {/if}
                </span>
                {#if comparison}
                  {#if group.diffCount === 0}
                    <span class="px-2 py-0.5 text-[10px] font-black uppercase bg-[var(--accent-mint)] text-[#111318]">
                      {t(locale, "syncStatusInSync")}
                    </span>
                  {:else}
                    {#if group.inSyncCount > 0}
                      <span class="px-2 py-0.5 text-[10px] font-black uppercase bg-[var(--accent-mint)] text-[#111318]">
                        ✓ {group.inSyncCount} {t(locale, "syncStatusInSync")}
                      </span>
                    {/if}
                    <span class="px-2 py-0.5 text-[10px] font-black uppercase bg-[var(--accent-yellow)] text-[#111318]">
                      {group.diffCount} {t(locale, "syncDiffsUnit")}
                    </span>
                  {/if}
                {/if}
              </div>
            </button>

            {#if isModGameExpanded(group)}
              <div
                transition:slide={{ duration: 180, easing: cubicOut }}
                class="border-t-2 border-[var(--frame)] bg-[var(--surface-alt)] p-3 flex flex-col gap-2.5"
              >
                {#each group.mods as row (row.id)}
                  <div class="bg-[var(--surface)] border-2 border-[var(--frame)] p-3 flex flex-col gap-2.5">
                    <div class="flex items-start justify-between gap-2 flex-wrap">
                      <div class="min-w-0 flex items-center gap-1.5 flex-wrap">
                        <span class="text-xs font-black font-mono text-[var(--ink)] break-all">
                          {row.mod_name ?? row.id}
                        </span>
                        {#if row.local?.disabled}
                          <span class="px-1.5 py-0.5 text-[10px] font-black uppercase bg-[var(--accent-coral)] text-[#111318]">
                            {t(locale, "syncModDisabledBadge")}
                          </span>
                        {/if}
                        {#if isBatchIgnored(row)}
                          <span class="px-1.5 py-0.5 text-[10px] font-black uppercase border border-[var(--frame)] bg-[var(--surface-alt)] text-[var(--muted)]">
                            {t(locale, "syncIgnoredBatchBadge")}
                          </span>
                        {/if}
                      </div>
                      {#if comparison}
                        <span class="shrink-0 px-2 py-0.5 text-[10px] font-black uppercase {statusBadgeClass(row.status)}">
                          {statusLabel(row.status)}
                        </span>
                      {/if}
                    </div>

                    <div class="grid grid-cols-1 sm:grid-cols-2 gap-2 text-xs">
                      <div class="bg-[var(--bg)] border border-[var(--frame)] p-2 flex flex-col gap-0.5">
                        <span class="text-[10px] font-black uppercase text-[var(--accent-sky)]">
                          {t(locale, "syncThisDevice")}
                        </span>
                        {#if row.local}
                          <span class="font-mono font-bold text-[var(--ink)]">
                            {formatDate(row.local.last_modified_ms, row.local.last_modified)}
                          </span>
                          <span class="text-[11px] font-mono text-[var(--muted)]">
                            {formatBytes(row.local.size_bytes)} • {row.local.file_count} {t(locale, "syncFilesUnit")}
                          </span>
                        {:else}
                          <span class="text-[11px] italic text-[var(--muted)]">
                            {t(locale, "syncNotPresent")}
                          </span>
                        {/if}
                      </div>

                      <div class="bg-[var(--bg)] border border-[var(--frame)] p-2 flex flex-col gap-0.5">
                        <span class="text-[10px] font-black uppercase text-[var(--accent-yellow)]">
                          {comparison ? comparison.peer.name : t(locale, "syncRemoteDevice")}
                        </span>
                        {#if !comparison}
                          <span class="text-[11px] italic text-[var(--muted)]">-</span>
                        {:else if row.remote}
                          <span class="font-mono font-bold text-[var(--ink)]">
                            {formatDate(row.remote.last_modified_ms, row.remote.last_modified)}
                          </span>
                          <span class="text-[11px] font-mono text-[var(--muted)]">
                            {formatBytes(row.remote.size_bytes)} • {row.remote.file_count} {t(locale, "syncFilesUnit")}
                          </span>
                        {:else}
                          <span class="text-[11px] italic text-[var(--muted)]">
                            {t(locale, "syncWillBeCreated")}
                          </span>
                        {/if}
                      </div>
                    </div>

                    <div class="flex flex-wrap items-center gap-2">
                      {#if comparison}
                        <button
                          type="button"
                          disabled={!row.local || Boolean(busyMessage)}
                          onclick={() => requestTransfer("push", row)}
                          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-sky)] text-[#111318] disabled:opacity-40"
                        >
                          {t(locale, "syncPushBtn")}
                        </button>
                        <button
                          type="button"
                          disabled={!row.remote || Boolean(busyMessage)}
                          onclick={() => requestTransfer("pull", row)}
                          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318] disabled:opacity-40"
                        >
                          {t(locale, "syncPullBtn")}
                        </button>
                        <button
                          type="button"
                          disabled={Boolean(busyMessage)}
                          onclick={() => toggleBatchIgnore(row)}
                          class="neo-btn px-2.5 py-1.5 text-[11px] bg-[var(--surface-alt)] text-[var(--ink)]"
                        >
                          {isBatchIgnored(row)
                            ? t(locale, "syncUnignoreBatchBtn")
                            : t(locale, "syncIgnoreBatchBtn")}
                        </button>
                      {/if}
                      {#if row.local}
                        {#if activePlatform === "switch"}
                          <button
                            type="button"
                            disabled={Boolean(busyMessage)}
                            onclick={() => toggleModDisabled(row)}
                            class="neo-btn px-2.5 py-1.5 text-[11px] bg-[var(--surface-alt)] text-[var(--ink)]"
                          >
                            {row.local.disabled
                              ? t(locale, "syncEnableModBtn")
                              : t(locale, "syncDisableModBtn")}
                          </button>
                        {/if}
                        {#if !host.is_android && row.local.local_path}
                          <button
                            type="button"
                            onclick={() => openFolder(row.local?.local_path)}
                            class="neo-btn px-2.5 py-1.5 text-[11px] bg-[var(--surface-alt)] text-[var(--ink)]"
                          >
                            {t(locale, "syncOpenFolderBtn")}
                          </button>
                        {/if}
                        {#if activePlatform === "switch"}
                          <button
                            type="button"
                            disabled={Boolean(busyMessage)}
                            onclick={() => (pendingDeleteMod = row)}
                            class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-[11px] bg-[var(--accent-coral)] text-[#111318]"
                          >
                            {t(locale, "syncDeleteModBtn")}
                          </button>
                        {/if}
                      {/if}
                    </div>
                  </div>
                {/each}
              </div>
            {/if}
          </article>
        {/each}
      </div>
    {:else}
      <div class="flex flex-col gap-3">
        {#each activeRows as row (row.id)}
          <article class="neo-box p-3.5 flex flex-col gap-3">
            <div class="flex items-start justify-between gap-2 flex-wrap">
              <div class="min-w-0 flex flex-col gap-0.5">
                <div class="text-sm font-black text-[var(--ink)] break-words flex items-center gap-1.5 flex-wrap">
                  <span>{row.game_name}</span>
                  {#if row.is_shared_memcard}
                    <span class="px-1.5 py-0.5 text-[10px] font-black uppercase bg-[var(--accent-yellow)] text-[#111318]">
                      {t(locale, "syncSharedMemcardBadge")}
                    </span>
                  {/if}
                  {#if isBatchIgnored(row)}
                    <span class="px-1.5 py-0.5 text-[10px] font-black uppercase border border-[var(--frame)] bg-[var(--surface-alt)] text-[var(--muted)]">
                      {t(locale, "syncIgnoredBatchBadge")}
                    </span>
                  {/if}
                </div>
                <div class="flex items-center gap-2 flex-wrap text-[11px] font-mono text-[var(--muted)]">
                  <span>{row.title_id}</span>
                  {#if row.mod_name}
                    <span class="px-1.5 py-0.5 border border-[var(--frame)] bg-[var(--surface-alt)] text-[var(--ink)] break-all">
                      {row.mod_name}
                    </span>
                  {/if}
                </div>
              </div>
              {#if comparison}
                <span class="shrink-0 px-2 py-0.5 text-[10px] font-black uppercase {statusBadgeClass(row.status)}">
                  {statusLabel(row.status)}
                </span>
              {/if}
            </div>

            <!-- Local vs Remote exact timestamps & sizes -->
            <div class="grid grid-cols-1 sm:grid-cols-2 gap-2 text-xs">
              <div class="bg-[var(--bg)] border border-[var(--frame)] p-2.5 flex flex-col gap-0.5">
                <span class="text-[10px] font-black uppercase text-[var(--accent-sky)]">
                  {t(locale, "syncThisDevice")}
                </span>
                {#if row.local}
                  <span class="font-mono font-bold text-[var(--ink)]">
                    {formatDate(row.local.last_modified_ms, row.local.last_modified)}
                  </span>
                  <span class="text-[11px] font-mono text-[var(--muted)]">
                    {formatBytes(row.local.size_bytes)} • {row.local.file_count} {t(locale, "syncFilesUnit")}
                  </span>
                {:else}
                  <span class="text-[11px] italic text-[var(--muted)]">
                    {t(locale, "syncNotPresent")}
                  </span>
                {/if}
              </div>

              <div class="bg-[var(--bg)] border border-[var(--frame)] p-2.5 flex flex-col gap-0.5">
                <span class="text-[10px] font-black uppercase text-[var(--accent-yellow)]">
                  {comparison ? comparison.peer.name : t(locale, "syncRemoteDevice")}
                </span>
                {#if !comparison}
                  <span class="text-[11px] italic text-[var(--muted)]">-</span>
                {:else if row.remote}
                  <span class="font-mono font-bold text-[var(--ink)]">
                    {formatDate(row.remote.last_modified_ms, row.remote.last_modified)}
                  </span>
                  <span class="text-[11px] font-mono text-[var(--muted)]">
                    {formatBytes(row.remote.size_bytes)} • {row.remote.file_count} {t(locale, "syncFilesUnit")}
                  </span>
                {:else}
                  <span class="text-[11px] italic text-[var(--muted)]">
                    {t(locale, "syncWillBeCreated")}
                  </span>
                {/if}
              </div>
            </div>

            <div class="flex flex-wrap items-center gap-2">
              {#if comparison}
                <button
                  type="button"
                  disabled={!row.local || Boolean(busyMessage)}
                  onclick={() => requestTransfer("push", row)}
                  class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-sky)] text-[#111318] disabled:opacity-40"
                >
                  {t(locale, "syncPushBtn")}
                </button>
                <button
                  type="button"
                  disabled={!row.remote || Boolean(busyMessage)}
                  onclick={() => requestTransfer("pull", row)}
                  class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318] disabled:opacity-40"
                >
                  {t(locale, "syncPullBtn")}
                </button>
                <button
                  type="button"
                  disabled={Boolean(busyMessage)}
                  onclick={() => toggleBatchIgnore(row)}
                  class="neo-btn px-2.5 py-1.5 text-[11px] bg-[var(--surface-alt)] text-[var(--ink)]"
                >
                  {isBatchIgnored(row)
                    ? t(locale, "syncUnignoreBatchBtn")
                    : t(locale, "syncIgnoreBatchBtn")}
                </button>
              {/if}
              {#if row.local}
                <button
                  type="button"
                  disabled={Boolean(busyMessage)}
                  onclick={() => exportSaveZip(row)}
                  class="neo-btn px-2.5 py-1.5 text-[11px] bg-[var(--surface-alt)] text-[var(--ink)]"
                >
                  {t(locale, "syncExportZipBtn")}
                </button>
                {#if !host.is_android && row.local.local_path}
                  <button
                    type="button"
                    onclick={() => openFolder(row.local?.local_path)}
                    class="neo-btn px-2.5 py-1.5 text-[11px] bg-[var(--surface-alt)] text-[var(--ink)]"
                  >
                    {t(locale, "syncOpenFolderBtn")}
                  </button>
                {/if}
              {/if}
            </div>
          </article>
        {/each}
      </div>
    {/if}
  {/if}
</div>

<!-- Single Transfer Confirmation & Overwrite Warning Modal -->
{#if pendingTransfer && comparison}
  <div
    role="presentation"
    transition:fade={{ duration: 150 }}
    onclick={(ev) => {
      if (ev.target === ev.currentTarget && !busyMessage) pendingTransfer = null;
    }}
    class="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-2 sm:p-4"
  >
    <div
      role="dialog"
      aria-modal="true"
      transition:fly={{ y: 18, duration: 190, easing: cubicOut }}
      style="max-height: calc(100vh - 1rem); max-height: calc(100dvh - 1rem);"
      class="neo-box w-full max-w-lg flex flex-col overflow-hidden"
    >
      <div class="shrink-0 flex items-center justify-between border-b-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)]">
        <h3 class="text-sm font-black uppercase text-[var(--ink)]">{t(locale, "syncConfirmTitle")}</h3>
        <button
          type="button"
          disabled={Boolean(busyMessage)}
          onclick={() => (pendingTransfer = null)}
          class="neo-btn px-2.5 py-1 text-xs bg-[var(--surface-alt)] text-[var(--ink)] disabled:opacity-40"
        >
          {t(locale, "close")}
        </button>
      </div>

      <div class="flex-1 min-h-0 overflow-y-auto px-4 py-3 flex flex-col gap-3 text-xs">
        <div>
          <div class="text-sm font-black text-[var(--ink)] break-words">
            {pendingTransfer.item.game_name}
          </div>
          <div class="font-mono text-[11px] text-[var(--muted)] break-all">
            {pendingTransfer.item.id}
          </div>
        </div>

        <div class="bg-[var(--bg)] border-2 border-[var(--frame)] p-2.5 font-black uppercase">
          {t(locale, "syncConfirmDirection")}:
          {#if pendingTransfer.direction === "push"}
            <span class="text-[var(--accent-sky)]">
              {status?.identity.name ?? t(locale, "syncThisDevice")} → {comparison.peer.name}
            </span>
          {:else}
            <span class="text-[var(--accent-yellow)]">
              {comparison.peer.name} → {status?.identity.name ?? t(locale, "syncThisDevice")}
            </span>
          {/if}
        </div>

        {#if pendingTransfer.item.is_shared_memcard}
          <div class="border-2 border-[#111318] bg-[var(--accent-yellow)] text-[#111318] p-2.5 font-bold">
            {t(locale, "syncSharedMemcardWarn")}
          </div>
        {/if}

        <div class="grid grid-cols-1 sm:grid-cols-2 gap-2">
          <div class="bg-[var(--bg)] border border-[var(--frame)] p-2.5 flex flex-col gap-0.5">
            <span class="text-[10px] font-black uppercase text-[var(--accent-mint)]">
              {t(locale, "syncConfirmSource")}
            </span>
            {#if pendingTransfer.direction === "push" && pendingTransfer.item.local}
              <span class="font-mono font-bold">
                {formatDate(pendingTransfer.item.local.last_modified_ms, pendingTransfer.item.local.last_modified)}
              </span>
              <span class="font-mono text-[11px] text-[var(--muted)]">
                {formatBytes(pendingTransfer.item.local.size_bytes)} • {pendingTransfer.item.local.file_count} {t(locale, "syncFilesUnit")}
              </span>
            {:else if pendingTransfer.direction === "pull" && pendingTransfer.item.remote}
              <span class="font-mono font-bold">
                {formatDate(pendingTransfer.item.remote.last_modified_ms, pendingTransfer.item.remote.last_modified)}
              </span>
              <span class="font-mono text-[11px] text-[var(--muted)]">
                {formatBytes(pendingTransfer.item.remote.size_bytes)} • {pendingTransfer.item.remote.file_count} {t(locale, "syncFilesUnit")}
              </span>
            {/if}
          </div>

          <div class="bg-[var(--bg)] border border-[var(--frame)] p-2.5 flex flex-col gap-0.5">
            <span class="text-[10px] font-black uppercase text-[var(--accent-yellow)]">
              {t(locale, "syncConfirmTarget")}
            </span>
            {#if pendingTransfer.direction === "push"}
              {#if pendingTransfer.item.remote}
                <span class="font-mono font-bold">
                  {formatDate(pendingTransfer.item.remote.last_modified_ms, pendingTransfer.item.remote.last_modified)}
                </span>
                <span class="font-mono text-[11px] text-[var(--muted)]">
                  {formatBytes(pendingTransfer.item.remote.size_bytes)} • {pendingTransfer.item.remote.file_count} {t(locale, "syncFilesUnit")}
                </span>
              {:else}
                <span class="italic text-[var(--muted)]">{t(locale, "syncWillBeCreated")}</span>
              {/if}
            {:else if pendingTransfer.item.local}
              <span class="font-mono font-bold">
                {formatDate(pendingTransfer.item.local.last_modified_ms, pendingTransfer.item.local.last_modified)}
              </span>
              <span class="font-mono text-[11px] text-[var(--muted)]">
                {formatBytes(pendingTransfer.item.local.size_bytes)} • {pendingTransfer.item.local.file_count} {t(locale, "syncFilesUnit")}
              </span>
            {:else}
              <span class="italic text-[var(--muted)]">{t(locale, "syncWillBeCreated")}</span>
            {/if}
          </div>
        </div>

        {#if pendingTransfer.isOverwritingNewer}
          <div class="neo-accent p-3 bg-[var(--accent-coral)] flex flex-col gap-1">
            <div class="font-black uppercase">{t(locale, "syncOverwriteWarningTitle")}</div>
            <div class="font-bold">{t(locale, "syncOverwriteWarningBody")}</div>
          </div>
        {/if}

        {#if busyMessage}
          <div class="neo-accent p-3 bg-[var(--accent-yellow)] flex flex-col gap-2">
            <div class="flex items-center justify-between gap-2 font-black">
              <div class="flex items-center gap-2 min-w-0">
                <span class="neo-spinner shrink-0" aria-hidden="true"></span>
                <span class="truncate">
                  {transferProgress ? phaseLabel(transferProgress.phase) : busyMessage}
                </span>
              </div>
              {#if transferProgress && transferProgress.phase !== "applying_remote"}
                <span class="font-mono text-[11px] shrink-0">{transferProgress.percent}%</span>
              {/if}
            </div>
            <div class="w-full h-3.5 border-2 border-[#111318] bg-[#111318]/20 overflow-hidden">
              <div
                class="h-full bg-[#111318] transition-[width] duration-100"
                style="width: {!transferProgress || transferProgress.phase === 'applying_remote'
                  ? 100
                  : transferProgress.percent}%;"
              ></div>
            </div>
            {#if transferProgress}
              <div class="text-[11px] font-mono font-bold">
                {#if transferProgress.bytes_total > 0}
                  {formatBytes(transferProgress.bytes_done)} / {formatBytes(transferProgress.bytes_total)}
                {:else if transferProgress.files_total > 0}
                  {transferProgress.files_done} / {transferProgress.files_total} {t(locale, "syncFilesUnit")}
                {/if}
              </div>
            {/if}
          </div>
        {/if}

        {#if transferModalError}
          <div class="neo-accent p-3 bg-[var(--accent-coral)] font-mono font-bold break-all">
            {transferModalError}
          </div>
        {/if}

        <p class="text-[11px] text-[var(--muted)]">{t(locale, "syncConfirmBackupNote")}</p>
      </div>

      <div class="shrink-0 border-t-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] flex justify-end gap-2 flex-wrap">
        <button
          type="button"
          onclick={() => (pendingTransfer = null)}
          class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
        >
          {t(locale, "syncCancel")}
        </button>
        <button
          type="button"
          onclick={confirmPendingTransfer}
          disabled={Boolean(busyMessage)}
          class="neo-btn neo-btn-dark-border px-4 py-1.5 text-xs {pendingTransfer.isOverwritingNewer
            ? 'bg-[var(--accent-coral)]'
            : 'bg-[var(--accent-mint)]'} text-[#111318]"
        >
          {pendingTransfer.isOverwritingNewer
            ? t(locale, "syncForceOverwrite")
            : t(locale, "syncConfirmProceed")}
        </button>
      </div>
    </div>
  </div>
{/if}

<!-- Batch "Sync all newer" Preview Modal -->
{#if showBatchPreview && comparison}
  <div
    role="presentation"
    transition:fade={{ duration: 150 }}
    onclick={(ev) => {
      if (ev.target === ev.currentTarget) showBatchPreview = false;
    }}
    class="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-2 sm:p-4"
  >
    <div
      role="dialog"
      aria-modal="true"
      transition:fly={{ y: 18, duration: 190, easing: cubicOut }}
      style="max-height: calc(100vh - 1rem); max-height: calc(100dvh - 1rem);"
      class="neo-box w-full max-w-xl flex flex-col overflow-hidden"
    >
      <div class="shrink-0 flex items-center justify-between border-b-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)]">
        <h3 class="text-sm font-black uppercase text-[var(--ink)]">{t(locale, "syncBatchTitle")}</h3>
        <button
          type="button"
          onclick={() => (showBatchPreview = false)}
          class="neo-btn px-2.5 py-1 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
        >
          {t(locale, "close")}
        </button>
      </div>
      <div class="flex-1 min-h-0 overflow-y-auto px-4 py-3 flex flex-col gap-2.5 text-xs">
        <p class="text-[var(--muted)] font-bold">{t(locale, "syncBatchIntro")}</p>
        {#if batchNewerPlan.length === 0}
          <p class="font-bold text-[var(--ink)]">{t(locale, "syncBatchEmpty")}</p>
        {:else}
          {#each batchNewerPlan as entry (entry.item.id)}
            <div class="bg-[var(--bg)] border border-[var(--frame)] p-2.5 flex flex-col gap-1">
              <div class="flex items-center justify-between gap-2 flex-wrap">
                <div class="flex items-center gap-1.5 flex-wrap min-w-0">
                  <span class="font-black text-[var(--ink)]">{entry.item.game_name}</span>
                  {#if entry.item.mod_name}
                    <span class="px-1.5 py-0.5 text-[10px] font-mono border border-[var(--frame)] bg-[var(--surface-alt)] text-[var(--ink)] break-all">
                      {entry.item.mod_name}
                    </span>
                  {/if}
                </div>
                <span
                  class="px-1.5 py-0.5 text-[10px] font-black uppercase {entry.direction === 'push'
                    ? 'bg-[var(--accent-sky)]'
                    : 'bg-[var(--accent-yellow)]'} text-[#111318]"
                >
                  {entry.direction === "push" ? t(locale, "syncPushBtn") : t(locale, "syncPullBtn")}
                </span>
              </div>
              <div class="text-[11px] font-mono text-[var(--muted)]">
                {t(locale, "syncThisDevice")}: {entry.item.local
                  ? formatDate(entry.item.local.last_modified_ms, entry.item.local.last_modified)
                  : t(locale, "syncNotPresent")}
                •
                {comparison.peer.name}: {entry.item.remote
                  ? formatDate(entry.item.remote.last_modified_ms, entry.item.remote.last_modified)
                  : t(locale, "syncWillBeCreated")}
              </div>
            </div>
          {/each}
        {/if}
      </div>
      <div class="shrink-0 border-t-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] flex justify-end gap-2">
        <button
          type="button"
          onclick={() => (showBatchPreview = false)}
          class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
        >
          {t(locale, "syncCancel")}
        </button>
        <button
          type="button"
          onclick={runBatchNewer}
          disabled={batchNewerPlan.length === 0 || Boolean(busyMessage)}
          class="neo-btn neo-btn-dark-border px-4 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318] disabled:opacity-40"
        >
          {t(locale, "syncBatchRun")} ({batchNewerPlan.length})
        </button>
      </div>
    </div>
  </div>
{/if}

<!-- Restore Backup Confirmation Modal -->
{#if pendingRestore}
  <div
    role="presentation"
    transition:fade={{ duration: 150 }}
    onclick={(ev) => {
      if (ev.target === ev.currentTarget) pendingRestore = null;
    }}
    class="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-2 sm:p-4"
  >
    <div
      role="dialog"
      aria-modal="true"
      transition:fly={{ y: 18, duration: 190, easing: cubicOut }}
      class="neo-box w-full max-w-md flex flex-col overflow-hidden"
    >
      <div class="border-b-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] font-black uppercase text-sm">
        {t(locale, "syncRestoreBtn")}
      </div>
      <div class="px-4 py-3 flex flex-col gap-2 text-xs">
        <div class="font-black text-[var(--ink)]">{pendingRestore.game_name}</div>
        <div class="font-mono text-[11px] text-[var(--muted)]">
          {formatDate(0, pendingRestore.created_at)} • {formatBytes(pendingRestore.size_bytes)}
        </div>
        <p class="font-bold text-[var(--ink)]">{t(locale, "syncRestoreConfirm")}</p>
      </div>
      <div class="border-t-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] flex justify-end gap-2">
        <button
          type="button"
          onclick={() => (pendingRestore = null)}
          class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
        >
          {t(locale, "syncCancel")}
        </button>
        <button
          type="button"
          onclick={confirmRestoreBackup}
          class="neo-btn neo-btn-dark-border px-4 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318]"
        >
          {t(locale, "syncRestoreBtn")}
        </button>
      </div>
    </div>
  </div>
{/if}

<!-- Delete Mod Confirmation Modal -->
{#if pendingDeleteMod}
  <div
    role="presentation"
    transition:fade={{ duration: 150 }}
    onclick={(ev) => {
      if (ev.target === ev.currentTarget) pendingDeleteMod = null;
    }}
    class="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-2 sm:p-4"
  >
    <div
      role="dialog"
      aria-modal="true"
      transition:fly={{ y: 18, duration: 190, easing: cubicOut }}
      class="neo-box w-full max-w-md flex flex-col overflow-hidden"
    >
      <div class="border-b-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] font-black uppercase text-sm">
        {t(locale, "syncDeleteModConfirmTitle")}
      </div>
      <div class="px-4 py-3 flex flex-col gap-2 text-xs">
        <div class="font-black text-[var(--ink)]">{pendingDeleteMod.game_name}</div>
        <div class="font-mono text-[11px] text-[var(--muted)] break-all">
          {pendingDeleteMod.mod_name ?? pendingDeleteMod.id}
        </div>
        <p class="font-bold text-[var(--ink)]">{t(locale, "syncDeleteModConfirmBody")}</p>
      </div>
      <div class="border-t-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] flex justify-end gap-2">
        <button
          type="button"
          onclick={() => (pendingDeleteMod = null)}
          class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
        >
          {t(locale, "syncCancel")}
        </button>
        <button
          type="button"
          onclick={confirmDeleteMod}
          class="neo-btn neo-btn-dark-border px-4 py-1.5 text-xs bg-[var(--accent-coral)] text-[#111318]"
        >
          {t(locale, "syncDeleteModBtn")}
        </button>
      </div>
    </div>
  </div>
{/if}

<!-- Import Save ZIP Modal -->
{#if pendingImportSave}
  <div
    role="presentation"
    transition:fade={{ duration: 150 }}
    onclick={(ev) => {
      if (ev.target === ev.currentTarget) pendingImportSave = null;
    }}
    class="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-2 sm:p-4"
  >
    <div
      role="dialog"
      aria-modal="true"
      transition:fly={{ y: 18, duration: 190, easing: cubicOut }}
      class="neo-box w-full max-w-md flex flex-col overflow-hidden"
    >
      <div class="border-b-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] font-black uppercase text-sm">
        {t(locale, "syncImportZipTitle")}
      </div>
      <div class="px-4 py-3 flex flex-col gap-2.5 text-xs">
        <div class="font-mono text-[11px] text-[var(--muted)] break-all">
          {pendingImportSave.zipPath}
        </div>
        <label class="flex flex-col gap-1 font-bold text-[var(--ink)]">
          <span>{t(locale, "syncImportZipTidLabel")}</span>
          <input
            type="text"
            maxlength="16"
            placeholder="010074F013262000"
            bind:value={pendingImportSave.titleId}
            class="bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-2 text-xs font-mono uppercase text-[var(--ink)]"
          />
        </label>
      </div>
      <div class="border-t-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] flex justify-end gap-2">
        <button
          type="button"
          onclick={() => (pendingImportSave = null)}
          class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
        >
          {t(locale, "syncCancel")}
        </button>
        <button
          type="button"
          onclick={confirmImportSaveZip}
          class="neo-btn neo-btn-dark-border px-4 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318]"
        >
          {t(locale, "syncImportZipConfirm")}
        </button>
      </div>
    </div>
  </div>
{/if}
