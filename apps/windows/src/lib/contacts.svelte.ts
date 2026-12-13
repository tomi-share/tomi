// Shared reactive state of the contacts of the big window: the list, the page of the selected contact,
// and the safety code while it is shown. The rules (search, filters, letters, recents, what a card of a
// sent offer offers) are in Rust (`contact_view.rs`); this only asks and keeps the answer.
//
// A name or a code is content: nothing here is logged, stored in the browser or sent anywhere. The
// safety code is read when the person presses "Show", held in memory only while it is shown, and dropped
// when the window loses the focus, the session is locked, another contact is chosen or the screen is left.

import {
  api,
  asAppError,
  events,
  type AddContactView,
  type ContactFilter,
  type ContactListView,
  type ContactSheet,
  type RequestsView,
} from "./api";
import { feed } from "./feed.svelte";

/** The 20 digits go back to hidden after this long on screen, even if nothing else hides them. */
const CODE_MS = 60_000;
/** Debounce for non-empty search typing; clearing the query refreshes immediately. */
const SEARCH_DEBOUNCE_MS = 120;
/** Coalescing window for bursty backend events (`contacts-changed`, `space-changed`). */
const EVENT_COALESCE_MS = 40;

class ContactsStore {
  /** `null` until the core has answered once. */
  view = $state<ContactListView | null>(null);
  filter = $state<ContactFilter>("all");
  query = $state("");
  /** The contact whose page is open (its space id: an identifier, never printed). */
  selected = $state<string | null>(null);
  sheet = $state<ContactSheet | null>(null);
  /** An action that talks to the relay is running: the buttons wait. */
  busy = $state(false);
  /** The safety code in groups while it is shown. */
  code = $state<string[] | null>(null);
  /** "Add a contact" (or "Verify again") is open. */
  adding = $state(false);
  /**
   * Where the course of it is. It holds the codes of the exchange (the code to show, the 6 digits, the 20
   * digits): read when it moves, dropped when the screen is left, never kept anywhere else.
   */
  addView = $state<AddContactView | null>(null);
  /** The Requests screen is open. */
  requestsOpen = $state(false);
  requests = $state<RequestsView | null>(null);
  /** The card the person opened (the first pending one is expanded otherwise). */
  chosenRequest = $state<string | null>(null);
  /** The requests a call is running for: one call at a time per request. */
  working = $state<Record<string, boolean>>({});

  /** The relay offers contacts and this PC can use them. Only known once the core has answered. */
  available = $derived(this.view?.available ?? false);
  /** The core has answered at least once. */
  loaded = $derived(this.view !== null);
  /** The requests that wait for an answer (the banner, the row of the list, the title of the screen). */
  pendingCount = $derived(this.requests?.pendingCount ?? this.view?.pendingRequests ?? 0);

  #seq = 0;
  #sheetSeq = 0;
  #wasPresent = false;
  #codeTimer: ReturnType<typeof setTimeout> | undefined;
  #queryTimer: ReturnType<typeof setTimeout> | undefined;
  #reloadTimer: ReturnType<typeof setTimeout> | undefined;
  #reloadInFlight: Promise<void> | null = null;
  #reloadDirty = false;
  #readers = 0;
  #stops: Array<() => void> = [];

