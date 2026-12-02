package eu.shaffe.tomi.ui.contacts

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import eu.shaffe.tomi.core.ContactsCore
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn

/** What the contact list shows. [loaded] is false until the core has answered once (an empty list is not a list that is still loading). */
data class ContactsUiState(
    val loaded: Boolean = false,
    val query: String = "",
    val filter: ContactFilter = ContactFilter.All,
    val model: ContactListModel = ContactListModel.Empty,
    /** Requests that wait for an answer (the "N pending requests" row). */
    val pendingRequests: Int = 0,
) {
    /** The address book has no contact at all, whatever the filter and the search. */
    val noContacts: Boolean get() = loaded && model.counts.all == 0
}

/**
 * The contact list: the core's contacts, the search and the filter of the person. It asks the core for nothing when it opens: the core reads the device sets itself after each sync. The names stay in memory of the screen only; nothing here
 * logs one (golden rule 3).
 */
class ContactsViewModel(private val core: ContactsCore) : ViewModel() {
    private val query = MutableStateFlow("")
    private val filter = MutableStateFlow(ContactFilter.All)

    val uiState: StateFlow<ContactsUiState> = combine(core.contacts, core.requests, query, filter) { contacts, requests, query, filter ->
        ContactsUiState(
            loaded = true,
            query = query,
            filter = filter,
            model = ContactListLogic.build(contacts, filter, query),
            pendingRequests = ContactListLogic.pendingRequests(requests),
        )
    }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_TIMEOUT_MS), ContactsUiState())

    fun setQuery(value: String) {
        query.value = value
    }

    fun setFilter(value: ContactFilter) {
        filter.value = value
    }

    private companion object {
        const val STOP_TIMEOUT_MS = 5_000L
    }
}
