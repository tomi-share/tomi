<script lang="ts" module>
  import type { RenderedItem } from "./api";

  const RENDER_CACHE_MAX = 64;
  const renderCache = new Map<string, RenderedItem>();

  function getCachedRender(key: string): RenderedItem | undefined {
    const hit = renderCache.get(key);
    if (hit !== undefined) {
      renderCache.delete(key);
      renderCache.set(key, hit);
    }
    return hit;
  }

  function setCachedRender(key: string, value: RenderedItem): void {
    if (renderCache.has(key)) {
      renderCache.delete(key);
    } else if (renderCache.size >= RENDER_CACHE_MAX) {
      const oldest = renderCache.keys().next().value;
      if (oldest !== undefined) renderCache.delete(oldest);
    }
    renderCache.set(key, value);
  }

  /** Drops every cached rendering (called when leaving or erasing the space). */
  export function clearRenderCache(): void {
    renderCache.clear();
  }
</script>

<script lang="ts">
  import { observeResize } from "./actions";
  import { api, type ItemView } from "./api";
  import { feed } from "./feed.svelte";
  import { msg } from "./i18n";
  import LinkifiedText from "./LinkifiedText.svelte";
  import SafeDocFrame, { estimateDocHeight } from "./SafeDocFrame.svelte";
  import { theme } from "./theme.svelte";

  /**
   * The text of an item that is not hidden, in two modes like Android: "Aperçu" (styled) and
   * "Markdown" (the literal source, only offered when the item has a Markdown representation).
   * HTML is never shown as source, and it is sanitised in Rust before it gets here (it is shown
   * in a sandboxed iframe with no script and no network).
   *
   * `oncut` tells the card whether the body is cut by the card limits, so that it can offer
   * "Lire la suite".
   */
  let {
    item,
    expanded = false,
    oncut,
  }: { item: ItemView; expanded?: boolean; oncut?: (cut: boolean) => void } = $props();

  /** Lines the card shows of a plain text or of the Markdown source before cutting. */
  const PLAIN_LINES = 4;
  const SOURCE_LINES = 8;
  const CARD_DOC_HEIGHT = 220;
  const DETAIL_DOC_HEIGHT = 520;

  let rendered = $state<RenderedItem | null>(null);
  let box: HTMLElement | undefined = $state();

  /** A card of a plain text needs no round trip: the preview is the text. */
  const needsRender = $derived(expanded || item.hasMarkdown || item.rich);
  const modes = $derived(rendered?.modes ?? []);

  // Reads the rendering again when the item, the chosen mode or the theme (document colours) changes.
  // Memoised on the id: a refresh of the feed hands over a new object for the same item, and
  // the document must not be built again (nor flash) for that.
  const itemId = $derived(item.id);
  const isSecret = $derived(item.secret);

  $effect(() => {
    const id = itemId;
    const secret = isSecret;
    const mode = feed.preferredMode ?? undefined;
    const dark = theme.dark;
    if (!needsRender) {
      rendered = null;
      return;
    }
    // Golden rule 3: never cache secrets.
    const cacheKey = secret ? null : `${id}\0${mode ?? ""}\0${dark ? 1 : 0}`;
    if (cacheKey !== null) {
      const hit = getCachedRender(cacheKey);
      if (hit) {
        rendered = hit;
        return;
      }
    }
    let stale = false;
    api
      .renderItem(id, mode, dark)
      .then((r) => {
        if (cacheKey !== null) setCachedRender(cacheKey, r);
        if (!stale) rendered = r;
      })
      .catch((e) => feed.fail(e));
    return () => {
      stale = true;
    };
  });

  const docHeight = $derived(
    estimateDocHeight(item.preview ?? "", expanded ? DETAIL_DOC_HEIGHT : CARD_DOC_HEIGHT, 64, 30, 24),
  );
  const docCut = $derived(!expanded && (item.previewTruncated || docHeight >= CARD_DOC_HEIGHT));

  // Plain text and Markdown source are clamped by CSS: the DOM says whether something was cut.
  function measure() {
    if (!oncut) return;
    if (rendered?.rendered.kind === "document") return oncut(docCut);
    if (expanded) return oncut(false);
    oncut(!!box && (box.scrollHeight > box.clientHeight + 1 || item.previewTruncated));
  }

  $effect(() => {
    void rendered;
    void item.preview;
    void docCut;
    measure();
  });

  // Keep one resize subscription bound only to `box` and `!expanded`.
  $effect(() => {
    if (!box || expanded) return;
    return observeResize(box, measure);
  });

  const shownMode = $derived(rendered?.mode ?? "preview");
  const plainText = $derived(
    rendered?.rendered.kind === "plain" ? rendered.rendered.text : (item.preview ?? ""),
  );
</script>

<div class="rich">
  {#if modes.length > 1}
    <div class="modes" role="group" aria-label={msg.renderModesLabel}>
      {#each modes as m (m)}
        <button
          class="seg"
          type="button"
          aria-pressed={shownMode === m}
          onclick={(e) => {
            e.stopPropagation();
            void feed.chooseMode(m);
          }}>{msg.renderModes[m]}</button
        >
      {/each}
    </div>
  {/if}

  {#if rendered?.rendered.kind === "document"}
    <SafeDocFrame srcdoc={rendered.rendered.srcdoc} height={docHeight} />
  {:else if rendered?.rendered.kind === "plain" && shownMode === "source"}
    <pre
      bind:this={box}
      class="source mono selectable"
      class:clamped={!expanded}
      style:--lines={SOURCE_LINES}>{rendered.rendered.text}</pre>
  {:else}
    <div
      bind:this={box}
      class="plain selectable"
      class:clamped={!expanded}
      style:--lines={PLAIN_LINES}><LinkifiedText text={plainText} /></div>
  {/if}
</div>

<style>
  .rich {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    min-width: 0;
  }
  /* Segmented control: two joined buttons. */
  .modes {
    display: inline-flex;
    align-self: stretch;
  }
  .seg {
    flex: 1;
    border-radius: 0;
    min-height: 32px;
    font-weight: 500;
  }
  .seg:first-child {
    border-radius: var(--radius-full) 0 0 var(--radius-full);
  }
  .seg:last-child {
    border-radius: 0 var(--radius-full) var(--radius-full) 0;
    margin-left: -1px;
  }
  .seg[aria-pressed="true"] {
    background: var(--brand-container);
    color: var(--brand);
    border-color: var(--brand);
    z-index: 1;
  }
  .plain,
  .source {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-size: var(--fs-body);
    line-height: var(--lh-body);
  }
  .source {
    font-size: 13px;
    line-height: 19px;
    background: var(--surface-alt);
    border-radius: var(--radius-sm);
    padding: var(--space-2) var(--space-3);
  }
  .clamped {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: var(--lines);
    line-clamp: var(--lines);
    overflow: hidden;
  }
</style>
