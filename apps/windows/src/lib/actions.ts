// Small Svelte actions shared by the cards and the viewers.
// A single module-level ResizeObserver and IntersectionObserver are shared across all cards so
// scrolling or resizing a large feed does not maintain dozens of native observer instances.

import { fitFileName } from "./itemLogic";

type ResizeHandler = (entry: ResizeObserverEntry) => void;
const resizeHandlers = new WeakMap<Element, Set<ResizeHandler>>();
let sharedRO: ResizeObserver | null = null;

function getResizeObserver(): ResizeObserver {
  return (sharedRO ??= new ResizeObserver((entries) => {
    for (const entry of entries) {
      const set = resizeHandlers.get(entry.target);
      if (!set) continue;
      for (const fn of set) fn(entry);
    }
  }));
}

/** Observes resizes on `node` using the shared ResizeObserver. Returns an unsubscribe function. */
export function observeResize(node: Element, handler: ResizeHandler): () => void {
  let set = resizeHandlers.get(node);
  if (!set) {
    set = new Set();
    resizeHandlers.set(node, set);
    getResizeObserver().observe(node);
  }
  set.add(handler);
  return () => {
    const current = resizeHandlers.get(node);
    if (!current) return;
    current.delete(handler);
    if (current.size === 0) {
      resizeHandlers.delete(node);
      sharedRO?.unobserve(node);
    }
  };
}

/** Share of a card that must be on screen to count as seen (or of the window, for a tall card). */
const SEEN_SHARE = 0.6;
/** How long a card must stay on screen before it counts as read: a quick scroll past reads nothing. */
export const SEEN_DWELL_MS = 1_500;
const SEEN_THRESHOLDS = [0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1];

type SeenHandler = (entry: IntersectionObserverEntry) => void;
const seenHandlers = new WeakMap<Element, SeenHandler>();
let sharedIO: IntersectionObserver | null = null;

function getSeenObserver(): IntersectionObserver {
  return (sharedIO ??= new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        seenHandlers.get(entry.target)?.(entry);
      }
    },
    { threshold: SEEN_THRESHOLDS },
  ));
}

/**
 * Tells whether the content of a node is cut by its CSS limits (a line clamp or a max height):
 * the card then offers "Lire la suite". Measured again when the node is resized; idle when
 * `enabled` is false (e.g. on the detail screen where nothing is clamped).
 */
export function cutWatch(
  node: HTMLElement,
  opts: { enabled: boolean; report: (cut: boolean) => void },
) {
  let enabled = false;
  let report = opts.report;
  let stopResize: (() => void) | undefined;

  const check = () => report(node.scrollHeight > node.clientHeight + 1);

  const setEnabled = (next: boolean) => {
    if (next === enabled) return;
    enabled = next;
    if (enabled) {
      stopResize = observeResize(node, check);
      check();
    } else {
      stopResize?.();
      stopResize = undefined;
      report(false);
    }
  };

  setEnabled(opts.enabled);
  return {
    update(next: { enabled: boolean; report: (cut: boolean) => void }) {
      report = next.report;
      setEnabled(next.enabled);
    },
    destroy() {
      stopResize?.();
      stopResize = undefined;
      if (enabled) report(false);
    },
  };
}

/**
 * Cell of a masonry grid (`grid-auto-rows: 1px` + `grid-auto-flow: row dense`): the cell spans as many
 * 1 px rows as its own height, so a short card lets the next one come up under it instead of waiting
 * for the tallest card of its row. The cell must size to its content (`align-self: start`), and any
 * gap below it is its own bottom padding (the border box is measured). Inactive when `enabled` is
 * false (e.g. single-column popover).
 */
