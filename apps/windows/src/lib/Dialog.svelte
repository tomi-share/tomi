<script lang="ts">
  import { onMount, tick, type Snippet } from "svelte";
  import { msg } from "./i18n";
  import Modal from "./Modal.svelte";

  /**
   * A confirmation (Android's AlertDialog): a title, a sentence, a destructive action and "Annuler".
   * Modal: the focus stays inside, Escape cancels (and does not close the popover), and the
   * focus starts on "Annuler" so that Enter never confirms a deletion by accident.
   *
   * The irreversible departure dialogs add what they need: more content (`details` is read with
   * the sentence, `children` holds the controls), a confirm button that stays disabled
   * (`confirmDisabled`: the 2 s anti-tap, the checkbox), a `busy` state in which nothing can close
   * the dialog (the focus then stays on the dialog itself, and comes back to "Annuler" when the
   * attempt fails), an "Annuler" that stays available during a long attempt (`cancellable`), a
   * sentence for screen readers (`announce`), an `error` line, and an inert window behind
   * (`inertBackground`, for a dialog drawn outside the main tree).
   */
  let {
    title,
    message,
    confirmLabel,
    neutral = false,
    plain = false,
    onconfirm,
    secondaryLabel,
    onsecondary,
    oncancel,
    confirmDisabled = false,
    busy = false,
    busyLabel,
    cancellable = false,
    oncancelbusy,
    announce = null,
    inertBackground = false,
    error = null,
    details,
    children,
  }: {
    title: string;
    message: string;
    confirmLabel: string;
    /** The confirm button is a plain action (a confirmation), not a destructive one drawn in red. */
    neutral?: boolean;
    /** "Annuler" and the second choice use the text colour (black in the light theme), not the brand colour. */
    plain?: boolean;
    onconfirm: () => void;
    /** A second choice, before the confirm button (the lesser one): drawn in the brand colour, not in red (as on Android). */
    secondaryLabel?: string;
    onsecondary?: () => void;
    oncancel: () => void;
    confirmDisabled?: boolean;
    busy?: boolean;
    busyLabel?: string;
    /** "Annuler" stays enabled while `busy`; it calls `oncancelbusy`. */
    cancellable?: boolean;
    oncancelbusy?: () => void;
    /** Said once to screen readers (a polite live region), e.g. when the button gets armed. */
    announce?: string | null;
    inertBackground?: boolean;
    error?: string | null;
    details?: Snippet;
    children?: Snippet;
  } = $props();

  let dialog: HTMLElement | undefined = $state();
  let cancelButton: HTMLButtonElement | undefined = $state();
  const uid = $props.id();
  let wasBusy = false;

  onMount(() => {
    cancelButton?.focus();
  });

  // A disabled button cannot hold the focus: while an attempt runs with nothing to press, the
  // dialog itself keeps it (a screen reader reads the status); when it fails the focus returns
  // to "Annuler", so the keyboard is never left on the page behind.
  $effect(() => {
    const nowBusy = busy;
    const canCancel = cancellable;
    void tick().then(() => {
      if (nowBusy && !canCancel) dialog?.focus();
      else if (nowBusy) cancelButton?.focus();
      else if (wasBusy) cancelButton?.focus();
      wasBusy = nowBusy;
    });
  });

  /** The button: during an attempt, it cancels the attempt (when the dialog allows it). */
  function cancelButtonClick() {
    if (busy) {
      if (cancellable) oncancelbusy?.();
    } else {
      oncancel();
    }
  }
</script>

<Modal
  bind:dialog
  role="alertdialog"
  ariaLabelledby="dlg-title-{uid}"
  ariaDescribedby={details ? `dlg-msg-${uid} dlg-details-${uid}` : `dlg-msg-${uid}`}
  ariaBusy={busy}
  {inertBackground}
  canClose={!busy}
  onclose={oncancel}
>
  <h2 id="dlg-title-{uid}">{title}</h2>
  <p id="dlg-msg-{uid}">{message}</p>
  {#if details}<div id="dlg-details-{uid}" class="details">{@render details()}</div>{/if}
  {@render children?.()}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if busy && busyLabel}<p class="busy" role="status">{busyLabel}</p>
    <progress aria-label={busyLabel}></progress>{/if}
  <!-- Always mounted: a live region that appears together with its text is often not read.
       Only its text changes (e.g. when the confirm button gets armed). -->
  <p class="sr-only" role="status" aria-live="polite">{announce ?? ""}</p>
  <div class="actions">
    <button
      bind:this={cancelButton}
      class="ghost accent"
      class:plain
      type="button"
      disabled={busy && !cancellable}
      onclick={cancelButtonClick}
    >
      {msg.common.cancel}
    </button>
    {#if secondaryLabel && onsecondary}
      <button class="ghost accent" class:plain type="button" disabled={busy} onclick={onsecondary}>
        {secondaryLabel}
      </button>
    {/if}
    <button class={neutral ? "ghost accent" : "ghost danger"} type="button" disabled={busy || confirmDisabled} onclick={onconfirm}>
      {confirmLabel}
    </button>
  </div>
</Modal>

<style>
  .details {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  p {
    margin: 0;
    color: var(--muted);
  }
  p.error {
    color: var(--error);
  }
  p.busy {
    color: var(--text);
  }
  /* "Annuler", the lesser choice and a plain confirmation: in the brand colour (Android's TextButton),
     not red (red is for what cannot be undone). */
  .actions .accent {
    color: var(--brand);
  }
  .actions .accent.plain {
    color: var(--text);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
    margin-top: var(--space-2);
  }
</style>
