<script lang="ts">
  import { tick } from "svelte";
  import { api, type AddState, type VerificationLevel } from "./api";
  import { contacts } from "./contacts.svelte";
  import Icon from "./Icon.svelte";
  import { errorMessage, format, formatRemaining, msg } from "./i18n";
  import CodeFeedback from "./pairing/CodeFeedback.svelte";
  import QrCode from "./pairing/QrCode.svelte";

  /**
   * "Add a contact" and "Verify again": the person picks how they meet the other one (in person or on a
   * live call), shows a code or types theirs, compares the 6 digits (and, to verify a link again remotely, all
   * 20 digits of the safety code) and decides. The course is in Rust (`add_contact.rs`, with the cases of the
   * Android flow); this draws the step it is on and sends the clicks.
   *
   * The window is excluded from screen capture. Nothing here copies or shares a code, and no text of it can be
   * selected: a code is read aloud or scanned by the other device, never sent. In a remote exchange there is no
   * QR code at all. There is no scan on this PC (no camera): a code is typed or pasted. What is typed is kept
   * in this component only, never in the browser.
   */
  const view = $derived(contacts.addView);
  const s = $derived<AddState | null>(view?.state ?? null);

  // Typed here, kept nowhere else.
  let presentedName = $state("");
  let code = $state("");
  let petname = $state("");
  let compared = $state(false);
  let lastStep: string | null = null;
  let titleEl: HTMLElement | undefined = $state();

  // A step starts empty (the comparison starts with the name of the contact), and takes the focus.
  $effect(() => {
    const step = s?.step ?? null;
    if (step === lastStep) return;
    lastStep = step;
    presentedName = "";
    code = "";
    compared = false;
    petname = s?.step === "verify" ? s.petname : "";
    void tick().then(() => titleEl?.focus());
  });

  let now = $state(Date.now());
  // The countdown of the code, while it is on screen.
  $effect(() => {
    if (s?.step !== "showCode") return;
    now = Date.now();
    const t = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(t);
  });

  const remote = $derived(
    s !== null &&
      "mode" in s &&
      (s.mode === "remote" || (s.step === "verify" && s.level === "remote")),
  );

  const title = $derived.by(() => {
    if (!view?.reverify) return msg.contacts.addTitle;
    return view.targetName ? format(msg.contacts.reverifyTitle, { name: view.targetName }) : msg.contacts.verifyAgain;
  });

  const code6 = $derived(s?.step === "verify" ? s.verificationCode : "");
  /** Five groups of four digits, two to a line, as they are read aloud. */
  const fullLines = $derived.by(() => {
    if (s?.step !== "verify") return [];
    const g = s.safetyCode;
    return [g.slice(0, 2), g.slice(2, 4), g.slice(4)].filter((l) => l.length > 0).map((l) => l.join(" "));
  });

  const canConfirm = $derived(
    s?.step === "verify" && petname.trim() !== "" && (!s.fullCodeRequired || compared),
  );

  function select(level: VerificationLevel) {
    void contacts.addDo(() => api.contactsAddSelectMode(level));
  }

  function submitCode() {
    if (s?.step !== "enterCode" || s.joining || code.trim() === "") return;
    const typed = code;
    // Gone from this component as soon as it is sent.
    code = "";
    void contacts.addDo(() => api.contactsAddSubmitCode(typed));
  }

  function savePresentedName() {
    if (s?.step !== "presentedName" || s.saving || presentedName.trim() === "") return;
    void contacts.addDo(() => api.contactsAddSaveName(presentedName));
  }

  function confirm() {
    if (!canConfirm) return;
    void contacts.addDo(() => api.contactsAddConfirm(petname, compared));
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "Escape" && !e.defaultPrevented) {
      e.preventDefault();
      e.stopPropagation();
      void contacts.addBack();
    }
  }

  const stateError = $derived(
    s?.step === "failed" ? (s.otherPerson ? msg.contacts.addOtherPerson : errorMessage(s.reason)) : "",
  );
</script>

<svelte:window onkeydown={onKey} />

