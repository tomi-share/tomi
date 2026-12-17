<script lang="ts">
  import { onMount } from "svelte";
  import { api, type AnsweredCard, type AnsweredLine, type RequestCard, type RequestWarning } from "./api";
  import { clock } from "./clock.svelte";
  import { contacts } from "./contacts.svelte";
  import Dialog from "./Dialog.svelte";
  import Icon from "./Icon.svelte";
  import OfferMessageView from "./OfferMessageView.svelte";
  import {
    format,
    formatBytes,
    formatRemainingTime,
    formatTimestamp,
    msg,
    plural,
    pluralWith,
  } from "./i18n";

  /**
   * The requests: what contacts offered to send, and nothing of it before the person agrees. Newest first, the
   * first pending request expanded and the others collapsed; every transfer is accepted or refused on its own
   * card (there is no "accept all"). A card shows the sender, the message (title, link, text: Markdown rendered,
   * else plain text, never HTML), the names and sizes of the files, the count and the total (no files block for a
   * message alone), how long the request lives and what the sender suggests about keeping the copies, with the warnings
   * that cannot be dismissed. No preview and no thumbnail: nothing was downloaded. Hidden content only says so, with how
   * many files and their total size: no title and no name before the person agrees. The rules are in Rust
   * (`request_view.rs`, with the cases of the Android ones); this draws them. What is shown is content (names of
   * contacts and of files): on this window and nowhere else.
   */
  const view = $derived(contacts.requests);

  /** The boxes "Keep them for ... only", per request: unticked by default, a tick counts only if suggested. */
  let kept = $state<Record<string, boolean>>({});
  /** The request whose sender the person is about to block: confirmed first. */
  let blocking = $state<RequestCard | null>(null);
  let titleEl: HTMLElement | undefined = $state();

  onMount(() => {
    titleEl?.focus();
    // Reading the time left: the shared clock runs while this screen is open.
    return clock.subscribe();
  });

  const senderName = (c: { sender: { petname: string } | null }) =>
    c.sender?.petname ?? msg.contacts.requestsSenderUnknown;

  /** "2 files · 4.1 MB" (nothing for a message alone). The names are never part of a line that is not the file list. */
  const countAndSize = (c: RequestCard): string | null =>
    c.fileCount === 0 ? null : pluralWith(msg.contacts.filesSummary, c.fileCount, { size: formatBytes(c.totalBytes) });

  /** "Alex wants to send you 2 files", "... a message" or "... hidden content". */
  function heading(c: RequestCard, name: string): string {
    if (c.hidden) return format(msg.contacts.requestsWantsToSendHidden, { name });
    if (c.fileCount === 0) return format(msg.contacts.requestsWantsToSendMessage, { name });
    return pluralWith(msg.contacts.requestsWantsToSend, c.fileCount, { name });
  }

  /** What it is, in a few words: "Hidden content", "2 files · 4.1 MB", both, or "Message". */
  function whatItIs(c: RequestCard): string[] {
    const files = countAndSize(c);
    if (c.hidden) return files === null ? [msg.contacts.hiddenContent] : [msg.contacts.hiddenContent, files];
    return [files ?? msg.contacts.offerMessageFallback];
  }

  /** "2 files · 4.1 MB · when it came · expires in 7 d": the expiry only while there is time left. */
  function whenAndExpiry(c: RequestCard): string {
    const parts = [...whatItIs(c), formatTimestamp(c.receivedAt, clock.day)];
    if (c.expiresAt > clock.now) {
      parts.push(format(msg.card.expiresIn, { when: formatRemainingTime(c.expiresAt - clock.now) }));
    }
    return parts.join(" · ");
  }

  function warningText(w: RequestWarning): string {
    switch (w) {
      case "unknownSender":
        return msg.contacts.requestsWarnUnknownSender;
      default:
        return msg.contacts.requestsWarnExecutable;
    }
  }

  function answeredText(line: AnsweredLine): string {
    switch (line) {
      case "accepted":
        return msg.contacts.requestsStatusAccepted;
      case "refused":
        return msg.contacts.requestsStatusRefused;
      case "expired":
        return msg.contacts.requestsStatusExpired;
      default:
        return msg.contacts.requestsRejected;
    }
  }

  const working = (c: RequestCard) => contacts.working[c.offerId] === true;

  function accept(c: RequestCard) {
    const keep = kept[c.offerId] === true;
    void contacts.requestAct(c.offerId, () => api.contactsRequestAccept(c.offerId, keep));
  }

  function refuse(c: RequestCard) {
    void contacts.requestAct(c.offerId, () => api.contactsRequestRefuse(c.offerId));
  }

  function block(c: RequestCard) {
    blocking = null;
    void contacts.requestAct(c.offerId, () => api.contactsRequestBlock(c.offerId));
  }

  function dismiss(a: AnsweredCard) {
    void contacts.requestAct(a.offerId, () => api.contactsRequestDismiss(a.offerId));
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "Escape" && !e.defaultPrevented && blocking === null) {
      e.preventDefault();
      contacts.closeRequests();
    }
  }

  // The request went away meanwhile (answered elsewhere, expired): nothing to block from here.
  $effect(() => {
    if (blocking && !view?.open.some((c) => c.offerId === blocking?.offerId)) blocking = null;
  });
