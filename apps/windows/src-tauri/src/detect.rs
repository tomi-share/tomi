//! Content-type detection and the "looks like a secret" heuristic.
//!
//! Pure functions, no I/O. The clipboard-format signal for secrets lives in
//! [`crate::clipboard`]; this module only holds the fallback heuristic.

use std::sync::OnceLock;

use serde::Serialize;

use crate::model::SourceFormat;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ContentKind {
    Link,
    Text,
    RichText,
    Image,
    File,
    Files,
}

/// Result of analysing a pasted payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detection {
    pub kind: ContentKind,
    pub source_format: Option<SourceFormat>,
    /// Set for links (alone or with a title).
    pub url: Option<String>,
    /// Title extracted next to a link ("Page title https://...").
    pub title: Option<String>,
}

const MAX_TITLE_PREFIX_CHARS: usize = 300;

/// `Some(url)` when the whole trimmed text is one http(s) URL.
pub fn single_url(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() || t.chars().any(char::is_whitespace) {
        return None;
    }
    let u = url::Url::parse(t).ok()?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() {
        return None;
    }
    Some(t.to_string())
}

/// Recognises "Some title https://example.org" (what Chrome's share sheet produces)
/// and "Title\nhttps://example.org": a link preceded by a short title, nothing else.
pub fn link_with_title(text: &str) -> Option<(String, String)> {
    let t = text.trim();
    let idx = t.rfind(char::is_whitespace)?;
    let (prefix, last) = t.split_at(idx);
    let url = single_url(last)?;
    let title = prefix.trim();
    if title.is_empty()
        || title.chars().count() > MAX_TITLE_PREFIX_CHARS
        || title.contains("://")
        || title.lines().count() > 1
    {
        return None;
    }
    Some((title.to_string(), url))
}

