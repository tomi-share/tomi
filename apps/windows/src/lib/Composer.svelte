<script lang="ts">
  import { onMount } from "svelte";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import {
    api,
    events,
    listenAll,
    type AllExpiryRules,
    type Attachment,
    type DraftInput,
    type ExpiryChoice,
    type FormShape,
    type PrefillPayload,
    type RecipientHint,
    type RecipientState,
    type Rejection,
    type SourceFormat,
  } from "./api";
  import { feed } from "./feed.svelte";
  import Icon from "./Icon.svelte";
  import ConfirmHiddenSend from "./ConfirmHiddenSend.svelte";
  import RecipientPicker from "./RecipientPicker.svelte";
  import { errorMessage, format, formatBytes, msg } from "./i18n";

  /** Files are being dropped on the window: a composer that is folded away shows itself. */
  let { onfiles = undefined }: { onfiles?: () => void } = $props();

  let text = $state("");
  let title = $state("");
  let url = $state("");
  /** Hidden ("masqué"): the text is the value to hide; the title is hidden with it. */
  let secret = $state(false);
  /** Shows what is typed in a hidden item (it is masked by default). */
  let showTyped = $state(false);
  let attachments = $state<Attachment[]>([]);
  let expiry = $state<ExpiryChoice>("never");
  let rules = $state<AllExpiryRules | null>(null);
  /** Rich flavour of the pasted text, kept while the text is untouched. */
  let rich = $state<{ plain: string; html: string | null; format: SourceFormat | null } | null>(null);
  let notes = $state<string[]>([]);
  let dropping = $state(false);
  /** A text pasted here was marked by the copying program as not to be kept (a password manager, a secret copied from Tomi). */
  let sensitiveText = $state(false);
  /** The pasted files of such a copy that are still in the draft (their staged paths). */
  let sensitivePaths = $state<string[]>([]);
  /**
   * "Hide content" was ticked by such a paste: it cannot be unticked until the field is emptied and those files are
   * removed (Android and Apple `secretLocked`).
   */
  const secretLocked = $derived(sensitiveText || sensitivePaths.length > 0);
  /** Why a paste ticked "Hide content", said under the field: the copying program marked it, or it looks like a password. */
  let secretHint = $state<"none" | "sensitive" | "heuristic">("none");
  let sending = $state(false);
  let area: HTMLTextAreaElement | undefined = $state();

  /** The other devices the item goes to ("Vers Pixel, Tablette"). */
  let targets = $state<string[]>([]);

  async function loadTargets() {
    try {
      const all = await api.devices();
      targets = all.filter((d) => !d.thisDevice && d.state === "verified").map((d) => d.name);
    } catch {
      targets = [];
    }
  }

  // ---- the recipient (the rules are in Rust, `recipient.rs`: what my devices get, with the same size limit; hidden content
  // goes hidden, after a confirmation that names the contact and Windows Hello, which Rust asks)

  /** The contact the draft goes to (its space id); `null` is the person's own devices. Never kept from one draft to the next. */
  let recipient = $state<string | null>(null);
  /** What Rust says of the recipient control for this form: whether it is there, who is chosen, what the form may do. */
  let rstate = $state<RecipientState | null>(null);
  let pickerOpen = $state(false);
  /** The hidden draft waits for "Send this hidden content to ...?": the contact it would go to. */
  let confirming = $state<{ peer: string; name: string } | null>(null);
  let recipientRow: HTMLElement | undefined = $state();
  let pickerPanel: HTMLElement | undefined = $state();
  let recipientSeq = 0;

  // A click anywhere else folds the picker away, like a menu.
  $effect(() => {
    if (!pickerOpen) return;
    const away = (e: PointerEvent) => {
      const at = e.target as Node;
      if (!pickerPanel?.contains(at) && !recipientRow?.contains(at)) pickerOpen = false;
    };
    window.addEventListener("pointerdown", away, true);
    return () => window.removeEventListener("pointerdown", away, true);
  });

  /** A title, a text or a link. */
  const hasText = $derived(title.trim() !== "" || text.trim() !== "" || url.trim() !== "");
  const hasFiles = $derived(attachments.length > 0);
  const form = $derived<FormShape>({
    hasText,
    hasFiles,
    secret,
  });
  const rrules = $derived(rstate?.rules ?? null);
  /** A contact is chosen. */
  const toContact = $derived(recipient !== null);
  const chosenName = $derived(rstate?.chosen?.petname ?? "");

  async function refreshRecipient(peer: string | null, shape: FormShape): Promise<void> {
    const mine = ++recipientSeq;
    try {
      const s = await api.recipientState(peer, shape);
      if (mine !== recipientSeq) return; // a newer look is in flight
      rstate = s;
      if (s.gone) {
        // The contact cannot receive any more (removed, blocked, suspended): back to My devices, said once.
        recipient = null;
        pickerOpen = false;
        confirming = null;
        feed.say(msg.contacts.recipientGone, "info", 6000);
      }
    } catch {
      // Not paired, store unavailable...: the control stays as it was.
    }
  }

  // Every change of the form or of the choice is read again by Rust.
  $effect(() => {
    void refreshRecipient(recipient, form);
  });

  function pickRecipient(peer: string | null): void {
    recipient = peer;
    pickerOpen = false;
    // The choice made, the keys go back to the text.
    area?.focus();
  }

  function hintText(h: RecipientHint): string | null {
    switch (h) {
      case "approval":
        return format(msg.contacts.recipientHintApproval, { name: chosenName });
      case "hiddenNotSupported":
        return errorMessage("error.contact_hidden_not_supported");
      case "none":
        return null;
    }
  }

  const attachBytes = $derived(attachments.reduce((n, a) => n + a.size, 0));
  /** A hidden item with files has no "Après lecture" (the first read would erase the files). */
  const kindRules = $derived(
    rules ? (secret ? (hasFiles ? rules.secretWithFiles : rules.secret) : rules.normal) : null,
  );
  const noReadOnce = $derived(secret && hasFiles);
  /**
   * "Après lecture" was chosen and a file was added to the hidden item. The choice is KEPT (never
   * silently switched to "Jamais", which would make a read-once secret last forever): the send is
   * blocked and the message is highlighted until the user picks another duration or removes the
   * files. `build_draft` refuses the combination too.
   */
  const readOnceWithFiles = $derived(noReadOnce && expiry === "afterFirstRead");
  /** What the select offers; the conflicting choice stays visible so the user sees what blocks. */
  const options = $derived(
    toContact && rrules
      ? // For a contact: no "Après lecture", and what is chosen is a suggestion.
        rrules.expiryOptions
      : readOnceWithFiles
        ? ["afterFirstRead" as ExpiryChoice, ...(kindRules?.options ?? [])]
        : (kindRules?.options ?? []),
  );
  const canSend = $derived(
    !sending &&
      (toContact
        ? (rrules?.canSend ?? false)
        : !readOnceWithFiles && (text.trim() !== "" || url.trim() !== "" || hasFiles)),
  );

  // A choice that is not offered for this kind of content falls back to its default, except the
  // read-once-with-files conflict above, which the user resolves. For a contact, a choice it cannot
  // have ("Après lecture") drops to "Jamais".
  $effect(() => {
    if (toContact && rrules) {
      if (!rrules.expiryOptions.includes(expiry)) expiry = "never";
    } else if (kindRules && !readOnceWithFiles && !kindRules.options.includes(expiry)) {
      expiry = kindRules.default;
    }
  });

  onMount(() => {
    api.expiryRules().then((r) => {
      rules = r;
      expiry = r.normal.default;
    });
    void loadTargets();
    // What is typed in a hidden item is shown only while the window is in use: leaving it (blur,
    // popover hidden) puts the mask back, like `feed.hideAllValues()` does for the feed.
    const hideTyped = () => (showTyped = false);
    const onVisibility = () => {
      if (document.hidden) hideTyped();
    };
    window.addEventListener("blur", hideTyped);
    document.addEventListener("visibilitychange", onVisibility);
    const stop = listenAll([
      events.spaceChanged(() => void loadTargets()),
      // A contact added, removed, blocked or suspended: the control follows.
      events.contactsChanged(() => void refreshRecipient(recipient, form)),
      // Files dropped on the window (the webview gives real paths).
      getCurrentWebview().onDragDropEvent((e) => {
        const p = e.payload;
        if (p.type === "enter") {
          dropping = true;
          onfiles?.();
        } else if (p.type === "leave") dropping = false;
        else if (p.type === "drop") {
          dropping = false;
          onfiles?.();
          void addPaths(p.paths);
        }
      }),
      // A lock or a sleep does not always move the focus: the mask goes back on its own event.
      events.sessionLocked(hideTyped),
    ]);
    return () => {
      stop();
      window.removeEventListener("blur", hideTyped);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  });

  export function focus(): void {
    area?.focus();
  }

  /**
   * "Send" on a contact's page: the contact is chosen as if it had been picked in the control, and a draft in
   * progress is kept as it is, hidden or not (only the recipient changes; Rust checks the contact again,
   * `recipient.rs`, and the control says when it cannot read hidden content). Nothing is sent.
   */
  export function chooseContact(peer: string): void {
    pickRecipient(peer);
    focus();
  }

  /** Content from a tomi-share:// link or "Envoyer vers": fills the form, sends nothing. */
  export function applyPrefill(p: PrefillPayload): void {
    if (p.error) {
      feed.say(errorMessage(p.error), "error");
      return;
    }
    // Never overwrite what the user already typed: a received link or title only fills
    // an empty field.
    let kept = false;
    if (p.url) {
      if (url.trim() === "") url = p.url;
      else kept = true;
    }
    if (p.title) {
      if (title.trim() === "") title = p.title;
      else kept = true;
    }
    if (kept) feed.say(msg.composer.prefillKept);
    if (p.text) text = text ? `${text}\n${p.text}` : p.text;
    if (p.files.length) attachments = [...attachments, ...p.files];
    if (p.rejected.length) notes = p.rejected.map(rejectionNote);
    if (p.truncated) feed.say(msg.truncatedPrefill);
    focus();
  }

  function rejectionNote(r: Rejection): string {
    return format(msg.rejected[r.reason], { name: r.name });
  }

  function reset(): void {
    text = title = url = "";
    secret = false;
    showTyped = false;
    attachments = [];
    rich = null;
    notes = [];
    sensitiveText = false;
    sensitivePaths = [];
    secretHint = "none";
    // A new draft starts on My devices, whoever the last one went to.
    recipient = null;
    pickerOpen = false;
    if (rules) expiry = rules.normal.default;
  }

  async function addPaths(paths: string[]): Promise<void> {
    try {
      const r = await api.describeFiles(paths, attachBytes, attachments.length);
      attachments = [...attachments, ...r.accepted];
      notes = r.rejected.map(rejectionNote);
    } catch (e) {
      feed.fail(e);
    }
  }

  async function pick(): Promise<void> {
    try {
      const r = await api.pickFiles(attachBytes, attachments.length);
      attachments = [...attachments, ...r.accepted];
      notes = r.rejected.map(rejectionNote);
    } catch (e) {
      feed.fail(e);
    }
  }

  /**
   * Pasted files (a screenshot, a document copied from a vault). When the copying program marked them as not to be kept,
   * the draft is hidden and stays so while one of them is in it, like for a text.
   */
  async function stageFiles(files: File[]): Promise<void> {
    // Asked before anything is awaited, while the clipboard still holds what is being pasted.
    const sensitive = await api.clipboardSensitive().catch(() => false);
    const maxFileBytes = await api.maxFileBytes();
    const rejected: string[] = [];
    for (const f of files) {
      if (f.size > maxFileBytes) {
        const max = Math.floor(maxFileBytes / 1048576);
        rejected.push(format(msg.rejected.tooLarge, { name: f.name || "image", max }));
        continue;
      }
      try {
        const name = f.name || (f.type === "image/png" ? "capture.png" : "fichier");
        const a = await api.stageBlob(name, new Uint8Array(await f.arrayBuffer()));
        attachments = [...attachments, a];
        if (sensitive && a.path) {
          sensitivePaths = [...sensitivePaths, a.path];
          hideByPaste("sensitive");
        }
      } catch (e) {
        feed.fail(e);
      }
    }
    notes = rejected;
  }

  function onPaste(e: ClipboardEvent): void {
    const cd = e.clipboardData;
    if (!cd) return;
    const files = Array.from(cd.files);
    const plain = cd.getData("text/plain");
    // Cells of a spreadsheet, a slide, a note: the clipboard carries the text AND a picture of
    // it. The text is what was copied; the picture alone (a screenshot) has no text beside it.
    const pictureOfText = plain !== "" && files.every((f) => f.type.startsWith("image/"));
    if (files.length && !pictureOfText) {
      e.preventDefault();
      void stageFiles(files);
      return;
    }
    if (!plain) return;
    e.preventDefault();
    const start = area?.selectionStart ?? text.length;
    const end = area?.selectionEnd ?? text.length;
    void pastedText(plain, cd.getData("text/html") || null, start, end);
  }

  async function pastedText(plain: string, html: string | null, start: number, end: number) {
    // Asked before anything is awaited, while the clipboard still holds what is being pasted. Only the formats the
    // copying program added are looked at, never the content (the webview already gave it).
    const sensitiveCheck = api.clipboardSensitive().catch(() => false);
    let d;
    try {
      d = await api.detectContent(plain, html);
    } catch {
      d = null;
    }
    const sensitive = await sensitiveCheck;
    const wasEmpty = text.trim() === "" && url === "";
    // Before anything else: a sensitive copy is hidden whatever it holds, a link included.
    if (sensitive) {
      sensitiveText = true;
      hideByPaste("sensitive");
    }
    // A link becomes a link item, except in a hidden item where it is just the value.
    if (!secret && d?.kind === "link" && d.url && wasEmpty) {
      url = d.url;
      title = d.title ?? "";
      return;
    }
    if (area) {
      // Through the field itself, so that the caret ends after what was pasted (assigning the
      // whole text sends it to the end, and the next keystrokes with it).
      area.setRangeText(plain, Math.min(start, area.value.length), Math.min(end, area.value.length), "end");
      text = area.value;
    } else {
      text = text.slice(0, start) + plain + text.slice(end);
    }
    if (!secret && wasEmpty && d && (d.kind === "richText" || (d.sourceFormat && d.sourceFormat !== "plain"))) {
      rich = { plain, html, format: d.sourceFormat };
    }
    // A suggestion: "Hide content" is ticked and stays editable (Android and Apple `onPasted`).
    if (!secret && d?.looksLikeSecret) hideByPaste("heuristic");
  }

  /**
   * A paste ticked "Hide content" by itself ("sensitive": the copying program marked it, and the box is locked;
   * "heuristic": it looks like a password). A contact already chosen stays: the content goes to them hidden, and only
   * once the person confirmed it.
   */
  function hideByPaste(why: "sensitive" | "heuristic"): void {
    setSecret(true);
    secretHint = why;
  }

  /**
   * The field was emptied: what a paste decided (the lock of a sensitive copy, the "looks like a password" hint) is taken
   * back. Not a choice of the person: "Hide content" ticked by hand survives an erased typo, or the value typed again
   * would be shown and sent in clear (Android and Apple `onTextChange`).
   */
  function onTextInput(value: string): void {
    if (rich && rich.plain.trim() !== value.trim()) rich = null;
    if (value === "" && (secretLocked || secretHint !== "none")) {
      sensitiveText = false;
      // Still locked by a sensitive file: nothing changes.
      setSecret(false);
    }
  }

  /**
   * Hides the item. The choice of expiry is kept when it is still offered (as on Android);
   * turning a hidden item back into a plain one drops "Après lecture" to "Jamais".
   * A box locked by a sensitive paste cannot be unticked.
   */
  function setSecret(on: boolean): void {
    if (secretLocked && !on) return;
    secret = on;
    secretHint = "none";
    showTyped = false;
    if (on) rich = null;
    if (rules) {
      const next = on ? rules.secret : rules.normal;
      if (!next.options.includes(expiry)) expiry = next.default;
    }
  }

  async function removeAttachment(i: number): Promise<void> {
    const [a] = attachments.splice(i, 1);
    if (a?.path && sensitivePaths.includes(a.path)) {
      sensitivePaths = sensitivePaths.filter((p) => p !== a.path);
      // The last thing a paste hid is gone and nothing else is in the draft: back to a plain one. Anything left stays hidden.
      if (!hasText && attachments.length === 0) setSecret(false);
    }
    if (a?.path) await api.discardStaged(a.path).catch(() => {});
  }

  /**
   * Offers the draft to a contact (who accepts first): the same undo window as any send, and the same draft as for
   * my devices (title, text, link, files). Rust applies the rules again (never HTML, the limits of a contact) and, for a
   * hidden draft, asks Windows Hello each time; what is looked at here is only that the contact can still receive, so
   * that nothing is sent to a recipient the person no longer sees. A hidden draft comes here only once confirmed.
   */
  async function sendToContact(peer: string): Promise<void> {
    sending = true;
    try {
      const fresh = await api.recipientState(peer, form);
      rstate = fresh;
      if (fresh.gone) {
        recipient = null;
        pickerOpen = false;
        feed.say(msg.contacts.recipientGone, "error", 6000);
        return;
      }
      if (!fresh.rules.canSend) return;
      await api.sendToContact(peer, await buildInput());
      reset();
    } catch (e) {
      feed.fail(e);
    } finally {
      sending = false;
    }
  }

  /** What the form holds, as the draft Rust checks: a text that is only a link becomes the link. */
  async function buildInput(): Promise<DraftInput> {
    let linkUrl = url.trim() || null;
    let linkTitle = title.trim() || null;
    let plain = text;
    let htmlFlavour: string | null = null;
    let sourceFormat: SourceFormat | null = null;

    if (plain.trim() && !secret) {
      const same = rich !== null && rich.plain.trim() === plain.trim();
      const d = await api.detectContent(plain, same ? rich!.html : null).catch(() => null);
      if (!linkUrl && d?.kind === "link" && d.url) {
        linkUrl = d.url;
        linkTitle = linkTitle ?? d.title;
        plain = "";
      } else {
        htmlFlavour = same ? rich!.html : null;
        sourceFormat = same ? (rich!.format ?? d?.sourceFormat ?? null) : (d?.sourceFormat ?? null);
      }
    }

    return {
      title: linkTitle,
      url: linkUrl,
      text: plain.trim()
        ? {
            plain,
            html: htmlFlavour,
            markdown: sourceFormat === "markdown" ? plain : null,
          }
        : null,
      attachments,
      secret,
      expiry,
      sourceFormat,
    };
  }

  async function send(): Promise<void> {
    if (!canSend) return;
    if (recipient !== null) {
      if (!secret) return sendToContact(recipient);
      confirming = { peer: recipient, name: chosenName };
      return;
    }
    sending = true;
    try {
      await api.sendDraft(await buildInput());
      reset();
    } catch (e) {
      feed.fail(e);
    } finally {
      sending = false;
    }
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      void send();
    }
  }
