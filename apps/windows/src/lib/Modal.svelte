<script lang="ts">
  import { onMount, tick, type Snippet } from "svelte";
  import { feed } from "./feed.svelte";

  /**
   * Shared modal scrim + dialog container: manages `feed.overlays` (and optional `feed.backdrops`),
   * saves and restores focus on unmount, traps Tab inside the dialog, and handles Escape / backdrop
   * clicks when `canClose` is true.
   */
  const FOCUSABLE =
    'button:not(:disabled), input:not(:disabled), a[href], select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])';

  let {
    role = "dialog",
    ariaLabel,
    ariaLabelledby,
    ariaDescribedby,
    ariaBusy = false,
    inertBackground = false,
    canClose = true,
    maxWidth = "360px",
    compact = false,
    scroll = true,
    onclose,
    dialog = $bindable<HTMLElement | undefined>(undefined),
    children,
  }: {
    role?: "dialog" | "alertdialog";
    ariaLabel?: string;
    ariaLabelledby?: string;
    ariaDescribedby?: string;
    ariaBusy?: boolean;
    inertBackground?: boolean;
    canClose?: boolean;
    maxWidth?: string;
    compact?: boolean;
    scroll?: boolean;
    onclose: () => void;
    dialog?: HTMLElement | undefined;
    children: Snippet;
  } = $props();

  onMount(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    feed.overlays += 1;
    if (inertBackground) feed.backdrops += 1;
    return () => {
      feed.overlays -= 1;
      if (inertBackground) feed.backdrops -= 1;
      // The background is still inert at this very moment (the page applies it on the next
      // tick): focusing now would be refused, and the keyboard would be left on <body>.
      void tick().then(() => previous?.focus());
    };
  });

  function close() {
    if (canClose) onclose();
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close();
    } else if (e.key === "Tab" && dialog) {
      const focusable = Array.from(dialog.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
        (el) => el.tabIndex >= 0,
      );
      if (focusable.length === 0) {
        // Nothing to press: the focus stays on the dialog, not on the window behind.
        e.preventDefault();
        dialog.focus();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (e.shiftKey && (document.activeElement === first || document.activeElement === dialog)) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && document.activeElement === last) {
        e.preventDefault();
        first.focus();
      }
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<div class="scrim" role="presentation" onclick={close} onkeydown={onKey}>
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
  <div
    bind:this={dialog}
    class="dialog"
    class:compact
    class:no-scroll={!scroll}
    style:--modal-width={maxWidth}
    {role}
    aria-modal="true"
    aria-label={ariaLabel}
    aria-labelledby={ariaLabelledby}
    aria-describedby={ariaDescribedby}
    aria-busy={ariaBusy || undefined}
    tabindex="-1"
    onclick={(e) => e.stopPropagation()}
  >
    {@render children()}
  </div>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 40;
    display: grid;
    place-items: center;
    padding: var(--space-4);
    background: color-mix(in srgb, var(--bg) 55%, transparent);
    backdrop-filter: blur(1px);
  }
  .dialog {
    width: min(var(--modal-width, 360px), 100%);
    max-height: 100%;
    overflow-y: auto;
    padding: var(--space-5);
    background: var(--surface);
    border: var(--border-width) solid var(--border);
    border-radius: var(--radius-lg);
    box-shadow: 0 8px 32px color-mix(in srgb, var(--text) 24%, transparent);
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  .dialog.compact {
    padding: var(--space-4);
  }
  .dialog.no-scroll {
    overflow: hidden;
  }
  .dialog:focus {
    outline: none;
  }
</style>
