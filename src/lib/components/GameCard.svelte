<script lang="ts">
  import { resolveLocalized, t, type Locale } from "../i18n";
  import type { GameEntry, InstallationRecord, PlatformBadge, UpdateCheckItem } from "../types";

  let {
    game,
    locale,
    selected,
    installation,
    updateItem,
    onSelect,
  }: {
    game: GameEntry;
    locale: Locale;
    selected: boolean;
    installation?: InstallationRecord;
    updateItem?: UpdateCheckItem;
    onSelect: () => void;
  } = $props();

  let coverBroken = $state(false);

  const primaryBadge: PlatformBadge = $derived(
    game.targets[0]?.platform_badge ?? "other"
  );

  function badgeColor(badge: PlatformBadge): string {
    switch (badge) {
      case "switch":
        return "bg-[var(--accent-coral)] text-[#111318]";
      case "switch2":
        return "bg-[var(--accent-yellow)] text-[#111318]";
      case "psp":
        return "bg-[var(--accent-sky)] text-[#111318]";
      case "ps1":
      case "ps2":
        return "bg-[var(--accent-mint)] text-[#111318]";
      case "pc":
        return "bg-[var(--accent-lilac)] text-[#111318]";
      case "gba":
      case "nds":
        return "bg-[var(--accent-sky)] text-[#111318]";
      default:
        return "bg-[var(--accent-yellow)] text-[#111318]";
    }
  }

  function formatBadge(badge: PlatformBadge): string {
    return badge === "switch2" ? "SWITCH 2" : badge.toUpperCase();
  }

  const distinctBadges = $derived(
    Array.from(new Set(game.targets.map((x) => x.platform_badge)))
  );

  const hasUpdate = $derived(updateItem?.kind === "update_available");
</script>

<button
  type="button"
  onclick={onSelect}
  class="neo-box text-left flex flex-col cursor-pointer transition-transform duration-75 hover:-translate-x-0.5 hover:-translate-y-0.5 {selected
    ? 'border-[var(--accent-yellow)]'
    : ''}"
>
  <div class="px-3 py-2 border-b-2 border-[var(--frame)] flex items-center justify-between font-black uppercase text-xs {badgeColor(primaryBadge)}">
    <span>{distinctBadges.map(formatBadge).join(" / ")}</span>
    <span class="font-mono">{game.latest_release.tag}</span>
  </div>

  {#if game.cover_url && !coverBroken}
    <div class="h-28 w-full border-b-2 border-[var(--frame)] overflow-hidden bg-[var(--surface-alt)]">
      <img
        src={game.cover_url}
        alt={game.title}
        loading="lazy"
        onerror={() => (coverBroken = true)}
        class="w-full h-full object-cover"
      />
    </div>
  {/if}

  <div class="p-3.5 flex flex-col gap-2 flex-1">
    <div class="font-black uppercase text-base leading-tight text-[var(--ink)]">
      {game.title}
    </div>
    <p class="text-xs leading-relaxed text-[var(--muted)]">
      {resolveLocalized(game.summary, locale)}
    </p>
  </div>

  <div class="px-3 py-2 border-t-2 border-[var(--frame)] bg-[var(--surface-alt)] flex items-center justify-between text-[11px] font-extrabold uppercase">
    {#if hasUpdate && installation}
      <span class="px-1.5 py-0.5 bg-[var(--accent-yellow)] text-[#111318] border-2 border-[#111318] font-mono">
        {installation.installed_tag} → {game.latest_release.tag}
      </span>
    {:else if installation && installation.status === "external_tracked"}
      <span class="text-[var(--accent-sky)]">
        {t(locale, "tracked")} ({installation.installed_tag})
      </span>
    {:else if installation}
      <span class="text-[var(--accent-mint)]">
        {t(locale, "upToDate")} ({installation.installed_tag})
      </span>
    {:else}
      <span class="text-[var(--muted)]">{t(locale, "notInstalled")}</span>
    {/if}
    <span class="font-mono text-[var(--muted)]">SHA-256</span>
  </div>
</button>
