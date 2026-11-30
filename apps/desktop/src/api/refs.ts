// Tagged items (`#`): files, Pages, rooms and threads, and in personal Chat
// also Spaces. The server lists what the caller may tag at a destination
// (GET /v1/refs) and checks every sent ref again; a ref only names an item,
// and opening one goes through that item's own access-checked route.

import { ApiError } from "./client";
import type { RequestFn } from "./client";

export type RefKind = "file" | "page" | "room" | "space";
export const REF_KINDS: readonly RefKind[] = ["space", "room", "page", "file"];

/** An item the caller may tag at a destination now. A room's id is `<spaceId>/<roomId>`. */
export type RefItem = {
  kind: RefKind; id: string; name: string;
  spaceId?: string; spaceName?: string; mimeType?: string;
};

/** A tag as sent: the item and the UTF-8 byte range of its `#label` in the text. */
export type WireRef = { kind: RefKind; id: string; start: number; end: number };

/** A stored tag of a message, in UTF-16 units of its text; `literal` is the `#label` as written. */
export type SentRef = { kind: RefKind; id: string; start: number; end: number; literal: string };

const object = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v);
export const isRefKind = (v: unknown): v is RefKind => typeof v === "string" && (REF_KINDS as readonly string[]).includes(v);
const goodId = (v: unknown): v is string => typeof v === "string" && v.length > 0 && v.length <= 160 && !/[\s]/.test(v);
const MAX_REFS = 16;

function readItem(v: unknown): RefItem | null {
  if (!object(v) || !isRefKind(v.kind) || !goodId(v.id) || typeof v.name !== "string" || !v.name.trim()) return null;
  const item: RefItem = { kind: v.kind, id: v.id, name: v.name };
  if (goodId(v.space_id)) item.spaceId = v.space_id;
  if (typeof v.space_name === "string") item.spaceName = v.space_name;
  if (typeof v.mime_type === "string") item.mimeType = v.mime_type;
  return item;
}

/** UTF-8 byte offset → UTF-16 offset at every code point boundary of `text`. */
function boundaries(text: string): Map<number, number> {
  const offsets = new Map([[0, 0]]);
  let bytes = 0, units = 0;
  for (const ch of text) {
    const cp = ch.codePointAt(0)!;
    bytes += cp <= 0x7f ? 1 : cp <= 0x7ff ? 2 : cp <= 0xffff ? 3 : 4;
    units += ch.length;
    offsets.set(bytes, units);
  }
  return offsets;
}

/** An event's stored refs; anything malformed drops them all, never guessed from text. */
export function readRefs(raw: unknown, text: string): SentRef[] | undefined {
  if (!Array.isArray(raw) || !raw.length || raw.length > MAX_REFS) return undefined;
  const offsets = boundaries(text);
  const out: SentRef[] = [];
  let last = 0;
  for (const r of raw) {
    if (!object(r) || !isRefKind(r.kind) || !goodId(r.id) || typeof r.start !== "number" || typeof r.end !== "number") return undefined;
    const from = offsets.get(r.start), to = offsets.get(r.end);
    if (from === undefined || to === undefined || from < last || to <= from + 1 || text[from] !== "#") return undefined;
    out.push({ kind: r.kind, id: r.id, start: from, end: to, literal: text.slice(from, to) });
    last = to;
  }
  return out;
}

/** `metro:<kind>/<id>` of an agent's link, or null. */
export function parseMetroUrl(url: string): { kind: RefKind; id: string } | null {
  const m = /^metro:([a-z]+)\/(\S{1,160})$/.exec(url);
  return m && isRefKind(m[1]) ? { kind: m[1], id: m[2]! } : null;
}

export function refsApi(request: RequestFn) {
  return {
    /** Items the caller may tag in `spaceId`'s rooms, or (none) in their personal Chat. */
    async suggestRefs(query: string, spaceId?: string, signal?: AbortSignal): Promise<RefItem[]> {
      const params = new URLSearchParams({ q: query });
      if (spaceId) params.set("space_id", spaceId);
      const v = await request("GET", `/v1/refs?${params}`, undefined, signal);
      if (!object(v) || !Array.isArray(v.items)) throw new ApiError("protocol", "Metro Server did not return items to tag.");
      return v.items.map(readItem).filter((i): i is RefItem => i !== null);
    },
  };
}
