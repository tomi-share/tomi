<script lang="ts">
  import Flash from "./lib/Flash.svelte";
  import Overlays from "./lib/Overlays.svelte";
  import { feed } from "./lib/feed.svelte";
  import { copyHiddenSelection, keepHiddenSelection } from "./lib/hiddenContent";

  // Both windows share one entry; the URL (see popover.rs) picks the view, loaded on demand so
  // the popover does not pull the history/contacts/settings/pairing panels and vice versa.
  const params = new URLSearchParams(window.location.search);
  const view = params.get("view") === "history" ? "history" : "popover";
  const tab = params.get("tab");

  const historyView = view === "history" ? import("./views/HistoryView.svelte") : null;
  const popoverView = view === "popover" ? import("./views/PopoverView.svelte") : null;
</script>

<svelte:document
  oncopy={copyHiddenSelection}
  oncut={copyHiddenSelection}
  ondragstart={keepHiddenSelection}
  oncontextmenu={keepHiddenSelection}
/>

<!-- Behind a full-window screen, nothing can be reached with the keyboard. -->
<div class="app" inert={feed.screenOpen || feed.backdrops > 0}>
  {#if historyView}
    {#await historyView then { default: HistoryView }}
      <HistoryView initialTab={tab} />
    {/await}
  {:else if popoverView}
    {#await popoverView then { default: PopoverView }}
      <PopoverView />
    {/await}
  {/if}
</div>
<Overlays />
<Flash />

<style>
  .app {
    height: 100%;
  }
</style>
