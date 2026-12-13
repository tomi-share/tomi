<script lang="ts">
  import { api, type OfferMessage } from "./api";
  import { feed } from "./feed.svelte";
  import LinkifiedText from "./LinkifiedText.svelte";
  import SafeDocFrame, { estimateDocHeight } from "./SafeDocFrame.svelte";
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

  $effect(() => {
    const text = message.text;
    const dark = theme.dark;
    srcdoc = null;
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

  const docHeight = $derived(estimateDocHeight(message.text ?? "", DOC_MAX_HEIGHT, 48, 26, 16));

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
        <SafeDocFrame {srcdoc} height={docHeight} />
      {/if}
    {:else}
      <p class="plain selectable"><LinkifiedText text={message.text} /></p>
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
</style>
