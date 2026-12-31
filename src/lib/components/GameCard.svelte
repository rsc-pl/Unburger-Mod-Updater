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
  const publishedDate = $derived(
    game.latest_release.published_at ? game.latest_release.published_at.slice(0, 10) : ""
  );
</script>

<button
  type="button"
  onclick={onSelect}
  class="group neo-box neo-card h-full w-full flex-1 text-left flex flex-col cursor-pointer {selected
    ? 'neo-card-selected'
    : ''}"
>
  <div class="px-3 py-2 border-b-2 border-[var(--frame)] flex items-center justify-between gap-2 font-black uppercase text-xs {badgeColor(primaryBadge)}">
    <span class="truncate">{distinctBadges.map(formatBadge).join(" / ")}</span>
    <span class="font-mono shrink-0">{game.latest_release.tag}</span>
  </div>

  {#if game.cover_url && !coverBroken}
    <div class="h-28 w-full border-b-2 border-[var(--frame)] overflow-hidden bg-[var(--surface-alt)]">
      <img
        src={game.cover_url}
        alt={game.title}
        loading="lazy"
        onerror={() => (coverBroken = true)}
        class="w-full h-full object-cover transition-transform duration-200 ease-out group-hover:scale-105"
      />
    </div>
  {/if}

  <div class="p-3.5 flex flex-col gap-2 flex-1 min-w-0">
    <div class="font-black uppercase text-base leading-tight text-[var(--ink)] break-words">
      {game.title}
    </div>
    <p class="text-xs leading-relaxed text-[var(--muted)] break-words">
      {resolveLocalized(game.summary, locale)}
    </p>
  </div>

  <div class="px-3 py-2 border-t-2 border-[var(--frame)] bg-[var(--surface-alt)] flex items-center justify-between gap-2 text-[11px] font-extrabold uppercase">
    {#if hasUpdate && installation}
      <span class="px-1.5 py-0.5 bg-[var(--accent-yellow)] text-[#111318] border-2 border-[#111318] font-mono truncate">
        {installation.installed_tag} → {game.latest_release.tag}
      </span>
    {:else if installation && installation.status === "external_tracked"}
      <span class="text-[var(--accent-sky)] truncate">
        {t(locale, "tracked")} ({installation.installed_tag})
      </span>
    {:else if installation}
      <span class="text-[var(--accent-mint)] truncate">
        {t(locale, "upToDate")} ({installation.installed_tag})
      </span>
    {:else}
      <span class="text-[var(--muted)] truncate">{t(locale, "notInstalled")}</span>
    {/if}
    <span class="font-mono text-[var(--muted)] shrink-0">{publishedDate || "SHA-256"}</span>
  </div>
</button>
