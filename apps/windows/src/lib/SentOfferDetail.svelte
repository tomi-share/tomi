<script lang="ts">
  import { onMount, tick } from "svelte";
  import type { OfferCard } from "./api";
  import { feed } from "./feed.svelte";
  import { formatBytes, formatDateTime, msg, pluralWith } from "./i18n";
  import OfferMessageView from "./OfferMessageView.svelte";

  /**
   * The detail of an offer sent to a contact, opened from its card: who it went to, where it is and since when,
   * then what it carried, shown like a request received (title, link, text, files with their sizes). The
   * device that sent it knows all of it; another device knows the first file name and the title only, and says
   * so. Modal: Escape and the background close it, the focus stays inside and goes back where it was.
   */
  let {
    offer,
    recipient,
    stateText,
    busy,
    onwithdraw,
    ondismiss,
    onclose,
  }: {
    offer: OfferCard;
    recipient: string;
    stateText: string;
    busy: boolean;
    onwithdraw: () => void;
    ondismiss: () => void;
    onclose: () => void;
  } = $props();

  let dialog: HTMLElement | undefined = $state();
  let closeButton: HTMLButtonElement | undefined = $state();
  const uid = Math.random().toString(36).slice(2, 8);

  onMount(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    feed.overlays += 1;
    closeButton?.focus();
    return () => {
      feed.overlays -= 1;
      void tick().then(() => previous?.focus());
    };
  });

  const rows = $derived([
    { key: msg.contacts.recipientLabel, value: recipient },
    { key: msg.detail.meta.status, value: stateText },
    { key: msg.detail.meta.sentAt, value: formatDateTime(offer.createdAt) },
  ]);

  const message = $derived(offer.message);
  const hasMessage = $derived(message.title !== null || message.text !== null || message.url !== null);
  /** Another device made it: what it carried is only partly known here. */
  const partial = $derived(offer.files.length < offer.fileCount || (offer.hasMessage && !hasMessage));

  function onKey(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      onclose();
    } else if (e.key === "Tab" && dialog) {
      const focusable = Array.from(dialog.querySelectorAll<HTMLElement>("button:not(:disabled), a[href]"));
      if (focusable.length === 0) return;
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (e.shiftKey && (document.activeElement === first || document.activeElement === dialog)) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && document.activeElement === last) {
        e.preventDefault();
        first.focus();
      }
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<div class="scrim" role="presentation" onclick={onclose} onkeydown={onKey}>
  <!-- svelte-ignore a11y_click_events_have_key_events -->
  <div
    bind:this={dialog}
    class="dialog"
    role="dialog"
    aria-modal="true"
    aria-labelledby="sent-title-{uid}"
    tabindex="-1"
    onclick={(e) => e.stopPropagation()}
  >
    <h2 id="sent-title-{uid}">{msg.contacts.offerDetailTitle}</h2>
    <dl class="meta">
      {#each rows as r (r.key)}
        <div class="row-meta">
          <dt class="muted">{r.key}</dt>
          <dd class:failed={r.key === msg.detail.meta.status && offer.label === "failed"}>{r.value}</dd>
        </div>
      {/each}
    </dl>
    {#if hasMessage}<OfferMessageView {message} />{/if}
    {#if offer.files.length > 0}
      <ul class="files">
        {#each offer.files as f, i (i)}
          <li>
            <span class="mono name">{f.name}</span>
            {#if f.size !== null}<span class="muted small tnum">{formatBytes(f.size)}</span>{/if}
          </li>
        {/each}
      </ul>
    {/if}
    {#if offer.fileCount > 0 && offer.files.length < offer.fileCount}
      <p class="muted small">
        {pluralWith(msg.contacts.filesSummary, offer.fileCount, { size: formatBytes(offer.totalBytes) })}
      </p>
    {/if}
    {#if partial}<p class="muted small">{msg.contacts.offerDetailPartial}</p>{/if}
    <div class="actions">
      {#if offer.action === "withdraw"}
        <button class="ghost danger" type="button" disabled={busy} onclick={onwithdraw}>
          {msg.contacts.offerWithdraw}
        </button>
      {:else if offer.action === "dismiss"}
        <!-- Local only, like the menu entry of the card: in the brand colour, not red. -->
        <button class="ghost accent" type="button" disabled={busy} onclick={ondismiss}>
          {msg.card.deleteLocal}
        </button>
      {/if}
      <button bind:this={closeButton} class="ghost" type="button" onclick={onclose}>{msg.common.close}</button>
    </div>
  </div>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 40;
    display: grid;
    place-items: center;
    padding: var(--space-4);
    background: color-mix(in srgb, var(--bg) 55%, transparent);
    backdrop-filter: blur(1px);
  }
  .dialog {
    width: min(440px, 100%);
    max-height: 100%;
    overflow-y: auto;
    padding: var(--space-5);
    background: var(--surface);
    border: var(--border-width) solid var(--border);
    border-radius: var(--radius-lg);
    box-shadow: 0 8px 32px color-mix(in srgb, var(--text) 24%, transparent);
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  .dialog:focus {
    outline: none;
  }
  h2 {
    margin: 0;
  }
  p {
    margin: 0;
  }
  .meta {
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  .row-meta {
    display: flex;
    gap: var(--space-3);
  }
  .row-meta dt {
    flex: none;
    width: 7.5em;
  }
  .row-meta dd {
    margin: 0;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .failed {
    color: var(--error);
  }
  .files {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  .files li {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
  }
  .name {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .accent {
    color: var(--brand);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
    margin-top: var(--space-2);
  }
</style>
