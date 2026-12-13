<script lang="ts" module>
  /** A rough height for a sandboxed document whose content cannot be measured from outside. */
  export function estimateDocHeight(
    text: string,
    maxHeight: number,
    minHeight: number,
    lineHeight: number,
    padding: number,
  ): number {
    const lines = text.split("\n").reduce((n, l) => n + Math.max(1, Math.ceil(l.length / 60)), 0);
    return Math.min(maxHeight, Math.max(minHeight, lines * lineHeight + padding));
  }
</script>

<script lang="ts">
  import { msg } from "./i18n";

  /**
   * Sandboxed iframe for Rust-sanitised HTML/Markdown previews: no script, no network, hidden until
   * loaded (no white flash of about:blank), and rebuilt if a second `load` occurs for the same
   * document (a link followed from the keyboard navigating the frame).
   */
  let {
    srcdoc,
    height,
    title = msg.card.details,
  }: { srcdoc: string; height: number; title?: string } = $props();

  let docReady = $state(false);
  let frameGen = $state(0);
  let loadedDoc: string | null = null;

  $effect(() => {
    if (srcdoc !== loadedDoc) {
      docReady = false;
      loadedDoc = null;
    }
  });

  function onDocLoad(doc: string) {
    if (docReady && loadedDoc === doc) {
      docReady = false;
      loadedDoc = null;
      frameGen += 1;
      return;
    }
    loadedDoc = doc;
    docReady = true;
  }
</script>

{#key frameGen}
  <iframe
    class="doc"
    class:ready={docReady}
    onload={() => onDocLoad(srcdoc)}
    sandbox="allow-popups"
    {title}
    {srcdoc}
    style:height="{height}px"
  ></iframe>
{/key}

<style>
  .doc {
    width: 100%;
    border: 0;
    background: transparent;
    /* Same scheme as the page (inherited, so `dark` in dark mode) and as the document inside
       (`wrap_document`): when the two differ, Chromium paints the frame with an opaque canvas,
       and a fresh frame first shows its white about:blank. */
    color-scheme: inherit;
    opacity: 0;
  }
  .doc.ready {
    opacity: 1;
  }
</style>
