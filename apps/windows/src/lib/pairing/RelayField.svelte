<script lang="ts">
  import { msg } from "../i18n";

  /**
   * The "Relais" field shared by pairing/Create and pairing/JoinForm: shown directly when the PC
   * has no relay yet (`needsRelay`), or folded under "Autre relais" otherwise.
   */
  let {
    id,
    value = $bindable(""),
    open = $bindable(false),
    needsRelay,
    fromLink,
    disabled,
    onedit,
    onsubmit,
  }: {
    id: string;
    value: string;
    open: boolean;
    needsRelay: boolean;
    fromLink: boolean;
    disabled: boolean;
    onedit: () => void;
    onsubmit: () => void;
  } = $props();
</script>

{#snippet field()}
  <div class="field">
    <label for={id}>{msg.pairing.relayLabel}</label>
    <input
      {id}
      class="mono"
      type="text"
      bind:value
      placeholder={msg.pairing.relayPlaceholder}
      autocomplete="off"
      autocapitalize="off"
      spellcheck="false"
      {disabled}
      required={needsRelay}
      oninput={onedit}
      onkeydown={(e) => e.key === "Enter" && onsubmit()}
    />
    <span class="muted small">
      {#if fromLink}
        {msg.pairing.relayFromLink}
      {:else if needsRelay}
        {msg.pairing.relayHintRequired}
      {:else}
        {msg.pairing.relayHint}
      {/if}
    </span>
  </div>
{/snippet}

{#if needsRelay}
  {@render field()}
{:else}
  <details bind:open>
    <summary>{msg.pairing.relayOther}</summary>
    {@render field()}
  </details>
{/if}

<style>
  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    align-self: stretch;
  }
  details {
    align-self: stretch;
  }
  summary {
    cursor: pointer;
    margin-bottom: 6px;
  }
</style>