export function masonryCell(node: HTMLElement, enabled = true) {
  let active = false;
  let stopResize: (() => void) | undefined;

  const apply = (height: number) => {
    node.style.gridRowEnd = `span ${Math.max(1, Math.ceil(height))}`;
  };

  const setEnabled = (next: boolean) => {
    if (next === active) return;
    active = next;
    if (active) {
      stopResize = observeResize(node, (entry) => {
        const box = entry.borderBoxSize?.[0];
        apply(box ? box.blockSize : node.offsetHeight);
      });
      apply(node.offsetHeight);
    } else {
      stopResize?.();
      stopResize = undefined;
      node.style.gridRowEnd = "";
    }
  };

  setEnabled(enabled);
  return {
    update(next: boolean) {
      setEnabled(next);
    },
    destroy() {
      stopResize?.();
      stopResize = undefined;
    },
  };
}

export interface SeenWatchOptions {
  enabled: boolean;
  wanted: () => boolean;
  ready: () => boolean;
  onseen: () => void;
}

/**
 * Reads a card by looking at it: `onseen` is called once the card has stayed on screen (at least
 * 60 % of it, or of the window when it is taller) for `SEEN_DWELL_MS` while `ready()` holds (the
 * window is visible, focused and nothing covers it). While the window is not attended the card is
 * looked at again later, so that it is read as soon as the user comes back. Only observes the DOM
 * while `enabled` is true.
 */
export function seenWatch(node: HTMLElement, opts: SeenWatchOptions) {
  let current = opts;
  let observing = false;
  let visible = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const stopTimer = () => {
    clearTimeout(timer);
    timer = undefined;
  };

  const arm = () => {
    if (timer !== undefined || !visible) return;
    timer = setTimeout(() => {
      timer = undefined;
      if (!visible || !current.wanted()) return;
      if (current.ready()) current.onseen();
      else arm();
    }, SEEN_DWELL_MS);
  };

  const onEntry: SeenHandler = (e) => {
    const view = e.rootBounds?.height ?? window.innerHeight;
    visible =
      e.isIntersecting &&
      (e.intersectionRatio >= SEEN_SHARE || e.intersectionRect.height >= view * SEEN_SHARE);
    if (visible) arm();
    else stopTimer();
  };

  const setEnabled = (next: boolean) => {
    if (next === observing) return;
    observing = next;
    if (observing) {
      seenHandlers.set(node, onEntry);
      getSeenObserver().observe(node);
    } else {
      stopTimer();
      visible = false;
      seenHandlers.delete(node);
      sharedIO?.unobserve(node);
    }
  };

  setEnabled(opts.enabled);
  return {
    update(next: SeenWatchOptions) {
      current = next;
      setEnabled(next.enabled);
    },
    destroy() {
      setEnabled(false);
    },
  };
}

/** Moves the focus into a node when it appears (a viewer or a screen that opens on top). */
export function focusOnMount(node: HTMLElement) {
  node.focus();
}

/**
 * Writes a file name into a node, cut BEFORE its extension so that it fits the node's CSS height
 * limit (`max-height` of N lines, `overflow: hidden`): "Courrier banque fonds de rési….pdf". The
 * name is measured where it is drawn (`itemLogic.fitFileName` searches, the DOM answers), again
 * when the width of the node changes or the fonts arrive.
 */
export function fitName(node: HTMLElement, opts: { name: string }) {
  let name = opts.name;
  let width = node.clientWidth;
  let destroyed = false;
  const fits = (text: string) => {
    node.textContent = text;
    return node.scrollHeight <= node.clientHeight + 1;
  };
  const run = () => {
    if (destroyed) return;
    node.textContent = fitFileName(name, fits);
  };
  // Deferred to the next frame: rewriting the text inside the observer callback would raise
  // "ResizeObserver loop completed with undelivered notifications".
  let frame = 0;
  const stopResize = observeResize(node, () => {
    // Only a change of width: writing the text changes the height, never the width.
    if (node.clientWidth === width) return;
    width = node.clientWidth;
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(run);
  });
  run();
  void document.fonts?.ready.then(() => {
    if (!destroyed) run();
  });
  return {
    update(next: { name: string }) {
      if (next.name === name) return;
      name = next.name;
      run();
    },
    destroy() {
      destroyed = true;
      cancelAnimationFrame(frame);
      stopResize();
    },
  };
}