  #scheduleReload(): void {
    this.#reloadTimer ??= setTimeout(() => {
      this.#reloadTimer = undefined;
      void this.reload();
    }, EVENT_COALESCE_MS);
  }

  /**
   * Starts listening (changes of the contacts and of the space, the window leaving the focus, the
   * session locking) and reads the list. Reference counted: the window calls it once, the returned
   * function stops it.
   */
  async start(): Promise<() => void> {
    const first = (this.#readers += 1) === 1;
    if (first) {
      const onBlur = () => this.hideCode();
      window.addEventListener("blur", onBlur);
      this.#stops = [() => window.removeEventListener("blur", onBlur)];
      const stops = await Promise.all([
        events.contactsChanged(() => this.#scheduleReload()),
        events.spaceChanged(() => this.#scheduleReload()),
        events.contactsAddChanged(() => void this.refreshAdd()),
        // A lock ends the exchange in Rust too (the code on screen does not survive it): the screen goes.
        events.sessionLocked(() => {
          this.hideCode();
          void this.closeAdd();
        }),
      ]);
      if (this.#readers === 0) {
        stops.forEach((s) => s());
        return () => {};
      }
      this.#stops.push(...stops);
    }
    await this.reload();
    let done = false;
    return () => {
      if (done) return;
      done = true;
      this.#readers -= 1;
      if (this.#readers === 0) {
        clearTimeout(this.#queryTimer);
        this.#queryTimer = undefined;
        clearTimeout(this.#reloadTimer);
        this.#reloadTimer = undefined;
        this.#stops.forEach((s) => s());
        this.#stops = [];
        this.hideCode();
        void this.closeAdd();
        this.requestsOpen = false;
        this.requests = null;
      }
    };
  }

  /** The list and the open page again. A failed read keeps what is on screen. */
  reload(): Promise<void> {
    clearTimeout(this.#reloadTimer);
    this.#reloadTimer = undefined;
    if (this.#reloadInFlight) {
      this.#reloadDirty = true;
      return this.#reloadInFlight;
    }
    this.#reloadDirty = false;
    const run = Promise.all([
      this.refresh(),
      this.loadSheet(),
      this.refreshRequests(),
    ]).then(
      () => undefined,
      () => undefined,
    ).finally(() => {
      if (this.#reloadInFlight === run) {
        this.#reloadInFlight = null;
        if (this.#reloadDirty) {
          this.#reloadDirty = false;
          void this.reload();
        }
      }
    });
    this.#reloadInFlight = run;
    return run;
  }

  async refresh(): Promise<void> {
    const seq = ++this.#seq;
    try {
      const view = await api.contactsListView(this.filter, this.query);
      if (seq !== this.#seq) return; // a newer request is in flight
      this.view = view;
      // A wide window shows a page next to the list: the first contact opens by itself.
      if (this.selected === null && view.available) {
        const first = view.sections[0]?.contacts[0];
        if (first) void this.select(first.peerSpaceId);
      }
    } catch {
      // Not paired, store unavailable...: the window says it elsewhere, and the list stays as it was.
    }
  }

  setFilter(f: ContactFilter): void {
    clearTimeout(this.#queryTimer);
    this.#queryTimer = undefined;
    this.filter = f;
    void this.refresh();
  }

  setQuery(q: string): void {
    this.query = q;
    clearTimeout(this.#queryTimer);
    this.#queryTimer = undefined;
    if (q === "") {
      void this.refresh();
    } else {
      this.#queryTimer = setTimeout(() => {
        this.#queryTimer = undefined;
        void this.refresh();
      }, SEARCH_DEBOUNCE_MS);
    }
  }

  async select(peer: string): Promise<void> {
    if (peer !== this.selected) {
      this.hideCode();
      this.#wasPresent = false;
      this.sheet = null;
    }
    this.selected = peer;
    // The device set may have changed (a new device to confirm): read it again, silently, like the list.
    void api
      .contactsRefreshDevices(peer)
      .then(() => this.loadSheet())
      .catch(() => {});
    await this.loadSheet();
  }

  /** The page of the selected contact. A contact that was there and is not any more is gone. */
  async loadSheet(): Promise<void> {
    const peer = this.selected;
    if (peer === null) return;
    const seq = ++this.#sheetSeq;
    try {
      const sheet = await api.contactsSheet(peer);
      if (seq !== this.#sheetSeq || peer !== this.selected) return;
      this.sheet = sheet;
      this.#wasPresent = true;
    } catch (e) {
      if (seq !== this.#sheetSeq || peer !== this.selected) return;
      if (asAppError(e).code === "error.contact_not_found" && this.#wasPresent) {
        // Removed here or on another device of this person: nothing left to show.
        this.leave();
        void this.refresh();
      }
    }
  }

  /** Back to no page (the contact is gone). */
  leave(): void {
    this.hideCode();
    this.selected = null;
    this.sheet = null;
    this.#wasPresent = false;
  }

  /** "Show": reads the 20 digits and holds them until they are hidden again. */
  async showCode(): Promise<void> {
    const peer = this.selected;
    if (peer === null || this.code !== null) return;
    try {
      const groups = await api.contactsSafetyCode(peer);
      // The person chose another contact, or left, while the code was read: it is not shown.
      if (peer !== this.selected) return;
      this.code = groups;
      clearTimeout(this.#codeTimer);
      this.#codeTimer = setTimeout(() => this.hideCode(), CODE_MS);
    } catch (e) {
      feed.fail(e);
    }
  }

  hideCode(): void {
    clearTimeout(this.#codeTimer);
    this.code = null;
  }

  /**
   * "Add a contact" (`reverifyPeer` null) or "Verify again" (the contact to verify): a fresh flow, from the
   * first step. Ends any exchange that was still going.
   */
  async openAdd(reverifyPeer: string | null = null): Promise<void> {
    this.hideCode();
    try {
      await api.contactsAddOpen(reverifyPeer);
    } catch (e) {
      feed.fail(e);
      return;
    }
    this.adding = true;
    await this.refreshAdd();
  }

  /** Reads the flow again (it moved, or a click was sent). A failed read keeps what is on screen. */
  async refreshAdd(): Promise<void> {
    if (!this.adding) return;
    try {
      const view = await api.contactsAddState();
      if (this.adding) this.addView = view;
    } catch {
      // The screen stays as it was.
    }
  }

  /** Sends a click of the flow and reads its answer. Nothing is awaited that the other person has to do. */
  async addDo(click: () => Promise<unknown>): Promise<void> {
    try {
      await click();
    } catch (e) {
      feed.fail(e);
    }
    await this.refreshAdd();
  }

  /** The screen is left (Cancel, Close, the tab, a lock): the exchange is closed and the codes are dropped. */
  async closeAdd(): Promise<void> {
    const was = this.adding;
    this.adding = false;
    this.addView = null;
    if (!was) return;
    try {
      await api.contactsAddClose();
    } catch {
      // The window is going; Rust closes the exchange when it goes.
    }
  }

  /** The back of the flow: one step back, or out of the screen from the first step. */
  async addBack(): Promise<void> {
    let stay = true;
    try {
      stay = await api.contactsAddBack();
    } catch (e) {
      feed.fail(e);
    }
    if (stay) await this.refreshAdd();
    else await this.closeAdd();
  }

  /** "Done": the screen is left and the contact it ended on is opened. */
  async finishAdd(peer: string): Promise<void> {
    await this.closeAdd();
    await this.reload();
    await this.select(peer);
  }

  /** Opens the Requests screen (from the row of the list, the banner, the toast): the toast goes. */
  async openRequests(): Promise<void> {
    await this.closeAdd();
    this.requestsOpen = true;
    this.chosenRequest = null;
    await this.refreshRequests();
    void api.contactsRequestsSeen().catch(() => {});
  }

  /** The screen is left: what it held (names of contacts and of files) is dropped. */
  closeRequests(): void {
    this.requestsOpen = false;
    this.requests = null;
    this.chosenRequest = null;
    this.working = {};
  }

  /** Reads the screen again. A failed read keeps what is on screen. */
  async refreshRequests(): Promise<void> {
    if (!this.requestsOpen) return;
    try {
      const view = await api.contactsRequestsView(this.chosenRequest);
      if (this.requestsOpen) this.requests = view;
    } catch {
      // The screen stays as it was.
    }
  }

  /** A card is opened: it expands and the one that was open collapses. */
  async expandRequest(offerId: string): Promise<void> {
    this.chosenRequest = offerId;
    await this.refreshRequests();
  }

  /**
   * One call at a time per request: a second press while the first runs does nothing, and the other requests
   * stay answerable meanwhile. A failure is a sentence, never a crash, and leaves the request where the core
   * left it.
   */
  async requestAct(offerId: string, action: () => Promise<unknown>): Promise<boolean> {
    if (this.working[offerId]) return false;
    this.working = { ...this.working, [offerId]: true };
    try {
      return await feed.run(action);
    } finally {
      const { [offerId]: _gone, ...rest } = this.working;
      this.working = rest;
      await this.reload();
    }
  }

  /** One action at a time: a second press while the first talks to the relay does nothing. */
  async act(action: () => Promise<unknown>, success?: string): Promise<boolean> {
    if (this.busy) return false;
    this.busy = true;
    try {
      return await feed.run(action, success);
    } finally {
      this.busy = false;
      await this.reload();
    }
  }
}

export const contacts = new ContactsStore();
