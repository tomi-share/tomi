<script lang="ts">
  import Icon from "./Icon.svelte";

  /** Rounded search input with a leading magnifying-glass icon (shared by History, Contacts, RecipientPicker). */
  let {
    value,
    placeholder,
    ariaLabel = placeholder,
    ariaControls,
    ariaActivedescendant,
    autocomplete,
    input = $bindable<HTMLInputElement | undefined>(undefined),
    oninput,
    onkeydown,
  }: {
    value: string;
    placeholder: string;
    ariaLabel?: string;
    ariaControls?: string;
    ariaActivedescendant?: string;
    autocomplete?: "off" | "on";
    input?: HTMLInputElement | undefined;
    oninput: (value: string) => void;
    onkeydown?: (e: KeyboardEvent) => void;
  } = $props();
</script>

<div class="search">
  <span class="search-icon"><Icon name="search" size={20} /></span>
  <input
    bind:this={input}
    type="search"
    {value}
    {placeholder}
    aria-label={ariaLabel}
    aria-controls={ariaControls}
    aria-activedescendant={ariaActivedescendant}
    {autocomplete}
    oninput={(e) => oninput(e.currentTarget.value)}
    {onkeydown}
  />
</div>

<style>
  .search {
    position: relative;
    width: 100%;
  }
  .search-icon {
    position: absolute;
    left: var(--space-2);
    top: 50%;
    transform: translateY(-50%);
    display: inline-flex;
    color: var(--muted);
    pointer-events: none;
  }
  .search input {
    padding-left: 36px;
    border-radius: var(--radius-full);
  }
</style>
