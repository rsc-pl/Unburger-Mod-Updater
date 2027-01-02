<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { open } from "@tauri-apps/plugin-dialog";
  import { cubicOut } from "svelte/easing";
  import { fade, fly } from "svelte/transition";
  import { androidTreeUriToFilePath, isAndroidSafAvailable, safPickDirectory } from "../androidSaf";
  import { DEFAULT_CATALOG_URL } from "../config";
  import { t, type Locale } from "../i18n";
  import type { EmulatorSyncRoot, SwitchProfileInfo, SyncPlatform } from "../types";

  let {
    locale,
    theme,
    catalogUrl,
    notificationsEnabled,
    wineCommand,
    switch1Dirs,
    separateSwitch2,
    switch2Dirs,
    preferredProfile = "",
    detectedProfiles = [],
    syncPort = 39445,
    showWine,
    isAndroid = false,
    onOpenPermissions,
    onSave,
    onClose,
  }: {
    locale: Locale;
    theme: "dark" | "light";
    catalogUrl: string;
    notificationsEnabled: boolean;
    wineCommand: string;
    switch1Dirs: string[];
    separateSwitch2: boolean;
    switch2Dirs: string[];
    preferredProfile?: string;
    detectedProfiles?: SwitchProfileInfo[];
    syncPort?: number;
    showWine: boolean;
    isAndroid?: boolean;
    onOpenPermissions?: () => void;
    onSave: (vals: {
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
    }) => Promise<void>;
    onClose: () => void;
  } = $props();

  let draftLocale = $state<Locale>("pl");
  let draftTheme = $state<"dark" | "light">("dark");
  let draftUrl = $state("");
  let draftNotify = $state(true);
  let draftWine = $state("");
  let draftSw1Dirs = $state<string[]>([]);
  let draftNewSw1 = $state("");
  let draftSepSw2 = $state(false);
  let draftSw2Dirs = $state<string[]>([]);
  let draftNewSw2 = $state("");
  let draftProfile = $state("");
  let draftSyncPort = $state("39445");
  let draftBackupMaxSaves = $state("5");
  let draftBackupMaxMods = $state("2");
  let draftEmuRoots = $state<EmulatorSyncRoot[]>([]);
  let syncSettingsLoaded = $state(false);
  let emuRootsTouched = $state(false);
  let emuRootsRemoved = $state(false);
  let newEmuPlatform = $state<SyncPlatform>("retroarch");
  let newEmuPath = $state("");

  $effect(() => {
    draftLocale = locale;
    draftTheme = theme;
    draftUrl = catalogUrl;
    draftNotify = notificationsEnabled;
    draftWine = wineCommand;
    draftSw1Dirs = [...switch1Dirs];
    draftSepSw2 = separateSwitch2;
    draftSw2Dirs = [...switch2Dirs];
    draftProfile = preferredProfile;
    draftSyncPort = String(syncPort || 39445);
    syncSettingsLoaded = false;
    emuRootsTouched = false;
    emuRootsRemoved = false;
    let cancelled = false;
    invoke<{
      backup_max_saves?: number;
      backup_max_mods?: number;
      emulator_roots?: EmulatorSyncRoot[];
    }>("sync_get_status")
      .then((st) => {
        if (cancelled) return;
        if (typeof st?.backup_max_saves === "number") {
          draftBackupMaxSaves = String(st.backup_max_saves);
        }
        if (typeof st?.backup_max_mods === "number") {
          draftBackupMaxMods = String(st.backup_max_mods);
        }
        if (Array.isArray(st?.emulator_roots) && !emuRootsRemoved) {
          const merged = [...st.emulator_roots];
          for (const added of draftEmuRoots) {
            if (!merged.some((r) => r.platform === added.platform && r.path === added.path)) {
              merged.push(added);
            }
          }
          draftEmuRoots = merged;
        }
        syncSettingsLoaded = true;
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  });

  function emuPlatformLabel(p: SyncPlatform): string {
    if (p === "retroarch") return t(locale, "syncEmuRetroarch");
    if (p === "ppsspp") return t(locale, "syncEmuPpsspp");
    if (p === "ps2") return t(locale, "syncEmuPs2");
    return t(locale, "syncEmuSwitch");
  }

  function addEmulatorRootEntry(platform: SyncPlatform, path: string, label?: string) {
    const clean = path.trim();
    if (!clean) return;
    if (draftEmuRoots.some((r) => r.platform === platform && r.path === clean)) return;
    emuRootsTouched = true;
    draftEmuRoots = [
      ...draftEmuRoots,
      {
        platform,
        label: label?.trim() || emuPlatformLabel(platform),
        path: clean,
      },
    ];
  }

  function removeEmulatorRoot(idx: number) {
    emuRootsTouched = true;
    emuRootsRemoved = true;
    draftEmuRoots = draftEmuRoots.filter((_, i) => i !== idx);
  }

  async function pickExtraEmuFolder() {
    if (isAndroidSafAvailable()) {
      const res = await safPickDirectory();
      if (res.ok && res.uri) newEmuPath = androidTreeUriToFilePath(res.uri);
    } else {
      const picked = await open({ directory: true, multiple: false });
      if (typeof picked === "string") newEmuPath = picked;
    }
  }

  async function autoDetectExtraEmulators() {
    try {
      const found = await invoke<EmulatorSyncRoot[]>("sync_detect_extra_emulators");
      for (const item of found) {
        addEmulatorRootEntry(item.platform, item.path, item.label);
      }
    } catch {
      // Ignore detection failure.
    }
  }

  function appendUnique(list: string[], value: string): string[] {
    const clean = value.trim();
    if (!clean) return list;
    if (list.includes(clean)) return list;
    return [...list, clean];
  }

  function addManual(which: "sw1" | "sw2") {
    if (which === "sw1") {
      draftSw1Dirs = appendUnique(draftSw1Dirs, draftNewSw1);
      draftNewSw1 = "";
    } else {
      draftSw2Dirs = appendUnique(draftSw2Dirs, draftNewSw2);
      draftNewSw2 = "";
    }
  }

  function removeDir(which: "sw1" | "sw2", dir: string) {
    if (which === "sw1") {
      draftSw1Dirs = draftSw1Dirs.filter((d) => d !== dir);
    } else {
      draftSw2Dirs = draftSw2Dirs.filter((d) => d !== dir);
    }
  }

  function makePrimary(which: "sw1" | "sw2", dir: string) {
    if (which === "sw1") {
      draftSw1Dirs = [dir, ...draftSw1Dirs.filter((d) => d !== dir)];
    } else {
      draftSw2Dirs = [dir, ...draftSw2Dirs.filter((d) => d !== dir)];
    }
  }

  async function pickFolder(which: "sw1" | "sw2") {
    let picked: string | null = null;
    if (isAndroidSafAvailable()) {
      const res = await safPickDirectory();
      if (res.ok && res.uri) picked = res.uri;
    } else {
      const p = await open({ directory: true, multiple: false });
      if (typeof p === "string") picked = p;
    }
    if (!picked) return;
    if (which === "sw1") {
      draftSw1Dirs = appendUnique(draftSw1Dirs, picked);
    } else {
      draftSw2Dirs = appendUnique(draftSw2Dirs, picked);
    }
  }

  async function submit() {
    const finalSw1 = appendUnique(draftSw1Dirs, draftNewSw1);
    const finalSw2 = appendUnique(draftSw2Dirs, draftNewSw2);
    const parsedPort = Number.parseInt(String(draftSyncPort).trim(), 10);
    const validPort =
      Number.isInteger(parsedPort) && parsedPort >= 1024 && parsedPort <= 65535
        ? parsedPort
        : 39445;
    const parsedMaxSaves = Number.parseInt(String(draftBackupMaxSaves).trim(), 10);
    const parsedMaxMods = Number.parseInt(String(draftBackupMaxMods).trim(), 10);
    const validMaxSaves = Number.isInteger(parsedMaxSaves) && parsedMaxSaves >= 0 ? parsedMaxSaves : 5;
    const validMaxMods = Number.isInteger(parsedMaxMods) && parsedMaxMods >= 0 ? parsedMaxMods : 2;
    if (newEmuPath.trim()) {
      addEmulatorRootEntry(newEmuPlatform, newEmuPath);
      newEmuPath = "";
    }
    try {
      if (syncSettingsLoaded) {
        await invoke("sync_set_backup_retention", {
          maxSaves: validMaxSaves,
          maxMods: validMaxMods,
        });
      }
      if (syncSettingsLoaded || emuRootsTouched) {
        await invoke("sync_set_emulator_roots", {
          roots: draftEmuRoots,
        });
      }
    } catch {
      // Non-fatal if sync settings cannot be saved right now.
    }
    await onSave({
      locale: draftLocale,
      theme: draftTheme,
      catalogUrl: draftUrl.trim() || DEFAULT_CATALOG_URL,
      notificationsEnabled: draftNotify,
      wineCommand: draftWine.trim(),
      switch1Dirs: finalSw1,
      separateSwitch2: draftSepSw2,
      switch2Dirs: finalSw2,
      preferredProfile: draftProfile.trim(),
      syncPort: validPort,
    });
    onClose();
  }

  function onKeydown(ev: KeyboardEvent) {
    if (ev.key === "Escape") {
      onClose();
    }
  }
</script>

<svelte:window onkeydown={onKeydown} />

<div
  role="presentation"
  transition:fade={{ duration: 170 }}
  onclick={(ev) => {
    if (ev.target === ev.currentTarget) onClose();
  }}
  class="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-2 sm:p-4"
>
  <div
    role="dialog"
    aria-modal="true"
    transition:fly={{ y: 20, duration: 220, easing: cubicOut }}
    style="max-height: calc(100vh - 1rem); max-height: calc(100dvh - 1rem);"
    class="neo-box w-full max-w-lg flex flex-col overflow-hidden"
  >
    <div class="shrink-0 flex items-center justify-between border-b-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)]">
      <h2 class="text-base font-black uppercase">{t(locale, "settingsTitle")}</h2>
      <button
        type="button"
        onclick={onClose}
        class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
      >
        {t(locale, "close")}
      </button>
    </div>

    <div class="flex-1 min-h-0 overflow-y-auto px-4 py-3 flex flex-col gap-3.5">
      <div class="grid grid-cols-2 gap-3">
        <div class="flex flex-col gap-1">
          <label for="settings-locale" class="text-xs font-black uppercase">{t(locale, "languageLabel")}</label>
          <select
            id="settings-locale"
            bind:value={draftLocale}
            class="bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-2 text-xs font-bold text-[var(--ink)]"
          >
            <option value="pl">Polski (PL)</option>
            <option value="en">English (EN)</option>
          </select>
        </div>

        <div class="flex flex-col gap-1">
          <label for="settings-theme" class="text-xs font-black uppercase">{t(locale, "themeLabel")}</label>
          <select
            id="settings-theme"
            bind:value={draftTheme}
            class="bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-2 text-xs font-bold text-[var(--ink)]"
          >
            <option value="dark">{t(locale, "themeDark")}</option>
            <option value="light">{t(locale, "themeLight")}</option>
          </select>
        </div>
      </div>

      <div class="border-2 border-[var(--frame)] bg-[var(--surface-alt)] p-3 flex flex-col gap-2.5">
        <div class="text-xs font-black uppercase text-[var(--accent-yellow)]">
          {t(locale, "emulatorsSection")}
        </div>

        <div class="flex flex-col gap-1.5">
          <label for="settings-sw1-dir" class="text-xs font-bold uppercase text-[var(--muted)]">
            {t(locale, "switch1DirLabel")}
          </label>

          {#if draftSw1Dirs.length > 0}
            <div class="flex flex-col gap-1.5">
              {#each draftSw1Dirs as dir, idx (dir)}
                <div class="flex items-center gap-1.5 bg-[var(--bg)] border-2 border-[var(--frame)] px-2 py-1.5">
                  <span class="flex-1 min-w-0 text-[11px] font-mono truncate" title={dir}>{dir}</span>
                  {#if idx === 0}
                    <span class="shrink-0 px-1.5 py-0.5 text-[10px] font-black uppercase bg-[var(--accent-mint)] text-[#111318]">
                      {t(locale, "defaultTag")}
                    </span>
                  {:else}
                    <button
                      type="button"
                      onclick={() => makePrimary("sw1", dir)}
                      class="shrink-0 px-1.5 py-0.5 text-[10px] font-bold uppercase border border-[var(--frame)] bg-[var(--surface)] text-[var(--ink)]"
                    >
                      {t(locale, "makeDefault")}
                    </button>
                  {/if}
                  <button
                    type="button"
                    onclick={() => removeDir("sw1", dir)}
                    class="shrink-0 px-1.5 py-0.5 text-[10px] font-bold uppercase bg-[var(--accent-coral)] text-[#111318]"
                  >
                    {t(locale, "removeDir")}
                  </button>
                </div>
              {/each}
            </div>
          {/if}

          <div class="flex gap-1.5">
            <input
              id="settings-sw1-dir"
              type="text"
              bind:value={draftNewSw1}
              onkeydown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  addManual("sw1");
                }
              }}
              class="flex-1 min-w-0 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
            />
            {#if draftNewSw1.trim()}
              <button
                type="button"
                onclick={() => addManual("sw1")}
                class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318]"
              >
                {t(locale, "addEmulatorDir")}
              </button>
            {/if}
            <button
              type="button"
              onclick={() => pickFolder("sw1")}
              class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--accent-sky)] text-[#111318]"
            >
              + {t(locale, "browseDir")}
            </button>
          </div>
        </div>

        <label class="flex items-center gap-2.5 text-xs font-bold cursor-pointer">
          <input type="checkbox" bind:checked={draftSepSw2} class="w-4 h-4 accent-[var(--accent-yellow)]" />
          <span>{t(locale, "separateSwitch2Label")}</span>
        </label>

        {#if draftSepSw2}
          <div class="flex flex-col gap-1.5">
            <label for="settings-sw2-dir" class="text-xs font-bold uppercase text-[var(--muted)]">
              {t(locale, "switch2DirLabel")}
            </label>

            {#if draftSw2Dirs.length > 0}
              <div class="flex flex-col gap-1.5">
                {#each draftSw2Dirs as dir, idx (dir)}
                  <div class="flex items-center gap-1.5 bg-[var(--bg)] border-2 border-[var(--frame)] px-2 py-1.5">
                    <span class="flex-1 min-w-0 text-[11px] font-mono truncate" title={dir}>{dir}</span>
                    {#if idx === 0}
                      <span class="shrink-0 px-1.5 py-0.5 text-[10px] font-black uppercase bg-[var(--accent-mint)] text-[#111318]">
                        {t(locale, "defaultTag")}
                      </span>
                    {:else}
                      <button
                        type="button"
                        onclick={() => makePrimary("sw2", dir)}
                        class="shrink-0 px-1.5 py-0.5 text-[10px] font-bold uppercase border border-[var(--frame)] bg-[var(--surface)] text-[var(--ink)]"
                      >
                        {t(locale, "makeDefault")}
                      </button>
                    {/if}
                    <button
                      type="button"
                      onclick={() => removeDir("sw2", dir)}
                      class="shrink-0 px-1.5 py-0.5 text-[10px] font-bold uppercase bg-[var(--accent-coral)] text-[#111318]"
                    >
                      {t(locale, "removeDir")}
                    </button>
                  </div>
                {/each}
              </div>
            {/if}

            <div class="flex gap-1.5">
              <input
                id="settings-sw2-dir"
                type="text"
                bind:value={draftNewSw2}
                onkeydown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    addManual("sw2");
                  }
                }}
                class="flex-1 min-w-0 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
              />
              {#if draftNewSw2.trim()}
                <button
                  type="button"
                  onclick={() => addManual("sw2")}
                  class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318]"
                >
                  {t(locale, "addEmulatorDir")}
                </button>
              {/if}
              <button
                type="button"
                onclick={() => pickFolder("sw2")}
                class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318]"
              >
                + {t(locale, "browseDir")}
              </button>
            </div>
          </div>
        {/if}

        {#if detectedProfiles.length > 1 || draftProfile}
          <div class="flex flex-col gap-1 pt-1 border-t border-[var(--frame)]/40">
            <label for="settings-sync-profile" class="text-xs font-bold uppercase text-[var(--muted)]">
              {t(locale, "syncProfileLabel")}
            </label>
            <select
              id="settings-sync-profile"
              bind:value={draftProfile}
              class="bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-2 text-xs font-mono text-[var(--ink)]"
            >
              <option value="">{t(locale, "syncProfileAuto")}</option>
              {#each detectedProfiles as prof (prof.profile_id)}
                <option value={prof.profile_id}>
                  {prof.profile_id.slice(0, 12)}... ({prof.save_count} {t(locale, "syncProfileSavesCount")})
                </option>
              {/each}
            </select>
          </div>
        {/if}
      </div>

      <!-- Additional LAN Sync Emulators (RetroArch, PPSSPP, PS2) -->
      <div class="border-2 border-[var(--frame)] bg-[var(--surface-alt)] p-3 flex flex-col gap-2.5">
        <div class="flex items-start justify-between gap-2 flex-wrap">
          <div class="flex flex-col gap-0.5">
            <span class="text-xs font-black uppercase text-[var(--ink)]">
              {t(locale, "settingsExtraEmusTitle")}
            </span>
            <span class="text-[11px] text-[var(--muted)]">
              {t(locale, "settingsExtraEmusHint")}
            </span>
          </div>
          <button
            type="button"
            onclick={autoDetectExtraEmulators}
            class="neo-btn neo-btn-dark-border px-2.5 py-1 text-[11px] bg-[var(--accent-sky)] text-[#111318]"
          >
            {t(locale, "settingsAutoDetectEmusBtn")}
          </button>
        </div>

        {#if draftEmuRoots.length > 0}
          <div class="flex flex-col gap-1.5">
            {#each draftEmuRoots as emu, idx (`${emu.platform}:${emu.path}`)}
              <div class="flex items-center gap-2 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5">
                <span class="shrink-0 px-1.5 py-0.5 text-[10px] font-black uppercase bg-[var(--accent-yellow)] text-[#111318]">
                  {emuPlatformLabel(emu.platform)}
                </span>
                <span class="flex-1 min-w-0 text-[11px] font-mono truncate" title={emu.path}>
                  {emu.path}
                </span>
                <button
                  type="button"
                  onclick={() => removeEmulatorRoot(idx)}
                  class="shrink-0 px-1.5 py-0.5 text-[10px] font-bold uppercase bg-[var(--accent-coral)] text-[#111318]"
                >
                  {t(locale, "removeDir")}
                </button>
              </div>
            {/each}
          </div>
        {/if}

        <div class="flex flex-col sm:flex-row gap-1.5">
          <select
            bind:value={newEmuPlatform}
            class="bg-[var(--bg)] border-2 border-[var(--frame)] px-2 py-1.5 text-xs font-bold text-[var(--ink)]"
          >
            <option value="retroarch">{t(locale, "syncEmuRetroarch")}</option>
            <option value="ppsspp">{t(locale, "syncEmuPpsspp")}</option>
            <option value="ps2">{t(locale, "syncEmuPs2")}</option>
          </select>
          <input
            type="text"
            bind:value={newEmuPath}
            placeholder={t(locale, "settingsEmuPathPlaceholder")}
            class="flex-1 min-w-0 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
          />
          <button
            type="button"
            onclick={pickExtraEmuFolder}
            class="neo-btn px-2.5 py-1.5 text-xs bg-[var(--surface)] text-[var(--ink)]"
          >
            {t(locale, "browseDir")}
          </button>
          <button
            type="button"
            disabled={!newEmuPath.trim()}
            onclick={() => {
              addEmulatorRootEntry(newEmuPlatform, newEmuPath);
              newEmuPath = "";
            }}
            class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318] disabled:opacity-40"
          >
            + {t(locale, "settingsAddEmuBtn")}
          </button>
        </div>
      </div>

      <label class="flex items-center gap-2.5 text-xs font-bold cursor-pointer">
        <input type="checkbox" bind:checked={draftNotify} class="w-4 h-4 accent-[var(--accent-yellow)]" />
        <span>{t(locale, "notificationsLabel")}</span>
      </label>

      {#if isAndroid && onOpenPermissions}
        <div>
          <button
            type="button"
            onclick={onOpenPermissions}
            class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
          >
            {t(locale, "androidPermissionsBtn")}
          </button>
        </div>
      {/if}

      {#if showWine}
        <div class="flex flex-col gap-1">
          <label for="settings-wine" class="text-xs font-black uppercase">{t(locale, "wineLabel")}</label>
          <input
            id="settings-wine"
            type="text"
            bind:value={draftWine}
            placeholder="wine"
            class="bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-2 text-xs font-mono text-[var(--ink)]"
          />
        </div>
      {/if}

      <details open class="border-2 border-[var(--frame)] bg-[var(--surface-alt)] p-3">
        <summary class="text-xs font-black uppercase cursor-pointer select-none">
          {t(locale, "advancedLabel")}
        </summary>
        <div class="mt-3 flex flex-col gap-2">
          <label for="settings-catalog-url" class="text-xs font-bold uppercase text-[var(--muted)]">
            {t(locale, "catalogUrlLabel")}
          </label>
          <input
            id="settings-catalog-url"
            type="url"
            bind:value={draftUrl}
            placeholder={DEFAULT_CATALOG_URL || "https://<user>.github.io/<repo>/index.json"}
            class="bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-2 text-xs font-mono text-[var(--ink)]"
          />
          {#if DEFAULT_CATALOG_URL}
            <div>
              <button
                type="button"
                onclick={() => (draftUrl = DEFAULT_CATALOG_URL)}
                class="neo-btn px-2.5 py-1 text-[11px] bg-[var(--surface)] text-[var(--ink)]"
              >
                {t(locale, "resetDefault")}
              </button>
            </div>
          {/if}

          <div class="pt-2 mt-1 border-t border-[var(--frame)]/40 flex flex-col gap-1.5">
            <label for="settings-sync-port" class="text-xs font-bold uppercase text-[var(--muted)]">
              {t(locale, "syncPortLabel")}
            </label>
            <div class="flex items-center gap-2">
              <input
                id="settings-sync-port"
                type="number"
                min="1024"
                max="65535"
                bind:value={draftSyncPort}
                placeholder="39445"
                class="w-36 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
              />
              <button
                type="button"
                onclick={() => (draftSyncPort = "39445")}
                class="neo-btn px-2.5 py-1 text-[11px] bg-[var(--surface)] text-[var(--ink)]"
              >
                {t(locale, "resetDefault")}
              </button>
            </div>
            <p class="text-[11px] text-[var(--muted)]">{t(locale, "syncPortHint")}</p>
          </div>

          <div class="pt-2 mt-1 border-t border-[var(--frame)]/40 flex flex-col gap-1.5">
            <div class="text-xs font-bold uppercase text-[var(--muted)]">
              {t(locale, "settingsBackupRetentionTitle")}
            </div>
            <div class="flex flex-wrap items-end gap-3">
              <label class="flex flex-col gap-1 text-[11px] font-bold text-[var(--ink)]">
                <span>{t(locale, "settingsBackupMaxSaves")}</span>
                <input
                  type="number"
                  min="0"
                  max="999"
                  bind:value={draftBackupMaxSaves}
                  class="w-24 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
                />
              </label>
              <label class="flex flex-col gap-1 text-[11px] font-bold text-[var(--ink)]">
                <span>{t(locale, "settingsBackupMaxMods")}</span>
                <input
                  type="number"
                  min="0"
                  max="999"
                  bind:value={draftBackupMaxMods}
                  class="w-24 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
                />
              </label>
            </div>
            <p class="text-[11px] text-[var(--muted)]">{t(locale, "settingsBackupUnlimitedHint")}</p>
          </div>
        </div>
      </details>
    </div>

    <div class="shrink-0 flex justify-end gap-2 px-4 py-3 border-t-2 border-[var(--frame)] bg-[var(--surface)]">
      <button
        type="button"
        onclick={submit}
        class="neo-btn neo-btn-dark-border px-4 py-2 text-xs bg-[var(--accent-yellow)] text-[#111318]"
      >
        {t(locale, "save")}
      </button>
    </div>
  </div>
</div>