</script>

<svelte:window onkeydown={onKey} />

{#snippet who(sender: { initial: string } | null)}
  <span class="avatar" aria-hidden="true">{sender?.initial ?? "?"}</span>
{/snippet}

<section class="requests" aria-labelledby="requests-title">
  <header class="bar">
    <button class="ghost icon" aria-label={msg.detail.back} title={msg.detail.back} onclick={() => contacts.closeRequests()}>
      <Icon name="arrow_back" size={24} />
    </button>
    <h1 id="requests-title" tabindex="-1" bind:this={titleEl}>{msg.contacts.requestsTitle}</h1>
    {#if view && view.pendingCount > 0}
      <span class="chip-count" role="status">{plural(msg.contacts.requestsPending, view.pendingCount)}</span>
    {/if}
  </header>

  <div class="list scroll">
    <p class="muted small">{msg.contacts.requestsIntro}</p>

    {#if view && view.open.length === 0 && view.answered.length === 0}
      <p class="muted empty">{msg.contacts.requestsEmpty}</p>
    {/if}

    {#each view?.open ?? [] as c (c.offerId)}
      {#if c.expanded}
        {@const name = senderName(c)}
        <article class="card open" aria-label={name}>
          <div class="row top">
            {@render who(c.sender)}
            <div class="grow">
              <h2>{heading(c, name)}</h2>
              <p class="muted small">{whenAndExpiry(c)}</p>
            </div>
          </div>
          {#if c.sender?.level}
            <p><span class="badge">{c.sender.level === "inPerson" ? msg.contacts.levelInPerson : msg.contacts.levelRemote}</span></p>
          {/if}
          <!-- The warnings come with the buttons: there is no way to dismiss them, and no button that skips them. -->
          {#each c.warnings as w (w)}
            <p class="warning" role="note"><Icon name="error" size={20} />{warningText(w)}</p>
          {/each}
          {#if c.hidden}
            <p class="note" role="note"><Icon name="visibility_off" size={20} />{msg.contacts.requestsHiddenNote}</p>
          {/if}
          <!-- The message first (title, link, text), then the files. Never HTML: Markdown is rendered in Rust. -->
          {#if c.message.title !== null || c.message.url !== null || c.message.text !== null}
            <OfferMessageView message={c.message} />
          {/if}
          {#if c.files.length > 0}
            <ul class="files" aria-label={msg.contacts.requestsTitle}>
              {#each c.files as f, i (i)}
                <li>
                  {#if f.program}<span class="program"><Icon name="error" size={16} label={msg.contacts.requestsProgramTag} /></span>{/if}
                  <span class="mono name">{f.name}</span>
                  <span class="muted small tnum">{formatBytes(f.size)}</span>
                </li>
              {/each}
            </ul>
          {/if}
          <!-- Only when the sender suggested a keep time. The sender never imposes an expiry: unticked, the copies never expire. -->
          {#if c.keepSuggestionSecs !== null}
            <label class="keep">
              <input
                type="checkbox"
                checked={kept[c.offerId] === true}
                disabled={working(c) || c.accepting}
                onchange={(e) => (kept[c.offerId] = e.currentTarget.checked)}
              />
              <span>
                <span>{format(msg.contacts.requestsKeepTitle, { time: formatRemainingTime(c.keepSuggestionSecs * 1000) })}</span>
                <span class="muted small">{format(msg.contacts.requestsKeepHelp, { name })}</span>
              </span>
            </label>
          {/if}
          {#if c.accepting || working(c)}
            <p class="small" role="status">{msg.contacts.requestsAccepting}</p>
            <progress aria-label={msg.contacts.requestsAccepting}></progress>
          {/if}
          {#if c.handledElsewhere}<p class="note" role="note"><Icon name="info" size={20} />{msg.contacts.requestsHandledElsewhere}</p>{/if}
          {#if c.suspended}
            <p class="note error" role="note"><Icon name="error" size={20} />{format(msg.contacts.requestsSuspendedNote, { name })}</p>
          {/if}
          <div class="row actions">
            <button disabled={!c.canRefuse || working(c)} onclick={() => refuse(c)}>{msg.contacts.requestsRefuse}</button>
            <button class="primary" disabled={!c.canAccept || working(c)} onclick={() => accept(c)}>{msg.contacts.requestsAccept}</button>
          </div>
          {#if c.sender}
            <div class="row">
              <button class="ghost danger" disabled={!c.canBlock || working(c)} onclick={() => (blocking = c)}>
                {format(msg.contacts.requestsBlock, { name })}
              </button>
            </div>
          {/if}
        </article>
      {:else}
        <button class="card collapsed" onclick={() => void contacts.expandRequest(c.offerId)} aria-expanded="false">
          {@render who(c.sender)}
          <span class="grow text">
            <span class="name">{senderName(c)}</span>
            <span class="muted small">{whenAndExpiry(c)}</span>
          </span>
          {#if c.warnings.length > 0}
            <span class="program"><Icon name="error" size={20} label={msg.contacts.requestsHasWarning} /></span>
          {/if}
          <Icon name="expand_more" size={24} />
        </button>
      {/if}
    {/each}

    {#if view && view.answered.length > 0}
      <h2 class="answered-title">{msg.contacts.requestsAnsweredTitle}</h2>
      {#each view.answered as a (a.offerId)}
        <div class="card answered">
          {@render who(a.sender)}
          <div class="grow">
            <p class="name">{senderName(a)}</p>
            <p class="muted small">
              {format(msg.contacts.offerStateDetail, { state: answeredText(a.line), detail: formatTimestamp(a.receivedAt, clock.day) })}
            </p>
          </div>
          <button class="ghost" disabled={contacts.working[a.offerId] === true} onclick={() => dismiss(a)}>
            {msg.contacts.offerDismiss}
          </button>
        </div>
      {/each}
    {/if}

    {#if view}
      <p class="muted small limits">
        {format(msg.contacts.requestsLimits, { max: view.maxPendingPerContact, days: view.offerLifetimeDays })}
      </p>
    {/if}
  </div>
</section>

{#if blocking}
  {@const target = blocking}
  <Dialog
    title={format(msg.contacts.blockTitle, { name: senderName(target) })}
    message={msg.contacts.blockBody}
    confirmLabel={msg.contacts.block}
    onconfirm={() => block(target)}
    oncancel={() => (blocking = null)}
  />
{/if}

<style>
  .requests {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    max-width: 720px;
    width: 100%;
    margin: 0 auto;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: var(--space-3);
  }
  .bar h1 {
    flex: 1;
  }
  .bar h1:focus {
    outline: none;
  }
  .chip-count {
    background: var(--brand-container);
    color: var(--brand);
    border-radius: var(--radius-full);
    padding: 2px var(--space-3);
    font-weight: 500;
  }
  .list {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding-bottom: var(--space-5);
  }
  .list > :global(*) {
    flex-shrink: 0;
  }
  p {
    margin: 0;
  }
  .empty {
    padding: var(--space-5) 0;
  }
  .card {
    background: var(--surface);
    border: var(--border-width) solid var(--border);
    border-radius: var(--radius-md);
    padding: var(--space-3) var(--space-4);
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  button.card {
    flex-direction: row;
    align-items: center;
    gap: var(--space-3);
    min-height: 64px;
    text-align: left;
    font-weight: 400;
    white-space: normal;
    width: 100%;
  }
  .card.answered {
    flex-direction: row;
    align-items: center;
  }
  .row {
    gap: var(--space-3);
  }
  .row.actions {
    gap: var(--space-2);
  }
  .row.actions button {
    flex: 1;
    min-height: 40px;
  }
  .top {
    align-items: flex-start;
  }
  .text {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .name {
    overflow-wrap: anywhere;
  }
  .avatar {
    flex: none;
    width: 40px;
    height: 40px;
    display: grid;
    place-items: center;
    border-radius: var(--radius-full);
    background: var(--brand-container);
    color: var(--brand);
    font-weight: 600;
  }
  .badge {
    font-size: var(--fs-caption);
    line-height: var(--lh-caption);
    background: var(--surface-alt);
    border-radius: var(--radius-full);
    padding: 2px var(--space-2);
  }
  .warning,
  .note {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3);
    border-radius: var(--radius-md);
  }
  .warning {
    background: var(--notice-bg);
    color: var(--text);
    border: var(--border-width) solid var(--secondary);
  }
  .note {
    background: var(--surface-alt);
  }
  .note.error {
    color: var(--error);
  }
  .program {
    color: var(--secondary);
    display: inline-flex;
  }
  .files {
    list-style: none;
    margin: 0;
    padding: var(--space-2) var(--space-3);
    background: var(--surface-alt);
    border-radius: var(--radius-sm);
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  .files li {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .files .name {
    flex: 1;
    min-width: 0;
  }
  .keep {
    display: flex;
    align-items: flex-start;
    gap: var(--space-3);
  }
  .keep > span {
    display: flex;
    flex-direction: column;
  }
  .answered-title {
    margin-top: var(--space-3);
  }
  .limits {
    padding: var(--space-2) var(--space-1);
  }
  progress {
    width: 100%;
  }
</style>
