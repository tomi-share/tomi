<script lang="ts">
  import { onMount, tick } from "svelte";
  import { api, events, type ContactAvailability, type PickerContact, type PickerEntry, type PickerModel } from "./api";
  import { feed } from "./feed.svelte";
  import Icon from "./Icon.svelte";
  import { format, msg, plural } from "./i18n";

  /**
   * The picker of a recipient: a search field and a listbox (My devices when the composer opens it, the
   * contacts last sent to, the favourites, then everybody by letter). The lines and their order come from
   * Rust (`recipient.rs`); this draws them and moves the choice with the keys: Up and Down, Home and End,
   * Enter picks, Escape closes (and does not close the popover).
   *
   * A contact whose link is suspended, who has no confirmed device or whom this person blocked is shown
   * with the reason and cannot be picked. The popover may show this: names and nothing else, no code, no
   * device. `modal`: the picker of an item (the "Send to a contact" of its menu) is its own small window
   * over the feed, with a "Cancel"; the composer's is a panel in the composer.
   */
  let {
    myDevices,
    selected = null,
    modal = false,
    onpick,
    onclose,
  }: {
    myDevices: boolean;
    /** The contact chosen now (`null`: My devices). */
    selected?: string | null;
    modal?: boolean;
    onpick: (peer: string | null) => void;
    onclose: () => void;
  } = $props();

  let query = $state("");
  let model = $state<PickerModel | null>(null);
  let active = $state<string | null>(null);
  let search: HTMLInputElement | undefined = $state();
  let list: HTMLElement | undefined = $state();
  const uid = Math.random().toString(36).slice(2, 8);
  let seq = 0;

  /** The lines that can be picked, in order. */
  const pickable = $derived(
    (model?.entries ?? []).filter(
      (e) => e.kind === "myDevices" || (e.kind === "row" && e.contact.availability === "ready"),
    ),
  );

  async function load(): Promise<void> {
    const mine = ++seq;
    try {
      const next = await api.recipientPicker(query, myDevices);
      if (mine !== seq) return; // a newer search is in flight
      model = next;
      if (!next.entries.some((e) => e.key === active)) active = pickable[0]?.key ?? null;
    } catch {
      // Not paired, store unavailable...: the picker keeps what it showed.
    }
  }

  function setQuery(q: string): void {
    query = q;
    active = null;
    void load();
  }

  onMount(() => {
    void load();
    search?.focus();
    let stop: (() => void) | undefined;
    let gone = false;
    events.contactsChanged(() => void load()).then((u) => (gone ? u() : (stop = u)));
    if (modal) feed.overlays += 1;
    return () => {
      gone = true;
      stop?.();
      if (modal) feed.overlays -= 1;
    };
  });

  // The first line that can be picked is the active one, until the keys say otherwise.
  $effect(() => {
    if (active === null && pickable.length > 0) active = pickable[0].key;
  });

  function pick(e: PickerEntry): void {
    if (e.kind === "myDevices") onpick(null);
    else if (e.kind === "row" && e.contact.availability === "ready") onpick(e.contact.peerSpaceId);
  }

  async function move(to: "next" | "previous" | "first" | "last"): Promise<void> {
    if (pickable.length === 0) return;
    const at = pickable.findIndex((e) => e.key === active);
    const index =
      to === "first"
        ? 0
        : to === "last"
          ? pickable.length - 1
          : to === "next"
            ? Math.min(pickable.length - 1, at + 1)
            : Math.max(0, at - 1);
    active = pickable[index].key;
    await tick();
    list?.querySelector<HTMLElement>(`[data-key="${CSS.escape(active)}"]`)?.scrollIntoView({ block: "nearest" });
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      if (query !== "") setQuery("");
      else onclose();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      void move("next");
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      void move("previous");
    } else if (e.key === "Home" && query === "") {
      e.preventDefault();
      void move("first");
    } else if (e.key === "End" && query === "") {
      e.preventDefault();
      void move("last");
    } else if (e.key === "Enter") {
      e.preventDefault();
      const entry = pickable.find((p) => p.key === active);
      if (entry) pick(entry);
    }
  }

  function reason(a: ContactAvailability): string | null {
    switch (a) {
      case "blocked":
        return msg.contacts.recipientBlocked;
      case "suspended":
        return msg.contacts.statusSuspended;
      case "notReady":
        return msg.contacts.recipientNotReady;
      case "ready":
        return null;
    }
  }

  async function jumpTo(letter: string): Promise<void> {
    list?.querySelector<HTMLElement>(`[data-letter="${CSS.escape(letter)}"]`)?.scrollIntoView({ block: "start" });
    await tick();
  }
</script>

