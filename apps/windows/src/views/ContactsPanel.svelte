<script lang="ts">
  import { onDestroy, onMount, tick } from "svelte";
  import type { ContactFilter, ContactRow, ContactStatus } from "../lib/api";
  import AddContactPanel from "../lib/AddContactPanel.svelte";
  import RequestsPanel from "../lib/RequestsPanel.svelte";
  import ContactSheetView from "../lib/ContactSheetView.svelte";
  import { contacts } from "../lib/contacts.svelte";
  import Icon from "../lib/Icon.svelte";
  import { format, msg, plural } from "../lib/i18n";

  /**
   * The contacts of the big window: the list on the left (search, three filters with their counts, the
   * recents, the letters and an index rail), the page of the selected contact on the right. The rules come
   * from Rust (`contact_view.rs`); this draws them. The count of requests that wait is shown as a count
   * only, until the requests screen exists.
   */
  const FILTERS: ContactFilter[] = ["all", "favourites", "toVerify"];

  /** "Send" on the page of a contact: the composer with this contact chosen. No button while it is undefined. */
  let { onsend = undefined }: { onsend?: (peer: string) => void } = $props();

  let search: HTMLInputElement | undefined = $state();
  let list: HTMLElement | undefined = $state();

  const view = $derived(contacts.view);

  function filterLabel(f: ContactFilter): string {
    const label =
      f === "all" ? msg.filters.all : f === "favourites" ? msg.contacts.filterFavourites : msg.contacts.filterToVerify;
    const count = view ? (f === "all" ? view.counts.all : f === "favourites" ? view.counts.favourites : view.counts.toVerify) : 0;
    return format(msg.contacts.chipCount, { label, count });
  }

  /** The second line of a row: the most urgent thing first. */
  function statusText(s: ContactStatus): string {
    switch (s) {
      case "suspended":
        return msg.contacts.statusSuspended;
      case "needsVerification":
        return msg.contacts.statusNeedsVerification;
      case "inPerson":
        return msg.contacts.levelInPerson;
      case "remote":
        return msg.contacts.levelRemote;
      default:
        return "";
    }
  }
  const needsAttention = (s: ContactStatus) => s === "suspended" || s === "needsVerification";

  const rows = () => Array.from(list?.querySelectorAll<HTMLButtonElement>("button.entry") ?? []);

  /** Arrows move between the rows, Home and End jump, Enter opens (a button). */
  function onRowKey(e: KeyboardEvent) {
    const all = rows();
    const at = all.indexOf(document.activeElement as HTMLButtonElement);
    let to = -1;
    if (e.key === "ArrowDown") to = Math.min(all.length - 1, at + 1);
    else if (e.key === "ArrowUp") to = at <= 0 ? -1 : at - 1;
    else if (e.key === "Home") to = 0;
    else if (e.key === "End") to = all.length - 1;
    else return;
    e.preventDefault();
    if (to === -1) search?.focus();
    else all[to]?.focus();
  }

  async function jumpTo(letter: string) {
    const header = list?.querySelector<HTMLElement>(`[data-letter="${CSS.escape(letter)}"]`);
    header?.scrollIntoView({ block: "start" });
    await tick();
    header?.parentElement?.querySelector<HTMLButtonElement>("button.entry")?.focus();
  }

  // The screen is left (another tab, the window): an exchange that was going is closed at the relay, and what
  // the Requests screen held is dropped.
  onDestroy(() => {
    void contacts.closeAdd();
    contacts.closeRequests();
  });

  onMount(() => {
    const onKey = (e: KeyboardEvent) => {
      // Ctrl+F: the search of this screen.
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        search?.focus();
        search?.select();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });
</script>

{#snippet row(c: ContactRow, prefix: string)}
  <li>
    <button
      class="entry"
      class:selected={contacts.selected === c.peerSpaceId}
      aria-current={contacts.selected === c.peerSpaceId ? "true" : undefined}
      data-key="{prefix}{c.peerSpaceId}"
      onclick={() => void contacts.select(c.peerSpaceId)}
      onkeydown={onRowKey}
    >
      <span class="avatar" aria-hidden="true">{c.initial}</span>
      <span class="text">
        <span class="name">{c.petname}</span>
        {#if statusText(c.status)}
          <span class="status small" class:warn={needsAttention(c.status)}>{statusText(c.status)}</span>
        {/if}
      </span>
      {#if c.favourite}
        <span class="fav"><Icon name="star" size={16} label={msg.contacts.favouriteMark} /></span>
      {/if}
    </button>
  </li>
{/snippet}

<section class="panel">
  {#if contacts.requestsOpen}
    <RequestsPanel />
  {:else if contacts.adding}
    <AddContactPanel />
  {:else}
  {#if view && view.pendingRequests > 0}
    <!-- Opens the Requests screen. A count, never who or what. -->
    <button class="requests" onclick={() => void contacts.openRequests()}>
      <span>{plural(msg.contacts.requestsPending, view.pendingRequests)}</span>
      <Icon name="chevron_right" size={20} />
    </button>
  {/if}
  <div class="layout">
    <div class="side">
      <button class="primary add" onclick={() => void contacts.openAdd()}>
        <Icon name="add" size={20} />
        {msg.contacts.addButton}
      </button>
      <div class="search">
        <span class="search-icon"><Icon name="search" size={20} /></span>
        <input
          type="search"
          bind:this={search}
          placeholder={msg.contacts.searchPlaceholder}
          aria-label={msg.contacts.searchPlaceholder}
          value={contacts.query}
          oninput={(e) => contacts.setQuery(e.currentTarget.value)}
          onkeydown={(e) => {
            if (e.key === "Escape" && contacts.query !== "") {
              e.preventDefault();
              contacts.setQuery("");
            } else if (e.key === "ArrowDown") {
              e.preventDefault();
              rows()[0]?.focus();
            }
          }}
        />
      </div>
      <div class="row filters" role="group" aria-label={msg.filtersLabel}>
        {#each FILTERS as f (f)}
          <button class="chip" aria-pressed={contacts.filter === f} onclick={() => contacts.setFilter(f)}>
            {filterLabel(f)}
          </button>
        {/each}
      </div>

      <div class="listwrap">
        <div class="list scroll" bind:this={list}>
          {#if view && view.counts.all === 0}
            <p class="muted empty">{msg.contacts.empty}</p>
          {:else if view && view.matching === 0}
            <p class="muted empty" role="status">{msg.contacts.emptyFiltered}</p>
          {/if}
          {#if view && view.recents.length > 0}
            <div class="group">
              <h3 class="letter" data-letter="recent">{msg.sections.recent}</h3>
              <ul>
                {#each view.recents as c (c.peerSpaceId)}{@render row(c, "recent:")}{/each}
              </ul>
            </div>
          {/if}
          {#if view}
            {#each view.sections as s (s.letter)}
              <div class="group">
                <h3 class="letter" data-letter={s.letter}>{s.letter}</h3>
                <ul>
                  {#each s.contacts as c (c.peerSpaceId)}{@render row(c, "contact:")}{/each}
                </ul>
              </div>
            {/each}
          {/if}
        </div>
        {#if view?.showsIndex}
          <nav class="index" aria-label={msg.contacts.title}>
            {#each view.sections as s (s.letter)}
              <button class="ghost" onclick={() => void jumpTo(s.letter)}>{s.letter}</button>
            {/each}
          </nav>
        {/if}
      </div>
    </div>

    <div class="detail">
      {#if contacts.selected}
        <ContactSheetView {onsend} />
      {/if}
    </div>
  </div>
  {/if}
</section>

<style>
  .panel {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  button.requests {
    justify-content: space-between;
    background: var(--brand-container);
    border-color: var(--brand-container);
    color: var(--brand);
    border-radius: var(--radius-md);
    padding: var(--space-2) var(--space-4);
    font-weight: 500;
  }
  .layout {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(300px, 380px) minmax(0, 1fr);
    gap: var(--space-5);
  }
  .side {
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  .detail {
    min-height: 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  button.add {
    align-self: flex-start;
  }
  .search {
    position: relative;
  }
  .search-icon {
    position: absolute;
    left: var(--space-2);
    top: 50%;
    transform: translateY(-50%);
    display: inline-flex;
    color: var(--muted);
    pointer-events: none;
  }
  .search input {
    padding-left: 36px;
    border-radius: var(--radius-full);
  }
  .filters {
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .listwrap {
    flex: 1;
    min-height: 0;
    display: flex;
    gap: var(--space-1);
  }
  .list {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  .group {
    flex-shrink: 0;
  }
  .letter {
    position: sticky;
    top: 0;
    z-index: 1;
    margin: 0;
    padding: var(--space-1) var(--space-3);
    color: var(--muted);
    background: var(--bg);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .empty {
    padding: var(--space-4);
    text-align: center;
    margin: 0;
  }
  button.entry {
    width: 100%;
    justify-content: flex-start;
    gap: var(--space-3);
    min-height: 52px;
    padding: var(--space-1) var(--space-3);
    border-color: transparent;
    background: transparent;
    text-align: left;
    white-space: normal;
  }
  button.entry:hover:not(:disabled) {
    background: var(--hover);
  }
  button.entry:focus-visible {
    outline-offset: -2px;
  }
  button.entry.selected {
    background: var(--brand-container);
    color: var(--brand);
  }
  .avatar {
    flex: none;
    width: 36px;
    height: 36px;
    display: grid;
    place-items: center;
    border-radius: var(--radius-full);
    background: var(--brand-container);
    color: var(--brand);
    font-weight: 600;
  }
  .selected .avatar {
    background: var(--surface);
  }
  .text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .status {
    color: var(--muted);
  }
  .status.warn {
    color: var(--secondary);
  }
  .fav {
    color: var(--secondary);
    display: inline-flex;
  }
  .index {
    flex: none;
    display: flex;
    flex-direction: column;
    justify-content: center;
    overflow-y: auto;
  }
  .index button {
    min-height: 20px;
    padding: 0 var(--space-1);
    font-size: var(--fs-caption);
    line-height: var(--lh-caption);
    color: var(--muted);
  }
  @media (max-width: 760px) {
    .layout {
      grid-template-columns: minmax(220px, 280px) minmax(0, 1fr);
      gap: var(--space-3);
    }
  }
</style>