/// The http(s) links written in a text, as byte ranges: what a reader expects to be able to
/// click. A link ends before the punctuation of the sentence around it ("see https://a.org.");
/// a closing parenthesis stays when it balances one inside the link. Same rule as `LinkExtractor`
/// (Android, Apple) and `linkify.ts` (the page).
pub fn url_spans(text: &str) -> Vec<std::ops::Range<usize>> {
    static URL: OnceLock<regex::Regex> = OnceLock::new();
    // The pattern is a constant verified by the unit tests below.
    let re = URL.get_or_init(|| {
        regex::Regex::new(r#"(?i)https?://[^\s<>"']+"#)
            .unwrap_or_else(|_| unreachable!("static regex"))
    });
    re.find_iter(text)
        .filter_map(|m| {
            let url = trim_trailing_punctuation(m.as_str());
            single_url(url).map(|_| m.start()..m.start() + url.len())
        })
        .collect()
}

fn trim_trailing_punctuation(url: &str) -> &str {
    const TRAILING: &str = ".,;:!?)]}>\u{2019}\u{201D}";
    let mut end = url.len();
    while let Some(last) = url[..end].chars().next_back() {
        if !TRAILING.contains(last) {
            break;
        }
        let kept = &url[..end];
        if last == ')' && kept.matches('(').count() >= kept.matches(')').count() {
            break;
        }
        end -= last.len_utf8();
    }
    &url[..end]
}

/// The signs of Markdown, one pattern each. The same patterns, in the same order, are in
/// `ContentDetectors.kt` (Android) and `ContentDetectors.swift` (Apple): keep the three aligned,
/// with the same cases in the three test suites.
const MARKDOWN_PATTERNS: [&str; 13] = [
    // Heading, bullet (task lists included), numbered line, fence, quote, table delimiter row.
    r"^[ \t]{0,3}#{1,6}[ \t]+\S",
    r"^[ \t]*[-*+][ \t]+\S",
    r"^[ \t]*\d{1,9}[.)][ \t]+\S",
    r"^[ \t]*(?:```|~~~)",
    r"^[ \t]{0,3}>[ \t]*\S",
    r"^[ \t]*\|?[ \t]*:?-+:?[ \t]*(?:\|[ \t]*:?-+:?[ \t]*)+\|?[ \t]*\r?$",
    // Link, bold (`**` and `__`), italic (`*` and `_`), strike, inline code.
    r"\[[^\]\n]+\]\([^)\s]+\)",
    r"\*\*[^*\n]+\*\*",
    r"(?:^|[^\p{L}\p{N}_])__[^\s_](?:[^_\n]*[^\s_])?__(?:$|[^\p{L}\p{N}_])",
    r"(?:^|[^\p{L}\p{N}*])\*[^\s*](?:[^*\n]*[^\s*])?\*(?:$|[^\p{L}\p{N}*])",
    r"(?:^|[^\p{L}\p{N}_])_[^\s_](?:[^_\n]*[^\s_])?_(?:$|[^\p{L}\p{N}_])",
    r"~~[^\s~](?:[^~\n]*[^\s~])?~~",
    r"`[^`\n]+`",
];

/// Wide on purpose: one sign is enough (a heading, one list line, a quote, a table, emphasis,
/// strike, inline code, a link, a fence), because a text shown raw with its `*` and `#` is the
/// common frustration and the receiver can always switch to the source. What keeps a text plain is
/// having no sign at all: an emphasis mark must hug a word on both sides (`2 * 3 * 4`, `*.txt`,
/// `snake_case` are not emphasis).
pub fn looks_like_markdown(text: &str) -> bool {
    static SET: OnceLock<regex::RegexSet> = OnceLock::new();
    // The patterns are constants verified by the unit tests below.
    SET.get_or_init(|| {
        regex::RegexSet::new(MARKDOWN_PATTERNS.map(|p| format!("(?m){p}")))
            .unwrap_or_else(|_| unreachable!("static regexes"))
    })
    .is_match(text)
}

/// How much an HTML clipboard flavour tells about the formatting of the copied text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HtmlRichness {
    /// Nothing but wrappers (`<meta><span>text</span>`): browsers add this to every copy.
    Plain,
    /// Only line and paragraph structure (`<div>`, `<p>`, `<br>`), with no formatting tag. Editors,
    /// terminals and chat windows copy raw Markdown like this: the HTML is the source text laid out
    /// in lines, not a rendering of it.
    Layout,
    /// Real formatting tags (links, emphasis, headings, lists, tables, code...).
    Formatted,
}

/// Classifies an HTML clipboard flavour. Browsers put one on every copy, even plain selections
/// (`<meta><span>text</span>`); those stay plain text.
pub fn html_richness(html: &str) -> HtmlRichness {
    const RICH: &[&str] = &[
        "a",
        "b",
        "strong",
        "i",
        "em",
        "u",
        "ul",
        "ol",
        "li",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "table",
        "pre",
        "code",
        "blockquote",
        "img",
        "hr",
    ];
    let mut rest = html;
    let mut paragraphs = 0;
    while let Some(pos) = rest.find('<') {
        rest = &rest[pos + 1..];
        let end = rest
            .bytes()
            .position(|b| !b.is_ascii_alphanumeric())
            .unwrap_or(rest.len());
        let name = &rest[..end];
        if RICH.iter().any(|r| name.eq_ignore_ascii_case(r)) {
            return HtmlRichness::Formatted;
        }
        if name.eq_ignore_ascii_case("p")
            || name.eq_ignore_ascii_case("div")
            || name.eq_ignore_ascii_case("br")
        {
            paragraphs += 1;
        }
    }
    if paragraphs >= 3 {
        HtmlRichness::Layout
    } else {
        HtmlRichness::Plain
    }
}

