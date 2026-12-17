package eu.shaffe.tomi.ui.feed

import eu.shaffe.tomi.core.ReadPolicy
import eu.shaffe.tomi.core.TomiItem

/** One action of the menu of a card (the "⋮" and the long press), in the order they are shown. */
enum class ItemMenuEntry {
    /** "Copier" (the text, else the link): only when the card has no copy icon of its own, i.e. a hidden item (behind the gate). */
    Copy,

    /** "Ouvrir" the link. */
    OpenLink,

    /** "Copier le lien" of an item that also has a text (the icon and "Copier" copy the text). */
    CopyLink,

    Share,

    /**
     * "Send to a contact": forwards the item (its title, text, link and files) to another person, who accepts first. A hidden one goes hidden,
     * after a confirmation and an authentication ([ItemMenuLogic.canSendToContact]).
     */
    SendToContact,

    /** "Épingler" / "Désépingler". */
    Pin,

    /** "Archiver" / "Désarchiver". */
    Archive,

    /** "Mark as unread" / "Mark as read", on every device ([ItemMenuLogic.canToggleRead]). */
    ReadState,

    /** The detail screen: full content, type, expiry, status. Reachable for every item. */
    Details,

    /** "Supprimer…": ONE entry, which asks where (this device only, or everywhere). Always last, after a divider. */
    Delete,
}

/**
 * Which entries the menu of a card has, without Android types so that it is unit tested. The menu stays short: what the card already
 * does with one tap (the copy icon, the tap that opens a link, the swipe that archives) is not repeated first, and the two deletions
 * are one entry. The detail screen has the full set in its toolbar.
 */
object ItemMenuLogic {

    /**
     * [hasInlineCopy]: the card shows its own copy icon ([CardTap.showsCopyButton]). [canArchive]: [ArchiveSwipe.canArchive].
     * [canShare]: there is something to share ([eu.shaffe.tomi.share.ItemSharing] / [eu.shaffe.tomi.share.FileSharing]).
     * [contactsAvailable]: the relay offers contacts (never in the demo); see [canSendToContact].
     */
    fun entries(
        item: TomiItem,
        revealed: Boolean,
        canArchive: Boolean,
        hasInlineCopy: Boolean,
        canShare: Boolean,
        contactsAvailable: Boolean = false,
    ): List<ItemMenuEntry> = buildList {
        if ((item.text != null || item.url != null) && !hasInlineCopy) add(ItemMenuEntry.Copy)
        if (item.url != null && (!item.secret || revealed)) add(ItemMenuEntry.OpenLink)
        if (item.url != null && item.text != null && !item.secret) add(ItemMenuEntry.CopyLink)
        if (canShare) add(ItemMenuEntry.Share)
        if (canSendToContact(item, contactsAvailable)) add(ItemMenuEntry.SendToContact)
        add(ItemMenuEntry.Pin)
        if (canArchive) add(ItemMenuEntry.Archive)
        if (canToggleRead(item)) add(ItemMenuEntry.ReadState)
        add(ItemMenuEntry.Details)
        add(ItemMenuEntry.Delete)
    }

    /**
     * Whether "Mark as unread" / "Mark as read" is offered (`spec/read-contract.md`, section 3): a readable item that is not "After
     * reading", which is never "read" while it exists. An item sent from this device can be marked too.
     */
    fun canToggleRead(item: TomiItem): Boolean = item.isReadable && item.readPolicy != ReadPolicy.AfterFirstRead

    /**
     * Whether "Send to a contact" is offered: the relay offers contacts ([contactsAvailable]), the item can be read and is not "After reading"
     * (reading it once erases it: it is never sent on). Text, link, files: any of them goes. A hidden item goes too, hidden. The same rule as the
     * core (`send_hidden_item_to_contact`: `secret_not_allowed`); this only keeps a menu from offering what would fail.
     */
    fun canSendToContact(item: TomiItem, contactsAvailable: Boolean): Boolean =
        contactsAvailable &&
            item.isReadable &&
            item.readPolicy == ReadPolicy.Normal
}
