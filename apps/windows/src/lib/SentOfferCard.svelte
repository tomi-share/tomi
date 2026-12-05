<script lang="ts">
  import { api, type OfferCard } from "./api";
  import { clock } from "./clock.svelte";
  import Dialog from "./Dialog.svelte";
  import { format, formatBytes, formatRemainingTime, formatTimestamp, msg, pluralWith } from "./i18n";

  /**
   * One offer sent to a contact. It says where the offer is (never what the recipient did with the files:
   * refused, ended, removed and blocked all read "Not accepted"), and offers "Withdraw" while the recipient
   * has not answered and "Clear" once it is over, as the core says. Both ask first. The rules are in Rust
   * (`contact_view.rs`); the names of the files are content, shown here and nowhere else.
   *
   * On the page of a contact it is the card of an offer to that contact; in the feed ("Sent to contacts",
   * `showRecipient`) it also says who it went to. `run` does the call for whoever shows the card (one at a
   * time: `busy`) and reads the list again afterwards. "Clear" is local to this device.
   */
  let {
    offer,
    recipient,
    showRecipient = false,
    busy,
    run,
  }: {
    offer: OfferCard;
    recipient: string;
    showRecipient?: boolean;
    busy: boolean;
    run: (action: () => Promise<unknown>, success?: string) => Promise<boolean>;
  } = $props();

  let confirming = $state<"withdraw" | "dismiss" | null>(null);

  const LABELS = {
    uploading: () => msg.contacts.offerUploading,
    pending: () => msg.contacts.offerPending,
    accepted: () => msg.contacts.offerAccepted,
    notAccepted: () => msg.contacts.offerNotAccepted,
    withdrawn: () => msg.contacts.offerWithdrawn,
    withdrawing: () => msg.contacts.offerWithdrawing,
    failed: () => msg.contacts.offerFailed,
  } as const;

  // The countdown refreshes by itself; only an offer that waits keeps the shared clock running.
  $effect(() => {
    if (offer.detail === "expiresIn") return clock.subscribe();
  });

  const title = $derived.by(() => {
    const first = offer.firstName;
    // An offer another device made: only its count and size are known here.
    if (first === null) {
      return pluralWith(msg.contacts.filesSummary, offer.fileCount, { size: formatBytes(offer.totalBytes) });
    }
    if (offer.fileCount > 1) {
      return format(msg.contacts.offerTitleMore, {
        first,
        more: pluralWith(msg.contacts.moreFiles, offer.fileCount - 1, {}),
      });
    }
    return first;
  });

  const stateText = $derived.by(() => {
    const label = LABELS[offer.label]();
    let detail: string | null = null;
    if (offer.detail === "expiresIn") {
      detail =
        offer.expiresAt <= clock.now
          ? null
          : format(msg.card.expiresIn, { when: formatRemainingTime(offer.expiresAt - clock.now) });
    } else if (offer.detail === "changedAt") {
      detail = formatTimestamp(offer.changedAt);
    }
    return detail ? format(msg.contacts.offerStateDetail, { state: label, detail }) : label;
  });

  async function withdraw() {
    confirming = null;
    await run(() => api.contactsWithdrawOffer(offer.offerId), msg.contacts.offerWithdrawnToast);
  }

  async function dismiss() {
    confirming = null;
    await run(() => api.contactsDismissOffer(offer.offerId), msg.contacts.offerClearedToast);
  }
</script>

<li class="card">
  <p class="title mono">{title}</p>
  {#if showRecipient}<p class="muted small to">{format(msg.contacts.sentOfferTo, { name: recipient })}</p>{/if}
  <p class="small" class:muted={offer.label !== "failed"} class:failed={offer.label === "failed"}>{stateText}</p>
  {#if offer.action === "withdraw"}
    <div class="row">
      <button disabled={busy} onclick={() => (confirming = "withdraw")}>{msg.contacts.offerWithdraw}</button>
    </div>
  {:else if offer.action === "dismiss"}
    <div class="row">
      <button class="ghost" disabled={busy} onclick={() => (confirming = "dismiss")}>
        {msg.contacts.offerDismiss}
      </button>
    </div>
  {/if}
</li>

{#if confirming === "withdraw"}
  <Dialog
    title={msg.contacts.withdrawTitle}
    message={format(msg.contacts.withdrawBody, { name: recipient })}
    confirmLabel={msg.contacts.offerWithdraw}
    onconfirm={withdraw}
    oncancel={() => (confirming = null)}
  />
{:else if confirming === "dismiss"}
  <!-- Local only: the card goes from this device. What the other person accepted is theirs. -->
  <Dialog
    title={msg.contacts.clearTitle}
    message={msg.contacts.clearBody}
    confirmLabel={msg.contacts.offerDismiss}
    onconfirm={dismiss}
    oncancel={() => (confirming = null)}
  />
{/if}

<style>
  .card {
    list-style: none;
    background: var(--surface);
    border: var(--border-width) solid var(--border);
    border-radius: var(--radius-md);
    padding: var(--space-3) var(--space-4);
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  p {
    margin: 0;
  }
  .title {
    overflow-wrap: anywhere;
  }
  .failed {
    color: var(--error);
  }
  .row {
    gap: var(--space-2);
  }
</style>
