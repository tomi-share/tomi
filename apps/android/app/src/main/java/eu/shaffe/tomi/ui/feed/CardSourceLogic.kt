package eu.shaffe.tomi.ui.feed

import eu.shaffe.tomi.core.Provenance
import eu.shaffe.tomi.core.TomiItem

/** Where the header of a card says an item comes from. */
sealed interface CardSource {
    /** An item the person accepted from a contact: "From Léa". The name is the one this person gave the contact when they accepted. */
    data class Contact(val petname: String) : CardSource {
        override fun toString(): String = "Contact(<redacted>)"
    }

    /** An item this device sent. */
    data object ThisDevice : CardSource

    /** An item another device of the person sent. */
    data class Device(val name: String) : CardSource
}

/** The rules of the source line of a card and of the provenance block of the detail screen, with no Android in them. */
object CardSources {
    /**
     * The contact comes first: an accepted item is made by the accepting device (so, on that device, it reads as sent from "this phone"), and
     * its device says nothing about where it came from. The core gives no provenance for a hidden item or an unreadable one.
     */
    fun of(item: TomiItem, outgoing: Boolean): CardSource {
        val provenance = provenance(item)
        return when {
            provenance != null -> CardSource.Contact(provenance.petname)
            outgoing -> CardSource.ThisDevice
            else -> CardSource.Device(item.sourceDevice.name)
        }
    }

    /** The provenance the detail screen shows (level and date of acceptance), or null for any other item. Never for a hidden item. */
    fun provenance(item: TomiItem): Provenance? = item.provenance?.takeUnless { item.secret }
}
