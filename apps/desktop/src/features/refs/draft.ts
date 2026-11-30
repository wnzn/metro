// A draft's tagged items: each `#label` the person picked, bound to the
// item's kind and id. Only a pick binds; typed `#text` stays text. Edits
// keep the bindings outside the edited range and drop any they touch, so a
// changed label never silently points somewhere else. The server checks
// every tag again when the message is sent and refuses a stale one.

import type { RefItem, RefKind, WireRef } from "../../api/refs";

export type RefAnchor = { readonly start: number; readonly end: number; readonly literal: string; readonly kind: RefKind; readonly id: string };
export type RefDraft = { readonly text: string; readonly anchors: readonly RefAnchor[] };
export const EMPTY_REF_DRAFT: RefDraft = { text: "", anchors: [] };
export const MAX_REFS = 16;
const MAX_LABEL = 200;

const opens = (prev: string | undefined) => prev === undefined || /[\s([{<"',;:!?*]/u.test(prev);
const closes = (rest: string) => /^[.,;:!?)\]}>"'*]*(\s|$)/u.test(rest);
const intact = (text: string, a: RefAnchor) => text.slice(a.start, a.end) === a.literal;

/** `anchors` after replacing `[from, to)` of `before` to make `text`: untouched ones kept (shifted), touched ones dropped. */
function shift(anchors: readonly RefAnchor[], before: string, text: string, from: number, to: number): RefAnchor[] {
  const delta = text.length - before.length;
  return anchors.flatMap(a => {
    const moved = a.end <= from ? a : a.start >= to ? { ...a, start: a.start + delta, end: a.end + delta } : null;
    return moved && intact(text, moved) ? [moved] : [];
  });
}

/** For a value-only change: the smallest single replacement, then [shift]. */
export function updateRefDraft(draft: RefDraft, text: string): RefDraft {
  const before = draft.text;
  if (before === text) return draft;
  if (!draft.anchors.length) return { text, anchors: [] };
  const limit = Math.min(before.length, text.length);
  let prefix = 0, suffix = 0;
  while (prefix < limit && before[prefix] === text[prefix]) prefix++;
  while (suffix < limit - prefix && before[before.length - suffix - 1] === text[text.length - suffix - 1]) suffix++;
  return { text, anchors: shift(draft.anchors, before, text, prefix, before.length - suffix) };
}

/** The `#query` being typed at `caret`, if any (not inside a tag, and not a Markdown heading's `# `). */
export function refSuggestion(draft: RefDraft, caret: number): { start: number; end: number; query: string } | null {
  const { text } = draft;
  if (caret < 1 || caret > text.length || !closes(text.slice(caret))) return null;
  const start = text.lastIndexOf("#", caret - 1);
  if (start < 0 || !opens(text[start - 1])) return null;
  const query = text.slice(start + 1, caret);
  if (/^\s|[\n\r#]/u.test(query) || query.length > 64) return null;
  if (draft.anchors.some(a => a.start < caret && start < a.end)) return null;
  return { start, end: caret, query };
}

/**
 * Bind `item` at `[start, end)` (a typed `#query`, or an empty selection to
 * insert at), writing `#name`. Null when the name can't be a label there.
 */
export function pickRef(draft: RefDraft, at: { start: number; end: number }, item: RefItem): { draft: RefDraft; caret: number } | null {
  const { text } = draft;
  const label = `#${item.name}`;
  if (at.start < 0 || at.end > text.length || at.start > at.end || /[\n\r]/.test(label) || item.name.trim() !== item.name
    || label.length > MAX_LABEL + 1 || draft.anchors.some(a => a.start < at.end && at.start < a.end && !(at.start === at.end && (at.start === a.start || at.start === a.end)))) return null;
  if (draft.anchors.length >= MAX_REFS) return null;
  const prefix = opens(text[at.start - 1]) ? "" : " ";
  const rest = text.slice(at.end);
  const suffix = rest && /^\s/u.test(rest) ? "" : " ";
  const next = text.slice(0, at.start) + prefix + label + suffix + rest;
  const start = at.start + prefix.length;
  const anchor: RefAnchor = { start, end: start + label.length, literal: label, kind: item.kind, id: item.id };
  const kept = shift(draft.anchors, text, next, at.start, at.end);
  return { draft: { text: next, anchors: [...kept, anchor].sort((a, b) => a.start - b.start) }, caret: anchor.end + suffix.length };
}

/** The draft without the tag at `start` (its label and one following space). */
export function removeRef(draft: RefDraft, start: number): RefDraft {
  const a = draft.anchors.find(x => x.start === start);
  if (!a) return draft;
  const end = a.end + (draft.text[a.end] === " " ? 1 : 0);
  const text = draft.text.slice(0, a.start) + draft.text.slice(end);
  return { text, anchors: shift(draft.anchors, draft.text, text, a.start, end) };
}

/**
 * The tags of the part `[from, from + sent.length)` of the draft that is
 * sent as `sent`, as UTF-8 byte ranges of `sent`. Null when a tag was edited
 * or falls outside what is sent (send nothing; the person re-tags).
 */
export function wireRefs(draft: RefDraft, from: number, sent: string): WireRef[] | null {
  if (draft.text.slice(from, from + sent.length) !== sent) return null;
  const encoder = new TextEncoder();
  const bytes = (s: string) => encoder.encode(s).length;
  const out: WireRef[] = [];
  for (const a of [...draft.anchors].sort((x, y) => x.start - y.start)) {
    if (!intact(draft.text, a) || a.start < from || a.end > from + sent.length) return null;
    const start = bytes(sent.slice(0, a.start - from));
    out.push({ kind: a.kind, id: a.id, start, end: start + bytes(a.literal) });
  }
  return out;
}