{#snippet banner(text: string)}
  <p class="note emphasised" role="note"><Icon name="info" size={20} />{text}</p>
{/snippet}

<section class="add" aria-labelledby="add-title">
  <header class="bar">
    <h1 id="add-title" tabindex="-1" bind:this={titleEl}>{title}</h1>
    {#if view?.step}
      <span class="muted small tnum">{format(msg.contacts.addStep, { step: view.step, total: view.totalSteps })}</span>
    {/if}
    <button class="icon" aria-label={msg.common.cancel} title={msg.common.cancel} onclick={() => void contacts.closeAdd()}>
      <Icon name="close" size={20} />
    </button>
  </header>

  <div class="step scroll">
    {#if s === null}
      <progress aria-label={msg.common.loading}></progress>
    {:else if s.step === "chooseMode"}
      <h2>{msg.contacts.addModeQuestion}</h2>
      <div class="modes" role="radiogroup" aria-label={msg.contacts.addModeQuestion}>
        {#each [{ level: "inPerson", title: msg.contacts.addModeInPerson, body: msg.contacts.addModeInPersonBody, tag: msg.contacts.addModeInPersonLevel }, { level: "remote", title: msg.contacts.addModeRemote, body: msg.contacts.addModeRemoteBody, tag: msg.contacts.addModeRemoteLevel }] as m (m.level)}
          <button
            class="mode"
            role="radio"
            aria-checked={s.selected === m.level}
            disabled={s.checking}
            onclick={() => select(m.level as VerificationLevel)}
          >
            <strong>{m.title}</strong>
            <span>{m.body}</span>
            <span class="tag small">{m.tag}</span>
          </button>
        {/each}
      </div>
      <p class="note"><Icon name="info" size={20} />{msg.contacts.addModeNote}</p>
      {#if s.checking}<progress aria-label={msg.common.loading}></progress>{/if}
      <div class="row">
        <button class="primary" disabled={s.checking} onclick={() => void contacts.addDo(() => api.contactsAddContinue())}>
          {msg.contacts.addContinue}
        </button>
      </div>
    {:else if s.step === "presentedName"}
      <h2>{msg.contacts.addNameTitle}</h2>
      <p class="muted">{msg.contacts.addNameBody}</p>
      <form
        class="field"
        onsubmit={(e) => {
          e.preventDefault();
          savePresentedName();
        }}
      >
        <label class="small" for="add-presented">{msg.contacts.addNameLabel}</label>
        <input
          id="add-presented"
          type="text"
          bind:value={presentedName}
          maxlength={64}
          autocomplete="off"
          spellcheck="false"
          aria-describedby="add-presented-hint"
        />
        <p id="add-presented-hint" class="small muted">{msg.contacts.addNameHint}</p>
        {#if s.invalid}<p class="error" role="alert">{msg.contacts.addNameInvalid}</p>{/if}
        {#if s.failure}<p class="error" role="alert">{errorMessage(s.failure)}</p>{/if}
        {#if s.saving}<progress aria-label={msg.common.loading}></progress>{/if}
        <div class="row">
          <button class="primary" type="submit" disabled={s.saving || presentedName.trim() === ""}>{msg.contacts.addContinue}</button>
        </div>
      </form>
    {:else if s.step === "liveCall"}
      {@render banner(msg.contacts.addCallBanner)}
      <h2>{msg.contacts.addCallTitle}</h2>
      <p class="muted">{msg.contacts.addCallBody}</p>
      <div class="row">
        <button class="primary" onclick={() => void contacts.addDo(() => api.contactsAddLiveCall())}>
          {msg.contacts.addCallConfirm}
        </button>
      </div>
    {:else if s.step === "chooseRole"}
      {#if s.mode === "remote"}{@render banner(msg.contacts.addCallBanner)}{/if}
      <h2>{msg.contacts.addRoleTitle}</h2>
      <p class="muted">{msg.contacts.addRoleBody}</p>
      <div class="row">
        <button class="primary" onclick={() => void contacts.addDo(() => api.contactsAddShowCode())}>{msg.contacts.addShowCode}</button>
        <button onclick={() => void contacts.addDo(() => api.contactsAddEnterCode())}>{msg.contacts.addEnterCode}</button>
      </div>
    {:else if s.step === "starting" || s.step === "connecting"}
      <p>{s.step === "starting" ? msg.contacts.addStarting : msg.contacts.addConnecting}</p>
      <progress aria-label={msg.common.loading}></progress>
      <div class="row"><button onclick={() => void contacts.addBack()}>{msg.common.cancel}</button></div>
    {:else if s.step === "showCode"}
      {#if s.mode === "remote"}{@render banner(msg.contacts.addCallBanner)}{/if}
      <h2>{msg.contacts.addShowTitle}</h2>
      <p class="muted">{s.mode === "remote" ? msg.contacts.addShowBodyRemote : msg.contacts.addShowBodyInPerson}</p>
      <div class="shown">
        <!-- Only in person: a remote exchange has no QR code at all. -->
        {#if s.qr}<QrCode qr={s.qr} label={msg.contacts.addQrDescription} />{/if}
        <div class="code-side">
          <!-- Shown, never copied: no selection, no copy, no menu. Read aloud or scanned. -->
          <span
            class="code mono"
            role="img"
            aria-label={format(msg.pairing.codeDescription, { code: s.code.replaceAll("-", " ") })}
            oncopy={(e) => e.preventDefault()}
            oncut={(e) => e.preventDefault()}
            oncontextmenu={(e) => e.preventDefault()}>{s.code}</span
          >
          {#if s.expiresAt !== null}
            <span class="muted small" aria-live="off">
              {s.expiresAt - now > 0
                ? format(msg.pairing.expiresIn, { time: formatRemaining(s.expiresAt - now) })
                : msg.pairing.expired}
            </span>
          {/if}
          <span class="muted small">{msg.contacts.addCodeSingleUse}</span>
        </div>
      </div>
      <p>{msg.contacts.addWaitingPeer}</p>
      <progress aria-label={msg.contacts.addWaitingPeer}></progress>
      <div class="row"><button onclick={() => void contacts.addBack()}>{msg.common.cancel}</button></div>
    {:else if s.step === "enterCode"}
      {#if s.mode === "remote"}{@render banner(msg.contacts.addCallBanner)}{/if}
      <h2>{msg.contacts.addEnterTitle}</h2>
      <p class="muted">{s.mode === "remote" ? msg.contacts.addEnterBodyRemote : msg.contacts.addEnterBodyTyped}</p>
      <form
        class="field"
        onsubmit={(e) => {
          e.preventDefault();
          submitCode();
        }}
      >
        <label class="small" for="add-code">{msg.contacts.addCodeLabel}</label>
        <!-- A number and two words of a fixed list: no completion, no correction, nothing a keyboard would keep. -->
        <input
          id="add-code"
          class="mono"
          type="text"
          bind:value={code}
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          disabled={s.joining}
          aria-invalid={s.invalid}
          aria-describedby="add-code-hint"
        />
        <p id="add-code-hint" class="small muted">{msg.contacts.addCodeHint}</p>
        <!-- The same help as the pairing form. A contact link is read elsewhere: not checked here. -->
        <CodeFeedback bind:code disabled={s.joining} />
        {#if s.invalid}<p class="error" role="alert">{errorMessage("error.contact_invalid_code")}</p>{/if}
        {#if s.joining}<progress aria-label={msg.common.loading}></progress>{/if}
        <div class="row">
          <button class="primary" type="submit" disabled={s.joining || code.trim() === ""}>{msg.contacts.addJoin}</button>
        </div>
      </form>
    {:else if s.step === "verify"}
      {#if remote}{@render banner(msg.contacts.addCallBannerCompare)}{/if}
      <h2>{msg.contacts.addVerifyTitle}</h2>
      {#if s.reverify}<p class="muted">{msg.contacts.addReverifyNote}</p>{/if}
      <!-- The level is the weaker of the two declarations: say so when the other person chose the live call. -->
      {#if s.level !== s.mode && s.level === "remote"}<p class="muted">{msg.contacts.addLevelLowered}</p>{/if}
      <div class="card">
        <span class="small muted">{msg.contacts.addCodeCard}</span>
        <span
          class="sas mono"
          role="img"
          aria-label={format(msg.pairing.codeDescription, { code: code6 })}
          oncopy={(e) => e.preventDefault()}
          oncut={(e) => e.preventDefault()}
          oncontextmenu={(e) => e.preventDefault()}>{code6}</span
        >
        <p class="small muted">{remote ? msg.contacts.addVerifyBodyRemote : msg.contacts.addVerifyBodyInPerson}</p>
      </div>
      {#if s.fullCodeRequired}
        <div class="card">
          <span class="small muted">{msg.contacts.addFullTitle}</span>
          <div
            class="full mono"
            role="img"
            aria-label={s.safetyCode.join(", ")}
            oncopy={(e) => e.preventDefault()}
            oncut={(e) => e.preventDefault()}
            oncontextmenu={(e) => e.preventDefault()}
          >
            {#each fullLines as line, i (i)}<div>{line}</div>{/each}
          </div>
          <p>{msg.contacts.addFullHelp}</p>
          <label class="check"><input type="checkbox" bind:checked={compared} />{msg.contacts.addFullCompared}</label>
        </div>
      {/if}
      <form
        class="field"
        onsubmit={(e) => {
          e.preventDefault();
          confirm();
        }}
      >
        <label class="small" for="add-petname">{msg.contacts.addPetnameLabel}</label>
        <input id="add-petname" type="text" bind:value={petname} maxlength={255} autocomplete="off" spellcheck="false" aria-describedby="add-petname-help" />
        <p id="add-petname-help" class="small muted">{format(msg.contacts.addPetnameHelp, { name: s.displayName })}</p>
      </form>
      <p class="note"><Icon name="info" size={20} />{msg.contacts.addRelayNote}</p>
      {#if s.reverify && remote}<p class="small muted">{msg.contacts.addReverifyHint}</p>{/if}
      {#if s.notice}<p class="error" role="alert">{errorMessage(s.notice)}</p>{/if}
      <div class="row">
        <button onclick={() => void contacts.addDo(() => api.contactsAddDifferent())}>{msg.contacts.addDifferent}</button>
        <button class="primary" disabled={!canConfirm} onclick={confirm}>{msg.contacts.addIdentical}</button>
      </div>
    {:else if s.step === "confirming"}
      <h2>{msg.contacts.addConfirmingTitle}</h2>
      <p>{msg.contacts.addConfirming}</p>
      <progress aria-label={msg.contacts.addConfirmingTitle}></progress>
      <!-- Back is ignored while the confirmation is out; Cancel (and the close button) still leave. -->
      <div class="row"><button onclick={() => void contacts.closeAdd()}>{msg.common.cancel}</button></div>
    {:else if s.step === "done"}
      {@const again = s.reverified}
      <div class="done">
        <span class="ok"><Icon name="check_circle" size={24} /></span>
        <h2>{again ? msg.contacts.addDoneTitleAgain : msg.contacts.addDoneTitle}</h2>
        <p class="muted">{format(again ? msg.contacts.addDoneBodyAgain : msg.contacts.addDoneBody, { name: s.petname })}</p>
        {#if s.level}<span class="badge">{s.level === "inPerson" ? msg.contacts.levelInPerson : msg.contacts.levelRemote}</span>{/if}
        <div class="row">
          <button class="primary" onclick={() => void contacts.finishAdd(s.peerSpaceId)}>{msg.pairing.finish}</button>
        </div>
      </div>
    {:else if s.step === "failed"}
      <h2>{msg.contacts.addFailedTitle}</h2>
      <p class="error" role="alert">{stateError}</p>
      <div class="row">
        <button class="primary" onclick={() => void contacts.addDo(() => api.contactsAddRetry())}>{msg.contacts.addTryAgain}</button>
        <button onclick={() => void contacts.closeAdd()}>{msg.common.close}</button>
      </div>
    {/if}
  </div>
</section>

<style>
  .add {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    max-width: 640px;
    width: 100%;
    margin: 0 auto;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: var(--space-3);
  }
  .bar h1 {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .bar h1:focus {
    outline: none;
  }
  .step {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding-bottom: var(--space-5);
  }
  .step > :global(*) {
    flex-shrink: 0;
  }
  p {
    margin: 0;
  }
  .row {
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .modes {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  button.mode {
    flex-direction: column;
    align-items: flex-start;
    gap: var(--space-1);
    padding: var(--space-3) var(--space-4);
    text-align: left;
    white-space: normal;
    border-radius: var(--radius-md);
    font-weight: 400;
  }
  button.mode[aria-checked="true"] {
    background: var(--brand-container);
    border-color: var(--brand);
    border-width: 2px;
  }
  .tag {
    color: var(--muted);
  }
  button.mode[aria-checked="true"] .tag {
    color: var(--brand);
  }
  .note {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3);
    border-radius: var(--radius-md);
    background: var(--surface-alt);
    color: var(--muted);
  }
  .note.emphasised {
    background: var(--brand-container);
    color: var(--brand);
    font-weight: 500;
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  .field .row {
    margin-top: var(--space-2);
  }
  .error {
    color: var(--error);
  }
  .shown {
    display: flex;
    gap: var(--space-4);
    align-items: center;
    flex-wrap: wrap;
  }
  .code-side {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  .code,
  .sas,
  .full {
    user-select: none;
    font-weight: 600;
    font-feature-settings: "tnum" 1, "calt" 0, "liga" 0;
  }
  .code {
    font-size: var(--fs-pairing-code);
    line-height: 1.2;
    letter-spacing: 0.02em;
  }
  .sas {
    font-size: var(--fs-pairing-code);
    letter-spacing: 0.08em;
  }
  .full {
    font-size: var(--fs-subtitle);
    line-height: var(--lh-subtitle);
  }
  .card {
    background: var(--surface);
    border: var(--border-width) solid var(--border);
    border-radius: var(--radius-md);
    padding: var(--space-3) var(--space-4);
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .done {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--space-3);
    text-align: center;
    padding: var(--space-5) 0;
  }
  .ok {
    color: var(--success);
  }
  .badge {
    font-size: var(--fs-caption);
    line-height: var(--lh-caption);
    background: var(--surface-alt);
    border-radius: var(--radius-full);
    padding: 2px var(--space-2);
  }
  progress {
    width: 100%;
  }
</style>
