import SwiftUI
import TomiDesign
import TomiKit

/// The "⋮" menu of a card (and its long-press menu), in the order of Android (ItemMenuLogic): what the card does with one tap
/// (its copy icon, the tap that opens a link) is not repeated first; copy (hidden items), open, copy the link, share, the files,
/// pin, archive, details, then ONE "Supprimer…" that asks where (this device only, or everywhere).
struct ItemMenu: View {
    let item: TomiItem
    let model: FeedViewModel
    let onDetails: () -> Void
    @Binding var confirmDelete: Bool

    private var revealed: Bool { model.isRevealed(item) }

    var body: some View {
        if item.isReadable && (item.text != nil || item.url != nil) && !CardTap.showsCopyButton(item) {
            let onlyLink = item.text == nil
            Button { model.copy(item) } label: {
                Label(L10n.text(onlyLink ? "action_copy_link" : "action_copy"), systemImage: TomiIcon.copy.systemName)
            }
        }
        if let url = item.url.flatMap(URL.init(string:)), !item.secret || revealed, LinkExtractor.isValidHTTPURL(url.absoluteString) {
            Button {
                model.onCardOpened(item)
                SystemActions.open(url)
            } label: {
                Label(L10n.text("action_open"), systemImage: TomiIcon.open.systemName)
            }
        }
        if item.text != nil && item.url != nil && !item.secret {
            Button { model.copyLink(item) } label: {
                Label(L10n.text("action_copy_link"), systemImage: TomiIcon.link.systemName)
            }
        }
        if ItemSharing.canShare(item) {
            Button { model.share(item) } label: {
                Label(L10n.text("action_share"), systemImage: TomiIcon.share.systemName)
            }
        }
        // "Send to a contact": any item but an "After reading" one. The first tap on a contact of the picker sends, after a confirmation and
        // an authentication for a hidden one (the card of the "Sent to contacts" section withdraws it).
        if ContactSending.canSendItem(item, contactsAvailable: model.contactsAvailable) {
            Button { model.contactPickerItem = item } label: {
                Label(L10n.text("action_send_to_contact"), systemImage: TomiIcon.contacts.systemName)
            }
        }
        // The files of the item: one, its actions here; several, one submenu each.
        if item.isReadable && !item.attachments.isEmpty {
            if item.attachments.count == 1 {
                Section { FileActions(item: item, index: 0, model: model) }
            } else {
                Menu {
                    // A hidden item tells nothing of its files but their number, even shown: a menu is drawn by the
                    // system, outside the layer that captures leave out.
                    let named = !item.secret
                    ForEach(Array(item.attachments.enumerated()), id: \.offset) { index, attachment in
                        Menu(named ? attachment.name : L10n.text("ios_file_number", index + 1)) {
                            FileActions(item: item, index: index, model: model)
                        }
                    }
                } label: {
                    Label(L10n.text("ios_files_menu"), systemImage: TomiIcon.file.systemName)
                }
            }
        }
        Button { model.togglePin(item) } label: {
            Label(L10n.text(item.pinned ? "action_unpin" : "action_pin"), systemImage: TomiIcon.pin.systemName)
        }
        if ArchiveSwipe.canArchive(item, localDeviceId: model.localDeviceId) {
            let unarchive = ArchiveSwipe.menuAction(item) == .unarchive
            Button { model.applyArchiveAction(item) } label: {
                Label(
                    L10n.text(unarchive ? "action_unarchive" : "action_archive"),
                    systemImage: (unarchive ? TomiIcon.unarchive : TomiIcon.archive).systemName
                )
            }
        }
        if item.canToggleRead {
            // The symbol is the unread dot of the card: filled to put it back, empty to clear it.
            Button { model.toggleRead(item) } label: {
                Label(
                    L10n.text(item.read ? "action_mark_unread" : "action_mark_read"),
                    systemImage: item.read ? "circle.fill" : "circle"
                )
            }
        }
        Button(action: onDetails) {
            Label(L10n.text("action_details"), systemImage: "info.circle")
        }
        Divider()
        Button(role: .destructive) { confirmDelete = true } label: {
            Label(L10n.text("action_delete_ellipsis"), systemImage: TomiIcon.delete.systemName)
        }
    }
}

extension View {
    /// "Supprimer cet élément ?": where to delete it, this device only or everywhere. The alert has no room for a text under each
    /// button, so its message names each choice before its consequence, in the order of the buttons (Android DeleteItemSheet).
    func deleteConfirmation(isPresented: Binding<Bool>, item: TomiItem, model: FeedViewModel) -> some View {
        alert(L10n.text("dialog_delete_item_title"), isPresented: isPresented) {
            Button(L10n.text("action_cancel"), role: .cancel) {}
            Button(L10n.text("action_delete_local")) { model.deleteLocal(item) }
            Button(L10n.text("action_delete_everywhere"), role: .destructive) { model.deleteEverywhere(item) }
        } message: {
            Text([
                L10n.text("dialog_delete_item_message"),
                L10n.text("action_delete_local") + "\n" + L10n.text("dialog_delete_item_local_hint"),
                L10n.text("action_delete_everywhere") + "\n"
                    + L10n.text(item.secret ? "dialog_delete_item_everywhere_hint_secret" : "dialog_delete_item_everywhere_hint"),
            ].joined(separator: "\n\n"))
        }
    }
}

/// What can be done with one file of an item: open it (when the caller can), share it (a hidden item asks the gate),
/// save it to Photos (images) or to Files. Never Photos nor Files for a hidden item (no lasting clear copy).
struct FileActions: View {
    let item: TomiItem
    let index: Int
    let model: FeedViewModel
    var onOpen: (() -> Void)?
    /// "Supprimer le fichier": the rows of a batch in the detail give them (see `AttachmentRemovals.canRemoveFromBatch`).
    /// "Partout" is nil when the relay cannot carry it; it asks for a confirmation that names the file.
    var onDeleteLocal: (() -> Void)?
    var onDeleteEverywhere: (() -> Void)?

    var body: some View {
        let attachment = item.attachments[index]
        if let onOpen {
            Button(action: onOpen) {
                Label(L10n.text("action_open"), systemImage: TomiIcon.open.systemName)
            }
        }
        Button { model.shareAttachment(item, index: index) } label: {
            Label(L10n.text(item.attachments.count == 1 ? "ios_share_file" : "action_share"), systemImage: TomiIcon.share.systemName)
        }
        if !item.secret {
            if attachment.isImage {
                Button { model.saveImage(item, attachmentIndex: index) } label: {
                    Label(L10n.text("viewer_save"), systemImage: "photo.badge.arrow.down")
                }
            }
            if !attachment.isImage || SystemActions.savesImagesInTwoPlaces {
                Button { model.saveAttachmentToFiles(item, index: index) } label: {
                    Label(L10n.text("ios_save_to_files"), systemImage: "folder")
                }
            }
        }
        if let onDeleteLocal {
            Divider()
            Button(action: onDeleteLocal) {
                Label(L10n.text("file_delete_local"), systemImage: TomiIcon.delete.systemName)
            }
            if let onDeleteEverywhere {
                Button(role: .destructive, action: onDeleteEverywhere) {
                    Label(L10n.text("file_delete_everywhere"), systemImage: "trash.slash")
                }
            }
        }
    }
}
