<script lang="ts">
  import { api, type OfferMessage } from "./api";
  import { feed } from "./feed.svelte";
  import { msg } from "./i18n";
  import { linkParts } from "./linkify";
  import { theme } from "./theme.svelte";

  /**
   * The message of an offer (a request received, or an offer sent): its title, its link, then its text.
   * The text is Markdown rendered like the "Aperçu" of an item when `markdown` (sanitised in Rust, shown in a
   * sandboxed frame with no script and no network), else plain text that keeps its line breaks, with the links
   * written in it clickable. Never HTML. A link opens through Rust, which hands only http(s) to the browser.
   */
  let { message }: { message: OfferMessage } = $props();

  const DOC_MAX_HEIGHT = 420;

  let srcdoc = $state<string | null>(null);
  let docReady = $state(false);

  $effect(() => {
    const text = message.text;
    const dark = theme.dark;
    srcdoc = null;
    docReady = false;
    if (!text || !message.markdown) return;
    let stale = false;
    api
      .renderMarkdown(text, dark)
      .then((d) => {
        if (!stale) srcdoc = d;
      })
      .catch((e) => feed.fail(e));
    return () => {
      stale = true;
    };
  });

  /** A rough height for the frame: its content cannot be measured from outside. */
  const docHeight = $derived.by(() => {
    const text = message.text ?? "";
    const lines = text.split("\n").reduce((n, l) => n + Math.max(1, Math.ceil(l.length / 60)), 0);
    return Math.min(DOC_MAX_HEIGHT, Math.max(48, lines * 26 + 16));
  });

  /** A second load of the same document: the frame went elsewhere (a link followed from the keyboard). */
  let frameGen = $state(0);
  let loaded: string | null = null;
  function onDocLoad(doc: string) {
    if (docReady && loaded === doc) {
      docReady = false;
      loaded = null;
      frameGen += 1;
      return;
    }
    loaded = doc;
    docReady = true;
  }

  const plainParts = $derived(message.text && !message.markdown ? linkParts(message.text) : []);

  function open(e: MouseEvent, url: string | undefined) {
    e.preventDefault();
    e.stopPropagation();
    if (url) api.openLink(url).catch((err) => feed.fail(err));
  }
</script>

<div class="message">
  {#if message.title}<p class="title selectable">{message.title}</p>{/if}
  {#if message.url}
    <a class="url mono" href={message.url} onclick={(e) => open(e, message.url ?? undefined)}>{message.url}</a>
  {/if}
  {#if message.text}
    {#if message.markdown}
      {#if srcdoc}
        {@const doc = srcdoc}
        {#key frameGen}
          <iframe
            class="doc"
            class:ready={docReady}
            onload={() => onDocLoad(doc)}
            sandbox="allow-popups"
            title={msg.card.details}
            srcdoc={doc}
            style:height="{docHeight}px"
          ></iframe>
        {/key}
      {/if}
    {:else}
      <p class="plain selectable">{#each plainParts as part, i (i)}{#if part.url}<a
            class="link"
            href={part.url}
            onclick={(e) => open(e, part.url)}>{part.text}</a
          >{:else}{part.text}{/if}{/each}</p>
    {/if}
  {/if}
</div>

<style>
  .message {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    min-width: 0;
  }
  p {
    margin: 0;
  }
  .title {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .url {
    color: var(--brand);
    text-decoration: underline;
    overflow-wrap: anywhere;
    font-size: 13px;
  }
  .plain {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-size: var(--fs-body);
    line-height: var(--lh-body);
  }
  .link {
    color: var(--brand);
    text-decoration: underline;
    cursor: pointer;
  }
  .doc {
    width: 100%;
    border: 0;
    background: transparent;
    color-scheme: inherit;
    opacity: 0;
  }
  .doc.ready {
    opacity: 1;
  }
</style>
