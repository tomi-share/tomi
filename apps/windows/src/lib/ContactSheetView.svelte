<script lang="ts">
  import { tick } from "svelte";
  import { api, type SheetDevice } from "./api";
  import { contacts } from "./contacts.svelte";
  import Dialog from "./Dialog.svelte";
  import Icon from "./Icon.svelte";
  import { format, msg } from "./i18n";
  import SentOfferCard from "./SentOfferCard.svelte";

  /**
   * The page of the selected contact: who they are and how the link was verified, the safety code behind
   * "Show", their devices (confirm a new one), favourite, rename, the files sent to them, and the two ways to
   * end the link (remove, block). Every rule (what needs attention, which device can be confirmed, what a
   * sent offer offers) comes from Rust (`contact_view.rs`). Nothing here is logged or copied: the 20 digits
   * are held only while they are shown, on a window excluded from screen capture.
   */
  type Pending = { kind: "device"; device: SheetDevice } | { kind: "remove" } | { kind: "block" };

  const sheet = $derived(contacts.sheet);
  const c = $derived(sheet?.contact ?? null);

  let renaming = $state(false);
  let nameDraft = $state("");
  let nameInput: HTMLInputElement | undefined = $state();
  let pending = $state<Pending | null>(null);

  // Another contact: nothing of the previous one's edit stays open.
  $effect(() => {
    void c?.peerSpaceId;
    renaming = false;
    pending = null;
  });

  async function startRename() {
    if (!c) return;
    nameDraft = c.petname;
    renaming = true;
    await tick();
    nameInput?.focus();
    nameInput?.select();
  }

  async function saveName() {
    if (!c || nameDraft.trim() === "" || nameDraft.trim() === c.petname) return;
    const peer = c.peerSpaceId;
    renaming = false;
    await contacts.act(() => api.contactsRename(peer, nameDraft));
  }

  function onNameKey(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      renaming = false;
    }
  }

  function deviceText(d: SheetDevice): string {
    return d.kind === "notCapable"
      ? msg.contacts.deviceNotCapable
      : d.kind === "confirmed"
        ? msg.contacts.deviceConfirmed
        : msg.contacts.deviceUnconfirmed;
  }

  async function confirmPending() {
    const p = pending;
    pending = null;
    if (!p || !c) return;
    const peer = c.peerSpaceId;
    if (p.kind === "device") {
      const fingerprint = p.device.fingerprint;
      await contacts.act(() => api.contactsConfirmDevice(peer, fingerprint));
    } else if (p.kind === "remove") {
      await contacts.act(() => api.contactsRemove(peer));
    } else {
      // The core flags the contact first: a block that cannot reach the relay fails and leaves it listed
      // as blocked, and blocking again is the retry. There is no "unblock" here, which would only undo
      // a block that is half done.
      await contacts.act(() => api.contactsBlock(peer));
    }
  }

  const dialog = $derived.by(() => {
    if (!pending || !c) return null;
    if (pending.kind === "device") {
      return {
        title: msg.contacts.confirmDeviceTitle,
        message: format(msg.contacts.confirmDeviceBody, { name: c.petname }),
        label: msg.contacts.actionConfirm,
      };
    }
    if (pending.kind === "remove") {
      return {
        title: format(msg.contacts.removeTitle, { name: c.petname }),
        message: msg.contacts.removeBody,
        label: msg.contacts.remove,
      };
    }
    return {
      title: format(msg.contacts.blockTitle, { name: c.petname }),
      message: msg.contacts.blockBody,
      label: msg.contacts.block,
    };
  });

  /** Five groups of four digits, two lines of at most three groups, as they are read aloud. */
  const codeLines = $derived(
    contacts.code ? [contacts.code.slice(0, 3).join(" "), contacts.code.slice(3).join(" ")].filter((l) => l !== "") : [],
  );
</script>

