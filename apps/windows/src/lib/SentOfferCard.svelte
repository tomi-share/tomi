<script lang="ts">
  import { api, type OfferCard } from "./api";
  import { clock } from "./clock.svelte";
  import Dialog from "./Dialog.svelte";
  import { format, formatBytes, formatRemainingTime, formatTimestamp, msg, pluralWith } from "./i18n";
  import Menu, { type MenuEntry } from "./Menu.svelte";
  import SentOfferDetail from "./SentOfferDetail.svelte";

  /**
   * One offer sent to a contact. It stays compact: what it is (its title, else its first file name), where it
   * is (never what the recipient did with it: refused, ended, removed and blocked all read "Not accepted") and,
   * in the feed, who it went to. A click opens its detail (`SentOfferDetail`: the message and the files).
   * "Withdraw" while the recipient has not answered (it asks first), and once it is over "Delete from this
   * device", as the core says: the counterpart of archiving a card of the feed, which on Windows is a menu entry
   * ("⋮" and right click) and not a swipe. It is local, touches nobody else and asks nothing, so it is drawn in
   * the brand colour, not in red. The rules are in Rust (`contact_view.rs`); the names and the message are
   * content, shown here and nowhere else.
   *
   * On the page of a contact it is the card of an offer to that contact; in the feed ("Sent to contacts",
   * `showRecipient`) it also says who it went to. `run` does the call for whoever shows the card (one at a
   * time: `busy`) and reads the list again afterwards.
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

  let confirmingWithdraw = $state(false);
  let showDetail = $state(false);
  let menu: Menu | undefined = $state();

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
    if (offer.heading !== null) return offer.heading;
    const first = offer.firstName;
    if (first === null) {
      // A message alone, or an offer another device made: only its count and size are known here.
      if (offer.fileCount === 0) return msg.contacts.offerMessageFallback;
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
      detail = formatTimestamp(offer.changedAt, clock.day);
    }
    return detail ? format(msg.contacts.offerStateDetail, { state: label, detail }) : label;
  });

  const entries = $derived.by((): MenuEntry[] => {
    const list: MenuEntry[] = [{ label: msg.card.details, icon: "info", onselect: () => (showDetail = true) }];
    if (offer.action === "withdraw") {
      list.push({ label: msg.contacts.offerWithdraw, icon: "close", onselect: () => (confirmingWithdraw = true) });
    } else if (offer.action === "dismiss") {
      list.push({ label: msg.card.deleteLocal, icon: "delete", separator: true, accent: true, onselect: dismiss });
    }
    return list;
  });

  function onContext(e: MouseEvent) {
    if (!menu) return;
    e.preventDefault();
    menu.openAt(e.clientX, e.clientY);
  }

  async function withdraw() {
    confirmingWithdraw = false;
    await run(() => api.contactsWithdrawOffer(offer.offerId), msg.contacts.offerWithdrawnToast);
  }

  /** Local only: the card goes from this device. What the other person accepted is theirs. */
  async function dismiss() {
    showDetail = false;
    if (busy) return;
    await run(() => api.contactsDismissOffer(offer.offerId), msg.contacts.offerClearedToast);
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<li class="card" oncontextmenu={onContext}>
  <div class="head">
    <button class="ghost open" type="button" aria-haspopup="dialog" onclick={() => (showDetail = true)}>
      <span class="title mono">{title}</span>
      {#if showRecipient}<span class="muted small">{format(msg.contacts.sentOfferTo, { name: recipient })}</span>{/if}
      <span class="small" class:muted={offer.label !== "failed"} class:failed={offer.label === "failed"}>{stateText}</span>
    </button>
    <Menu bind:this={menu} {entries} label={msg.card.more} />
  </div>
  {#if offer.action === "withdraw"}
    <div class="row">
      <button disabled={busy} onclick={() => (confirmingWithdraw = true)}>{msg.contacts.offerWithdraw}</button>
    </div>
  {/if}
</li>

{#if showDetail}
  <SentOfferDetail
    {offer}
    {recipient}
    {stateText}
    {busy}
    onwithdraw={() => {
      showDetail = false;
      confirmingWithdraw = true;
    }}
    ondismiss={() => void dismiss()}
    onclose={() => (showDetail = false)}
  />
{/if}

{#if confirmingWithdraw}
  <Dialog
    title={msg.contacts.withdrawTitle}
    message={format(msg.contacts.withdrawBody, { name: recipient })}
    confirmLabel={msg.contacts.offerWithdraw}
    onconfirm={withdraw}
    oncancel={() => (confirmingWithdraw = false)}
  />
{/if}

<style>
  .card {
    list-style: none;
    background: var(--surface);
    border: var(--border-width) solid var(--border);
    border-radius: var(--radius-md);
    padding: var(--space-2) var(--space-2) var(--space-2) var(--space-4);
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  .head {
    display: flex;
    align-items: flex-start;
    gap: var(--space-1);
  }
  /* The card itself opens the detail: a plain block of text, not a drawn button. */
  .open {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--space-1);
    padding: var(--space-1) 0;
    min-height: 0;
    font-weight: 400;
    text-align: left;
    border-radius: var(--radius-sm);
  }
  .open:hover {
    background: transparent;
  }
  .title {
    overflow-wrap: anywhere;
  }
  .failed {
    color: var(--error);
  }
  .row {
    gap: var(--space-2);
    padding-bottom: var(--space-1);
  }
</style>
