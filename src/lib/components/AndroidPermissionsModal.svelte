<script lang="ts">
  import { cubicOut } from "svelte/easing";
  import { fade, fly } from "svelte/transition";
  import {
    safGetPermissionStatus,
    safPickDirectory,
    safRequestAllFilesPermission,
    safRequestNotificationPermission,
    type SafPermissionStatus,
  } from "../androidSaf";
  import { t, type Locale } from "../i18n";

  let {
    locale,
    switch1Dir,
    onPickedDefaultFolder,
    onComplete,
  }: {
    locale: Locale;
    switch1Dir: string;
    onPickedDefaultFolder: (uri: string) => Promise<void>;
    onComplete: () => Promise<void>;
  } = $props();

  let status = $state<SafPermissionStatus | null>(safGetPermissionStatus());
  let pickedUri = $state("");
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);

  $effect(() => {
    pickedUri = switch1Dir;
    status = safGetPermissionStatus();
  });

  function refresh() {
    status = safGetPermissionStatus();
  }

  async function askAllFilesStorage() {
    busy = true;
    errorMsg = null;
    try {
      await safRequestAllFilesPermission();
      refresh();
    } catch (e) {
      errorMsg = String(e);
    } finally {
      busy = false;
    }
  }

  async function askNotifications() {
    busy = true;
    errorMsg = null;
    try {
      await safRequestNotificationPermission();
      refresh();
    } catch (e) {
      errorMsg = String(e);
    } finally {
      busy = false;
    }
  }

  async function pickSwitchFolderOptional() {
    busy = true;
    errorMsg = null;
    try {
      const picked = await safPickDirectory();
      if (picked.ok && picked.uri) {
        pickedUri = picked.uri;
        await onPickedDefaultFolder(picked.uri);
      } else if (!picked.cancelled && picked.error) {
        errorMsg = picked.error;
      }
      refresh();
    } catch (e) {
      errorMsg = String(e);
    } finally {
      busy = false;
    }
  }

  const hasAllFiles = $derived(Boolean(status?.all_files_granted));
</script>

<div
  transition:fade={{ duration: 170 }}
  class="fixed inset-0 z-50 bg-black/80 flex items-center justify-center p-2 sm:p-4"
>
  <div
    role="dialog"
    aria-modal="true"
    transition:fly={{ y: 20, duration: 220, easing: cubicOut }}
    style="max-height: calc(100vh - 1rem); max-height: calc(100dvh - 1rem);"
    class="neo-box w-full max-w-lg flex flex-col overflow-hidden"
  >
    <div class="shrink-0 flex items-center justify-between border-b-2 border-[var(--frame)] px-4 py-3 bg-[var(--accent-yellow)] text-[#111318]">
      <h2 class="text-sm sm:text-base font-black uppercase">{t(locale, "permWizardTitle")}</h2>
      <button
        type="button"
        onclick={onComplete}
        class="neo-btn neo-btn-dark-border px-2.5 py-1 text-xs bg-[var(--surface)] text-[var(--ink)]"
      >
        {t(locale, "close")}
      </button>
    </div>

    <div class="flex-1 min-h-0 overflow-y-auto px-4 py-3 flex flex-col gap-3">
      <p class="text-xs text-[var(--muted)]">{t(locale, "permWizardIntro")}</p>

      <div class="border-2 border-[var(--frame)] bg-[var(--surface-alt)] p-3 flex flex-col gap-2">
        <div class="flex items-center justify-between gap-2 flex-wrap">
          <strong class="text-xs font-black uppercase">{t(locale, "permStorageTitle")}</strong>
          <span
            class="px-2 py-0.5 text-[10px] font-mono font-bold border-2 border-[var(--frame)] {hasAllFiles
              ? 'bg-[var(--accent-mint)] text-[#111318]'
              : 'bg-[var(--surface)] text-[var(--ink)]'}"
          >
            {hasAllFiles ? t(locale, "permGranted") : t(locale, "permPending")}
          </span>
        </div>
        <p class="text-xs text-[var(--muted)]">{t(locale, "permStorageReason")}</p>
        <div class="flex flex-wrap gap-2">
          {#if !hasAllFiles}
            <button
              type="button"
              disabled={busy}
              onclick={askAllFilesStorage}
              class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-sky)] text-[#111318] disabled:opacity-50"
            >
              {t(locale, "permStorageBtn")}
            </button>
          {/if}
          <button
            type="button"
            disabled={busy}
            onclick={pickSwitchFolderOptional}
            class="neo-btn px-3 py-1.5 text-xs disabled:opacity-50 {pickedUri
              ? 'neo-btn-dark-border bg-[var(--accent-mint)] text-[#111318]'
              : 'bg-[var(--surface)] text-[var(--ink)]'}"
          >
            {pickedUri ? t(locale, "permSwitchFolderLinked") : t(locale, "permSwitchFolderBtn")}
          </button>
        </div>
        {#if pickedUri}
          <div class="text-[11px] font-mono bg-[var(--bg)] border border-[var(--frame)] px-2 py-1 truncate">
            {pickedUri}
          </div>
        {/if}
      </div>

      <div class="border-2 border-[var(--frame)] bg-[var(--surface-alt)] p-3 flex flex-col gap-2">
        <div class="flex items-center justify-between gap-2 flex-wrap">
          <strong class="text-xs font-black uppercase">{t(locale, "permNotifTitle")}</strong>
          <span
            class="px-2 py-0.5 text-[10px] font-mono font-bold border-2 border-[var(--frame)] {status?.notifications_granted
              ? 'bg-[var(--accent-mint)] text-[#111318]'
              : 'bg-[var(--surface)] text-[var(--ink)]'}"
          >
            {status?.notifications_granted ? t(locale, "permGranted") : t(locale, "permPending")}
          </span>
        </div>
        <p class="text-xs text-[var(--muted)]">{t(locale, "permNotifReason")}</p>
        {#if !status?.notifications_granted}
          <div>
            <button
              type="button"
              disabled={busy}
              onclick={askNotifications}
              class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318] disabled:opacity-50"
            >
              {t(locale, "permNotifBtn")}
            </button>
          </div>
        {/if}
      </div>

      {#if errorMsg}
        <div class="border-2 border-[#111318] bg-[var(--accent-coral)] text-[#111318] p-2 text-xs font-bold">
          {errorMsg}
        </div>
      {/if}
    </div>

    <div class="shrink-0 flex justify-between gap-2 px-4 py-3 border-t-2 border-[var(--frame)] bg-[var(--surface)]">
      <button
        type="button"
        onclick={onComplete}
        class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
      >
        {t(locale, "permSkipForNow")}
      </button>
      <button
        type="button"
        onclick={onComplete}
        class="neo-btn neo-btn-dark-border px-4 py-1.5 text-xs bg-[var(--accent-mint)] text-[#111318]"
      >
        {t(locale, "permDone")}
      </button>
    </div>
  </div>
</div>
