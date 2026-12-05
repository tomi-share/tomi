<script lang="ts">
  import { format, msg } from "./i18n";
  import Icon from "./Icon.svelte";
  import { update } from "./update.svelte";

  // A version is downloaded and checked, and waits for the person. Calm on purpose, like the other
  // banners: the choice is theirs, "Plus tard" puts it off until the next start (the settings keep
  // the button). Nothing at all in any other state: a check or a download is not announced.
  const view = $derived(update.view);
  const version = $derived(view && "version" in view ? view.version : "");
  const busy = $derived(view?.phase === "installing");
</script>

{#if update.banner}
  <div class="banner row" role="status">
    <Icon name="download" size={20} />
    <span class="grow">
      <strong>{format(msg.update.bannerTitle, { version })}</strong>
      <span class="text">{msg.update.bannerText}</span>
    </span>
    <button class="ghost" disabled={busy} onclick={() => void update.later()}>{msg.update.later}</button>
    <button disabled={busy} onclick={() => void update.install()}>{msg.update.install}</button>
  </div>
{/if}

<style>
  .banner {
    background: var(--surface-alt);
    border: var(--border-width) solid var(--border);
    border-radius: var(--radius-md);
    padding: var(--space-2) var(--space-3);
    align-items: flex-start;
    color: var(--text);
    flex-wrap: wrap;
  }
  .banner :global(.icon) {
    margin-top: 1px;
    color: var(--muted);
  }
  .text {
    display: block;
    color: var(--muted);
  }
</style>
