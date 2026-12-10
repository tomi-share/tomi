<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import { events, type ItemFilter } from "../lib/api";
  import Composer from "../lib/Composer.svelte";
  import DepartureBanner from "../lib/DepartureBanner.svelte";
  import FeedList from "../lib/FeedList.svelte";
  import Icon from "../lib/Icon.svelte";
  import JobBar from "../lib/JobBar.svelte";
  import Logo from "../lib/Logo.svelte";
  import RotationBanner from "../lib/RotationBanner.svelte";
  import UpdateBanner from "../lib/UpdateBanner.svelte";
  import StatusBanner from "../lib/StatusBanner.svelte";
  import { contacts } from "../lib/contacts.svelte";
  import { feed } from "../lib/feed.svelte";
  import { msg, plural } from "../lib/i18n";
  import ContactsPanel from "./ContactsPanel.svelte";
  import DevicesPanel from "./DevicesPanel.svelte";
  import OnboardingPanel from "./OnboardingPanel.svelte";
  import SettingsPanel from "./SettingsPanel.svelte";

  // `requests` is not a tab: it is the Requests screen of the contacts tab, reached through an internal route
  // (the toast of a request, the banner, the popover): `go` below.
  type Tab = "history" | "settings" | "devices" | "contacts" | "onboarding";
  type Route = Tab | "requests";
  const TABS: Tab[] = ["history", "contacts", "settings", "devices"];
  const FILTERS: ItemFilter[] = ["all", "links", "text", "files", "secrets", "archives"];

  let { initialTab = null }: { initialTab?: string | null } = $props();

  const isRoute = (t: string | null | undefined): t is Route =>
    t === "history" || t === "settings" || t === "devices" || t === "contacts" || t === "onboarding" || t === "requests";

  // The URL only picks the first tab; later changes come from the "navigate" event.
  /** The composer is open above the feed (Android's "Envoyer" button). */
  let composing = $state(false);
  let composer: Composer | undefined = $state();

  /**
   * "Send" on the page of a contact: the history with the composer open, this contact chosen and the draft in
   * progress kept. The contacts tab is one click away to go back.
   */
  async function sendTo(peer: string) {
    tab = "history";
    composing = true;
    await tick();
    composer?.chooseContact(peer);
  }

  let tab = $state<Tab>(
    untrack(() => (initialTab === "requests" ? "contacts" : isRoute(initialTab) && initialTab !== "requests" ? initialTab : "history")),
  );

  /** Goes to a tab, or to the Requests screen of the contacts. */
  function go(route: Route) {
    if (route === "requests") {
      tab = "contacts";
      void contacts.openRequests();
    } else {
      tab = route;
    }
  }

  /** "Contacts" is only a tab when the relay offers them (and this PC can use them): never a dead end. */
  const shownTabs = $derived(TABS.filter((t) => t !== "contacts" || contacts.available));
  // The tab was asked for (a deep link, a notification) but there are no contacts here: the history.
  $effect(() => {
    if (tab === "contacts" && contacts.loaded && !contacts.available) tab = "history";
  });

  onMount(() => {
    let stop: (() => void) | undefined;
    let unNavigate: (() => void) | undefined;
    let stopContacts: (() => void) | undefined;
    let gone = false;
    void (async () => {
      stop = await feed.start();
      unNavigate = await events.navigate((t) => {
        if (isRoute(t)) go(t);
      });
      // Whether there are contacts decides if their tab is there: asked whatever the tab.
      stopContacts = await contacts.start();
      // Asked for the Requests screen (the toast of a request): the contacts are known now.
      if (initialTab === "requests" && contacts.available) void contacts.openRequests();
      if (gone) {
        stop();
        unNavigate();
        stopContacts();
      }
    })();
    return () => {
      gone = true;
      stop?.();
      unNavigate?.();
      stopContacts?.();
    };
  });
</script>

