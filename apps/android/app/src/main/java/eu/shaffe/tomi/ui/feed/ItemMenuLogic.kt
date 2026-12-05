package eu.shaffe.tomi.ui.feed

import eu.shaffe.tomi.core.ReadPolicy
import eu.shaffe.tomi.core.RichText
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
     * "Send to a contact": forwards the files of the item to another person, who accepts first. Only for an item that is files and nothing else, and
     * never a hidden one ([ItemMenuLogic.canSendToContact]).
     */
    SendToContact,

    /** "Épingler" / "Désépingler". */
    Pin,

    /** "Archiver" / "Désarchiver". */
    Archive,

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
        add(ItemMenuEntry.Details)
        add(ItemMenuEntry.Delete)
    }

    /**
     * Whether "Send to a contact" is offered: the relay offers contacts ([contactsAvailable]), the item can be read, is not hidden (neither a secret
     * nor "After reading", which is hidden content too) and is FILES and nothing else: no title, no text, no link. The same rules as the core
     * (`send_item_to_contact`: `secret_not_allowed`, `offer_files_only`), which refuses the others on its own; this only keeps a menu from offering
     * what would fail.
     */
    fun canSendToContact(item: TomiItem, contactsAvailable: Boolean): Boolean =
        contactsAvailable &&
            item.isReadable &&
            !item.secret &&
            item.readPolicy == ReadPolicy.Normal &&
            item.attachments.isNotEmpty() &&
            item.title.isNullOrEmpty() &&
            item.url.isNullOrEmpty() &&
            item.text.isEmptyText()

    /** No text in any of its flavours (the core counts a flavour that is empty as none). */
    private fun RichText?.isEmptyText(): Boolean =
        this == null || (plain.isEmpty() && html.isNullOrEmpty() && markdown.isNullOrEmpty())
}