{#snippet contactRow(key: string, c: PickerContact)}
  {@const why = reason(c.availability)}
  <button
    id="opt-{uid}-{key}"
    type="button"
    role="option"
    class="entry"
    class:active={active === key}
    class:selected={selected === c.peerSpaceId}
    data-key={key}
    aria-selected={selected === c.peerSpaceId}
    aria-disabled={why !== null}
    tabindex="-1"
    onclick={() => {
      if (why === null) onpick(c.peerSpaceId);
    }}
    onmousemove={() => {
      if (why === null) active = key;
    }}
  >
    <span class="avatar" aria-hidden="true">{c.initial}</span>
    <span class="text">
      <span class="name">{c.petname}</span>
      {#if why}<span class="why small">{why}</span>{/if}
    </span>
    {#if c.favourite}
      <span class="fav"><Icon name="star" size={16} label={msg.contacts.favouriteMark} /></span>
    {/if}
  </button>
{/snippet}

{#snippet body()}
  <div class="picker">
    <div class="field">
      <span class="search-icon"><Icon name="search" size={20} /></span>
      <input
        type="search"
        bind:this={search}
        value={query}
        placeholder={plural(msg.contacts.recipientSearch, model?.total ?? 0)}
        aria-label={plural(msg.contacts.recipientSearch, model?.total ?? 0)}
        aria-controls="list-{uid}"
        aria-activedescendant={active ? `opt-${uid}-${active}` : undefined}
        autocomplete="off"
        oninput={(e) => setQuery(e.currentTarget.value)}
        onkeydown={onKey}
      />
    </div>
    <div class="listwrap">
      <div
        id="list-{uid}"
        class="list scroll"
        role="listbox"
        aria-label={msg.contacts.recipientPickerTitle}
        bind:this={list}
      >
        {#if model && model.entries.length === 0}
          <p class="muted empty" role="status">{msg.contacts.emptyFiltered}</p>
        {/if}
        {#each model?.entries ?? [] as e (e.key)}
          {#if e.kind === "myDevices"}
            <button
              id="opt-{uid}-{e.key}"
              type="button"
              role="option"
              class="entry"
              class:active={active === e.key}
              class:selected={selected === null}
              data-key={e.key}
              aria-selected={selected === null}
              tabindex="-1"
              onclick={() => onpick(null)}
              onmousemove={() => (active = e.key)}
            >
              <span class="avatar devices" aria-hidden="true"><Icon name="devices" size={20} /></span>
              <span class="text">
                <span class="name">{msg.contacts.recipientMyDevices}</span>
                <span class="why small">{msg.contacts.recipientDefault}</span>
              </span>
            </button>
          {:else if e.kind === "recentHeader"}
            <div class="letter" role="presentation">{msg.sections.recent}</div>
          {:else if e.kind === "favouritesHeader"}
            <div class="letter" role="presentation">{msg.contacts.filterFavourites}</div>
          {:else if e.kind === "allHeader"}
            <div class="letter" role="presentation">{format(msg.contacts.recipientAll, { n: e.count })}</div>
          {:else if e.kind === "letter"}
            <div class="letter" role="presentation" data-letter={e.letter}>{e.letter}</div>
          {:else}
            {@render contactRow(e.key, e.contact)}
          {/if}
        {/each}
      </div>
      {#if model?.showsIndex}
        <nav class="index" aria-label={msg.contacts.title}>
          {#each model.letters as letter (letter)}
            <button type="button" class="ghost" tabindex="-1" onclick={() => void jumpTo(letter)}>{letter}</button>
          {/each}
        </nav>
      {/if}
    </div>
  </div>
{/snippet}

{#if modal}
  <!-- svelte-ignore a11y_click_events_have_key_events -->
  <div class="scrim" role="presentation" onclick={onclose}>
    <!-- svelte-ignore a11y_click_events_have_key_events -->
    <div
      class="dialog"
      role="dialog"
      aria-modal="true"
      aria-label={msg.contacts.recipientPickerTitle}
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
    >
      <h2>{msg.contacts.recipientPickerTitle}</h2>
      {@render body()}
      <div class="actions">
        <button class="ghost" type="button" onclick={onclose}>{msg.common.cancel}</button>
      </div>
    </div>
  </div>
{:else}
  {@render body()}
{/if}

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
    width: min(360px, 100%);
    max-height: 100%;
    overflow: hidden;
    padding: var(--space-4);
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
  .actions {
    display: flex;
    justify-content: flex-end;
  }
  .picker {
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  .field {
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
  .field input {
    padding-left: 36px;
    border-radius: var(--radius-full);
  }
  .listwrap {
    min-height: 0;
    display: flex;
    gap: var(--space-1);
  }
  .list {
    flex: 1;
    min-width: 0;
    max-height: 260px;
    display: flex;
    flex-direction: column;
  }
  .letter {
    position: sticky;
    top: 0;
    z-index: 1;
    margin: 0;
    padding: var(--space-1) var(--space-3);
    color: var(--muted);
    background: var(--surface);
    font-size: var(--fs-caption);
    line-height: var(--lh-caption);
  }
  .empty {
    padding: var(--space-3);
    text-align: center;
    margin: 0;
  }
  button.entry {
    flex: none;
    width: 100%;
    justify-content: flex-start;
    gap: var(--space-3);
    min-height: 48px;
    padding: var(--space-1) var(--space-3);
    border-color: transparent;
    background: transparent;
    text-align: left;
    white-space: normal;
  }
  button.entry.active {
    background: var(--hover);
  }
  button.entry.selected {
    background: var(--brand-container);
    color: var(--brand);
  }
  button.entry[aria-disabled="true"] {
    cursor: default;
    opacity: 0.7;
  }
  .avatar {
    flex: none;
    width: 32px;
    height: 32px;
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
  .why {
    color: var(--muted);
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
</style>
