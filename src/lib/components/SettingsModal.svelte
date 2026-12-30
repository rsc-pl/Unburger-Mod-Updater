<script lang="ts">
  import { open } from "@tauri-apps/plugin-dialog";
  import { isAndroidSafAvailable, safPickDirectory } from "../androidSaf";
  import { DEFAULT_CATALOG_URL } from "../config";
  import { t, type Locale } from "../i18n";

  let {
    locale,
    theme,
    catalogUrl,
    notificationsEnabled,
    wineCommand,
    switch1Dir,
    separateSwitch2,
    switch2Dir,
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
    switch1Dir: string;
    separateSwitch2: boolean;
    switch2Dir: string;
    showWine: boolean;
    isAndroid?: boolean;
    onOpenPermissions?: () => void;
    onSave: (vals: {
      locale: Locale;
      theme: "dark" | "light";
      catalogUrl: string;
      notificationsEnabled: boolean;
      wineCommand: string;
      switch1Dir: string;
      separateSwitch2: boolean;
      switch2Dir: string;
    }) => Promise<void>;
    onClose: () => void;
  } = $props();

  let draftLocale = $state<Locale>("pl");
  let draftTheme = $state<"dark" | "light">("dark");
  let draftUrl = $state("");
  let draftNotify = $state(true);
  let draftWine = $state("");
  let draftSw1 = $state("");
  let draftSepSw2 = $state(false);
  let draftSw2 = $state("");

  $effect(() => {
    draftLocale = locale;
    draftTheme = theme;
    draftUrl = catalogUrl;
    draftNotify = notificationsEnabled;
    draftWine = wineCommand;
    draftSw1 = switch1Dir;
    draftSepSw2 = separateSwitch2;
    draftSw2 = switch2Dir;
  });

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
      draftSw1 = picked;
    } else {
      draftSw2 = picked;
    }
  }

  async function submit() {
    await onSave({
      locale: draftLocale,
      theme: draftTheme,
      catalogUrl: draftUrl.trim() || DEFAULT_CATALOG_URL,
      notificationsEnabled: draftNotify,
      wineCommand: draftWine.trim(),
      switch1Dir: draftSw1.trim(),
      separateSwitch2: draftSepSw2,
      switch2Dir: draftSw2.trim(),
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
  onclick={(ev) => {
    if (ev.target === ev.currentTarget) onClose();
  }}
  class="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-2 sm:p-4"
>
  <div
    role="dialog"
    aria-modal="true"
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

        <div class="flex flex-col gap-1">
          <label for="settings-sw1-dir" class="text-xs font-bold uppercase text-[var(--muted)]">
            {t(locale, "switch1DirLabel")}
          </label>
          <div class="flex gap-2">
            <input
              id="settings-sw1-dir"
              type="text"
              bind:value={draftSw1}
              class="flex-1 min-w-0 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
            />
            <button
              type="button"
              onclick={() => pickFolder("sw1")}
              class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--accent-sky)] text-[#111318]"
            >
              {t(locale, "browseDir")}
            </button>
          </div>
        </div>

        <label class="flex items-center gap-2.5 text-xs font-bold cursor-pointer">
          <input type="checkbox" bind:checked={draftSepSw2} class="w-4 h-4 accent-[var(--accent-yellow)]" />
          <span>{t(locale, "separateSwitch2Label")}</span>
        </label>

        {#if draftSepSw2}
          <div class="flex flex-col gap-1">
            <label for="settings-sw2-dir" class="text-xs font-bold uppercase text-[var(--muted)]">
              {t(locale, "switch2DirLabel")}
            </label>
            <div class="flex gap-2">
              <input
                id="settings-sw2-dir"
                type="text"
                bind:value={draftSw2}
                class="flex-1 min-w-0 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
              />
              <button
                type="button"
                onclick={() => pickFolder("sw2")}
                class="neo-btn neo-btn-dark-border px-2.5 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318]"
              >
                {t(locale, "browseDir")}
              </button>
            </div>
          </div>
        {/if}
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

      <details open={!DEFAULT_CATALOG_URL} class="border-2 border-[var(--frame)] bg-[var(--surface-alt)] p-3">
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
