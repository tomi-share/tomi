<script lang="ts">
  import { api, type AttachmentView, type ItemView } from "./api";
  import { cutWatch, seenWatch } from "./actions";
  import AttachmentList from "./AttachmentList.svelte";
  import { clock } from "./clock.svelte";
  import DeleteItemDialog from "./DeleteItemDialog.svelte";
  import { feed } from "./feed.svelte";
  import { msg, format, formatRemainingTime, formatTimestamp, plural } from "./i18n";
  import Icon from "./Icon.svelte";
  import {
    copyItem,
    deleteItem,
    formatDeliveryStatus,
    itemKindLabel,
    openItem,
    saveItem,
  } from "./itemActions";
  import {
    NO_OVERFLOW,
    consumedButShown,
    canArchive,
    canToggleRead,
    itemActionFlags,
    kindIcon,
    showsCopyButton,
    showsReadMore,
    tapAction,
    type CardTapAction,
  } from "./itemLogic";
  import Menu, { type MenuEntry } from "./Menu.svelte";
  import ConfirmHiddenSend from "./ConfirmHiddenSend.svelte";
  import RecipientPicker from "./RecipientPicker.svelte";
  import RichText from "./RichText.svelte";

  /**
   * An item of the feed. The same card is the body of the detail screen (`expanded`: nothing is
   * cut, and the menu is the toolbar of the screen instead).
   *
   * A click does the natural action of the type (see `tapAction`, the table of Android's
   * CardTap.kt): a link opens, a hidden item is shown, a cut content opens the detail, an image
   * and a code file open in Tomi, another single file opens with its application. Everything the
   * click does is also in the "⋮" menu or on a visible button, for the keyboard.
   */
  let {
    item,
    expanded = false,
    showMenu = true,
  }: { item: ItemView; expanded?: boolean; showMenu?: boolean } = $props();

  let titleCut = $state(false);
  let bodyCut = $state(false);
  let confirmDelete = $state(false);
  /** The picker of "Send to a contact" is open. */
  let choosingContact = $state(false);
  /** A hidden item waits for "Send this hidden content to ...?": the contact picked. */
  let confirmingContact = $state<{ peer: string; name: string } | null>(null);
  let menu: Menu | undefined = $state();
  let el: HTMLElement | undefined = $state();

  const shown = $derived(feed.revealed[item.id] ?? null);
  const revealed = $derived(shown !== null);
  /** An item sent from here is read until it is marked unread: it then shows the dot too. */
  const unread = $derived(!item.read);
  /**
   * The "Non lu" dot stays a few seconds after the item is read by being seen, so that the user
   * can tell what was new (the count of the tray is updated at once).
   */
  let lingering = $state(false);
  const showUnread = $derived(unread || lingering);
  $effect(() => {
    if (unread) {
      lingering = true;
    } else if (lingering) {
      const t = setTimeout(() => (lingering = false), UNREAD_LINGER_MS);
      return () => clearTimeout(t);
    }
  });
  /** Reading by looking (see `seenWatch`): never a hidden item, which "Afficher" reads. */
  const readable = $derived(
    !expanded && !item.read && !item.secret && !item.unreadable,
  );
  const focused = $derived(feed.focusId === item.id);
  /** The item is already erased in the core but still shown (read once): only "Masquer" makes sense. */
  const gone = $derived(consumedButShown(item, revealed));
  const overflow = $derived(expanded ? NO_OVERFLOW : { title: titleCut, body: bodyCut });
  const tap = $derived(tapAction(item, revealed, overflow));
  const readMore = $derived(!expanded && showsReadMore(item, revealed, overflow));
  const kindLabel = $derived(itemKindLabel(item));
  const timestamp = $derived(formatTimestamp(item.createdAt, clock.day));

  $effect(() => {
    if (focused && el) el.scrollIntoView({ block: "nearest", behavior: "smooth" });
  });

  // What the card measured about a hidden item is only valid while it is shown.
  $effect(() => {
    void revealed;
    titleCut = false;
    bodyCut = false;
  });

  // The countdown ("expire dans…") refreshes by itself; only cards that expire keep the shared clock running.
  $effect(() => {
    if (item.expiresAt === null || item.readPolicy === "afterFirstRead") return;
    return clock.subscribe();
  });

  const footer = $derived.by(() => {
    if (item.unreadable) return null;
    const parts: string[] = [];
    const delivery = formatDeliveryStatus(item, { includeComplete: expanded });
    if (delivery) parts.push(delivery.text);
    if (item.readPolicy === "afterFirstRead") {
      parts.push(msg.card.afterRead);
    } else if (item.expiresAt !== null) {
      parts.push(
        item.expiresAt <= clock.now
          ? msg.card.expired
          : format(msg.card.expiresIn, { when: formatRemainingTime(item.expiresAt - clock.now) }),
      );
    }
    return parts.length > 0
      ? { text: parts.join(" · "), icon: delivery?.icon ?? null, tone: delivery?.tone ?? "muted" }
      : null;
  });

  // ---- actions

  /** Marks an unread item read, like a tap on the card does (never a hidden one: showing it does). */
  function opened() {
    if (!item.read && !item.secret && !item.unreadable) {
      void api.markRead(item.id).catch(() => {});
    }
  }

  /**
   * "Send to a contact": the files of the item go to the contact picked, who accepts first, after the same 3 s undo window as
   * every send: the job bar says "Envoi dans 3 s · Annuler", then "Envoyé" (the offer is taken back from "Sent to contacts"
   * while nobody answered). A hidden item goes hidden, once the person confirmed who gets it, then Windows Hello (asked by
   * Rust, each time). A second click on the same item and contact is the job that is already there.
   */
  function contactPicked(peer: string | null, name: string) {
    choosingContact = false;
    if (peer === null) return;
    if (item.secret) confirmingContact = { peer, name };
    else void sendToContact(peer);
  }

  async function sendToContact(peer: string) {
    confirmingContact = null;
    try {
      await api.contactsSendItem(peer, item.id);
    } catch (e) {
      feed.fail(e);
    }
  }

  const copy = () => copyItem(item);
  const openIt = () => openItem(item);
  const save = () => saveItem(item);

  async function remove(scope: "local" | "everywhere") {
    confirmDelete = false;
    if (await deleteItem(item, scope)) {
      if (expanded) feed.closeDetail();
    }
  }

  function perform(action: CardTapAction) {
    opened();
    switch (action) {
      case "openLink":
      case "openAttachment":
        return void openIt();
      case "reveal":
        return void feed.reveal(item);
      case "hide":
        return feed.hideValues(item.id);
      case "openCodeFile":
        return feed.openCode(item.id, item.attachments[0]?.slot ?? 0);
      case "openImage":
        return feed.openImage(item.id, item.attachments[0]?.slot ?? 0);
      case "openDetail":
        return void feed.openDetail(item.id);
      case "none":
        return;
    }
  }

  function onContentClick(e: MouseEvent) {
    if (expanded) return;
    const target = e.target as HTMLElement;
    // A button, a link or the preview inside the card has its own action; selecting text is not a tap.
    if (target.closest("button, a, input, iframe")) return;
    if ((window.getSelection()?.toString() ?? "") !== "") return;
    perform(tap);
  }

  function onContext(e: MouseEvent) {
    if (!showMenu || gone || !menu) return;
    e.preventDefault();
    menu.openAt(e.clientX, e.clientY);
  }

  /** A plain Ctrl+C would copy the value without the "sensitive" clipboard formats. */
  function blockCopy(e: ClipboardEvent) {
    e.preventDefault();
  }

  function openMore() {
    opened();
    void feed.openDetail(item.id);
  }

  /** The attachments of a revealed hidden item, shaped like the others (no thumbnail, no action). */
  const revealedFiles = $derived<AttachmentView[]>(
    (shown?.attachments ?? []).map((a) => ({ ...a, mime: "", thumbnail: null, available: true })),
  );
  /** A tap on the card opens the single generic file with its application: its tile shows the outgoing arrow. */
  const opensExternally = $derived(!expanded && tap === "openAttachment");
  /** Unread without a title: the names carry the weight the title would (semi-bold). */
  const emphasizeNames = $derived(showUnread && !item.title);

  // ---- menu

  const flags = $derived(itemActionFlags(item, revealed));
  const hasFiles = $derived(flags.hasFiles);
  const canOpen = $derived(flags.canOpen);
  const linkOnly = $derived(flags.linkOnly);
  const canCopy = $derived(flags.canCopy);

  // Same entries and order as Android (`ItemMenuLogic`): what the card does with one tap (its copy icon, the tap that opens a link) is
  // not repeated first, and the two deletions are ONE entry that asks where.
  const entries = $derived.by((): MenuEntry[] => {
    const list: MenuEntry[] = [];
    if (canCopy && !showsCopyButton(item)) {
      list.push({
        label: linkOnly ? msg.card.copyLink : msg.card.copy,
        icon: linkOnly ? "link" : "content_copy",
        onselect: () => void copy(),
      });
    }
    if (canOpen) {
      list.push({ label: msg.card.open, icon: "open_in_new", onselect: () => void openIt() });
    }
    if (flags.canSave) {
      list.push({ label: msg.card.save, icon: "download", onselect: () => void save() });
    }
    // Any item that can be read and is not "After reading" (Rust: `can_send_to_contact`), and only while the relay offers contacts (Android: `ItemMenuLogic`).
    if (feed.contactsAvailable && item.canSendToContact) {
      list.push({ label: msg.contacts.sendToContact, icon: "send", onselect: () => (choosingContact = true) });
    }
    list.push({
      label: item.pinned ? msg.card.unpin : msg.card.pin,
      icon: item.pinned ? "push_pin_fill1" : "push_pin",
      onselect: () => void feed.togglePin(item),
    });
    if (canToggleRead(item)) {
      list.push({
        label: item.read ? msg.card.markUnread : msg.card.markRead,
        icon: item.read ? "mark_unread" : "mark_read",
        onselect: () => void feed.toggleRead(item),
      });
    }
    // A send still queued or failed stays visible: no entry.
    if (canArchive(item)) {
      list.push({
        label: item.archived ? msg.card.unarchive : msg.card.archive,
        icon: item.archived ? "unarchive" : "archive",
        onselect: () => void feed.toggleArchive(item),
      });
    }
    if (!expanded) {
      list.push({
        label: msg.card.details,
        icon: "info",
        onselect: () => {
          opened();
          void feed.openDetail(item.id);
        },
      });
    }
    list.push({
      label: msg.detail.deleteMenu,
      icon: "delete",
      separator: true,
      danger: true,
      onselect: () => (confirmDelete = true),
    });
    return list;
  });

  const tapLabel = $derived.by(() => {
    switch (tap) {
      case "openLink":
      case "openAttachment":
        return msg.card.open;
      case "openImage":
        return msg.card.viewImage;
      case "openCodeFile":
        return msg.card.viewCode;
      case "reveal":
        return msg.card.reveal;
      case "hide":
        return msg.card.hide;
      case "openDetail":
        return msg.card.details;
      case "none":
        return undefined;
    }
  });

  const UNREAD_LINGER_MS = 3_000;
  const MASK = "••••••••••";
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<article
  class="card"
  class:secret={item.secret}
  class:focused
  class:expanded
  data-item-id={item.id}
  tabindex="-1"
  bind:this={el}
  oncontextmenu={onContext}
  use:seenWatch={{
    enabled: readable,
    wanted: () => readable,
    ready: () => feed.feedAttended,
    onseen: () => feed.markSeen(item.id),
  }}