/// Detects the kind of a pasted or prefilled payload.
/// `file_mimes` is the MIME type of each attached file.
pub fn detect(plain: &str, html: Option<&str>, file_mimes: &[&str]) -> Detection {
    match file_mimes {
        [] => {}
        [mime] => {
            let kind = if mime.starts_with("image/") {
                ContentKind::Image
            } else {
                ContentKind::File
            };
            return Detection {
                kind,
                source_format: None,
                url: None,
                title: None,
            };
        }
        _ => {
            return Detection {
                kind: ContentKind::Files,
                source_format: None,
                url: None,
                title: None,
            }
        }
    }

    if let Some(url) = single_url(plain) {
        return Detection {
            kind: ContentKind::Link,
            source_format: None,
            url: Some(url),
            title: None,
        };
    }
    if let Some((title, url)) = link_with_title(plain) {
        return Detection {
            kind: ContentKind::Link,
            source_format: None,
            url: Some(url),
            title: Some(title),
        };
    }
    let richness = html.map_or(HtmlRichness::Plain, html_richness);
    if richness == HtmlRichness::Formatted {
        return Detection {
            kind: ContentKind::RichText,
            source_format: Some(SourceFormat::Html),
            url: None,
            title: None,
        };
    }
    // An HTML flavour made only of lines and paragraphs does not outrank Markdown syntax in the
    // plain text: the receivers would show the raw `# Title` / `- item` laid out as HTML.
    let is_markdown = looks_like_markdown(plain);
    if richness == HtmlRichness::Layout && !is_markdown {
        return Detection {
            kind: ContentKind::RichText,
            source_format: Some(SourceFormat::Html),
            url: None,
            title: None,
        };
    }
    if is_markdown {
        return Detection {
            kind: ContentKind::RichText,
            source_format: Some(SourceFormat::Markdown),
            url: None,
            title: None,
        };
    }
    Detection {
        kind: ContentKind::Text,
        source_format: Some(SourceFormat::Plain),
        url: None,
        title: None,
    }
}

// "Looks like a secret": the same rule, the same order and the same test cases as
// `SecretDetector.kt` (Android) and `SecretDetector.swift` (Apple). AGENTS.md, "Duplicated on
// purpose": a change here is made in the three in the same commit.

/// Lengths are counted in UTF-16 units, like Kotlin (`String.length`) and Swift (`utf16.count`).
const SECRET_MIN_LENGTH: usize = 8;
const SECRET_MAX_LENGTH: usize = 512;
/// A two-class token (one of them digits) counts from this length: hex digests, API keys.
const SECRET_LONG_TOKEN_LENGTH: usize = 20;
/// Well-known token prefixes, a secret from 16 UTF-16 units on.
const SECRET_TOKEN_PREFIXES: [&str; 9] = [
    "sk-",
    "ghp_",
    "gho_",
    "github_pat_",
    "xoxb-",
    "xoxp-",
    "AKIA",
    "AIza",
    "eyJ",
];
const SECRET_PREFIXED_MIN_LENGTH: usize = 16;

/// Fallback heuristic when the clipboard does not carry the "sensitive" flag: a private-key
/// block, or a single word (no whitespace, not a link, an email address or a Windows path) that
/// starts with a well-known token prefix or mixes character classes (three of lower case, upper
/// case, digits and symbols; or two with digits from 20 units on).
/// Never a certainty: the composer pre-checks "Hide content" and the box stays editable.
pub fn looks_like_secret(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return false;
    }
    if t.contains("-----BEGIN") && t.contains("PRIVATE KEY") {
        return true;
    }
    if t.chars().any(char::is_whitespace) {
        return false;
    }
    let length = t.encode_utf16().count();
    if !(SECRET_MIN_LENGTH..=SECRET_MAX_LENGTH).contains(&length) {
        return false;
    }
    if t.contains("://") || is_email(t) || is_windows_path(t) {
        return false;
    }
    if length >= SECRET_PREFIXED_MIN_LENGTH
        && SECRET_TOKEN_PREFIXES.iter().any(|p| t.starts_with(p))
    {
        return true;
    }
    let (mut lower, mut upper, mut digit, mut symbol) = (false, false, false, false);
    for c in t.chars() {
        // Outside the BMP a character is two UTF-16 surrogates, neither a letter nor a digit
        // for Kotlin: a symbol, as there.
        if u32::from(c) > 0xFFFF {
            symbol = true;
        } else if c.is_lowercase() {
            lower = true;
        } else if c.is_uppercase() {
            upper = true;
        } else if c.is_numeric() {
            // Kotlin and Swift take decimal digits only (Nd); `is_numeric` also takes the other
            // numbers (`²`, `Ⅳ`), which they count as symbols. Std Rust has no Nd test.
            digit = true;
        } else {
            symbol = true;
        }
    }
    let classes = [lower, upper, digit, symbol].iter().filter(|b| **b).count();
    classes >= 3 || (classes == 2 && digit && length >= SECRET_LONG_TOKEN_LENGTH)
}

