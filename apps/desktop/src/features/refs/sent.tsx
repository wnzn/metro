// Tagged items in sent messages: a person's `#` tags (stored ranges) and an
// agent's `[label](metro:<kind>/<id>)` links (checked by the server before
// the reply was stored) render as chips. A chip opens the item through its
// own access-checked route; one the reader can't open shows its name only.
// A tagged image also shows inline, its bytes read through the Library's
// authenticated content route (never a remote URL).

import { effect, lifecycle, signal, untracked } from "nsh";
import type { RoomEvent } from "../../api/client";
import { mediaKindOf } from "../../api/library";
import type { LibraryAsset } from "../../api/library";
import { parseMetroUrl } from "../../api/refs";
import type { RefKind } from "../../api/refs";
import { ApiError, apiClient, notice, onSessionEnd, onSpacePurged, openLocation, openPlace, readHostedAccess, selectSpace, sessionGuard, spaces } from "../../store";
import { goPages } from "../../pagesState";
import { InlineImage, InlineImageStatus, MentionToken, Row } from "../../ui";
import { onAssetRemoved, openAsset } from "../library/libraryState";
import { KIND_LABEL } from "./RefPicker";

/** One chip's place in a message's text, in UTF-16 units; `literal` is shown. */
export type RefPiece = { start: number; end: number; literal: string; kind: RefKind; id: string };

const LINK = /\[([^\[\]\n]{1,200})\]\(metro:([a-z]+)\/([^\s()]{1,160})\)/g;

