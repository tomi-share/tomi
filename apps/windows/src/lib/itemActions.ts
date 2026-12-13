import { api, type AttachmentRemoval, type ItemView } from "./api";
import { feed } from "./feed.svelte";
import { format, msg } from "./i18n";
import { deliverySummary } from "./itemLogic";

/** Display label for the item's kind (card icon label and detail metadata). */
export function itemKindLabel(item: ItemView): string {
  return item.unreadable
    ? msg.card.unreadableShort
    : item.secret
      ? msg.card.secret
      : msg.kinds[item.kind];
}

export interface DeliveryDisplay {
  text: string;
  icon: "schedule" | "error" | "done_all" | "check" | null;
  tone: "secondary" | "error" | "success" | "muted";
}

/**
 * Delivery state formatted for a card footer (`includeComplete: expanded`) or the detail metadata
 * table (`includeComplete: true, includeReceived: true`).
 */
export function formatDeliveryStatus(
  item: ItemView,
  opts: { includeComplete?: boolean; includeReceived?: boolean } = {},
): DeliveryDisplay | null {
  const s = deliverySummary(item);
  switch (s.state) {
    case "received":
      return opts.includeReceived
        ? { text: msg.detail.meta.received, icon: null, tone: "muted" }
        : null;
    case "queued":
      return { text: msg.card.status.queued, icon: "schedule", tone: "secondary" };
    case "failed":
      return { text: msg.card.status.failed, icon: "error", tone: "error" };
    case "sent":
      return { text: msg.card.status.sent, icon: "check", tone: "muted" };
    case "delivered":
      if (s.delivered === s.total) {
        return opts.includeComplete
          ? { text: msg.card.status.deliveredAll, icon: "done_all", tone: "success" }
          : null;
      }
      return {
        text: format(msg.card.status.deliveredSome, { delivered: s.delivered, total: s.total }),
        icon: "done_all",
        tone: "muted",
      };
    case "expired":
      return {
        text: format(msg.card.status.expired, { delivered: s.delivered, devices: s.devices.join(", ") }),
        icon: "done_all",
        tone: "muted",
      };
  }
}

/**
 * The actions of an item, shared by its card ("⋮" menu, copy icon) and by the toolbar of the
 * detail screen: one place, so that both do exactly the same thing.
 */

export async function copyItem(item: ItemView): Promise<void> {
  const consumed = item.secret && item.readPolicy === "afterFirstRead" && !item.outgoing;
  const ok = await feed.run(
    () => (item.secret ? api.copySecret(item.id) : api.copyItem(item.id, feed.preferredMode ?? undefined)),
    consumed ? msg.card.copiedAndGone : item.secret ? msg.card.copiedSecret : msg.card.copied,
  );
  if (ok) void feed.refresh();
}

export async function openItem(item: ItemView): Promise<void> {
  await feed.run(async () => {
    await api.openItem(item.id);
  });
  void feed.refresh();
}

export async function saveItem(item: Pick<ItemView, "id">): Promise<void> {
  try {
    const r = await api.saveItem(item.id);
    feed.say(format(msg.card.saved, { dir: r.dir }));
  } catch (e) {
    feed.fail(e);
  }
}

/** Deletes on this device or everywhere. Returns true when the core did it. */
export function deleteItem(item: ItemView, scope: "local" | "everywhere"): Promise<boolean> {
  return feed.run(
    () => api.deleteItem(item.id, scope),
    scope === "local" ? msg.card.deletedLocal : msg.card.deletedEverywhere,
  );
}

/**
 * Removes ONE file of an item (by slot), from this PC or everywhere, and says what happened. The
 * core deletes the whole item, with the same scope, when nothing else is left in it: the message is
 * then the one of an item deletion. Returns the answer of the core, `null` when it failed.
 */
export async function removeAttachment(
  item: ItemView,
  slot: number,
  everywhere: boolean,
  image: boolean,
): Promise<AttachmentRemoval | null> {
  try {
    const removal = await api.deleteAttachment(item.id, slot, everywhere);
    if (removal === "itemDeleted") {
      feed.say(everywhere ? msg.card.deletedEverywhere : msg.card.deletedLocal);
    } else if (image) {
      feed.say(everywhere ? msg.card.imageDeletedEverywhere : msg.card.imageDeletedLocal);
    } else {
      feed.say(everywhere ? msg.card.fileDeletedEverywhere : msg.card.fileDeletedLocal);
    }
    void feed.refresh();
    return removal;
  } catch (e) {
    feed.fail(e);
    return null;
  }
}
