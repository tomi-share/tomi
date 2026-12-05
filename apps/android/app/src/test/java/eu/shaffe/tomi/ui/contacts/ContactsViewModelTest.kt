package eu.shaffe.tomi.ui.contacts

import eu.shaffe.tomi.core.ContactLinkState
import eu.shaffe.tomi.core.ContactRequest
import eu.shaffe.tomi.core.FakeContactsCore
import eu.shaffe.tomi.core.FakeContactsCore.Companion.fakeContact
import eu.shaffe.tomi.core.RequestStatus
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.time.Instant

/** The state of the contact list: what the core lists, the search and the filter of the person, the counts and the pending requests. */
@OptIn(ExperimentalCoroutinesApi::class)
class ContactsViewModelTest {
    private val lea = "00000000-0000-4000-8000-000000000001"
    private val marc = "00000000-0000-4000-8000-000000000002"
    private val ana = "00000000-0000-4000-8000-000000000003"

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private fun core(): FakeContactsCore = FakeContactsCore().also {
        it.contactsState.value = listOf(
            fakeContact(lea, "Léa").copy(favourite = true),
            fakeContact(marc, "Marc", state = ContactLinkState.Suspended),
            fakeContact(ana, "Ana"),
        )
    }

    private fun names(state: ContactsUiState) = state.model.sections.flatMap { s -> s.contacts.map { it.petname } }

    private fun request(id: String, status: RequestStatus) =
        ContactRequest(id, null, status, Instant.EPOCH, Instant.EPOCH, false, null, null, null)

    @Test
    fun `the list is what the core lists, by name, and it is loaded once the core answered`() = runTest {
        val viewModel = ContactsViewModel(core())
        val state = viewModel.uiState.first { it.loaded }

        assertEquals(listOf("Ana", "Léa", "Marc"), names(state))
        assertEquals(ContactFilter.All, state.filter)
        assertEquals("", state.query)
        assertFalse(state.noContacts)
    }

    @Test
    fun `opening the list asks the core for nothing`() = runTest {
        val core = core()
        ContactsViewModel(core).uiState.first { it.loaded }
        assertTrue("calls: ${core.calls}", core.calls.isEmpty())
    }

    @Test
    fun `the counts are over every contact, the filter and the search narrow the list`() = runTest {
        val viewModel = ContactsViewModel(core())

        viewModel.setFilter(ContactFilter.Favourites)
        val favourites = viewModel.uiState.first { it.filter == ContactFilter.Favourites }
        assertEquals(listOf("Léa"), names(favourites))
        assertEquals(ContactCounts(all = 3, favourites = 1, toVerify = 1), favourites.model.counts)

        viewModel.setFilter(ContactFilter.ToVerify)
        assertEquals(listOf("Marc"), names(viewModel.uiState.first { it.filter == ContactFilter.ToVerify }))

        viewModel.setFilter(ContactFilter.All)
        viewModel.setQuery("LÉ")
        val searched = viewModel.uiState.first { it.query == "LÉ" && it.filter == ContactFilter.All }
        assertEquals(listOf("Léa"), names(searched))
        // The search does not change what the chips count.
        assertEquals(3, searched.model.counts.all)
    }

    @Test
    fun `an empty address book is no contacts at all, a search with no answer is not`() = runTest {
        val empty = ContactsViewModel(FakeContactsCore())
        assertTrue(empty.uiState.first { it.loaded }.noContacts)

        val viewModel = ContactsViewModel(core())
        viewModel.setQuery("zzz")
        val state = viewModel.uiState.first { it.query == "zzz" }
        assertFalse(state.noContacts)
        assertTrue(state.model.entries.isEmpty())
    }

    @Test
    fun `a contact that goes is followed`() = runTest {
        val core = core()
        val viewModel = ContactsViewModel(core)
        assertEquals(3, viewModel.uiState.first { it.loaded }.model.counts.all)

        core.contactsState.value = core.contactsState.value.filterNot { it.peerSpaceId == marc }

        assertEquals(listOf("Ana", "Léa"), names(viewModel.uiState.first { it.model.counts.all == 2 }))
    }

    @Test
    fun `the pending requests are counted from the core, whatever the contacts`() = runTest {
        val core = FakeContactsCore()
        val viewModel = ContactsViewModel(core)
        assertEquals(0, viewModel.uiState.first { it.loaded }.pendingRequests)

        core.requestsState.value = listOf(request("a", RequestStatus.Pending), request("b", RequestStatus.Accepted))

        val state = viewModel.uiState.first { it.pendingRequests > 0 }
        assertEquals(1, state.pendingRequests)
        // No contact at all, and still a request to answer: the screen keeps the row.
        assertTrue(state.noContacts)
    }
}
