<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import {
    isPermissionGranted,
    requestPermission,
    sendNotification,
  } from "@tauri-apps/plugin-notification";
  import { onMount } from "svelte";
  import GameCard from "./lib/components/GameCard.svelte";
  import InstallPanel from "./lib/components/InstallPanel.svelte";
  import SettingsModal from "./lib/components/SettingsModal.svelte";
  import AndroidPermissionsModal from "./lib/components/AndroidPermissionsModal.svelte";
  import { isAndroidSafAvailable, safConfigureBackgroundChecks } from "./lib/androidSaf";
  import { DEFAULT_CATALOG_URL } from "./lib/config";
  import { detectInitialLocale, formatUpdatesBanner, t, type Locale } from "./lib/i18n";
  import type {
    CatalogIndex,
    CatalogSyncPayload,
    DetectedLocation,
    HostInfo,
    InstallationRecord,
    PlatformBadge,
    UpdateSummary,
  } from "./lib/types";

  let host = $state<HostInfo>({
    os: "linux",
    arch: "x86_64",
    host_key: "linux-x64",
    app_version: "0.1.0",
    is_android: false,
  });

  let locale = $state<Locale>(detectInitialLocale());
  let theme = $state<"dark" | "light">("dark");
  let catalogUrl = $state(DEFAULT_CATALOG_URL);
  let notificationsEnabled = $state(true);
  let wineCommand = $state("");
  let switch1Dir = $state("");
  let separateSwitch2 = $state(false);
  let switch2Dir = $state("");

  let catalog = $state<CatalogIndex | null>(null);
  let installations = $state<InstallationRecord[]>([]);
  let updates = $state<UpdateSummary>({ items: [], available_count: 0, app_update: null });
  let detectedSwitchEmus = $state<DetectedLocation[]>([]);

  let syncState = $state<"idle" | "fresh" | "cached" | "offline">("idle");
  let syncError = $state<string | null>(null);
  let syncing = $state(false);

  let platformFilter = $state<"all" | PlatformBadge>("all");
  let navFilter = $state<"all" | "updates" | "installed">("all");
  let query = $state("");
  let selectedGameId = $state<string | null>(null);
  let showSettings = $state(false);
  let showAndroidOnboarding = $state(false);

  const filteredGames = $derived.by(() => {
    if (!catalog) return [];
    return catalog.games.filter((g) => {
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
    filteredGames.find((g) => g.id === selectedGameId) ?? filteredGames[0] ?? null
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
          title: t(locale, "updateNotificationTitle"),
          body: formatUpdatesBanner(locale, count),
        });
      }
    } catch {
      // System notifications may be unavailable in headless or restricted sessions.
    }
  }

  async function syncNow(notifyOnUpdates = false) {
    if (!catalogUrl.trim()) return;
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
      if (!selectedGameId && payload.index.games.length > 0) {
        selectedGameId = payload.index.games[0].id;
      }
      if (notifyOnUpdates && payload.updates.available_count > 0) {
        await notifyStartupUpdates(payload.updates.available_count);
      }
    } catch (err) {
      syncError = String(err);
    } finally {
      syncing = false;
    }
  }

  async function saveSettings(vals: {
    locale: Locale;
    theme: "dark" | "light";
    catalogUrl: string;
    notificationsEnabled: boolean;
    wineCommand: string;
    switch1Dir: string;
    separateSwitch2: boolean;
    switch2Dir: string;
  }) {
    locale = vals.locale;
    theme = vals.theme;
    catalogUrl = vals.catalogUrl;
    notificationsEnabled = vals.notificationsEnabled;
    wineCommand = vals.wineCommand;
    switch1Dir = vals.switch1Dir;
    separateSwitch2 = vals.separateSwitch2;
    switch2Dir = vals.switch2Dir;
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
        invoke("set_setting", { key: "default_switch1_dir", value: switch1Dir }),
        invoke("set_setting", {
          key: "separate_switch2_emu",
          value: separateSwitch2 ? "true" : "false",
        }),
        invoke("set_setting", { key: "default_switch2_dir", value: switch2Dir }),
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
    switch1Dir = uri;
    try {
      await invoke("set_setting", { key: "default_switch1_dir", value: uri });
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
          "separate_switch2_emu",
          "default_switch2_dir",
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
      if (saved.default_switch1_dir) switch1Dir = saved.default_switch1_dir;
      if (saved.separate_switch2_emu) separateSwitch2 = saved.separate_switch2_emu === "true";
      if (saved.default_switch2_dir) switch2Dir = saved.default_switch2_dir;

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

<div class="min-h-screen flex flex-col pb-16 sm:pb-6">
  <div class="max-w-6xl w-full mx-auto p-3 sm:p-5 flex flex-col gap-4 flex-1">
    <header class="neo-accent px-4 py-3 flex items-center justify-between gap-3 flex-wrap bg-[var(--accent-yellow)]">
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
          onclick={toggleQuickLocale}
          class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--surface)] text-[var(--ink)]"
        >
          {locale.toUpperCase()}
        </button>
        <button
          type="button"
          onclick={() => syncNow(false)}
          disabled={syncing || !catalogUrl}
          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--surface)] text-[var(--ink)] disabled:opacity-50"
        >
          {t(locale, "refresh")}
        </button>
        <button
          type="button"
          onclick={() => (showSettings = true)}
          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--surface)] text-[var(--ink)]"
        >
          {t(locale, "settings")}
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
      <div class="neo-accent px-4 py-2.5 bg-[var(--accent-sky)] flex items-center justify-between gap-3 flex-wrap text-xs font-black uppercase">
        <span>{t(locale, "appUpdateBanner")}: {updates.app_update.tag}</span>
        <span class="font-mono">{updates.app_update.release_url}</span>
      </div>
    {/if}

    {#if updates.available_count > 0}
      <div class="neo-accent px-4 py-3 bg-[var(--accent-coral)] flex items-center justify-between gap-3 flex-wrap">
        <strong class="text-sm font-black uppercase">
          {formatUpdatesBanner(locale, updates.available_count)}
        </strong>
        <button
          type="button"
          onclick={() => (navFilter = navFilter === "updates" ? "all" : "updates")}
          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318]"
        >
          {navFilter === "updates" ? t(locale, "showAll") : t(locale, "showUpdates")}
        </button>
      </div>
    {/if}

    {#if syncError}
      <div class="neo-accent px-4 py-3 bg-[var(--accent-coral)] text-xs font-mono font-bold">
        {syncError}
      </div>
    {/if}

    {#if !catalogUrl}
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

        <input
          type="search"
          bind:value={query}
          placeholder={t(locale, "searchPlaceholder")}
          class="bg-[var(--surface)] border-2 border-[var(--frame)] px-3 py-1.5 text-xs font-bold text-[var(--ink)] placeholder:text-[var(--muted)] w-full sm:w-56"
        />
      </div>

      {#if filteredGames.length === 0}
        <div class="neo-box p-5 text-sm text-[var(--muted)] font-bold">
          {t(locale, "noGamesMatch")}
        </div>
      {:else}
        <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-4">
          {#each filteredGames as game (game.id)}
            <GameCard
              {game}
              {locale}
              selected={selectedGame?.id === game.id}
              installation={installations.find((i) => i.game_id === game.id)}
              updateItem={updates.items.find((u) => u.game_id === game.id)}
              onSelect={() => (selectedGameId = game.id)}
            />
          {/each}
        </div>

        {#if selectedGame}
          <InstallPanel
            game={selectedGame}
            {host}
            {locale}
            {installations}
            updateItems={updates.items}
            {detectedSwitchEmus}
            defaultSwitch1Dir={switch1Dir}
            {separateSwitch2}
            defaultSwitch2Dir={switch2Dir}
            onStateChanged={() => syncNow(false)}
          />
        {/if}
      {/if}
    {/if}
  </div>

  <nav class="sm:hidden fixed bottom-0 left-0 right-0 h-14 bg-[var(--accent-yellow)] text-[#111] border-t-[3px] border-[#111] grid grid-cols-3 z-40">
    <button
      type="button"
      onclick={() => (navFilter = "all")}
      class="font-black uppercase text-xs border-r-2 border-[#111] {navFilter === 'all' ? 'bg-[#111] text-[var(--accent-yellow)]' : ''}"
    >
      {t(locale, "all")}
    </button>
    <button
      type="button"
      onclick={() => (navFilter = "updates")}
      class="font-black uppercase text-xs border-r-2 border-[#111] {navFilter === 'updates' ? 'bg-[#111] text-[var(--accent-yellow)]' : ''}"
    >
      {t(locale, "updates")} ({updates.available_count})
    </button>
    <button
      type="button"
      onclick={() => (navFilter = "installed")}
      class="font-black uppercase text-xs {navFilter === 'installed' ? 'bg-[#111] text-[var(--accent-yellow)]' : ''}"
    >
      {t(locale, "installed")}
    </button>
  </nav>

  {#if showSettings}
    <SettingsModal
      {locale}
      {theme}
      {catalogUrl}
      {notificationsEnabled}
      {wineCommand}
      {switch1Dir}
      {separateSwitch2}
      {switch2Dir}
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
      {switch1Dir}
      onPickedDefaultFolder={savePickedSwitch1FromOnboarding}
      onComplete={completeAndroidOnboarding}
    />
  {/if}
</div>
