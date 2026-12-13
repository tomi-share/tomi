<script lang="ts">
  import { api } from "./api";
  import { feed } from "./feed.svelte";
  import { linkParts } from "./linkify";

  /**
   * Plain text with http(s) links made clickable. Clicking never navigates the webview: the URL
   * is sent to Rust, which validates http(s) and opens it in the system browser.
   */
  let { text }: { text: string } = $props();

  const parts = $derived(linkParts(text));

  function openLink(e: MouseEvent, url: string | undefined) {
    e.preventDefault();
    // A card underneath has its own click action (open, read more).
    e.stopPropagation();
    if (url) api.openLink(url).catch((err) => feed.fail(err));
  }
</script>

{#each parts as part, i (i)}{#if part.url}<a
      class="link"
      href={part.url}
      onclick={(e) => openLink(e, part.url)}>{part.text}</a
    >{:else}{part.text}{/if}{/each}

<style>
  .link {
    color: var(--brand);
    text-decoration: underline;
    cursor: pointer;
  }
</style>