/** Fenced blocks and inline code spans of `text`: links there are code, not chips. */
function codeRanges(text: string): { start: number; end: number }[] {
  const out: { start: number; end: number }[] = [];
  for (const m of text.matchAll(/^```[^\n]*\n[\s\S]*?(?:^```[^\n]*$|(?![\s\S]))/gm)) out.push({ start: m.index, end: m.index + m[0].length });
  for (const m of text.matchAll(/`[^`\n]+`/g)) out.push({ start: m.index, end: m.index + m[0].length });
  return out;
}

/** The chips of `event`: a person's stored tags, or an agent reply's `metro:` links. */
export function refPieces(event: RoomEvent): RefPiece[] {
  if (event.kind === "message") return (event.refs ?? []).map(r => ({ ...r }));
  if (event.kind !== "agent") return [];
  const code = codeRanges(event.text);
  const out: RefPiece[] = [];
  for (const m of event.text.matchAll(LINK)) {
    const target = parseMetroUrl(`metro:${m[2]}/${m[3]}`);
    const start = m.index, end = start + m[0].length;
    if (!target || code.some(c => c.start < end && start < c.end)) continue;
    out.push({ start, end, literal: m[1]!.trim() || m[1]!, kind: target.kind, id: target.id });
  }
  return out;
}

// ---- Access, as the reader can open it now ----

type Access = { state: "pending" } | { state: "no" } | { state: "ok"; asset?: LibraryAsset; spaceId?: string | null };
type Preview = { state: "loading" | "unavailable" } | { state: "ready"; url: string };
const PENDING: Access = { state: "pending" };
const UNAVAILABLE: Access = { state: "no" };
// Mounted chips share metadata. Mounted previews share at most 16 URLs
// (including pending reads), each with at most 4 MiB of compressed bytes.
const MAX_INLINE_IMAGE_BYTES = 4 * 1024 * 1024;
const MAX_INLINE_IMAGES = 16;
const RECHECK_MS = 15_000;
const keyOf = (kind: RefKind, id: string) => `${kind}:${id}`;
type Entry = ReturnType<typeof newEntry>;
const entries = new Map<string, Entry>();
const previews = new Set<Entry>();
let recheck: ReturnType<typeof setInterval> | undefined;

function newEntry(kind: "file" | "page", id: string) {
  return {
    kind, id, refs: 0, imageRefs: 0, access: signal<Access>(PENDING),
    preview: signal<Preview>({ state: "loading" }), spaceId: undefined as string | null | undefined,
    probe: undefined as AbortController | undefined, image: undefined as AbortController | undefined,
    url: undefined as string | undefined,
  };
}

function releaseImage(entry: Entry, state: "loading" | "unavailable" = "loading") {
  entry.image?.abort();
  entry.image = undefined;
  if (entry.url) URL.revokeObjectURL(entry.url);
  entry.url = undefined;
  previews.delete(entry);
  entry.preview.set({ state });
  if (!previews.size && recheck !== undefined) {
    clearInterval(recheck);
    recheck = undefined;
  }
}

function invalidate(entry: Entry) {
  entry.probe?.abort();
  entry.probe = undefined;
  releaseImage(entry, "unavailable");
  entry.access.set(UNAVAILABLE);
}

onAssetRemoved(id => {
  const entry = entries.get(keyOf("file", id));
  if (entry) invalidate(entry);
});
onSpacePurged(sid => {
  for (const entry of entries.values()) {
    if (entry.spaceId === sid) invalidate(entry);
    // A first probe hasn't revealed its Space yet. Discard that answer
    // and ask again after the purge so it can't reintroduce old access.
    else if (entry.spaceId === undefined && entry.probe) {
      entry.probe.abort();
      entry.probe = undefined;
      queueMicrotask(() => { if (entries.get(keyOf(entry.kind, entry.id)) === entry) void probe(entry); });
    }
  }
});
onSessionEnd(() => {
  for (const entry of entries.values()) invalidate(entry);
  entries.clear();
});

async function probe(entry: Entry) {
  const c = apiClient();
  if (!c || entry.probe) return;
  const live = sessionGuard(entry.spaceId ?? undefined);
  const ctl = new AbortController();
  entry.probe = ctl;
  try {
    const result: Extract<Access, { state: "ok" }> = entry.kind === "file"
      ? await readHostedAccess(c, () => c.getAsset(entry.id, ctl.signal)).then(asset => ({ state: "ok", asset, spaceId: asset.spaceId }))
      : await readHostedAccess(c, () => c.getPage(entry.id, ctl.signal)).then(page => ({ state: "ok", spaceId: page.space_id }));
    if (!live() || ctl.signal.aborted) return;
    entry.spaceId = result.spaceId;
    if (entry.spaceId && !spaces().some(s => s.id === entry.spaceId)) invalidate(entry);
    else if (entry.access().state !== "ok") entry.access.set(result);
  } catch {
    if (live() && !ctl.signal.aborted) invalidate(entry);
  } finally {
    if (entry.probe === ctl) entry.probe = undefined;
  }
}

function retain(kind: "file" | "page", id: string) {
  const key = keyOf(kind, id);
  let entry = entries.get(key);
  if (!entry) {
    entry = newEntry(kind, id);
    entries.set(key, entry);
    void probe(entry);
  }
  entry.refs++;
  return entry;
}

function release(entry: Entry) {
  if (--entry.refs > 0) return;
  const key = keyOf(entry.kind, entry.id);
  if (entries.get(key) === entry) entries.delete(key);
  entry.probe?.abort();
  releaseImage(entry);
}

function localAccess(kind: "space" | "room", id: string): Access {
  const sid = kind === "space" ? id : id.split("/")[0];
  return spaces().some(s => s.id === sid) ? { state: "ok" } : UNAVAILABLE;
}

/** Open a tagged item, checking access again on the way. */
function openRef(kind: RefKind, id: string, a: Access) {
  if (a.state !== "ok") {
    notice.set(`You can't open this ${KIND_LABEL[kind].toLowerCase()}.`);
    return;
  }
  if (kind === "space") void selectSpace(id);
  else if (kind === "room") {
    const [spaceId, roomId] = id.split("/");
    void openLocation({ spaceId: spaceId!, roomId: roomId! });
  } else if (kind === "page") goPages({ kind: "page", id });
  else if (a.asset) {
    openPlace("library");
    openAsset(a.asset);
  }
}

/** A chip for one tagged item. */
export function RefToken(props: { piece: RefPiece; testID: string }) {
  const entry = signal<Entry | null>(null);
  effect(() => {
    const { kind, id } = props.piece;
    if (kind === "space" || kind === "room") return;
    const held = untracked(() => retain(kind, id));
    entry.set(held);
    return () => { release(held); entry.set(null); };
  });
  const a = () => {
    const { kind, id } = props.piece;
    if (kind === "space" || kind === "room") return localAccess(kind, id);
    const held = entry();
    return held?.id === id && held.kind === kind ? held.access() : PENDING;
  };
  const label = () => props.piece.literal;
  const accessible = () => `${label()}, ${KIND_LABEL[props.piece.kind]}. ${a().state === "ok" ? "Open." : a().state === "pending" ? "Checking access." : "Unavailable."}`;
  return <MentionToken testID={props.testID} label={label()} tone={a().state === "ok" ? "item" : "unavailable"}
    accessibilityLabel={accessible()}
    onPress={a().state === "ok" ? () => openRef(props.piece.kind, props.piece.id, a()) : undefined} />;
}