>
  <header class="head">
    <span class="kind" class:secret-kind={item.secret} class:error-kind={item.unreadable}>
      <Icon name={kindIcon(item)} size={20} label={kindLabel} />
    </span>
    <span class="meta grow ellipsis">
      {#if item.provenance}{format(msg.contacts.sourceFromContact, { name: item.provenance.petname })}{:else if item.outgoing}{msg.card.thisPc}{:else}{format(msg.card.from, { device: item.sourceDevice.name })}{/if}
      · <span class="tnum">{timestamp}</span>
    </span>
    {#if item.pinned}
      <span class="pin"><Icon name="push_pin_fill1" size={16} label={msg.card.pinned} /></span>
    {/if}
    {#if item.archived}
      <span class="archived"><Icon name="archive" size={16} />{msg.card.archived}</span>
    {/if}
    {#if showUnread}<span class="dot" role="img" aria-label={msg.card.new}></span>{/if}
    {#if showMenu && !gone}
      {#if showsCopyButton(item)}
        <button class="ghost icon" type="button" title={msg.card.copy} aria-label={msg.card.copy} onclick={copy}>
          <Icon name="content_copy" size={20} />
        </button>
      {/if}
      <Menu bind:this={menu} {entries} label={msg.card.more} />
    {/if}
  </header>

  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div
    class="content"
    class:tappable={!expanded && tap !== "none"}
    title={!expanded ? tapLabel : undefined}
    onclick={onContentClick}
  >
    {#if item.unreadable}
      <p class="muted">
        {item.unreadableReason === "updateRequired" ? msg.card.unreadableUpdate : msg.card.unreadable}
      </p>
    {:else if item.secret}
      <div class="secret-label">{msg.card.secret}</div>
      {#if !revealed}
        <div class="mask">
          <span class="dots mono" aria-hidden="true">{MASK}</span>
          <button class="ghost reveal" type="button" onclick={() => feed.reveal(item)}>
            <Icon name="visibility" size={20} />
            {msg.card.reveal}
          </button>
        </div>
        <!-- Name, size, thumbnail and type of a hidden file stay hidden: only the count, with a paperclip. -->
        {#if item.attachmentCount > 0}
          <div class="hidden-files muted small">
            <Icon name="attach_file" size={16} />
            <span>
              {item.attachmentCount === 1
                ? msg.card.fileHidden
                : format(msg.card.filesHidden, { n: item.attachmentCount })}
            </span>
          </div>
        {/if}
      {:else if shown}
        {#if shown.title}
          <div
            class="title"
            class:clamp={!expanded}
            use:cutWatch={{ enabled: !expanded, report: (c) => (titleCut = c) }}
            oncopy={blockCopy}>{shown.title}</div>
        {/if}
        <div class="revealed" oncopy={blockCopy}>
          {#if shown.text}
            <pre
              class="value mono password"
              class:clamp6={!expanded}
              use:cutWatch={{ enabled: !expanded, report: (c) => (bodyCut = c) }}>{shown.text}</pre>
          {/if}
          {#if shown.url}<div class="value mono">{shown.url}</div>{/if}
          {#if revealedFiles.length > 0}
            <AttachmentList
              {item}
              attachments={revealedFiles}
              {expanded}
              secretShown
              {emphasizeNames}
              {readMore}
              {gone}
              onopen={opened}
            />
          {/if}
          <div class="reveal-actions row">
            {#if shown.text}
              <span class="muted small">{plural(msg.card.characters, shown.text.length)}</span>
            {/if}
            <span class="grow"></span>
            <!-- In the detail, "Ouvrir" is in the toolbar of the screen. -->
            {#if hasFiles && !gone && !expanded && item.attachmentCount === 1}
              <button class="ghost" type="button" onclick={openIt}>
                <Icon name="open_in_new" size={20} />{msg.card.open}
              </button>
            {/if}
            <button class="ghost" type="button" onclick={() => feed.hideValues(item.id)}>
              <Icon name="visibility_off" size={20} />{msg.card.hide}
            </button>
          </div>
        </div>
        <div class="muted small">{msg.card.revealedHint}</div>
      {/if}
    {:else}
      {#if item.title}
        <div
          class="title selectable"
          class:strong={showUnread}
          class:clamp={!expanded}
          use:cutWatch={{ enabled: !expanded, report: (c) => (titleCut = c) }}>{item.title}</div>
      {/if}
      {#if item.preview !== null}
        <RichText {item} {expanded} oncut={(c) => (bodyCut = c)} />
      {/if}
      {#if item.url}
        <div class="url mono selectable" class:ellipsis={!expanded}>{item.url}</div>
      {/if}
      {#if item.attachments.length > 0}
        <AttachmentList
          {item}
          attachments={item.attachments}
          {expanded}
          {opensExternally}
          {emphasizeNames}
          {readMore}
          {gone}
          onopen={opened}
        />
      {/if}
    {/if}
  </div>

  {#if readMore}
    <div class="more">
      <button class="ghost" type="button" onclick={openMore}>
        {msg.card.readMore}
        <Icon name="chevron_right" size={20} />
      </button>
    </div>
  {/if}

  {#if footer}
    <footer class="foot small" class:tone-secondary={footer.tone === "secondary"} class:tone-error={footer.tone === "error"} class:tone-success={footer.tone === "success"}>
      {#if footer.icon}<Icon name={footer.icon} size={16} />{/if}
      <span>{footer.text}</span>
    </footer>
  {/if}
</article>

{#if choosingContact}
  <RecipientPicker
    modal
    myDevices={false}
    hidden={item.secret}
    onpick={contactPicked}
    onclose={() => (choosingContact = false)}
  />
{/if}

{#if confirmingContact}
  {@const to = confirmingContact}
  <ConfirmHiddenSend
    name={to.name}
    onconfirm={() => void sendToContact(to.peer)}
    oncancel={() => (confirmingContact = null)}
  />
{/if}

{#if confirmDelete}
  <DeleteItemDialog
    secret={item.secret}
    onlocal={() => void remove("local")}
    oneverywhere={() => void remove("everywhere")}
    oncancel={() => (confirmDelete = false)}
  />
{/if}

<style>
  .card {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-2) var(--space-3) var(--space-4);
    background: var(--surface);
    border: var(--border-width) solid var(--border);
    border-radius: var(--radius-md);
    min-width: 0;
  }
  /*
   * Hidden items have a plum edge on the left (border.width.secret-accent), DRAWN behind the
   * content (a background clipped by the rounded corners): it takes no room, so the text lines
   * up with the one of a normal card.
   */
  .card.secret {
    border-left-color: transparent;
    background-color: var(--surface);
    background-image: linear-gradient(var(--secret), var(--secret));
    background-origin: border-box;
    background-repeat: no-repeat;
    background-size: var(--secret-accent-width) 100%;
  }
  .card.focused {
    outline: var(--focus-width) solid var(--brand);
    outline-offset: 1px;
  }
  .head {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-height: 36px;
  }
  .kind {
    display: inline-flex;
    color: var(--muted);
  }
  .kind.secret-kind {
    color: var(--secret);
  }
  .kind.error-kind {
    color: var(--error);
  }
  .meta {
    color: var(--muted);
    font-size: var(--fs-caption);
    line-height: var(--lh-caption);
  }
  .pin {
    display: inline-flex;
    color: var(--muted);
  }
  /* Badge "Archivé": a search under "Tous" also finds archived items. */
  .archived {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    color: var(--muted);
    font-size: var(--fs-caption);
    line-height: var(--lh-caption);
    white-space: nowrap;
  }
  /* Non-lu: a filled dot in brand (FILL 1 is reserved for the selected state and this dot). */
  .dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: var(--radius-full);
    background: var(--brand);
  }
  .content {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding-right: var(--space-2);
    min-width: 0;
  }
  .content.tappable {
    cursor: pointer;
  }
  .content p {
    margin: 0;
  }
  .title {
    font-weight: 500;
    overflow-wrap: anywhere;
  }
  .title.strong {
    font-weight: 600;
  }
  .clamp {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
  }
  .url {
    color: var(--brand);
    overflow-wrap: anywhere;
  }
  .secret-label {
    color: var(--secret);
    font-size: var(--fs-label);
    line-height: var(--lh-label);
    font-weight: 500;
  }
  .mask {
    display: flex;
    align-items: center;
    background: var(--secret-container);
    border-radius: var(--radius-md);
    padding-left: var(--space-4);
    min-height: 48px;
  }
  .dots {
    flex: 1;
    font-size: var(--fs-subtitle);
    letter-spacing: 0.1em;
  }
  .reveal {
    min-height: 48px;
    color: var(--text);
  }
  .revealed {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    background: var(--surface-alt);
    /* Explicit text colour: the revealed value stays very readable. */
    color: var(--text);
    border-radius: var(--radius-md);
    padding: var(--space-3) var(--space-4);
  }
  .value {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    /* Not selectable on purpose (see blockCopy): copying goes through "Copier". */
    user-select: none;
    -webkit-user-select: none;
  }
  .clamp6 {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 6;
    line-clamp: 6;
    overflow: hidden;
  }
  .reveal-actions {
    flex-wrap: wrap;
    gap: var(--space-1);
  }
  .reveal-actions button {
    min-height: 32px;
    color: var(--muted);
  }
  .hidden-files {
    display: flex;
    align-items: center;
    gap: var(--space-1);
  }
  .more {
    display: flex;
    justify-content: flex-end;
  }
  .more button {
    color: var(--brand);
    padding-right: var(--space-1);
  }
  .foot {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    color: var(--muted);
  }
  .foot.tone-secondary {
    color: var(--secondary);
  }
  .foot.tone-error {
    color: var(--error);
  }
  .foot.tone-success {
    color: var(--success);
  }
</style>
