/**
 * The http(s) links written in a plain text, so that the page can make them clickable. Same rule
 * as `url_spans` in `detect.rs` (which does it for rendered Markdown) and `LinkExtractor` on
 * Android and Apple: a link ends before the punctuation of the sentence around it, and a closing
 * parenthesis stays when it balances one inside the link.
 */
export interface TextPart {
  text: string;
  /** Set when this part is a link. */
  url?: string;
}

const URL_PATTERN = /https?:\/\/[^\s<>"']+/gi;
const TRAILING = ".,;:!?)]}>’”";

function count(text: string, char: string): number {
  return text.split(char).length - 1;
}

function trimTrailing(url: string): string {
  let end = url.length;
  while (end > 0 && TRAILING.includes(url[end - 1])) {
    const kept = url.slice(0, end);
    if (url[end - 1] === ")" && count(kept, "(") >= count(kept, ")")) break;
    end--;
  }
  return url.slice(0, end);
}

function isHttpUrl(value: string): boolean {
  try {
    const parsed = new URL(value);
    return (parsed.protocol === "http:" || parsed.protocol === "https:") && parsed.hostname !== "";
  } catch {
    return false;
  }
}

/** `text` cut into plain parts and links, in order. A text without a link is one part. */
export function linkParts(text: string): TextPart[] {
  const parts: TextPart[] = [];
  let at = 0;
  for (const match of text.matchAll(URL_PATTERN)) {
    const url = trimTrailing(match[0]);
    if (!isHttpUrl(url)) continue;
    const start = match.index ?? 0;
    if (start > at) parts.push({ text: text.slice(at, start) });
    parts.push({ text: url, url });
    at = start + url.length;
  }
  if (at < text.length || parts.length === 0) parts.push({ text: text.slice(at) });
  return parts;
}