{#if c}
  <article class="sheet scroll" aria-labelledby="contact-name">
    <header class="identity">
      <span class="avatar big" aria-hidden="true">{c.initial}</span>
      <div class="who">
        {#if renaming}
          <form
            class="rename"
            onsubmit={(e) => {
              e.preventDefault();
              void saveName();
            }}
          >
            <label class="small" for="contact-rename">{msg.contacts.nameLabel}</label>
            <input
              id="contact-rename"
              type="text"
              bind:this={nameInput}
              bind:value={nameDraft}
              onkeydown={onNameKey}
              maxlength={255}
              autocomplete="off"
              spellcheck="false"
            />
            <div class="row">
              <button class="primary" type="submit" disabled={contacts.busy || nameDraft.trim() === "" || nameDraft.trim() === c.petname}>
                {msg.card.save}
              </button>
              <button type="button" onclick={() => (renaming = false)}>{msg.common.cancel}</button>
            </div>
          </form>
        {:else}
          <h1 id="contact-name">{c.petname}</h1>
        {/if}
        {#if c.presentsAs}
          <p class="muted">{format(msg.contacts.presentsAs, { name: c.presentsAs })}</p>
        {/if}
        {#if c.level}
          <p class="level"><span class="badge">{c.level === "inPerson" ? msg.contacts.levelInPerson : msg.contacts.levelRemote}</span></p>
        {/if}
      </div>
      <div class="tools row">
        <button
          class="icon"
          class:on={c.favourite}
          aria-pressed={c.favourite}
          aria-label={c.favourite ? msg.contacts.favouriteRemove : msg.contacts.favouriteAdd}
          title={c.favourite ? msg.contacts.favouriteRemove : msg.contacts.favouriteAdd}
          disabled={contacts.busy}
          onclick={() => contacts.act(() => api.contactsSetFavourite(c.peerSpaceId, !c.favourite))}
        >
          <Icon name={c.favourite ? "star" : "star_border"} size={24} />
        </button>
        <button class="icon" aria-label={msg.contacts.rename} title={msg.contacts.rename} disabled={contacts.busy || renaming} onclick={startRename}>
          <Icon name="edit" size={20} />
        </button>
      </div>
    </header>

    {#if c.attention !== "none"}
      <section class="card attention" role="group" aria-labelledby="attention-title">
        <h2 id="attention-title">
          <Icon name="error" size={20} />
          {c.attention === "suspended" ? msg.contacts.suspendedTitle : msg.contacts.needsVerificationTitle}
        </h2>
        <p>{c.attention === "suspended" ? msg.contacts.suspendedBody : msg.contacts.needsVerificationBody}</p>
        <div class="row">
          <button class="primary" disabled={contacts.busy} onclick={() => void contacts.openAdd(c.peerSpaceId)}>
            {msg.contacts.verifyAgain}
          </button>
        </div>
      </section>
    {/if}

    <section class="card" aria-labelledby="safety-title">
      <h2 id="safety-title">{msg.contacts.safetyCode}</h2>
      <p class="muted">{msg.contacts.safetyCodeHint}</p>
      {#if contacts.code}
        <!-- Never copied: no selection, no copy, no menu. The window is excluded from screen capture. -->
        <div
          class="code mono tnum"
          role="group"
          aria-label={msg.contacts.safetyCode}
          oncopy={(e) => e.preventDefault()}
          oncut={(e) => e.preventDefault()}
          oncontextmenu={(e) => e.preventDefault()}
        >
          {#each codeLines as line (line)}<div>{line}</div>{/each}
        </div>
      {/if}
      <div class="row">
        <button
          aria-expanded={contacts.code !== null}
          onclick={() => (contacts.code ? contacts.hideCode() : void contacts.showCode())}
        >
          <Icon name={contacts.code ? "visibility_off" : "visibility"} size={20} />
          {contacts.code ? msg.card.hide : msg.card.reveal}
        </button>
        <!-- Always offered, not only when the link needs it: a link verified remotely is raised by verifying in person. -->
        {#if c.attention === "none"}
          <button class="ghost" disabled={contacts.busy} onclick={() => void contacts.openAdd(c.peerSpaceId)}>
            {msg.contacts.verifyAgain}
          </button>
        {/if}
      </div>
    </section>

    <section class="card" aria-labelledby="devices-title">
      <h2 id="devices-title">{msg.devices.title}</h2>
      {#if c.devices.length === 0}
        <p class="muted">{msg.contacts.devicesNone}</p>
      {/if}
      <ul class="devices">
        {#each c.devices as d (d.fingerprint)}
          <li>
            <span class="mono">{d.fingerprint}</span>
            <span class="small" class:accent={d.kind === "toConfirm"} class:muted={d.kind !== "toConfirm"}>{deviceText(d)}</span>
            {#if d.kind === "toConfirm"}
              <span class="small muted">{msg.contacts.deviceConfirmHelp}</span>
              <!-- Disabled, not hidden, while an action runs or the link is suspended. -->
              <div class="row">
                <button disabled={!c.canConfirm || contacts.busy} onclick={() => (pending = { kind: "device", device: d })}>
                  {msg.contacts.deviceConfirm}
                </button>
              </div>
            {/if}
          </li>
        {/each}
      </ul>
    </section>

    {#if sheet && sheet.offers.length > 0}
      <section aria-labelledby="sent-title" class="sent">
        <h2 id="sent-title">{msg.contacts.sentTitle}</h2>
        <p class="small muted">{msg.contacts.sentHint}</p>
        <ul class="offers">
          {#each sheet.offers as o (o.offerId)}
            <SentOfferCard offer={o} recipient={c.petname} busy={contacts.busy} run={(a, ok) => contacts.act(a, ok)} />
          {/each}
        </ul>
      </section>
    {/if}

    <section class="end" aria-label={msg.contacts.remove}>
      {#if c.blocked}
        <!-- Set on this device, the link is not closed at the relay yet (it was out of reach): blocking again is the retry. -->
        <p class="error" role="status">{msg.contacts.blockedPending}</p>
      {/if}
      <div class="row">
        <button class="ghost danger" disabled={contacts.busy} onclick={() => (pending = { kind: "block" })}>{msg.contacts.block}</button>
        <button class="ghost danger" disabled={contacts.busy} onclick={() => (pending = { kind: "remove" })}>{msg.contacts.remove}</button>
      </div>
    </section>
  </article>

  {#if dialog}
    <Dialog
      title={dialog.title}
      message={dialog.message}
      confirmLabel={dialog.label}
      neutral={pending?.kind === "device"}
      onconfirm={confirmPending}
      oncancel={() => (pending = null)}
    />
  {/if}
{/if}

<style>
  .sheet {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    min-height: 0;
    padding-bottom: var(--space-5);
  }
  p {
    margin: 0;
  }
  .identity {
    display: flex;
    align-items: flex-start;
    gap: var(--space-4);
  }
  .who {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  h1 {
    overflow-wrap: anywhere;
  }
  .tools {
    gap: var(--space-1);
  }
  .avatar {
    flex: none;
    display: grid;
    place-items: center;
    border-radius: var(--radius-full);
    background: var(--brand-container);
    color: var(--brand);
    font-weight: 600;
  }
  .avatar.big {
    width: 56px;
    height: 56px;
    font-size: var(--fs-title);
  }
  .badge {
    font-size: var(--fs-caption);
    line-height: var(--lh-caption);
    background: var(--surface-alt);
    border-radius: var(--radius-full);
    padding: 2px var(--space-2);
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
  .card h2 {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .attention {
    border-color: var(--error);
  }
  .attention h2 {
    color: var(--error);
  }
  .code {
    font-size: var(--fs-subtitle);
    line-height: var(--lh-subtitle);
    letter-spacing: 0.04em;
    user-select: none;
  }
  .devices,
  .offers {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  .devices li {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    padding-top: var(--space-2);
    border-top: var(--border-width) solid var(--border);
  }
  .devices li:first-child {
    padding-top: 0;
    border-top: 0;
  }
  .accent {
    color: var(--brand);
  }
  .sent {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  .end {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  .error {
    color: var(--error);
  }
  .rename {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  .row {
    gap: var(--space-2);
  }
</style>
