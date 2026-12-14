<script lang="ts">
  import type { ItemFilter } from "./api";
  import { feed } from "./feed.svelte";
  import { msg } from "./i18n";
  import Icon from "./Icon.svelte";

  /**
   * `compact` (the popover, 400 px wide): the chips stay on one line. The kinds keep their word; "Hidden" and
   * "Archives", which are other views of the feed rather than kinds, are their icon alone, at the end of the line,
   * with the word as tooltip and accessible name.
   */
  let { compact = false }: { compact?: boolean } = $props();

  const FILTERS: ItemFilter[] = ["all", "links", "text", "files", "secrets", "archives"];
  const ICONS = { secrets: "visibility_off", archives: "archive" } as const;
</script>

<div class="row filters" class:compact role="group" aria-label={msg.filtersLabel}>
  {#each FILTERS as f (f)}
    {@const icon = f === "secrets" || f === "archives" ? ICONS[f] : null}
    <button
      class="chip"
      class:secret={f === "secrets"}
      class:view={icon !== null}
      class:first-view={f === "secrets"}
      aria-pressed={feed.filter === f}
      title={compact && icon ? msg.filters[f] : undefined}
      aria-label={compact && icon ? msg.filters[f] : undefined}
      onclick={() => feed.setFilter(f)}
    >
      {#if icon}<Icon name={icon} size={compact ? 20 : 16} />{/if}
      {#if !(compact && icon)}{msg.filters[f]}{/if}
    </button>
  {/each}
</div>

<style>
  .filters {
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  /* One line as long as the words fit (they do in the languages checked); a longer language still wraps. */
  .compact {
    gap: var(--space-1);
  }
  .compact .chip {
    padding: 0 10px;
  }
  .compact .view {
    width: 32px;
    padding: 0;
  }
  .compact .first-view {
    margin-left: auto;
  }
</style>