<div class="window">
  {#if tab !== "onboarding"}
    <header class="top">
      <div class="brand row">
        <Logo />
        <span class="name">{msg.appName}</span>
      </div>
      <nav class="tabs row" aria-label={msg.sectionsLabel}>
        {#each shownTabs as t (t)}
          <button
            class="tab"
            class:active={tab === t}
            aria-current={tab === t ? "page" : undefined}
            onclick={() => (tab = t)}>{msg.tabs[t]}</button
          >
        {/each}
      </nav>
    </header>
    <!-- On every tab but the welcome screen: a pending departure is never hidden by a tab. -->
    <div class="departure-slot"><DepartureBanner /><RotationBanner /><UpdateBanner /></div>
  {/if}

  <main class="content">
    <!--
      The history stays mounted under the other tabs, and the composer under its button: what was
      typed or attached is a draft, and a visit to "Devices" or a second click on "Send" must not
      throw it away (with its staged files) without a word.
    -->
    <div class="history" class:off={tab !== "history"}>
      <div class="tools">
        <div class="search">
          <span class="search-icon"><Icon name="search" size={20} /></span>
          <input
            type="search"
            placeholder={msg.popover.search}
            aria-label={msg.popover.search}
            value={feed.query}
            oninput={(e) => feed.setQuery(e.currentTarget.value)}
            onkeydown={(e) => {
              // The keyboard "back" of Android's search: Escape closes it and empties the query.
              if (e.key === "Escape" && feed.query !== "") {
                e.preventDefault();
                feed.setQuery("");
              }
            }}
          />
        </div>
        <div class="row filters" role="group" aria-label={msg.filtersLabel}>
          {#each FILTERS as f (f)}
            <button
              class="chip"
              class:secret={f === "secrets"}
              aria-pressed={feed.filter === f}
              onclick={() => feed.setFilter(f)}
            >
              {#if f === "secrets"}<Icon name="visibility_off" size={16} />{:else if f === "archives"}<Icon name="archive" size={16} />{/if}
              {msg.filters[f]}
            </button>
          {/each}
        </div>
        {#if feed.canSend}
          <!-- Open, it folds the composer away: not the label of the composer's own "Send". -->
          <button class="send" class:primary={!composing} aria-expanded={composing} onclick={() => (composing = !composing)}>
            <Icon name={composing ? "close" : "send"} size={20} />
            {composing ? msg.common.close : msg.composer.send}
          </button>
        {/if}
      </div>
      <StatusBanner />
      {#if contacts.available && contacts.pendingCount > 0}
        <!-- A contact offered files and nothing comes in until the person says yes. It says how many, never who or what,
             and goes by itself once every request is answered. -->
        <div class="banner" role="status">
          <div class="grow">
            <strong>{msg.contacts.requestsTitle}</strong>
            <span>{plural(msg.contacts.requestsBannerText, contacts.pendingCount)}</span>
          </div>
          <button class="primary" onclick={() => go("requests")}>{msg.card.open}</button>
        </div>
      {/if}
      <section class="list scroll">
        {#if feed.canSend}
          <div class="compose" hidden={!composing}>
            <!-- Files dropped on the window go to the composer: it shows itself to say so. -->
            <Composer bind:this={composer} onfiles={() => (composing = true)} />
          </div>
        {/if}
        <JobBar />
        <FeedList wide />
      </section>
    </div>
    {#if tab === "settings"}
      <SettingsPanel />
    {:else if tab === "contacts"}
      <!-- The composer lives in the history: with none (this PC cannot send), the page of a contact has no "Send". -->
      <ContactsPanel onsend={feed.canSend ? sendTo : undefined} />
    {:else if tab === "devices"}
      <DevicesPanel />
    {:else if tab === "onboarding"}
      <OnboardingPanel ondone={() => (tab = "history")} />
    {/if}
  </main>
</div>

<style>
  .window {
    height: 100%;
    display: flex;
    flex-direction: column;
  }
  .top {
    display: flex;
    align-items: center;
    gap: var(--space-5);
    padding: var(--space-2) var(--space-4);
    border-bottom: var(--border-width) solid var(--border);
    background: var(--bg);
  }
  .brand {
    gap: var(--space-2);
  }
  .name {
    font-size: var(--fs-subtitle);
    font-weight: 600;
    letter-spacing: 0.01em;
  }
  .tabs {
    gap: var(--space-1);
  }
  .tab {
    border: 0;
    background: transparent;
    border-radius: var(--radius-full);
    padding: 0 var(--space-4);
    color: var(--muted);
  }
  .tab:hover:not(:disabled) {
    background: var(--hover);
    color: var(--text);
  }
  .tab.active {
    background: var(--brand-container);
    color: var(--brand);
  }
  .departure-slot {
    padding: var(--space-2) var(--space-4) 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  .departure-slot:empty {
    display: none;
  }
  .content {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    padding: var(--space-3) var(--space-4);
    gap: var(--space-3);
  }
  .history {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  .history.off,
  .compose[hidden] {
    display: none;
  }
  .tools {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-3);
  }
  .search {
    position: relative;
    flex: 0 1 300px;
    min-width: 200px;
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
  .send {
    margin-left: auto;
  }
  .banner {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-2) var(--space-4);
    border-radius: var(--radius-md);
    background: var(--brand-container);
    color: var(--brand);
  }
  .banner .grow {
    display: flex;
    flex-direction: column;
  }
  .list {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding-bottom: var(--space-4);
  }
  .list > :global(*) {
    flex-shrink: 0;
  }
  .compose {
    max-width: 640px;
  }
</style>