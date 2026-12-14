//! What the webview gets to see of an item.
//!
//! A hidden ("masqué") item never crosses to the webview in a list or notification
//! payload: no title, no preview, no link, no file name (only how many files there are).
//! Everything is fetched on explicit action (`reveal_secret`), or copied entirely inside
//! Rust (`copy_secret`). The title of a hidden item is part of the secret
//! (`spec/format-v1.md` §5.4.5): it is not shown without an explicit reveal, and not
//! searched.

use serde::{Deserialize, Serialize};

use crate::detect::ContentKind;
use crate::model::{
    Delivery, DeviceRef, Item, Provenance, ReadPolicy, SourceFormat, UnreadableReason,
};

pub const PREVIEW_CHARS: usize = 400;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentView {
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub thumbnail: Option<String>,
    /// `false` when the file cannot be fetched any more.
    pub available: bool,
    /// `Attachment::slot` (the position without a removal): what the page sends to read, open or
    /// remove ONE file, never its position in the list.
    pub slot: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemView {
    pub id: String,
    pub kind: ContentKind,
    pub title: Option<String>,
    pub preview: Option<String>,
    pub url: Option<String>,
    /// Has an HTML or Markdown flavour.
    pub rich: bool,
    /// Has a Markdown representation: the card then offers the "Aperçu" / "Markdown" switch.
    pub has_markdown: bool,
    /// The text is longer than preview: the card cuts it and offers "Lire la suite".
    pub preview_truncated: bool,
    pub source_format: Option<SourceFormat>,
    /// Empty for a hidden item: see `attachment_count`.
    pub attachments: Vec<AttachmentView>,
    /// Number of files, also for a hidden item (whose file names stay hidden).
    pub attachment_count: usize,
    pub secret: bool,
    pub source_device: DeviceRef,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub read_policy: ReadPolicy,
    pub read: bool,
    pub outgoing: bool,
    pub delivery: Vec<Delivery>,
    pub unreadable: bool,
    /// Why the item is unreadable: `"updateRequired"` (the sentence that says an update of Tomi
    /// will show it) or `"other"` (unreadable for now, a synchronisation or an update may help);
    /// `null` for a readable item. Always set when `unreadable` is `true`.
    pub unreadable_reason: Option<UnreadableReason>,
    /// Pinned on all devices; the UI builds the "Épinglés" section from it.
    pub pinned: bool,
    /// Time of the decision to pin (ms), to sort the section, most recent first.
    pub pinned_at: Option<i64>,
    /// Archived on all devices and not pinned (the pin wins): the item is only in the
    /// "Archives" filter, and in a search under "Tous" (badge "Archivé").
    pub archived: bool,
    /// Time of the decision to archive (ms), `null` when not (shown) archived.
    pub archived_at: Option<i64>,
    /// The contact the files of this item came from (an accepted offer), `null` for any other
    /// item. Never set for a hidden item. The name is the one this person gave the contact WHEN
    /// they accepted: it does not follow a later rename. Its `Debug` is redacted (a name is
    /// content).
    pub provenance: Option<Provenance>,
    /// The item can be forwarded to a contact ("Send to a contact" in its menu): see
    /// [`can_send_to_contact`]. The menu also needs the relay to offer contacts.
    pub can_send_to_contact: bool,
}

/// Whether "Send to a contact" is offered for the item: it can be read, is not hidden (neither a secret
/// nor "After reading", which is hidden content too) and has something to send: a title, a text, a link
/// or files (the core forwards them all). The same rules as the core (`send_item_to_contact`:
/// `secret_not_allowed`), which refuses the others on its own; this only keeps a menu from offering what
/// would fail. The Windows copy of Android's `ItemMenuLogic.canSendToContact`.
pub fn can_send_to_contact(item: &Item) -> bool {
    let filled = |s: &Option<String>| s.as_deref().is_some_and(|v| !v.trim().is_empty());
    let has_text = item
        .text
        .as_ref()
        .is_some_and(|t| !t.plain.trim().is_empty() || filled(&t.html) || filled(&t.markdown));
    !item.unreadable
        && !item.secret
        && item.read_policy == ReadPolicy::Normal
        && (!item.attachments.is_empty() || filled(&item.title) || filled(&item.url) || has_text)
}

pub fn item_kind(item: &Item) -> ContentKind {
    match item.attachments.as_slice() {
        [] => {}
        [a] => {
            return if a.mime.starts_with("image/") {
                ContentKind::Image
            } else {
                ContentKind::File
            }
        }
        _ => return ContentKind::Files,
    }
    if item.url.is_some() {
        return ContentKind::Link;
    }
    if is_rich(item) {
        return ContentKind::RichText;
    }
    ContentKind::Text
}

fn is_rich(item: &Item) -> bool {
    item.text.as_ref().is_some_and(|t| {
        t.html.is_some()
            || t.markdown.is_some()
            || matches!(
                item.source_format,
                Some(SourceFormat::Html | SourceFormat::Markdown)
            )
    })
}

fn make_preview(plain: &str) -> (Option<String>, bool) {
    let trimmed = plain.trim();
    if trimmed.is_empty() {
        return (None, false);
    }
    match trimmed.char_indices().nth(PREVIEW_CHARS) {
        Some((idx, _)) => {
            let mut out = String::with_capacity(idx + '…'.len_utf8());
            out.push_str(&trimmed[..idx]);
            out.push('…');
            (Some(out), true)
        }
        None => (Some(trimmed.to_string()), false),
    }
}

impl ItemView {
    #[cfg(test)]
    pub fn from_item(item: &Item) -> Self {
        Self::into_view(item.clone())
    }

    pub fn into_view(item: Item) -> Self {
        let secret = item.secret;
        // The kind of a hidden item would tell what it holds: it is always "masqué".
        let kind = if secret {
            ContentKind::Text
        } else {
            item_kind(&item)
        };
        let rich = !secret && is_rich(&item);
        let has_markdown = !secret && item.text.as_ref().is_some_and(|t| t.markdown.is_some());
        let attachment_count = item.attachments.len();
        let archived = item.is_shown_archived();
        let can_send = can_send_to_contact(&item);
        let (preview, preview_truncated) = if secret || item.unreadable {
            (None, false)
        } else {
            item.text
                .as_ref()
                .map_or((None, false), |t| make_preview(&t.plain))
        };
        let attachments = if secret {
            Vec::new()
        } else {
            item.attachments
                .into_iter()
                .enumerate()
                .map(|(position, a)| AttachmentView {
                    name: a.name,
                    mime: a.mime,
                    size: a.size,
                    thumbnail: a.thumbnail,
                    available: a.available,
                    slot: a.slot.map_or(position, |s| s as usize),
                })
                .collect()
        };
        Self {
            id: item.id,
            kind,
            title: if secret { None } else { item.title },
            preview,
            preview_truncated,
            url: if secret { None } else { item.url },
            rich,
            has_markdown,
            source_format: if secret { None } else { item.source_format },
            attachments,
            attachment_count,
            secret,
            source_device: item.source_device,
            created_at: item.created_at,
            expires_at: item.expires_at,
            read_policy: item.read_policy,
            read: item.read,
            outgoing: item.outgoing,
            delivery: item.delivery,
            unreadable: item.unreadable,
            // An unreadable item always has a reason (never `null` on the page): a core that
            // gave none counts as "other".
            unreadable_reason: item
                .unreadable
                .then(|| item.unreadable_reason.unwrap_or(UnreadableReason::Other)),
            pinned: item.pinned,
            pinned_at: item.pinned_at,
            archived,
            archived_at: archived.then_some(item.archived_at).flatten(),
            // An accepted offer is an ordinary item: a hidden one never carries a provenance, and
            // if one ever did, it is not shown.
            provenance: if secret { None } else { item.provenance },
            can_send_to_contact: can_send,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ItemFilter {
    #[default]
    All,
    Links,
    Text,
    Files,
    Secrets,
    /// The only filter that shows archived items; they are absent from every other one.
    Archives,
}

/// Archived items belong to [`ItemFilter::Archives`] only; every other filter ("Tous"
/// included) leaves them out, so they are neither in "Récents" nor in the typed filters
/// (`FeedFiltering.matches`). A pinned item is never shown archived.
pub fn matches_filter(item: &Item, filter: ItemFilter) -> bool {
    if filter == ItemFilter::Archives {
        return item.is_shown_archived();
    }
    if item.is_shown_archived() {
        return false;
    }
    match filter {
        ItemFilter::Archives => false,
        ItemFilter::All => true,
        ItemFilter::Secrets => item.secret,
        ItemFilter::Links => !item.secret && item.url.is_some(),
        ItemFilter::Files => !item.secret && !item.attachments.is_empty(),
        ItemFilter::Text => {
            !item.secret && item.attachments.is_empty() && item.url.is_none() && item.text.is_some()
        }
    }
}

/// Pre-normalises a search query once so it can be matched across the whole feed.
pub fn normalize_query(query: &str) -> String {
    query.trim().to_lowercase()
}

fn matches_normalized_query(item: &Item, q: &str) -> bool {
    if q.is_empty() {
        return true;
    }
    let has = |s: &str| s.to_lowercase().contains(q);
    if has(&item.source_device.name) {
        return true;
    }
    if item.secret {
        return false;
    }
    // The name this person gave the contact WHEN they accepted: an accepted item is found by it ("from Léa").
    // A hidden item has none (it never carries a provenance) and is not searched here at all.
    item.provenance.as_ref().is_some_and(|p| has(&p.petname))
        || item.title.as_deref().is_some_and(has)
        || item.url.as_deref().is_some_and(has)
        || item.text.as_ref().is_some_and(|t| has(&t.plain))
        || item.attachments.iter().any(|a| has(&a.name))
}

/// Local search (case-insensitive). A hidden item is searched by its source device name
/// only: neither its title nor its content (text, link, file names) is ever searched, so
/// the search field cannot be used to guess or to confirm anything about it. Same rule as
/// Android (`FeedFiltering.kt`).
#[cfg(test)]
pub fn matches_query(item: &Item, query: &str) -> bool {
    matches_normalized_query(item, &normalize_query(query))
}

/// Filter then search (`FeedFiltering.apply`) with a pre-normalised query from [`normalize_query`].
pub fn is_listed_normalized(item: &Item, filter: ItemFilter, normalized_query: &str) -> bool {
    let searching_everywhere = filter == ItemFilter::All && !normalized_query.is_empty();
    (matches_filter(item, filter) || (searching_everywhere && item.is_shown_archived()))
        && matches_normalized_query(item, normalized_query)
}

/// Filter then search (`FeedFiltering.apply`). An archived item is "findable": while the
/// user types a search under "Tous", archived items are searched too (the card carries the
/// "Archivé" badge). With an empty search they only show under "Archives". The search rules
/// of a hidden item stay those of [`matches_query`].
#[cfg(test)]
pub fn is_listed(item: &Item, filter: ItemFilter, query: &str) -> bool {
    is_listed_normalized(item, filter, &normalize_query(query))
}

/// Number of unread items, as the tray announces it (`spec/read-contract.md` section 3). An
/// item sent from here is read until the user marks it unread; then it counts like any other.
/// An item that came with a history transfer is not "new": it counts only if the other device
/// had not read it either. Two kinds never count, because nothing on screen could ever clear them: an item
/// the user archived (it is no longer in the feed, so it is never seen) and an unreadable one
/// (a card with no content to read). Archiving still does not mark read: the item keeps its
/// dot under "Archives".
pub fn unread_count(items: &[Item]) -> usize {
    items
        .iter()
        .filter(|i| !i.read && !i.is_shown_archived() && !i.unreadable)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Attachment, TextBody};

    pub(crate) fn base() -> Item {
        Item {
            id: "i1".into(),
            title: None,
            text: None,
            url: None,
            attachments: vec![],
            secret: false,
            source_device: DeviceRef {
                id: "d".into(),
                name: "Pixel".into(),
            },
            created_at: 1,
            expires_at: None,
            read_policy: ReadPolicy::Normal,
            read: false,
            outgoing: false,
            imported: false,
            delivery: vec![],
            source_format: None,
            unreadable: false,
            unreadable_reason: None,
            pinned: false,
            pinned_at: None,
            archived: false,
            archived_at: None,
            provenance: None,
        }
    }

    fn archived(mut i: Item) -> Item {
        i.archived = true;
        i.archived_at = Some(1_700_000_000_000);
        i
    }

    fn attachment(name: &str, mime: &str) -> Attachment {
        Attachment {
            name: name.into(),
            mime: mime.into(),
            size: 1,
            path: None,
            thumbnail: None,
            available: true,
            slot: None,
        }
    }

    // ---- "Send to a contact" (the cases of Android's `ItemMenuLogicTest`) ----

    fn files_item() -> Item {
        let mut i = base();
        i.attachments = vec![attachment("devis.pdf", "application/pdf")];
        i
    }

    #[test]
    fn an_item_that_is_files_and_nothing_else_can_go_to_a_contact() {
        assert!(can_send_to_contact(&files_item()));
        assert!(ItemView::from_item(&files_item()).can_send_to_contact);
        // Several files too.
        let mut many = files_item();
        many.attachments.push(attachment("b.png", "image/png"));
        assert!(can_send_to_contact(&many));
    }

    #[test]
    fn a_hidden_or_read_once_item_never_goes_to_a_contact() {
        let mut secret = files_item();
        secret.secret = true;
        assert!(!can_send_to_contact(&secret));
        assert!(!ItemView::from_item(&secret).can_send_to_contact);
        let mut once = files_item();
        once.read_policy = ReadPolicy::AfterFirstRead;
        assert!(!can_send_to_contact(&once));
    }

    #[test]
    fn a_title_a_text_or_a_link_goes_to_a_contact_with_or_without_files() {
        assert!(can_send_to_contact(&text_item("court")));
        let mut caption = files_item();
        caption.text = Some(TextBody {
            plain: "a caption".into(),
            html: None,
            markdown: None,
        });
        assert!(can_send_to_contact(&caption));
        let mut link = base();
        link.url = Some("https://a.example".into());
        assert!(can_send_to_contact(&link));
        let mut titled = files_item();
        titled.title = Some("Devis".into());
        assert!(can_send_to_contact(&titled));
        // A hidden text never does.
        let mut hidden = text_item("motdepasse");
        hidden.secret = true;
        assert!(!can_send_to_contact(&hidden));
        // Nothing at all: nothing to send.
        assert!(!can_send_to_contact(&base()));
    }

    #[test]
    fn a_text_with_nothing_in_any_flavour_is_no_text() {
        let mut item = base();
        item.text = Some(TextBody {
            plain: " ".into(),
            html: Some(String::new()),
            markdown: Some(String::new()),
        });
        item.title = Some(String::new());
        assert!(!can_send_to_contact(&item));
    }

    #[test]
    fn an_unreadable_item_cannot_go_to_a_contact() {
        let mut item = files_item();
        item.unreadable = true;
        assert!(!can_send_to_contact(&item));
    }

    fn text_item(t: &str) -> Item {
        let mut i = base();
        i.text = Some(TextBody {
            plain: t.into(),
            html: None,
            markdown: None,
        });
        i
    }

    fn secret_item() -> Item {
        let mut i = text_item("Tr0ub4dor&3");
        i.secret = true;
        i.title = Some("banque".into());
        i.url = Some("https://banque.example/login".into());
        i
    }

    #[test]
    fn a_hidden_item_reveals_nothing_to_the_feed() {
        let mut i = secret_item();
        i.attachments = vec![attachment("releve.png", "image/png")];
        i.attachments[0].thumbnail = Some("data:image/png;base64,AAA".into());
        i.source_format = Some(SourceFormat::Markdown);
        let view = ItemView::from_item(&i);
        let json = serde_json::to_string(&view).unwrap();
        for leaked in ["Tr0ub4dor", "banque", "releve", "base64", "markdown"] {
            assert!(!json.contains(leaked), "{leaked} leaked: {json}");
        }
        assert!(view.title.is_none() && view.preview.is_none() && view.url.is_none());
        assert!(view.attachments.is_empty());
        assert_eq!(view.attachment_count, 1, "only how many files");
        assert!(view.secret && !view.rich);
        assert_eq!(view.kind, ContentKind::Text, "no hint about what it holds");
    }

    #[test]
    fn the_title_of_a_hidden_item_is_never_in_the_view_but_a_plain_title_is() {
        let mut plain = text_item("hello");
        plain.title = Some("Un titre".into());
        assert_eq!(
            ItemView::from_item(&plain).title.as_deref(),
            Some("Un titre")
        );
        let mut hidden = plain.clone();
        hidden.secret = true;
        assert_eq!(ItemView::from_item(&hidden).title, None);
    }

    #[test]
    fn a_plain_attachment_keeps_its_thumbnail_and_availability() {
        let mut i = base();
        let mut a = attachment("a.png", "image/png");
        a.thumbnail = Some("data:image/png;base64,AAA".into());
        a.available = false;
        i.attachments = vec![a];
        let v = ItemView::from_item(&i);
        assert_eq!(
            v.attachments[0].thumbnail.as_deref(),
            Some("data:image/png;base64,AAA")
        );
        assert!(!v.attachments[0].available);
        assert_eq!(v.attachment_count, 1);
    }

    #[test]
    fn the_pin_reaches_the_view() {
        let mut i = text_item("a");
        i.pinned = true;
        i.pinned_at = Some(1_700_000_000_000);
        let v = ItemView::from_item(&i);
        assert!(v.pinned);
        assert_eq!(v.pinned_at, Some(1_700_000_000_000));
        let json = serde_json::to_value(&v).unwrap();
        assert_eq!(json["pinned"], true);
        assert_eq!(json["pinnedAt"], 1_700_000_000_000i64);
        assert!(!ItemView::from_item(&text_item("b")).pinned);
    }

    #[test]
    fn the_reason_of_an_unreadable_item_reaches_the_page_as_camel_case_or_null() {
        let readable = serde_json::to_value(ItemView::from_item(&text_item("a"))).unwrap();
        assert_eq!(readable["unreadable"], false);
        assert!(readable["unreadableReason"].is_null());
        assert!(
            readable
                .as_object()
                .unwrap()
                .contains_key("unreadableReason"),
            "present even when null"
        );

        let mut i = base();
        i.unreadable = true;
        i.unreadable_reason = Some(UnreadableReason::UpdateRequired);
        let json = serde_json::to_value(ItemView::from_item(&i)).unwrap();
        assert_eq!(json["unreadable"], true);
        assert_eq!(json["unreadableReason"], "updateRequired");

        i.unreadable_reason = Some(UnreadableReason::Other);
        let json = serde_json::to_value(ItemView::from_item(&i)).unwrap();
        assert_eq!(json["unreadableReason"], "other");

        // An unreadable item never reaches the page without a reason.
        i.unreadable_reason = None;
        let json = serde_json::to_value(ItemView::from_item(&i)).unwrap();
        assert_eq!(json["unreadableReason"], "other");
        // And nothing of the item is in the view.
        let v = ItemView::from_item(&i);
        assert!(v.preview.is_none() && v.title.is_none() && v.url.is_none());
    }

    #[test]
    fn a_pin_time_up_to_2_pow_53_survives_the_json_round_trip() {
        // 2^53 - 1: the largest integer a JavaScript number holds exactly.
        const MAX: i64 = (1 << 53) - 1;
        let mut i = text_item("a");
        i.pinned = true;
        i.pinned_at = Some(MAX);
        let json = serde_json::to_string(&ItemView::from_item(&i)).unwrap();
        assert!(json.contains(&format!("\"pinnedAt\":{MAX}")));
    }

    #[test]
    fn kinds() {
        assert_eq!(item_kind(&text_item("a")), ContentKind::Text);
        let mut link = base();
        link.url = Some("https://a.org".into());
        assert_eq!(item_kind(&link), ContentKind::Link);
        let mut rich = text_item("a");
        rich.text.as_mut().unwrap().html = Some("<b>a</b>".into());
        assert_eq!(item_kind(&rich), ContentKind::RichText);
        let mut img = base();
        img.attachments = vec![attachment("a.png", "image/png")];
        assert_eq!(item_kind(&img), ContentKind::Image);
        img.attachments.push(img.attachments[0].clone());
        assert_eq!(item_kind(&img), ContentKind::Files);
    }

    #[test]
    fn preview_is_bounded() {
        let v = ItemView::from_item(&text_item(&"é".repeat(1000)));
        assert!(v.preview_truncated);
        assert_eq!(v.preview.unwrap().chars().count(), PREVIEW_CHARS + 1);
        assert!(!ItemView::from_item(&text_item("court")).preview_truncated);
    }

    #[test]
    fn the_markdown_mode_is_offered_only_with_a_markdown_representation() {
        let mut md = text_item("# T");
        md.text.as_mut().unwrap().markdown = Some("# T".into());
        assert!(ItemView::from_item(&md).has_markdown);
        let mut html = text_item("a");
        html.text.as_mut().unwrap().html = Some("<b>a</b>".into());
        let v = ItemView::from_item(&html);
        assert!(v.rich && !v.has_markdown);
        // Nothing of a hidden item, not even that it has Markdown.
        md.secret = true;
        assert!(!ItemView::from_item(&md).has_markdown);
    }

    #[test]
    fn filters() {
        let mut link = base();
        link.url = Some("https://a.org".into());
        let text = text_item("hello");
        let mut file = base();
        file.attachments = vec![attachment("a.pdf", "application/pdf")];
        let secret = secret_item();
        assert!(matches_filter(&link, ItemFilter::Links));
        assert!(!matches_filter(&link, ItemFilter::Text));
        assert!(matches_filter(&text, ItemFilter::Text));
        assert!(matches_filter(&file, ItemFilter::Files));
        assert!(matches_filter(&secret, ItemFilter::Secrets));
        assert!(!matches_filter(&secret, ItemFilter::Text));
        assert!(!matches_filter(&secret, ItemFilter::Links));
        for i in [&link, &text, &file, &secret] {
            assert!(matches_filter(i, ItemFilter::All));
        }
    }

    const ALL_FILTERS: [ItemFilter; 6] = [
        ItemFilter::All,
        ItemFilter::Links,
        ItemFilter::Text,
        ItemFilter::Files,
        ItemFilter::Secrets,
        ItemFilter::Archives,
    ];

    #[test]
    fn an_archived_item_is_only_in_the_archives_filter() {
        let mut link = base();
        link.url = Some("https://a.org".into());
        let mut file = base();
        file.attachments = vec![attachment("a.pdf", "application/pdf")];
        for plain in [archived(link), archived(text_item("hello")), archived(file)] {
            for f in ALL_FILTERS {
                assert_eq!(
                    matches_filter(&plain, f),
                    f == ItemFilter::Archives,
                    "{f:?}"
                );
            }
        }
        // A hidden archived item is not under "Secrets" either, only under "Archives".
        let hidden = archived(secret_item());
        assert!(matches_filter(&hidden, ItemFilter::Archives));
        assert!(!matches_filter(&hidden, ItemFilter::Secrets));
        assert!(!matches_filter(&hidden, ItemFilter::All));
        // Not archived: never in "Archives".
        assert!(!matches_filter(&text_item("x"), ItemFilter::Archives));
        assert!(!matches_filter(&secret_item(), ItemFilter::Archives));
    }

    #[test]
    fn a_pin_wins_over_an_archive_at_display() {
        let mut both = archived(text_item("hello"));
        both.pinned = true;
        both.pinned_at = Some(2);
        assert!(!both.is_shown_archived());
        assert!(matches_filter(&both, ItemFilter::All));
        assert!(matches_filter(&both, ItemFilter::Text));
        assert!(!matches_filter(&both, ItemFilter::Archives));
        let v = ItemView::from_item(&both);
        assert!(v.pinned && !v.archived);
        assert_eq!(v.archived_at, None);
    }

    #[test]
    fn a_search_under_all_also_finds_archived_items_but_an_empty_one_does_not() {
        let kept = archived(text_item("Réunion Lundi"));
        let recent = text_item("Réunion Mardi");
        // Empty (or blank) search: "Tous" leaves archived items out.
        assert!(!is_listed(&kept, ItemFilter::All, ""));
        assert!(!is_listed(&kept, ItemFilter::All, "   "));
        assert!(is_listed(&recent, ItemFilter::All, ""));
        // Searching under "Tous": archived items are searched too.
        assert!(is_listed(&kept, ItemFilter::All, "lundi"));
        assert!(is_listed(&recent, ItemFilter::All, "réunion"));
        assert!(!is_listed(&kept, ItemFilter::All, "mardi"));
        // A typed filter does not widen the search: archived stay out.
        assert!(!is_listed(&kept, ItemFilter::Text, "lundi"));
        // Under "Archives" only archived items, searched like the others.
        assert!(is_listed(&kept, ItemFilter::Archives, ""));
        assert!(is_listed(&kept, ItemFilter::Archives, "lundi"));
        assert!(!is_listed(&kept, ItemFilter::Archives, "mardi"));
        assert!(!is_listed(&recent, ItemFilter::Archives, "réunion"));
    }

    #[test]
    fn the_search_finds_an_accepted_item_by_the_name_of_the_contact() {
        let accepted = |name: &str| {
            let mut i = text_item("devis.pdf");
            i.provenance = Some(crate::model::Provenance {
                peer_space_id: "p".into(),
                petname: name.into(),
                level: crate::contacts::VerificationLevel::InPerson,
                accepted_at: 1,
            });
            i
        };
        let item = accepted("Léa");
        assert!(matches_query(&item, "léa"));
        assert!(matches_query(&item, "LÉA"));
        assert!(!matches_query(&item, "marc"));
        // Still found by its other fields.
        assert!(matches_query(&item, "devis"));
        assert!(is_listed(&item, ItemFilter::All, "Léa"));
        // An item that came from nobody is not found by a contact's name.
        assert!(!matches_query(&text_item("devis.pdf"), "Léa"));
    }

    #[test]
    fn a_hidden_item_is_never_found_by_a_contact_name_even_if_one_was_handed_over() {
        let mut hidden = secret_item();
        hidden.provenance = Some(crate::model::Provenance {
            peer_space_id: "p".into(),
            petname: "Léa".into(),
            level: crate::contacts::VerificationLevel::InPerson,
            accepted_at: 1,
        });
        assert!(!matches_query(&hidden, "léa"));
        assert!(matches_query(&hidden, "pixel"));
    }

    #[test]
    fn an_archived_hidden_item_is_searched_by_its_device_only() {
        let hidden = archived(secret_item());
        for q in ["tr0ub4dor", "banque", "login"] {
            assert!(!is_listed(&hidden, ItemFilter::All, q), "{q}");
            assert!(!is_listed(&hidden, ItemFilter::Archives, q), "{q}");
        }
        assert!(is_listed(&hidden, ItemFilter::All, "pixel"));
        assert!(is_listed(&hidden, ItemFilter::Archives, "pixel"));
        // The view of an archived hidden item still shows nothing of its content.
        let json = serde_json::to_string(&ItemView::from_item(&hidden)).unwrap();
        for leaked in ["Tr0ub4dor", "banque"] {
            assert!(!json.contains(leaked), "{leaked} leaked: {json}");
        }
    }

    #[test]
    fn the_archive_reaches_the_view_as_camel_case() {
        let v = ItemView::from_item(&archived(text_item("a")));
        assert!(v.archived);
        assert_eq!(v.archived_at, Some(1_700_000_000_000));
        let json = serde_json::to_value(&v).unwrap();
        assert_eq!(json["archived"], true);
        assert_eq!(json["archivedAt"], 1_700_000_000_000i64);
        let plain = serde_json::to_value(ItemView::from_item(&text_item("b"))).unwrap();
        assert_eq!(plain["archived"], false);
        assert!(plain["archivedAt"].is_null());
        // 2^53 - 1 survives the JSON round trip (spec/archive-contract.md §2).
        const MAX: i64 = (1 << 53) - 1;
        let mut i = archived(text_item("c"));
        i.archived_at = Some(MAX);
        let json = serde_json::to_string(&ItemView::from_item(&i)).unwrap();
        assert!(json.contains(&format!("\"archivedAt\":{MAX}")));
    }

    #[test]
    fn archiving_never_marks_read_but_the_tray_stops_counting_it() {
        let mut a = archived(text_item("a"));
        a.id = "a".into();
        assert!(!a.read, "archiving does not mark read");
        assert_eq!(
            unread_count(&[a]),
            0,
            "an archived item is out of the feed: nothing could clear it"
        );
    }

    #[test]
    fn search_covers_content_but_never_what_is_hidden() {
        let text = text_item("Réunion Lundi");
        assert!(matches_query(&text, "lundi"));
        assert!(matches_query(&text, "pixel"));
        assert!(!matches_query(&text, "mardi"));
        let mut secret = secret_item();
        secret.attachments = vec![attachment("releve-2026.pdf", "application/pdf")];
        // Neither the value, nor the title, nor the link, nor a file name.
        for q in ["tr0ub4dor", "banque", "login", "releve"] {
            assert!(!matches_query(&secret, q), "{q}");
        }
        // Only the source device, which is not part of the secret.
        assert!(matches_query(&secret, "pixel"));
        assert!(matches_query(&text, "  "));
    }

    #[test]
    fn unread_counts_what_is_shown_unread() {
        let mut a = base();
        let mut b = base();
        b.read = true;
        // The core gives an item sent from here as read...
        let mut c = base();
        c.outgoing = true;
        c.read = true;
        a.id = "a".into();
        assert_eq!(unread_count(&[a.clone(), b.clone(), c.clone()]), 1);
        // ...until the user marks it unread: it then counts like any other.
        c.read = false;
        assert_eq!(unread_count(&[a, b, c]), 2);
    }

    #[test]
    fn an_unreadable_item_or_an_archived_one_is_not_counted_but_a_pinned_archived_one_is() {
        let mut u = base();
        u.unreadable = true;
        let mut pinned = archived(base());
        pinned.pinned = true;
        assert_eq!(unread_count(&[u]), 0);
        assert_eq!(
            unread_count(&[pinned]),
            1,
            "a pinned item stays in the feed"
        );
    }
}
