// Unread counts, read positions, mutes and notification preferences
// (GET /v1/notifications and friends; see crates/server/src/notifications.rs).
import { ApiError } from "./client";
import type { RequestFn } from "./client";

export type NotifyMode = "all" | "mentions";
export type NotifyPrefs = { sound: boolean; system: boolean; mode: NotifyMode; spaces: boolean; dms: boolean; chat: boolean };
export const DEFAULT_NOTIFY_PREFS: NotifyPrefs = { sound: true, system: true, mode: "all", spaces: true, dms: true, chat: true };

export type RoomCount = { id: string; unread: number; mentions: number; muted: boolean };
export type SpaceCount = RoomCount & { rooms: RoomCount[] };
export type ThreadCount = { id: string; unread: number; muted: boolean };
export type ChatCount = { unread: number; muted: boolean; total: number; threads: ThreadCount[] };
export type DmCount = ThreadCount;
export type NotifyPlace =
  | { kind: "room"; spaceId: string; roomId: string }
  | { kind: "chat"; threadId: string | null }
  | { kind: "dm"; dmId: string };
export type NotifyItem = { eventId: number; place: NotifyPlace; author: string; context: string; preview: string; mention: boolean };
export type NotifySummary = {
  cursor: string; spaces: SpaceCount[]; chat: ChatCount; dms: DmCount[]; items: NotifyItem[]; prefs: NotifyPrefs;
};
export type MuteTarget =
  | { kind: "space"; space_id: string }
  | { kind: "room"; space_id: string; room_id: string }
  | { kind: "dm"; dm_id: string }
  | { kind: "chat"; thread_id: string | null };

const bad = () => new ApiError("protocol", "The server did not return notifications.");
const isObj = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v);
const count = (v: unknown) => {
  if (typeof v !== "number" || !Number.isInteger(v) || v < 0 || v > 99) throw bad();
  return v;
};
const text = (v: unknown, max: number) => {
  if (typeof v !== "string") throw bad();
  return v.length > max ? `${v.slice(0, max - 1)}…` : v;
};
const id = (v: unknown) => {
  if (typeof v !== "string" || !v || v.length > 256) throw bad();
  return v;
};
const list = (v: unknown) => {
  if (!Array.isArray(v)) throw bad();
  return v;
};

function decodeRoom(v: unknown): RoomCount {
  if (!isObj(v) || typeof v.muted !== "boolean") throw bad();
  return { id: id(v.id), unread: count(v.unread), mentions: count(v.mentions), muted: v.muted };
}

function decodeThread(v: unknown): ThreadCount {
  if (!isObj(v) || typeof v.muted !== "boolean") throw bad();
  return { id: id(v.id), unread: count(v.unread), muted: v.muted };
}

export function decodePrefs(v: unknown): NotifyPrefs {
  if (!isObj(v)) throw bad();
  const flags = ["sound", "system", "spaces", "dms", "chat"] as const;
  if (flags.some(f => typeof v[f] !== "boolean") || (v.mode !== "all" && v.mode !== "mentions")) throw bad();
  return { sound: v.sound as boolean, system: v.system as boolean, mode: v.mode, spaces: v.spaces as boolean, dms: v.dms as boolean, chat: v.chat as boolean };
}

function decodePlace(v: unknown): NotifyPlace {
  if (!isObj(v)) throw bad();
  if (v.kind === "room") return { kind: "room", spaceId: id(v.space_id), roomId: id(v.room_id) };
  if (v.kind === "chat") return { kind: "chat", threadId: v.thread_id == null ? null : id(v.thread_id) };
  if (v.kind === "dm") return { kind: "dm", dmId: id(v.dm_id) };
  throw bad();
}

function decodeItem(v: unknown): NotifyItem {
  if (!isObj(v) || typeof v.event_id !== "number" || !Number.isSafeInteger(v.event_id) || typeof v.mention !== "boolean") throw bad();
  return {
    eventId: v.event_id, place: decodePlace(v.place), author: text(v.author, 80), context: text(v.context, 160),
    preview: text(v.preview, 140), mention: v.mention,
  };
}

export function decodeSummary(v: unknown): NotifySummary {
  if (!isObj(v) || typeof v.cursor !== "string" || !/^\d+\.\d+\.\d+$/.test(v.cursor) || !isObj(v.chat)) throw bad();
  const chat = v.chat;
  if (typeof chat.muted !== "boolean") throw bad();
  return {
    cursor: v.cursor,
    spaces: list(v.spaces).map(s => {
      const room = decodeRoom(s);
      return { ...room, rooms: list((s as Record<string, unknown>).rooms).map(decodeRoom) };
    }),
    chat: { unread: count(chat.unread), muted: chat.muted, total: count(chat.total), threads: list(chat.threads).map(decodeThread) },
    dms: list(v.dms).map(decodeThread),
    items: list(v.items).slice(-20).map(decodeItem),
    prefs: decodePrefs(v.prefs),
  };
}

export function notificationsApi(request: RequestFn) {
  return {
    async notificationSummary(after?: string, signal?: AbortSignal): Promise<NotifySummary> {
      const query = after ? `?after=${encodeURIComponent(after)}` : "";
      return decodeSummary(await request("GET", `/v1/notifications${query}`, undefined, signal));
    },
    async saveNotifyPrefs(prefs: NotifyPrefs): Promise<NotifyPrefs> {
      return decodePrefs(await request("PUT", "/v1/notifications/prefs", prefs));
    },
    setMuted: (target: MuteTarget, muted: boolean) => request("PUT", "/v1/notifications/mute", { target, muted }),
    readRoom: (spaceId: string, roomId: string, lastRead: number) =>
      request("PUT", `/v1/spaces/${encodeURIComponent(spaceId)}/rooms/${encodeURIComponent(roomId)}/read`, { last_read: lastRead }),
    readChat: (threadId: string | null, lastRead: number) =>
      request("PUT", "/v1/chat/read", threadId ? { last_read: lastRead, thread_id: threadId } : { last_read: lastRead }),
  };
}