function loadImage(entry: Entry, asset: LibraryAsset) {
  const c = apiClient();
  if (!c || previews.size >= MAX_INLINE_IMAGES || asset.sizeBytes > MAX_INLINE_IMAGE_BYTES) {
    entry.preview.set({ state: "unavailable" });
    return;
  }
  const live = sessionGuard(asset.spaceId ?? undefined);
  const ctl = new AbortController();
  entry.image = ctl;
  previews.add(entry);
  recheck ??= setInterval(() => {
    if (lifecycle() === "active") for (const entry of previews) void probe(entry);
  }, RECHECK_MS);
  entry.preview.set({ state: "loading" });
  const active = () => live() && !ctl.signal.aborted;
  void (async () => {
    try {
      const content = await readHostedAccess(c, () => c.assetContentPart(asset.id, MAX_INLINE_IMAGE_BYTES, ctl.signal));
      if (!active()) return;
      // A response already in flight can outlive remote deletion.
      const current = await readHostedAccess(c, () => c.getAsset(asset.id, ctl.signal));
      if (!active()) return;
      if (current.spaceId !== asset.spaceId || (current.spaceId && !spaces().some(s => s.id === current.spaceId))) {
        invalidate(entry);
        return;
      }
      if (!content.whole) { releaseImage(entry, "unavailable"); return; }
      const url = URL.createObjectURL(new Blob([content.bytes as BlobPart], { type: asset.mimeType }));
      entry.url = url;
      entry.preview.set({ state: "ready", url });
    } catch (e: unknown) {
      if (!active()) return;
      if (e instanceof ApiError && (e.status === 404 || e.status === 403)) invalidate(entry);
      else releaseImage(entry, "unavailable");
    }
  })();
}

function RefPreview(props: { entry: Entry; asset: LibraryAsset; eventId: number }) {
  effect(() => {
    const { entry, asset } = props;
    if (++entry.imageRefs === 1) untracked(() => loadImage(entry, asset));
    return () => { if (--entry.imageRefs === 0) releaseImage(entry); };
  });
  const preview = () => props.entry.preview();
  const src = () => {
    const value = preview();
    return value.state === "ready" ? value.url : null;
  };
  return (
    <If when={src()} else={
      <InlineImageStatus text={preview().state === "loading" ? "Loading preview…" : "Preview unavailable"}
        accessibilityLabel={`${props.asset.name}. ${preview().state === "loading" ? "Loading preview." : "Preview unavailable."}`} />
    }>
      {url => <InlineImage src={url()} testID={`ref-image:${props.eventId}:${props.asset.id}`}
        accessibilityLabel={`Open image: ${props.asset.name}`}
        onPress={() => openRef("file", props.asset.id, props.entry.access())}
        onError={() => releaseImage(props.entry, "unavailable")} />}
    </If>
  );
}

/** Tagged images the reader can open, shown under the message (bounded); pressing one opens it whole. */
export function RefImages(props: { pieces: readonly RefPiece[]; eventId: number }) {
  const held = signal<Entry[]>([]);
  effect(() => {
    const ids = new Set(props.pieces.filter(p => p.kind === "file").map(p => p.id));
    const next = untracked(() => [...ids].map(id => retain("file", id)));
    held.set(next);
    return () => { for (const entry of next) release(entry); };
  });
  const images = () => held().flatMap(entry => {
    const a = entry.access();
    return a.state === "ok" && a.asset && mediaKindOf(a.asset.mimeType) === "image" ? [{ entry, asset: a.asset }] : [];
  }).slice(0, 4);
  return (
    <If when={images().length > 0}>
      <Row gap={2} wrap testID={`ref-images:${props.eventId}`}>
        <Each of={images()} key={i => i.asset.id}>
          {i => <RefPreview entry={i().entry} asset={i().asset} eventId={props.eventId} />}
        </Each>
      </Row>
    </If>
  );
}
