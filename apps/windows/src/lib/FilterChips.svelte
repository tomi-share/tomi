<script lang="ts">
  import type { ItemFilter } from "./api";
  import { feed } from "./feed.svelte";
  import { msg } from "./i18n";
  import Icon from "./Icon.svelte";

  const FILTERS: ItemFilter[] = ["all", "links", "text", "files", "secrets", "archives"];
</script>

<div class="row filters" role="group" aria-label={msg.filtersLabel}>
  {#each FILTERS as f (f)}
    <button
      class="chip"
      class:secret={f === "secrets"}
      aria-pressed={feed.filter === f}
      onclick={() => feed.setFilter(f)}
    >
      {#if f === "secrets"}<Icon name="visibility_off" size={16} />{:else if f === "archives"}<Icon name="archive" size={16} />{/if}
      {msg.filters[f]}
    </button>
  {/each}
</div>

<style>
  .filters {
    flex-wrap: wrap;
    gap: var(--space-2);
  }
</style>
