<script lang="ts">
  import { onMount } from "svelte";
  import type { OfferCard } from "./api";
  import { formatBytes, formatDateTime, msg, pluralWith } from "./i18n";
  import Modal from "./Modal.svelte";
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

  let closeButton: HTMLButtonElement | undefined = $state();
  const uid = $props.id();

  onMount(() => {
    closeButton?.focus();
  });

  const rows = $derived([
    { key: msg.contacts.recipientLabel, value: recipient },
    { key: msg.detail.meta.status, value: stateText },
    { key: msg.detail.meta.sentAt, value: formatDateTime(offer.createdAt) },
  ]);

  const message = $derived(offer.message);
  const hasMessage = $derived(message.title !== null || message.text !== null || message.url !== null);
  /** Another device made it: what it carried is only partly known here. (A hidden one says nothing more, on purpose.) */
  const partial = $derived(
    !offer.hidden && (offer.files.length < offer.fileCount || (offer.hasMessage && !hasMessage)),
  );
</script>

<Modal ariaLabelledby="sent-title-{uid}" maxWidth="440px" {onclose}>
  <h2 id="sent-title-{uid}">{msg.contacts.offerDetailTitle}</h2>
  <dl class="meta">
    {#each rows as r (r.key)}
      <div class="row-meta">
        <dt class="muted">{r.key}</dt>
        <dd class:failed={r.key === msg.detail.meta.status && offer.label === "failed"}>{r.value}</dd>
      </div>
    {/each}
  </dl>
  {#if offer.hidden}<p>{msg.contacts.hiddenContent}</p>{/if}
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
</Modal>

<style>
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