</script>

<section class="composer" class:dropping aria-label={msg.composer.label}>
  {#if dropping}<div class="drop">{msg.composer.drop}</div>{/if}

  <textarea
    bind:this={area}
    bind:value={text}
    class:masked={secret && !showTyped}
    class:secret
    rows="3"
    placeholder={secret ? msg.composer.placeholderSecret : msg.composer.placeholder}
    aria-label={msg.composer.label}
    autocomplete="off"
    spellcheck={secret ? false : undefined}
    onpaste={onPaste}
    onkeydown={onKey}
    oninput={(e) => onTextInput(e.currentTarget.value)}
  ></textarea>

  {#if secretHint !== "none"}
    <div class="hint row" role="status">
      <Icon name="visibility_off" size={20} />
      <span class="grow">{secretHint === "sensitive" ? msg.composer.hiddenSensitive : msg.composer.hiddenLooksSecret}</span>
    </div>
  {/if}

  {#if url || secret}
    <div class="row">
      <input
        type="text"
        bind:value={title}
        placeholder={secret ? msg.composer.titleSecret : msg.composer.title}
        aria-label={secret ? msg.composer.titleSecret : msg.composer.title}
        maxlength="300"
        autocomplete="off"
        spellcheck={secret ? false : undefined}
      />
      {#if secret}
        <button class="ghost" onclick={() => (showTyped = !showTyped)} aria-pressed={showTyped}>
          <Icon name={showTyped ? "visibility_off" : "visibility"} size={20} />
          {showTyped ? msg.composer.hideInput : msg.composer.showInput}
        </button>
      {/if}
    </div>
  {/if}
  {#if url}
    <div class="row">
      <input
        type="text"
        class="mono"
        bind:value={url}
        placeholder={msg.composer.url}
        aria-label={msg.composer.url}
        autocomplete="off"
        spellcheck={secret ? false : undefined}
      />
      <button class="ghost icon" onclick={() => (url = "")} aria-label={msg.composer.removeField}>
        <Icon name="close" size={20} />
      </button>
    </div>
  {/if}

  {#if attachments.length}
    <ul class="chips">
      {#each attachments as a, i (`${i}:${a.name}`)}
        <li class="file row">
          {#if a.thumbnail}<img src={a.thumbnail} alt="" />{:else}<Icon name="draft" size={16} />{/if}
          <span class="grow nm">{a.name}</span>
          <span class="muted small tnum">{formatBytes(a.size)}</span>
          <button
            class="ghost icon"
            onclick={() => removeAttachment(i)}
            aria-label={format(msg.composer.removeFile, { name: a.name })}
          >
            <Icon name="close" size={20} />
          </button>
        </li>
      {/each}
    </ul>
  {/if}

  {#each notes as n, i (i)}
    <div class="note small" role="alert">{n}</div>
  {/each}

  {#if rstate?.showSection}
    <!-- Who it goes to: My devices, or a contact who accepts first. -->
    <div class="row recipient" bind:this={recipientRow}>
      <span class="muted small">{msg.contacts.recipientLabel}</span>
      <button
        type="button"
        class="chip pick"
        class:active={toContact}
        aria-haspopup="listbox"
        aria-expanded={pickerOpen}
        onclick={() => (pickerOpen = !pickerOpen)}
      >
        <span class="who">{toContact ? chosenName : msg.contacts.recipientMyDevices}</span>
        <Icon name="expand_more" size={16} />
      </button>
      <!-- Which devices "My devices" means, next to the choice it explains. -->
      {#if !toContact && targets.length > 0}
        <span class="grow muted small ellipsis" title={targets.join(", ")}>{targets.join(", ")}</span>
      {/if}
    </div>
    {#if pickerOpen}
      <div class="picker-panel" bind:this={pickerPanel}>
        <RecipientPicker
          myDevices
          hidden={secret}
          selected={recipient}
          onpick={pickRecipient}
          onclose={() => (pickerOpen = false)}
        />
      </div>
    {/if}
    {#if rrules}
      {@const hint = hintText(rrules.hint)}
      {#if hint}<div class="small muted" role="status">{hint}</div>{/if}
    {/if}
  {/if}

  <div class="row bar">
    <label class="switch row">
      <input
        type="checkbox"
        checked={secret}
        disabled={secretLocked}
        onchange={(e) => setSecret(e.currentTarget.checked)}
      />
      <span>
        {msg.composer.secret}
        <span class="muted small block">{secret ? msg.composer.secretHint : msg.composer.secretOff}</span>
      </span>
    </label>
  </div>

  <div class="row bar">
    <button class="ghost icon" onclick={pick} title={msg.composer.addFiles} aria-label={msg.composer.addFiles}>
      <Icon name="attach_file" size={20} />
    </button>
    <span class="grow"></span>
    <label class="row small" title={msg.composer.expires}>
      <span class="muted">{msg.composer.expires}</span>
      <select bind:value={expiry} aria-label={msg.composer.expires} aria-invalid={readOnceWithFiles}>
        {#each options as o (o)}
          <option value={o}>{msg.expiry[o]}</option>
        {/each}
      </select>
    </label>
    <button class="primary" disabled={!canSend} onclick={send}>
      <Icon name="send" size={20} />
      {msg.composer.send}
    </button>
  </div>
  {#if toContact && rrules?.expiryIsSuggestion}
    <div class="muted small">{format(msg.contacts.recipientExpiryHint, { name: chosenName })}</div>
  {/if}
  {#if expiry === "afterFirstRead" && !readOnceWithFiles}
    <div class="muted small">{msg.composer.afterReadHint}</div>
  {/if}
  {#if readOnceWithFiles}
    <div class="note small" role="alert">{msg.composer.afterReadNoFiles}</div>
  {:else if noReadOnce}
    <div class="muted small">{msg.composer.afterReadNoFiles}</div>
  {/if}
  {#if toContact}
    <div class="muted small">{format(msg.contacts.recipientToContact, { name: chosenName })}</div>
  {:else if targets.length > 0 && !rstate?.showSection}
    <!-- With the recipient control on screen, the devices are named next to it. -->
    <div class="muted small">{format(msg.composer.to, { devices: targets.join(", ") })}</div>
  {/if}
</section>

{#if confirming}
  {@const to = confirming}
  <ConfirmHiddenSend
    name={to.name}
    onconfirm={() => {
      confirming = null;
      void sendToContact(to.peer);
    }}
    oncancel={() => (confirming = null)}
  />
{/if}

<style>
  .composer {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
    background: var(--surface);
    border: var(--border-width) solid var(--border);
    border-radius: var(--radius-md);
  }
  .composer.dropping {
    border-color: var(--brand);
    border-style: dashed;
  }
  .drop {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    background: color-mix(in srgb, var(--brand) 14%, var(--surface));
    border-radius: var(--radius-md);
    font-weight: 600;
    z-index: 2;
  }
  textarea {
    min-height: 76px;
  }
  /* The value of a hidden item is masked while it is typed (Chromium-based WebView2). */
  textarea.masked {
    -webkit-text-security: disc;
  }
  textarea.secret {
    font-family: var(--font-mono);
    font-feature-settings: "zero" 1;
    background: var(--secret-container);
  }
  .hint {
    background: var(--notice-bg);
    padding: var(--space-1) var(--space-2);
    border-radius: var(--radius-md);
    color: var(--text);
  }
  .note {
    color: var(--error);
  }
  .chips {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  .file {
    background: var(--surface-alt);
    border-radius: var(--radius-sm);
    padding: 0 var(--space-1) 0 var(--space-2);
    color: var(--muted);
  }
  /* The whole name, in the proportional font like the tiles of the cards: it wraps, it is never cut. */
  .file .nm {
    min-width: 0;
    padding: var(--space-1) 0;
    color: var(--text);
    font-size: var(--fs-label);
    line-height: var(--lh-label);
    font-weight: 500;
    overflow-wrap: anywhere;
  }
  .file img {
    width: 24px;
    height: 24px;
    object-fit: cover;
    border-radius: var(--radius-sm);
  }
  .file button {
    min-height: 32px;
    width: 32px;
  }
  .recipient {
    gap: var(--space-2);
  }
  .recipient .pick {
    max-width: 100%;
    min-width: 0;
  }
  .recipient .who {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* A list that belongs to the chip above it: same surface as the composer, outlined, no grey slab. */
  .picker-panel {
    padding: var(--space-1);
    border: var(--border-width) solid var(--border);
    border-radius: var(--radius-lg);
  }
  .switch {
    align-items: flex-start;
    cursor: pointer;
    font-weight: 500;
    font-size: var(--fs-label);
  }
  .switch input {
    margin-top: 2px;
  }
  .block {
    display: block;
    font-weight: 400;
  }
  .bar {
    flex-wrap: wrap;
  }
  .bar select {
    width: auto;
    min-height: 32px;
  }
</style>