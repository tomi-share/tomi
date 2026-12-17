/**
 * The text of a shown hidden item can be selected (a user name and a password often share one
 * note). The webview's own copy would skip the "sensitive" clipboard formats, so any copy of a
 * selection that touches such text is taken over and written by Rust, like "Copier".
 *
 * The elements showing hidden text carry `data-hidden-item="<item id>"`. The handlers are on the
 * document (App.svelte): a selection may start outside the hidden block and end inside it.
 */

import { api } from "./api";
import { feed } from "./feed.svelte";
import { msg } from "./i18n";

/** The hidden item whose shown text the current selection touches, if any. */
function selectedHiddenItem(): { id: string; text: string } | null {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  const element = [...document.querySelectorAll<HTMLElement>("[data-hidden-item]")].find((el) => range.intersectsNode(el));
  const id = element?.dataset.hiddenItem;
  return id ? { id, text: selection.toString() } : null;
}

export function copyHiddenSelection(e: ClipboardEvent): void {
  const hit = selectedHiddenItem();
  if (!hit) return;
  e.preventDefault();
  if (hit.text !== "") void feed.run(() => api.copyHiddenSelection(hit.id, hit.text), msg.card.copiedSecret);
}

/**
 * No drag to another program, and no menu of the webview (it can send a selection elsewhere):
 * what leaves a hidden text goes through the protected copy.
 */
export function keepHiddenSelection(e: DragEvent | MouseEvent): void {
  if (selectedHiddenItem()) e.preventDefault();
}
