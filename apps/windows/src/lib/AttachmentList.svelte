<script lang="ts">
  import { onDestroy } from "svelte";
  import { api, type AttachmentView, type ItemView } from "./api";
  import { fitName } from "./actions";
  import Dialog from "./Dialog.svelte";
  import { feed } from "./feed.svelte";
  import { format, formatBytes, msg, plural } from "./i18n";
  import Icon from "./Icon.svelte";
  import { removeAttachment } from "./itemActions";
  import {
    attachmentPlan,
    badgeExtension,
    canRemoveFromBatch,
    isCodeFile,
    isImage,
    rowAction,
  } from "./itemLogic";
  import Menu, { type MenuEntry } from "./Menu.svelte";

  /**
   * Attachments of a card (feed and detail), as on Android: one attachment = ONE object with ONE
   * click target (a tile, or an image frame), plus the mosaic of an image batch. Also handles
   * drag-out to Explorer and per-file batch removal menus/confirmations on the detail screen.
   */
  let {
    item,
    attachments,
    expanded = false,
    secretShown = false,
    opensExternally = false,
    emphasizeNames = false,
    readMore = false,
    gone = false,
    onopen,
  }: {
    item: ItemView;
    attachments: AttachmentView[];
    expanded?: boolean;
    secretShown?: boolean;
    opensExternally?: boolean;
    emphasizeNames?: boolean;
    readMore?: boolean;
    gone?: boolean;
    onopen: () => void;
  } = $props();

  // Drag a file out of the window (Explorer, mail...): a pressed move of a few pixels on its row.
  let dragFrom: { x: number; y: number } | null = null;
  let dragged = false;
  function clearDrag() {
    if (!dragFrom) return;
    dragFrom = null;
    window.removeEventListener("mouseup", clearDrag);
    window.removeEventListener("blur", clearDrag);
  }
  function dragDown(e: MouseEvent) {
    if (e.button !== 0) return;
    clearDrag();
    dragFrom = { x: e.clientX, y: e.clientY };
    dragged = false;
    window.addEventListener("mouseup", clearDrag, { once: true });
    window.addEventListener("blur", clearDrag, { once: true });
  }
  function dragMove(e: MouseEvent) {
    if (!dragFrom) return;
    if (e.buttons !== 1) {
      clearDrag();
      return;
    }
    if (Math.hypot(e.clientX - dragFrom.x, e.clientY - dragFrom.y) > 8) {
      clearDrag();
      dragged = true;
      void api.startDrag(item.id).catch(() => {});
    }
  }
  onDestroy(clearDrag);

  /** A click on an attachment (tile, frame, mosaic cell): its own viewer, or nothing for an inert file. */
  function onRow(act: ReturnType<typeof rowAction>, slot: number) {
    if (dragged) {
      dragged = false;
      return;
    }
    onopen();
    if (act === "openImage") feed.openImage(item.id, slot);
    else if (act === "openCodeFile") feed.openCode(item.id, slot);
  }

  /** "N autres fichiers ›" and the "+N" of a mosaic: the detail (opening it counts as opening the card). */
  function openMore() {
    onopen();
    void feed.openDetail(item.id);
  }

  function hintOf(act: ReturnType<typeof rowAction>): string {
    return act === "openImage"
      ? msg.card.viewImage
      : act === "openCodeFile"
        ? msg.card.viewCode
        : msg.card.dragOut;
  }

  // ---- removal of ONE file of a batch (the detail only; the item stays)

  /** The rows of the files get a "⋮": a batch of 2 or more, readable, already out of this PC. */
  const rowMenus = $derived(expanded && canRemoveFromBatch(item) && !gone);
  /** Slot of the file whose "partout" removal waits for its confirmation. */
  let confirmFileSlot = $state<number | null>(null);
  /** Slot of the file whose "de cet appareil" removal waits for its confirmation (it cannot be undone either). */
  let confirmLocalFileSlot = $state<number | null>(null);
  let removingFile = false;

  $effect(() => {
    if (expanded) void feed.refreshRemovalSupport();
  });

  function rowEntries(a: AttachmentView): MenuEntry[] {
    const list: MenuEntry[] = [
      { label: msg.card.fileDeleteLocal, icon: "delete", onselect: () => (confirmLocalFileSlot = a.slot) },
    ];
    if (feed.removalEverywhere) {
      list.push({
        label: msg.card.fileDeleteEverywhere,
        icon: "delete_forever",
        danger: true,
        onselect: () => (confirmFileSlot = a.slot),
      });
    }
    return list;
  }

  async function removeFile(slot: number, a: Pick<AttachmentView, "mime">, everywhere: boolean) {
    if (removingFile) return;
    removingFile = true;
    try {
      const removal = await removeAttachment(item, slot, everywhere, isImage(a));
      if (removal === "itemDeleted") {
        if (expanded) feed.closeDetail();
      } else if (removal && item.secret) {
        // What "Afficher" showed lists the old files: masked again, shown anew on request.
        feed.hideValues(item.id);
      }
    } finally {
      removingFile = false;
    }
  }

  function confirmFile() {
    const slot = confirmFileSlot;
    confirmFileSlot = null;
    if (slot === null) return;
    const a = attachments.find((f) => f.slot === slot);
    if (a) void removeFile(slot, a, true);
  }

  function confirmLocalFile() {
    const slot = confirmLocalFileSlot;
    confirmLocalFileSlot = null;
    if (slot === null) return;
    const a = attachments.find((f) => f.slot === slot);
    if (a) void removeFile(slot, a, false);
  }

  const confirmFileName = $derived(
    confirmFileSlot === null ? "" : (attachments.find((f) => f.slot === confirmFileSlot)?.name ?? ""),
  );

  const plan = $derived(attachmentPlan(attachments, expanded, !secretShown));
  const summary = $derived.by(() => {
    if (attachments.length < 2) return null;
    const allImages = attachments.every(isImage);
    return format(allImages ? msg.card.summaryImages : msg.card.summaryFiles, {
      n: attachments.length,
      size: formatBytes(attachments.reduce((n, a) => n + a.size, 0)),
    });
  });
