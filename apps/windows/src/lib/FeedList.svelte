<script lang="ts">
  import Icon from "./Icon.svelte";
  import ItemCard from "./ItemCard.svelte";
  import SentOfferCard from "./SentOfferCard.svelte";
  import { masonryCell } from "./actions";
  import { feed } from "./feed.svelte";
  import { msg, plural } from "./i18n";

  /** The full window shows the cards in a masonry grid (no gap under a short card), the popover in a column. */
  /**
   * `foldSent` (the popover): "Sent to contacts" is one line that says how many offers wait, and unfolds on a
   * click; `sentOpen` is that state, which the popover folds again each time it is shown. An offer that could not
   * be sent is said on the line itself, in the error colour: a fold must not hide a failure.
   */
  let {
    wide = false,
    foldSent = false,
    sentOpen = $bindable(false),
  }: { wide?: boolean; foldSent?: boolean; sentOpen?: boolean } = $props();

  const sentWaiting = $derived(
    feed.sent.filter((r) => r.card.label === "pending" || r.card.label === "uploading").length,
  );
  const sentFailed = $derived(feed.sent.filter((r) => r.card.label === "failed").length);
  const sentListId = $props.id();

  const count = $derived(feed.sections.pinned.length + feed.sections.recent.length);
  const empty = $derived(count === 0);
  const searching = $derived(feed.query.trim() !== "");
  /** Title of the section below "Épinglés": "Archives" under that filter, "Récents" otherwise. */
  const otherTitle = $derived(feed.filter === "archives" ? msg.sections.archives : msg.sections.recent);
  /** The counter is noise for an empty query with the "Tous" filter (Android: FeedSearchDisplay). */
  const showCounter = $derived(searching || feed.filter !== "all");
  /** Only the boolean `secret` is read, never a title or a content (golden rule 3). */
  const showMaskedNote = $derived(
    searching &&
      (feed.sections.pinned.some((i) => i.secret) || feed.sections.recent.some((i) => i.secret)),
  );
  const flat = $derived(searching ? [...feed.sections.pinned, ...feed.sections.recent] : []);
</script>

