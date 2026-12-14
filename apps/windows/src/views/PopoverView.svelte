<script lang="ts">
  import { onMount, tick } from "svelte";
  import { api, events } from "../lib/api";
  import Composer from "../lib/Composer.svelte";
  import DepartureBanner from "../lib/DepartureBanner.svelte";
  import FeedList from "../lib/FeedList.svelte";
  import FilterChips from "../lib/FilterChips.svelte";
  import Icon from "../lib/Icon.svelte";
  import JobBar from "../lib/JobBar.svelte";
  import Logo from "../lib/Logo.svelte";
  import RotationBanner from "../lib/RotationBanner.svelte";
  import UpdateBanner from "../lib/UpdateBanner.svelte";
  import StatusBanner from "../lib/StatusBanner.svelte";
  import { focusOnMount } from "../lib/actions";
  import { feed } from "../lib/feed.svelte";
  import { msg, plural } from "../lib/i18n";

  let composer: Composer | undefined = $state();
  let pinned = $state(false);
  let searching = $state(false);
  /** "Sent to contacts" is unfolded. Not remembered: the popover shows it folded each time it comes up. */
  let sentOpen = $state(false);

  async function togglePin() {
    pinned = !pinned;
    await feed.run(() => api.setPinned(pinned));
  }

  /**
   * How many requests wait for an answer: a COUNT and nothing else. What a request holds (who asks, the names
   * of the files) is content, for the big window only: this opens it.
   */
  let pending = $state(0);
  async function loadPending() {
    try {
      pending = await api.contactsPendingCount();
    } catch {
      pending = 0;
    }
  }

  async function consumePrefill() {
    // Without a composer (this PC cannot send) the prefill stays where it is.
    if (!composer) return;
    try {
      const p = await api.takePrefill();
      if (p) composer?.applyPrefill(p);
    } catch (e) {
      feed.fail(e);
    }
  }

  onMount(() => {
    let gone = false;
    const cleanups: Array<() => void> = [];
    void (async () => {
      const settled = await Promise.all([
        feed.start(),
        events.popoverShown(async () => {
          // Folded again, unless a dialog of one of its cards is open (a pinned popover coming back).
          if (!feed.hasOverlay) sentOpen = false;
          // Fetch what waits on the relay; the feed follows through the events.
          void api.syncNow().catch(() => {});
          await Promise.all([loadPending(), feed.refresh()]);
          await tick();
          composer?.focus();
          await consumePrefill();
        }),
        events.prefillAvailable(() => void consumePrefill()),
        events.spaceChanged(() => void loadPending()),
      ]);
      if (gone) {
        settled.forEach((u) => u());
        return;
      }
      cleanups.push(...settled);
      await Promise.all([consumePrefill(), loadPending()]);
    })();

    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !pinned && !e.defaultPrevented && !feed.hasOverlay) void api.hidePopover();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      gone = true;
      cleanups.forEach((u) => u());
      cleanups.length = 0;
      window.removeEventListener("keydown", onKey);
    };
  });
</script>

<main class="popover">
  <header class="row top">
    <Logo />
    <strong class="grow name">{msg.appName}</strong>
    <button
      class="ghost icon"
      class:on={searching}
      title={msg.popover.search}
      aria-label={msg.popover.search}
      aria-pressed={searching}
      onclick={() => {
        if (searching) feed.setQuery("");
        searching = !searching;
      }}
    >
      <Icon name="search" size={20} />
    </button>
    <button
      class="ghost icon"
      class:on={pinned}
      title={pinned ? msg.popover.unpin : msg.popover.pin}
      aria-label={pinned ? msg.popover.unpin : msg.popover.pin}
      aria-pressed={pinned}
      onclick={togglePin}
    >
      <Icon name={pinned ? "push_pin_fill1" : "push_pin"} size={20} />
    </button>
    <button class="ghost icon" title={msg.popover.history} aria-label={msg.popover.history} onclick={() => api.openWindow("history")}>
      <Icon name="open_in_new" size={20} />
    </button>
    <button class="ghost icon" title={msg.popover.settings} aria-label={msg.popover.settings} onclick={() => api.openWindow("settings")}>
      <Icon name="tune" size={20} />
    </button>
  </header>

  <div class="body scroll">
    <StatusBanner link />
    <DepartureBanner />
    <RotationBanner link />
    <UpdateBanner />
    {#if pending > 0}
      <button class="pending" onclick={() => api.openWindow("requests")}>
        {plural(msg.contacts.requestsBannerText, pending)}
      </button>
    {/if}
    {#if feed.canSend}
      <Composer bind:this={composer} />
    {/if}
    <JobBar />

    {#if searching}
      <input
        use:focusOnMount
        type="search"
        placeholder={msg.popover.search}
        aria-label={msg.popover.search}
        value={feed.query}
        oninput={(e) => feed.setQuery(e.currentTarget.value)}
        onkeydown={(e) => {
          // Escape closes the search and empties the query; the popover itself stays.
          if (e.key === "Escape") {
            e.preventDefault();
            feed.setQuery("");
            searching = false;
          }
        }}
      />
    {/if}

    <FilterChips compact />

    <section class="list">
      <FeedList foldSent bind:sentOpen />
    </section>
  </div>
</main>

<style>
  /* A count of the requests that wait: nothing of who asks or what. */
  .pending {
    justify-content: flex-start;
    background: var(--brand-container);
    border-color: var(--brand-container);
    color: var(--brand);
    font-weight: 500;
  }
  .popover {
    height: 100%;
    display: flex;
    flex-direction: column;
    background: var(--bg);
  }
  .top {
    padding: var(--space-2) var(--space-2) var(--space-1) var(--space-4);
    gap: var(--space-1);
  }
  .name {
    margin-left: var(--space-1);
    font-size: var(--fs-subtitle);
  }
  .body {
    flex: 1;
    min-height: 0;
    padding: var(--space-1) var(--space-3) var(--space-3);
    overflow-x: hidden;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  .body > :global(*),
  .list > :global(*) {
    flex-shrink: 0;
  }
  .list {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
</style>