<script lang="ts">
  import { feed } from "./feed.svelte";
  import { format, msg } from "./i18n";
  import Icon from "./Icon.svelte";
  import { update } from "./update.svelte";

  // The one-time suggestion to turn the automatic check on (Rust decides when: only a settled person
  // in a real space, only while it is off, only once; "Pas maintenant" or "Activer" both answer it for good).
  // Whether it may show follows the space (paired, demo), so the state is read again when that changes.
  $effect(() => {
    const status = feed.status;
    if (status === null) return;
    void status.paired;
    void status.space;
    void feed.demo;
    void update.refresh();
  });

  // A version is downloaded and checked, and waits for the person. Calm on purpose, like the other
  // banners: the choice is theirs, "Plus tard" puts it off until the next start (the settings keep
  // the button). Nothing at all in any other state: a check or a download is not announced.
  const view = $derived(update.view);
  const version = $derived(view && "version" in view ? view.version : "");
  const busy = $derived(view?.phase === "installing");
</script>

{#if update.prompt}
  <div class="banner row" role="status">
    <Icon name="info" size={20} />
    <span class="grow">
      <strong>{msg.update.promptTitle}</strong>
      <span class="text">{msg.update.promptText}</span>
    </span>
    <button class="ghost" onclick={() => void update.answerPrompt(false)}>{msg.update.promptLater}</button>
    <button onclick={() => void update.answerPrompt(true)}>{msg.update.promptOn}</button>
  </div>
{:else if update.banner}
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