{#snippet card(item: (typeof feed.sections.recent)[number])}
  <div class="cell" use:masonryCell={wide}>
    <ItemCard {item} />
  </div>
{/snippet}

{#if showCounter && feed.loaded}
  <p class="muted small count" role="status">
    {plural(msg.searchResults, count)}{#if showMaskedNote} · {msg.searchMaskedNote}{/if}
  </p>
{/if}

{#if searching}
  <!-- Flat results (Android): pinned first, then the others, no section titles. -->
  <div class="cards" class:grid={wide}>
    {#each flat as item (item.id)}
      {@render card(item)}
    {/each}
  </div>
{:else}
  {#if feed.sections.pinned.length > 0}
    <section class="group" aria-label={msg.sections.pinned}>
      <h3 class="title">{msg.sections.pinned}</h3>
      <div class="cards" class:grid={wide}>
        {#each feed.sections.pinned as item (item.id)}
          {@render card(item)}
        {/each}
      </div>
    </section>
  {/if}

  {#if feed.sent.length > 0}
    <!-- Not items: what this person offered to contacts, with where each one stands. Never while filtering or searching. -->
    <section class="group" aria-label={msg.contacts.feedSentTitle}>
      {#if foldSent}
        <button
          type="button"
          class="fold"
          class:open={sentOpen}
          class:failed={sentFailed > 0}
          aria-expanded={sentOpen}
          aria-controls="sent-{sentListId}"
          onclick={() => (sentOpen = !sentOpen)}
        >
          {#if !sentOpen}<Icon name="send" size={20} />{/if}
          <span class="grow ellipsis">
            {msg.contacts.feedSentTitle}
            <span class="info">
              {#if sentFailed > 0}· <span class="bad">{plural(msg.contacts.feedSentFailed, sentFailed)}</span>{/if}
              {#if sentWaiting > 0}· {plural(msg.contacts.feedSentWaiting, sentWaiting)}{/if}
              {#if sentFailed === 0 && sentWaiting === 0}· {feed.sent.length}{/if}
            </span>
          </span>
          <span class="chevron"><Icon name="expand_more" size={20} /></span>
        </button>
      {:else}
        <h3 class="title">{msg.contacts.feedSentTitle}</h3>
      {/if}
      {#if !foldSent || sentOpen}
        <ul class="sent" id="sent-{sentListId}">
          {#each feed.sent as row (row.card.offerId)}
            <SentOfferCard
              offer={row.card}
              recipient={row.recipientName ?? msg.contacts.unknownContact}
              showRecipient
              busy={feed.sentBusy}
              run={(action, success) => feed.actOnSent(action, success)}
            />
          {/each}
        </ul>
      {/if}
    </section>
  {/if}

  {#if feed.sections.recent.length > 0}
    <section class="group" aria-label={otherTitle}>
      <!-- Without a pinned section there is nothing to tell the cards apart from; "Archives" is always titled (Android: FeedScreen). -->
      {#if feed.sections.pinned.length > 0 || feed.filter === "archives"}<h3 class="title">{otherTitle}</h3>{/if}
      <div class="cards" class:grid={wide}>
        {#each feed.sections.recent as item (item.id)}
          {@render card(item)}
        {/each}
      </div>
    </section>
  {/if}
{/if}

{#if empty && feed.loaded}
  <p class="muted empty">
    {searching
      ? msg.empty.search
      : feed.filter === "archives"
        ? msg.empty.archives
        : feed.filter !== "all"
          ? msg.empty.filtered
          : feed.canSend
            ? msg.empty.all
            : msg.empty.receiveOnly}
  </p>
{/if}

<style>
  .group {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  /* Air above the section titles, not between the cards (owner feedback on Android). */
  .group + .group {
    margin-top: var(--space-4);
  }
  .title {
    font-size: var(--fs-label);
    line-height: var(--lh-label);
    font-weight: 600;
    color: var(--muted);
    margin: var(--space-2) var(--space-1) 0;
  }
  .count {
    margin: 0 var(--space-1);
  }
  /* "Sent to contacts" folded into one line (the popover): a filled line while folded, a plain title once open. */
  .fold {
    width: 100%;
    min-height: 40px;
    justify-content: flex-start;
    padding: 0 var(--space-2) 0 var(--space-3);
    border-color: transparent;
    background: var(--brand-container);
    color: var(--brand);
    text-align: left;
  }
  .fold:hover:not(:disabled) {
    background: color-mix(in srgb, var(--brand) 8%, var(--brand-container));
  }
  .fold .info {
    font-weight: 400;
  }
  .fold.failed:not(.open) {
    background: var(--error-bg);
    color: var(--text);
  }
  .fold.failed:not(.open):hover {
    background: color-mix(in srgb, var(--error) 18%, var(--surface));
  }
  .fold .bad {
    color: var(--error);
    font-weight: 500;
  }
  .fold.open {
    min-height: 32px;
    padding-left: var(--space-1);
    background: transparent;
    color: var(--muted);
    font-weight: 600;
  }
  .fold.open:hover:not(:disabled) {
    background: var(--hover);
  }
  .chevron {
    display: inline-flex;
    transition: transform var(--dur-short);
  }
  .fold.open .chevron {
    transform: rotate(180deg);
  }
  .cards {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  /* Masonry: 1 px rows, each cell spans its own height (masonryCell) and "dense" lets the next card
     come up under the shortest column. The gap between rows is the bottom padding of the cell. */
  .cards.grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(320px, 1fr));
    grid-auto-rows: 1px;
    grid-auto-flow: row dense;
    column-gap: var(--space-3);
    row-gap: 0;
    align-content: start;
    align-items: start;
  }
  .cell {
    min-width: 0;
  }
  .cards.grid > .cell {
    padding-bottom: var(--space-3);
  }
  .cards > :global(*) {
    flex-shrink: 0;
  }
  .sent {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  .sent > :global(*) {
    flex-shrink: 0;
  }
  .empty {
    text-align: center;
    padding: var(--space-6) var(--space-4);
    margin: 0;
  }
</style>