fn is_email(text: &str) -> bool {
    static EMAIL: OnceLock<regex::Regex> = OnceLock::new();
    // The pattern is a constant verified by the unit tests below.
    EMAIL
        .get_or_init(|| {
            regex::Regex::new(r"^[^@\s]+@[^@\s]+\.[A-Za-z]{2,}$")
                .unwrap_or_else(|_| unreachable!("static regex"))
        })
        .is_match(text)
}

/// "C:\..." or "C:/...": a path copied from Explorer or a terminal is never a password.
fn is_windows_path(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(plain: &str, html: Option<&str>, files: &[&str]) -> ContentKind {
        detect(plain, html, files).kind
    }

    #[test]
    fn static_regexes_compile() {
        // Forces every lazily-built regex once.
        assert!(looks_like_markdown("# t"));
        assert!(looks_like_markdown("```\nx\n```"));
        assert!(looks_like_markdown("[a](b)"));
        assert!(looks_like_markdown("**a**"));
        assert!(looks_like_markdown("- a\n- b"));
    }

    #[test]
    fn single_http_line_is_a_link() {
        let d = detect("https://example.org/a?b=1\n", None, &[]);
        assert_eq!(d.kind, ContentKind::Link);
        assert_eq!(d.url.as_deref(), Some("https://example.org/a?b=1"));
        assert_eq!(kind("http://localhost:8080", None, &[]), ContentKind::Link);
    }

    #[test]
    fn non_http_or_multiword_is_not_a_link() {
        assert_eq!(kind("ftp://example.org/x", None, &[]), ContentKind::Text);
        assert_eq!(kind("javascript:alert(1)", None, &[]), ContentKind::Text);
        assert_eq!(
            kind("voir https://a.org et https://b.org", None, &[]),
            ContentKind::Text
        );
        assert_eq!(kind("example.org", None, &[]), ContentKind::Text);
    }

    #[test]
    fn title_plus_url_is_a_link_with_title() {
        let d = detect("Un bel article https://example.org/x", None, &[]);
        assert_eq!(d.kind, ContentKind::Link);
        assert_eq!(d.title.as_deref(), Some("Un bel article"));
        assert_eq!(d.url.as_deref(), Some("https://example.org/x"));

        let d = detect("Un bel article\nhttps://example.org/x", None, &[]);
        assert_eq!(d.title.as_deref(), Some("Un bel article"));
    }

    #[test]
    fn html_flavour_of_a_plain_copy_stays_plain() {
        let html = "<meta charset='utf-8'><span style=\"color: red\">bonjour</span>";
        assert_eq!(kind("bonjour", Some(html), &[]), ContentKind::Text);
    }

    #[test]
    fn formatted_html_is_rich_text() {
        let d = detect("Titre\n- a", Some("<h1>Titre</h1><ul><li>a</li></ul>"), &[]);
        assert_eq!(d.kind, ContentKind::RichText);
        assert_eq!(d.source_format, Some(SourceFormat::Html));
        assert_eq!(
            kind(
                "x",
                Some("<p>un <a href=\"https://a.org\">lien</a></p>"),
                &[]
            ),
            ContentKind::RichText
        );
    }

    #[test]
    fn markdown_copied_as_lines_of_html_stays_markdown() {
        // What an editor, a terminal or a chat window puts next to raw Markdown: one <div> per line.
        let plain = "# Titre\n\nDécisions : a\n\n## Conclusion";
        let html = "<div># Titre</div><div><br></div><div>Décisions : a</div><div><br></div><div>## Conclusion</div>";
        let d = detect(plain, Some(html), &[]);
        assert_eq!(d.kind, ContentKind::RichText);
        assert_eq!(d.source_format, Some(SourceFormat::Markdown));
        // Lines of HTML without Markdown syntax still count as rich text.
        let d = detect("a\nb\nc", Some("<div>a</div><div>b</div><div>c</div>"), &[]);
        assert_eq!(d.source_format, Some(SourceFormat::Html));
        // Real formatting tags win over the syntax of the plain text.
        let d = detect("# Titre", Some("<h1>Titre</h1>"), &[]);
        assert_eq!(d.source_format, Some(SourceFormat::Html));
    }

    #[test]
    fn markdown_syntax_is_rich_text_with_markdown_format() {
        let d = detect("# Titre\n\ntexte", None, &[]);
        assert_eq!(d.kind, ContentKind::RichText);
        assert_eq!(d.source_format, Some(SourceFormat::Markdown));
        assert_eq!(
            kind("voir [la doc](https://a.org/doc)", None, &[]),
            ContentKind::RichText
        );
        assert_eq!(kind("- un\n- deux", None, &[]), ContentKind::RichText);
    }

    #[test]
    fn ordinary_text_is_not_markdown() {
        let d = detect("Rendez-vous à 14h - salle 3", None, &[]);
        assert_eq!(d.kind, ContentKind::Text);
        assert_eq!(d.source_format, Some(SourceFormat::Plain));
        assert_eq!(kind("#hashtag", None, &[]), ContentKind::Text);
    }

    #[test]
    fn links_in_a_text_end_before_the_punctuation_of_the_sentence() {
        let spans = |t: &str| -> Vec<String> {
            url_spans(t).into_iter().map(|r| t[r].to_string()).collect()
        };
        assert_eq!(
            spans("voir https://example.org/a, puis http://b.org/x?y=1."),
            ["https://example.org/a", "http://b.org/x?y=1"]
        );
        assert_eq!(
            spans("(https://fr.wikipedia.org/wiki/Tomi_(ville))"),
            ["https://fr.wikipedia.org/wiki/Tomi_(ville)"]
        );
        assert_eq!(spans("« https://a.org/x »"), ["https://a.org/x"]);
        assert!(spans("ftp://a.org, example.org, https:// rien").is_empty());
    }

    /// The same two lists are in `SharePayloadParserTest.kt` and `SharePayloadParserTests.swift`.
    #[test]
    fn one_sign_of_markdown_is_enough_and_a_text_without_any_stays_plain() {
        for md in [
            "# Titre",
            "- un seul élément",
            "1. Bonjour",
            "2) deux",
            "> citation",
            "*italique*",
            "un mot en _italique_ ici",
            "__gras__",
            "~~barré~~",
            "du `code` en ligne",
            "| a | b |\n|---|---|\n| 1 | 2 |",
            "a | b\n--- | ---\n1 | 2",
            "- [ ] tâche",
            "   ```\ncode\n```",
            "~~~\ncode\n~~~",
            "**gras**",
            "voir [la doc](https://a.org/doc)",
            "(*note*)",
            "# Titre\r\n\r\ntexte",
            "a | b\r\n--- | ---\r\n1 | 2",
        ] {
            assert!(looks_like_markdown(md), "{md:?}");
        }
        for plain in [
            "Rendez-vous à 14h - salle 3",
            "#hashtag",
            "2 * 3 * 4 = 24",
            "mon_nom_de_fichier.txt",
            "snake_case_name et autre_nom",
            "*.txt et *.md",
            "a*b_c*d",
            "Bonjour,\nà demain",
            "voir https://example.org/a_b_c demain",
            "5 > 3",
            "prix : 3 ~ 4",
            "C'est l'heure",
            "a | b",
            "---",
            "3.14 est pi",
            "-5 degrés",
            "note* voir conditions*",
            "",
            "trois\nlignes\nsimples",
            "2026.12.08",
            "x = a * b; y = c * d;",
            "~approximativement~",
        ] {
            assert!(!looks_like_markdown(plain), "{plain:?}");
        }
    }

    #[test]
    fn files_are_detected_by_count_and_mime() {
        assert_eq!(kind("", None, &["image/png"]), ContentKind::Image);
        assert_eq!(kind("", None, &["application/pdf"]), ContentKind::File);
        assert_eq!(
            kind("", None, &["image/png", "image/png"]),
            ContentKind::Files
        );
        // Files win over any text flavour that came with them.
        assert_eq!(kind("photo.png", None, &["image/png"]), ContentKind::Image);
    }

    // The cases of `SecretDetectorTest.kt` (Android) and `SecretDetectorTests.swift` (Apple),
    // one for one: a change here is made there too.

    #[test]
    fn secret_mixed_single_words_are_secrets() {
        assert!(looks_like_secret("Tr0ub4dor&3"));
        assert!(looks_like_secret("  correcthorse9Battery!  "));
        assert!(looks_like_secret("p@ssw0rd"));
        assert!(looks_like_secret("kJ8#mQ2$vL9!"));
        assert!(looks_like_secret("Ab1!efgh"));
        assert!(looks_like_secret("Ab1!🔑🔑"));
    }

    #[test]
    fn secret_long_digit_tokens_are_secrets() {
        assert!(looks_like_secret("3f9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c"));
        assert!(looks_like_secret("abc123def456ghi789jk"));
        assert!(!looks_like_secret("abc123def456ghi789j"));
        assert!(looks_like_secret("123e4567-e89b-12d3-a456-426614174000"));
    }

    #[test]
    fn secret_known_prefixes_and_private_keys_are_secrets() {
        assert!(looks_like_secret("ghp_abcdefghijklmnopqrstuvwxyz"));
        assert!(looks_like_secret("  ghp_AbCdEf0123456789xyz  "));
        assert!(looks_like_secret("ghp_abcdefghijkl"));
        assert!(!looks_like_secret("ghp_abcdefghijk"));
        assert!(looks_like_secret(
            "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----"
        ));
    }

    #[test]
    fn secret_ordinary_text_is_not_a_secret() {
        assert!(!looks_like_secret("Rendez-vous demain à 14 h"));
        assert!(!looks_like_secret("bonjour"));
        assert!(!looks_like_secret("Password"));
        assert!(!looks_like_secret("crayon-lune"));
        assert!(!looks_like_secret("correct horse battery staple"));
        assert!(!looks_like_secret("Hello everyone 42!"));
        assert!(!looks_like_secret("1234567890"));
        assert!(!looks_like_secret(""));
        assert!(!looks_like_secret("   "));
    }

    #[test]
    fn secret_links_emails_and_paths_are_not_secrets() {
        assert!(!looks_like_secret("https://example.org/A1b2C3d4E5"));
        assert!(!looks_like_secret("https://example.org/a?b=1&c=2"));
        assert!(!looks_like_secret("jean.dupont42@example.org"));
        assert!(!looks_like_secret(r"C:\Users\alice\file.txt"));
        assert!(!looks_like_secret("D:/projets/Tomi2/notes.md"));
    }

    #[test]
    fn secret_too_short_or_too_long_is_not_a_secret() {
        assert!(!looks_like_secret("Ab1!"));
        assert!(!looks_like_secret("a1!"));
        assert!(!looks_like_secret("Ab1!efg"));
        assert!(looks_like_secret(&"Aa1!".repeat(128)));
        assert!(!looks_like_secret(&format!("{}x", "Aa1!".repeat(128))));
        assert!(!looks_like_secret(&"A1!".repeat(300)));
        assert!(looks_like_secret(&format!(
            "sk-proj-{}",
            "aB3dE5".repeat(25)
        )));
    }
}