</script>

<!-- A file name: whole (detail, wraps even without a space) or cut before its extension (feed). -->
{#snippet nameText(name: string, lines: 1 | 2, strong: boolean)}
  {#if expanded}
    <span class="nm" class:strong>{name}</span>
  {:else}
    <span class="nm" class:strong>
      <span class="sr-only">{name}</span>
      <span class="cut" style:--lines={lines} aria-hidden="true" use:fitName={{ name }}></span>
    </span>
  {/if}
{/snippet}

<!-- File tile: type badge 40x40, name, size below, action on the right (chevron: Tomi's viewer; arrow: the application). -->
{#snippet tile(a: AttachmentView, act: ReturnType<typeof rowAction>, onAlt: boolean)}
  {@const img = isImage(a)}
  {@const thumb = !onAlt && img ? a.thumbnail : null}
  {@const ext = img ? null : badgeExtension(a.name)}
  {@const tonal = act !== "none"}
  <svelte:element
    this={act === "none" ? "div" : "button"}
    class="tile"
    class:alt={onAlt}
    class:openable={tonal}
    type={act === "none" ? undefined : "button"}
    title={onAlt ? a.name : expanded ? hintOf(act) : `${a.name} — ${hintOf(act)}`}
    onmousedown={onAlt ? undefined : dragDown}
    onmousemove={onAlt ? undefined : dragMove}
    onclick={onAlt ? undefined : () => onRow(act, a.slot)}
    role={act === "none" ? undefined : "button"}
  >
    <span class="badge" class:tonal class:gen={!tonal} class:th={!!thumb} aria-hidden="true">
      {#if thumb}
        <img src={thumb} alt="" draggable="false" />
      {:else if ext}
        <span class="mono">{ext}</span>
      {:else}
        <Icon name={img ? "image" : isCodeFile(a) ? "code" : "draft"} size={20} />
      {/if}
    </span>
    <span class="tx">
      {@render nameText(a.name, 2, emphasizeNames)}
      <span class="muted small tnum sz">
        {formatBytes(a.size)}{#if !a.available} · {msg.card.fileGone}{/if}
      </span>
    </span>
    {#if tonal}
      <span class="tr"><Icon name="chevron_right" size={20} /></span>
    {:else if opensExternally}
      <span class="tr"><Icon name="open_in_new" size={20} /></span>
    {/if}
  </svelte:element>
{/snippet}

<!-- Image alone: the thumbnail and its caption in a single frame. Feed: 180 px at most; detail: whole when alone, 200 px when several. -->
{#snippet frame(a: AttachmentView, act: ReturnType<typeof rowAction>, count: number)}
  <svelte:element
    this={act === "none" ? "div" : "button"}
    class="frame"
    class:openable={act !== "none"}
    type={act === "none" ? undefined : "button"}
    title={expanded ? hintOf(act) : `${a.name} — ${hintOf(act)}`}
    onmousedown={dragDown}
    onmousemove={dragMove}
    onclick={() => onRow(act, a.slot)}
    role={act === "none" ? undefined : "button"}
  >
    <img
      class="shot"
      class:feed={!expanded}
      class:whole={expanded && count === 1}
      class:multi={expanded && count > 1}
      src={a.thumbnail}
      alt=""
      draggable="false"
    />
    <span class="cap">
      {@render nameText(a.name, 1, emphasizeNames)}
      <span class="muted small tnum sz">
        {formatBytes(a.size)}{#if !a.available} · {msg.card.fileGone}{/if}
      </span>
      {#if act !== "none"}<span class="tr"><Icon name="chevron_right" size={20} /></span>{/if}
    </span>
  </svelte:element>
{/snippet}

<!-- Images only (2 or more): 2 square cells, or a large one (2/3) and two small ones; "+N" on the last, which opens the detail. -->
{#snippet mosaic(shownCount: number, more: number)}
  <div class="mosaic" class:two={shownCount === 2}>
    {#each attachments.slice(0, shownCount) as a, i (`${i}:${a.name}`)}
      {@const plus = i === shownCount - 1 && more > 0}
      {@const act = rowAction(a, false)}
      <svelte:element
        this={plus || act !== "none" ? "button" : "div"}
        class="cell"
        class:openable={plus || act !== "none"}
        type={plus || act !== "none" ? "button" : undefined}
        title={plus ? plural(msg.card.moreFiles, more) : `${a.name} — ${hintOf(act)}`}
        aria-label={plus ? plural(msg.card.moreFiles, more) : a.name}
        onmousedown={plus ? undefined : dragDown}
        onmousemove={plus ? undefined : dragMove}
        onclick={plus ? openMore : () => onRow(act, a.slot)}
        role={plus || act !== "none" ? "button" : undefined}
      >
        <img src={a.thumbnail} alt="" draggable="false" />
        {#if plus}<span class="plus" aria-hidden="true">+{more}</span>{/if}
      </svelte:element>
    {/each}
  </div>
{/snippet}

<!-- One file of the list: a frame (image with a thumbnail) or a tile. -->
{#snippet oneFile(e: { index: number; look: "frame" | "tile" })}
  {@const a = attachments[e.index]}
  {@const act = rowAction(a, secretShown)}
  {#if e.look === "frame"}
    {@render frame(a, act, attachments.length)}
  {:else}
    {@render tile(a, act, secretShown)}
  {/if}
{/snippet}

<div class="files">
  {#if plan.kind === "mosaic"}
    {@render mosaic(plan.shown, plan.more)}
    {#if summary}<div class="muted small">{summary}</div>{/if}
  {:else}
    {#if expanded && summary}<div class="group muted small">{summary}</div>{/if}
    {#each plan.entries as e (`${attachments[e.index].slot}:${attachments[e.index].name}`)}
      {#if rowMenus}
        <div class="frow" class:top={e.look === "frame"}>
          <div class="fgrow">{@render oneFile(e)}</div>
          <Menu entries={rowEntries(attachments[e.index])} label={msg.card.fileActions} />
        </div>
      {:else}
        {@render oneFile(e)}
      {/if}
    {/each}
    {#if plan.more > 0}
      {#if readMore}
        <div class="muted small">{plural(msg.card.moreFilesCaption, plan.more)}</div>
      {:else}
        <div class="more">
          <button class="ghost" type="button" onclick={openMore}>
            {plural(msg.card.moreFiles, plan.more)}
            <Icon name="chevron_right" size={20} />
          </button>
        </div>
      {/if}
    {/if}
  {/if}
</div>

{#if confirmLocalFileSlot !== null}
  <Dialog
    plain
    title={msg.card.deleteLocalTitle}
    message={msg.card.deleteLocalMessage}
    confirmLabel={msg.card.fileDeleteLocal}
    onconfirm={confirmLocalFile}
    oncancel={() => (confirmLocalFileSlot = null)}
  />
{/if}

{#if confirmFileSlot !== null}
  <Dialog
    plain
    title={msg.card.fileDeleteTitle}
    message={item.secret
      ? msg.card.fileDeleteSecretMessage
      : format(msg.card.fileDeleteMessage, { name: confirmFileName })}
    confirmLabel={msg.card.fileDeleteEverywhere}
    onconfirm={confirmFile}
    oncancel={() => (confirmFileSlot = null)}
  />
{/if}

<style>
  .files {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  /* A file with its "⋮" next to it (the detail of a batch): the menu is a sibling, a button never holds a button. */
  .frow {
    display: flex;
    align-items: center;
    gap: var(--space-1);
  }
  .frow.top {
    align-items: flex-start;
  }
  .fgrow {
    flex: 1;
    min-width: 0;
  }
  .group {
    padding-top: var(--space-1);
    font-weight: 500;
  }
  /* Tile: 56 px at least, surface-alt (surface inside the block of a revealed hidden item), radius 8, padding 8. */
  .tile,
  .frame {
    display: flex;
    justify-content: flex-start;
    width: 100%;
    min-height: 0;
    padding: 0;
    text-align: left;
    white-space: normal;
    font-weight: 400;
    color: var(--text);
    background-color: var(--surface-alt);
    border: 0;
    border-radius: var(--radius-md);
  }
  .tile {
    flex-direction: row;
    align-items: center;
    gap: var(--space-3);
    min-height: 56px;
    padding: var(--space-2);
  }
  .tile.alt {
    background-color: var(--surface);
  }
  .frame {
    flex-direction: column;
    align-items: stretch;
    overflow: hidden;
  }
  /* Only what does something reacts to the pointer (the global button:hover would repaint the background). */
  .tile.openable,
  .frame.openable {
    cursor: pointer;
  }
  .tile.openable:hover,
  .frame.openable:hover {
    background-color: var(--surface-alt);
    background-image: linear-gradient(var(--hover), var(--hover));
  }
  .tile.alt.openable:hover {
    background-color: var(--surface);
  }
  .tile.openable:active,
  .frame.openable:active {
    background-color: var(--surface-alt);
    background-image: linear-gradient(var(--pressed), var(--pressed));
  }
  /* Type badge 40 x 40, radius 4: tonal (brand) when the file opens in Tomi, neutral otherwise. */
  .badge {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 40px;
    height: 40px;
    overflow: hidden;
    border-radius: var(--radius-sm);
    font-size: var(--fs-caption);
    line-height: var(--lh-caption);
    font-weight: 600;
    letter-spacing: 0.04em;
  }
  .badge .mono {
    font-size: var(--fs-caption);
    line-height: var(--lh-caption);
  }
  .badge.gen {
    background: var(--surface);
    color: var(--text);
    box-shadow: inset 0 0 0 var(--border-width) var(--border);
  }
  .tile.alt .badge.gen {
    background: var(--surface-alt);
  }
  .badge.tonal {
    background: var(--brand-container);
    color: var(--brand);
  }
  .badge.th img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .tx {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  /* Name: Inter 14/20 medium (semi-bold when unread without title). Feed: 2 lines (1 under an image), cut before the extension. */
  .nm {
    display: block;
    min-width: 0;
    font-size: var(--fs-label);
    line-height: var(--lh-label);
    font-weight: 500;
    overflow-wrap: anywhere;
  }
  .nm.strong {
    font-weight: 600;
  }
  .cut {
    display: block;
    max-height: calc(var(--lh-label) * var(--lines));
    overflow: hidden;
    overflow-wrap: anywhere;
  }
  .sz {
    white-space: nowrap;
  }
  .tr {
    flex: none;
    display: inline-flex;
    margin-right: var(--space-1);
    color: var(--muted);
  }
  /* Image: the thumbnail and its caption in one frame. */
  .shot {
    display: block;
    width: 100%;
    object-fit: cover;
    background: var(--surface-alt);
  }
  .shot.feed {
    max-height: 180px;
  }
  .shot.multi {
    max-height: 200px;
  }
  .shot.whole {
    height: auto;
    object-fit: contain;
  }
  .cap {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-height: 40px;
    padding: var(--space-2) var(--space-2) var(--space-2) var(--space-3);
  }
  .cap .nm {
    flex: 1;
  }
  /* Mosaic: a large cell on the left (2/3) and two small ones; two images: two square cells. "+N" on a dark veil. */
  .mosaic {
    display: grid;
    grid-template-columns: 2fr 1fr;
    grid-template-rows: 1fr 1fr;
    gap: 4px;
    aspect-ratio: 5 / 3;
    max-height: 240px;
    border-radius: var(--radius-md);
    overflow: hidden;
  }
  .mosaic.two {
    grid-template-columns: 1fr 1fr;
    grid-template-rows: 1fr;
    aspect-ratio: 2.2 / 1;
  }
  .mosaic:not(.two) .cell:first-child {
    grid-row: 1 / span 2;
  }
  .cell {
    position: relative;
    display: block;
    min-width: 0;
    min-height: 0;
    padding: 0;
    border: 0;
    border-radius: 0;
    background: var(--surface-alt);
    overflow: hidden;
  }
  .cell img {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .cell.openable {
    cursor: pointer;
  }
  .cell.openable:hover img {
    opacity: 0.88;
  }
  .plus {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    /* viewer-chip of the charter (black at 55 %), as the image viewer. */
    background: rgba(0, 0, 0, 0.55);
    color: #ffffff;
    font-size: var(--fs-title);
    line-height: var(--lh-title);
    font-weight: 600;
  }
  .more {
    display: flex;
    justify-content: flex-end;
  }
  .more button {
    color: var(--brand);
    padding-right: var(--space-1);
  }
</style>
