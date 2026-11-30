// Tagged items in sent messages: a person's `#` tags (stored ranges) and an
// agent's `[label](metro:<kind>/<id>)` links (checked by the server before
// the reply was stored) render as chips. A chip opens the item through its
// own access-checked route; one the reader can't open shows its name only.
// A tagged image also shows inline, its bytes read through the Library's
// authenticated content route (never a remote URL).

import { announce, effect, signal } from "nsh";
import type { RoomEvent } from "../../api/client";
import { mediaKindOf } from "../../api/library";
import type { LibraryAsset } from "../../api/library";
import { parseMetroUrl } from "../../api/refs";
import type { RefKind } from "../../api/refs";
import { ApiError, apiClient, notice, onSessionEnd, openLocation, openPlace, selectSpace, sessionGuard, spaces } from "../../store";
import { goPages } from "../../pagesState";
import { InlineImage, MentionToken, Row } from "../../ui";
import { openAsset } from "../library/libraryState";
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

type Access = { state: "pending" } | { state: "no" } | { state: "ok"; asset?: LibraryAsset };
const access = signal<ReadonlyMap<string, Access>>(new Map());
const imageUrls = new Map<string, string>();
const imageState = signal<ReadonlyMap<string, string | "failed">>(new Map());
/** Images shown inline: at most this many bytes each. */
const MAX_INLINE_IMAGE_BYTES = 4 * 1024 * 1024;

onSessionEnd(() => {
  access.set(new Map());
  for (const url of imageUrls.values()) {
    try { URL.revokeObjectURL(url); } catch { /* already gone */ }
  }
  imageUrls.clear();
  imageState.set(new Map());
});

const keyOf = (kind: RefKind, id: string) => `${kind}:${id}`;

function settle(key: string, value: Access) {
  access.set(new Map(access()).set(key, value));
}

/** Whether the reader can open the item: local for Spaces and rooms, asked once per session for files and Pages. */
export function refAccess(kind: RefKind, id: string): Access {
  if (kind === "space") return spaces().some(s => s.id === id) ? { state: "ok" } : { state: "no" };
  if (kind === "room") return spaces().some(s => s.id === id.split("/")[0]) ? { state: "ok" } : { state: "no" };
  const key = keyOf(kind, id);
  const known = access().get(key);
  if (known) return known;
  const c = apiClient();
  if (!c) return { state: "pending" };
  const ok = sessionGuard();
  queueMicrotask(() => {
    if (access().has(key) || !ok()) return;
    settle(key, { state: "pending" });
    const probe: Promise<Access> = kind === "file"
      ? c.getAsset(id).then(asset => ({ state: "ok", asset }))
      : c.getPage(id).then(() => ({ state: "ok" }));
    probe.then(a => { if (ok()) settle(key, a); }, (e: unknown) => {
      if (!ok()) return;
      // Not found or forbidden: name only. Anything else: try again next time.
      if (e instanceof ApiError && (e.kind === "not_found" || e.status === 403)) settle(key, { state: "no" });
      else { const next = new Map(access()); next.delete(key); access.set(next); }
    });
  });
  return { state: "pending" };
}

/** Open a tagged item, checking access again on the way. */
export function openRef(kind: RefKind, id: string) {
  const a = refAccess(kind, id);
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
  const a = () => refAccess(props.piece.kind, props.piece.id);
  const label = () => props.piece.literal;
  return <MentionToken testID={props.testID} label={label()} tone={a().state === "no" ? "unavailable" : "item"}
    accessibilityLabel={a().state === "ok" ? `${label()}, ${KIND_LABEL[props.piece.kind]}. Open.` : `${label()}, ${KIND_LABEL[props.piece.kind]}`}
    onPress={a().state === "ok" ? () => openRef(props.piece.kind, props.piece.id) : undefined} />;
}

function loadImage(asset: LibraryAsset) {
  if (imageState().has(asset.id)) return;
  const c = apiClient();
  if (!c) return;
  const ok = sessionGuard();
  imageState.set(new Map(imageState()).set(asset.id, ""));
  if (asset.sizeBytes > MAX_INLINE_IMAGE_BYTES) {
    imageState.set(new Map(imageState()).set(asset.id, "failed"));
    return;
  }
  c.assetContent(asset.id).then(content => {
    if (!ok()) return;
    const url = URL.createObjectURL(new Blob([content.bytes as BlobPart], { type: asset.mimeType }));
    imageUrls.set(asset.id, url);
    imageState.set(new Map(imageState()).set(asset.id, url));
  }, () => { if (ok()) imageState.set(new Map(imageState()).set(asset.id, "failed")); });
}

/** Tagged images the reader can open, shown under the message (bounded); pressing one opens it whole. */
export function RefImages(props: { pieces: readonly RefPiece[]; eventId: number }) {
  const images = () => {
    const seen = new Set<string>();
    return props.pieces.flatMap(p => {
      if (p.kind !== "file" || seen.has(p.id)) return [];
      seen.add(p.id);
      const a = refAccess(p.kind, p.id);
      return a.state === "ok" && a.asset && mediaKindOf(a.asset.mimeType) === "image" ? [{ asset: a.asset, label: p.literal }] : [];
    }).slice(0, 4);
  };
  effect(() => { for (const i of images()) loadImage(i.asset); });
  return (
    <If when={images().length > 0}>
      <Row gap={2} wrap testID={`ref-images:${props.eventId}`}>
        <Each of={images()} key={i => i.asset.id}>
          {i => {
            const src = () => imageState().get(i().asset.id);
            return <If when={src() && src() !== "failed" ? src() : null}>
              {url => <InlineImage src={url()} testID={`ref-image:${props.eventId}:${i().asset.id}`}
                accessibilityLabel={`${i().asset.name}. Open image.`}
                onPress={() => { openPlace("library"); openAsset(i().asset); }}
                onError={() => { imageState.set(new Map(imageState()).set(i().asset.id, "failed")); announce(`${i().asset.name} couldn't be shown.`); }} />}
            </If>;
          }}
        </Each>
      </Row>
    </If>
  );
}
