<script lang="ts">
  import { api, type CodeCheck } from "../api";
  import { msg } from "../i18n";

  /**
   * Under a field where a pairing code is typed: what the core says about it, and the words of
   * the list that fit the letters being typed (`spec/pairing-v1.md` §4.4, Annex B).
   *
   * It only helps. It never blocks the field or the button: a partial code says nothing, and a code
   * it calls wrong is still sent if the user insists (the core has the last word). The text stays
   * in the field; nothing of it is kept here, logged or sent anywhere (both calls are local and
   * pure). `suppressed`: the text is a link or a token, which this check does not read.
   */
  let {
    code = $bindable(""),
    suppressed = false,
    disabled = false,
  }: {
    code: string;
    suppressed?: boolean;
    disabled?: boolean;
  } = $props();

  let check = $state<CodeCheck>("empty");
  let words = $state<string[]>([]);

  /** The word being typed, folded as the core folds a code: after a number, only letters, and still being typed. */
  const typing = $derived.by(() => {
    if (suppressed || code.includes("://") || !/[\p{L}\p{M}]$/u.test(code)) return "";
    const tokens = code
      .normalize("NFD")
      .replace(/\p{Mn}/gu, "")
      .toLowerCase()
      .split(/[^a-z0-9]+/)
      .filter(Boolean);
    const last = tokens[tokens.length - 1] ?? "";
    return tokens.length >= 2 && /^[a-z]{2,}$/.test(last) ? last : "";
  });

  $effect(() => {
    const text = code;
    if (suppressed || text.includes("://")) {
      check = "empty";
      return;
    }
    let current = true;
    api
      .pairingCheckCode(text)
      .then((result) => {
        if (current) check = result;
      })
      .catch(() => {
        if (current) check = "empty";
      });
    return () => {
      current = false;
    };
  });

  $effect(() => {
    const prefix = typing;
    if (prefix === "") {
      words = [];
      return;
    }
    let current = true;
    api
      .pairingSuggestWords(prefix)
      .then((list) => {
        // A word that is already complete needs no offer.
        if (current) words = list.length === 1 && list[0] === prefix ? [] : list;
      })
      .catch(() => {
        if (current) words = [];
      });
    return () => {
      current = false;
    };
  });

  const feedback = $derived.by(() => {
    switch (check) {
      case "valid":
        return { ok: true, text: msg.pairing.checkOk };
      case "invalidChannel":
        return { ok: false, text: msg.pairing.checkChannel };
      case "unknownFirstWord":
        return { ok: false, text: msg.pairing.checkFirstWord };
      case "unknownSecondWord":
        return { ok: false, text: msg.pairing.checkSecondWord };
      case "invalidFormat":
        return { ok: false, text: msg.pairing.checkFormat };
      default:
        // Nothing typed, or a code still being typed: nothing to say.
        return null;
    }
  });

  function pick(word: string) {
    // The last run of letters, accents included, becomes the whole word.
    code = code.replace(/[\p{L}\p{M}]+([^\p{L}\p{M}]*)$/u, (_, tail: string) => word + tail);
  }
</script>

<div class="feedback" role="status" aria-live="polite">
  {#if feedback}
    <span class="small" class:ok={feedback.ok} class:warn={!feedback.ok}>{feedback.text}</span>
  {/if}
</div>
{#if words.length > 0}
  <div class="words" role="group" aria-label={msg.pairing.suggestionsLabel}>
    <span class="small muted">{msg.pairing.suggestionsLabel}</span>
    {#each words as word (word)}
      <button type="button" class="word mono" {disabled} onclick={() => pick(word)}>{word}</button>
    {/each}
  </div>
{/if}

<style>
  .feedback:empty {
    display: none;
  }
  .ok {
    color: var(--success);
  }
  .warn {
    color: var(--error);
  }
  .words {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1);
  }
  .word {
    min-height: 28px;
    padding: 0 var(--space-2);
  }
</style>
