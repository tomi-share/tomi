//! File names, types and the message of a received offer (`spec/contacts-v1.md` §7.1, §7.4).
//!
//! A name in a manifest is chosen by the sender: it is shown to the recipient before any consent
//! and later written into an item, so it goes through [`sanitize_name`]. The type of a file is
//! never declared by the sender: [`mime_for`] derives it locally from the sanitised extension, with
//! a fixed table that never types anything that renders active content or executes.
//!
//! Both are pure functions, with no Unicode normalisation library (vectors `names.json`).

/// The name given to a file whose sanitised name is empty.
pub const FALLBACK_FILE_NAME: &str = "file";
/// Longest sanitised name, in UTF-8 bytes.
pub const FILE_NAME_MAX_BYTES: usize = 255;
/// Longest extension kept when a name is cut, dot included.
const EXTENSION_KEEP_MAX: usize = 16;

/// The format characters dropped from a name: soft hyphen, Arabic letter mark, Mongolian vowel
/// separator, zero-width and directional marks, the bidirectional embeddings and overrides, the
/// invisible operators, the byte order mark and the interlinear annotation characters.
fn is_format_char(c: char) -> bool {
    matches!(u32::from(c),
        0x00AD | 0x061C | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F
        | 0xFEFF | 0xFFF9..=0xFFFB)
}

fn is_dropped(c: char) -> bool {
    (c.is_control() && !c.is_whitespace()) || is_format_char(c) || matches!(c, '/' | '\\' | ':')
}

/// The characters that reorder text (directional marks, embeddings, overrides and isolates): dropped
/// from the message of an offer, so that a sender cannot make a link or a word read otherwise than it
/// is. The other format characters (the zero-width joiner of an emoji) stay.
fn is_bidi_control(c: char) -> bool {
    matches!(u32::from(c), 0x061C | 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069)
}

/// What a link of a message never holds (`contacts-v1.md` §7.1): the reordering characters and the
/// invisible ones (zero-width space, joiners, word joiner, byte order mark, soft hyphen, Mongolian
/// vowel separator), which would make a link read otherwise than where it goes. A sender drops them;
/// a reader refuses a link that has one.
pub fn is_hidden_in_link(c: char) -> bool {
    is_bidi_control(c)
        || matches!(
            u32::from(c),
            0x00AD | 0x180E | 0x200B..=0x200D | 0x2060..=0x2064 | 0xFEFF
        )
}

/// The title of a message (`contacts-v1.md` §7.1): the reordering and control characters are
/// dropped, every run of white space is one space, both ends are trimmed. `None` if nothing is left.
pub fn sanitize_title(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for c in raw.chars() {
        if is_bidi_control(c) || (c.is_control() && !c.is_whitespace()) {
            continue;
        }
        if c.is_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(c);
    }
    (!out.is_empty()).then_some(out)
}

/// The text of a message (`contacts-v1.md` §7.1): the reordering characters and the control
/// characters other than line feed and tab are dropped (a carriage return included, so `\r\n` is one
/// line break), and white space is trimmed at both ends. `None` if nothing is left.
pub fn sanitize_text(raw: &str) -> Option<String> {
    let kept: String = raw
        .chars()
        .filter(|&c| !is_bidi_control(c) && (!c.is_control() || c == '\n' || c == '\t'))
        .collect();
    let kept = kept.trim();
    (!kept.is_empty()).then(|| kept.to_owned())
}

/// A Windows reserved device name: `CON`, `PRN`, `AUX`, `NUL`, `COM1` to `COM9`, `LPT1` to `LPT9`.
fn is_reserved_stem(stem: &str) -> bool {
    let up = stem.to_ascii_uppercase();
    if matches!(up.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let b = up.as_bytes();
    b.len() == 4 && (up.starts_with("COM") || up.starts_with("LPT")) && matches!(b[3], b'1'..=b'9')
}

/// Cuts `s` to `max` bytes on a character boundary.
pub(crate) fn cut_on_boundary(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Sanitises a file name coming from a sender (`contacts-v1.md` §7.1).
///
/// Drops control characters, the format characters (including the bidirectional overrides) and the
/// path characters `/`, `\` and `:`; turns every run of white space into one space; trims spaces
/// and dots at both ends; prefixes `_` to a Windows reserved device name (the part before the
/// **first** dot); cuts a name longer than 255 bytes before its extension (the last dot, if the
/// extension is at most 16 bytes) on a character boundary; an empty result is `file`.
pub fn sanitize_name(raw: &str) -> String {
    let mut name = String::with_capacity(raw.len().min(FILE_NAME_MAX_BYTES * 2));
    let mut pending_space = false;
    for c in raw.chars() {
        if is_dropped(c) {
            continue;
        }
        if c.is_whitespace() || c.is_control() {
            pending_space = true;
            continue;
        }
        if pending_space && !name.is_empty() {
            name.push(' ');
        }
        pending_space = false;
        name.push(c);
    }
    let mut name = name.trim_matches([' ', '.']).to_owned();
    let stem = name.split('.').next().unwrap_or_default();
    if is_reserved_stem(stem) {
        name.insert(0, '_');
    }
    if name.len() > FILE_NAME_MAX_BYTES {
        let ext = name
            .rfind('.')
            .filter(|&i| name.len() - i <= EXTENSION_KEEP_MAX)
            .map(|i| name[i..].to_owned())
            .unwrap_or_default();
        let base = &name[..name.len() - ext.len()];
        let kept = cut_on_boundary(base, FILE_NAME_MAX_BYTES - ext.len());
        name = format!("{}{}", kept.trim_end_matches([' ', '.']), ext);
    }
    if name.is_empty() {
        FALLBACK_FILE_NAME.to_owned()
    } else {
        name
    }
}

/// The type of a file derived locally from the extension of its (sanitised) name, case
/// insensitive (`contacts-v1.md` §7.4). Anything outside the table, and every HTML, SVG or script
/// type, is `application/octet-stream`. The table may only grow with types that neither render
/// active content nor execute.
pub fn mime_for(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("txt") => "text/plain",
        Some("md") => "text/markdown",
        Some("csv") => "text/csv",
        Some("json") => "application/json",
        Some("zip") => "application/zip",
        Some("mp3") => "audio/mpeg",
        Some("mp4") => "video/mp4",
        _ => "application/octet-stream",
    }
}
