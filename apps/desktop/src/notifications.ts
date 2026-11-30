// Unread counts, mutes, Metro's sound and system notifications.
//
// - One read (GET /v1/notifications) gives every count the navigation shows:
//   Spaces, their rooms and threads, the Chat and its threads, DMs. It
//   repeats every few seconds while signed in (less often while the app is
//   in the background) and never once per conversation.
// - After the first read, each read also returns the new messages worth a
//   notification since the last one: never the person's own, nothing muted,
//   nothing they can't read (the server checks access on every read).
//   Messages in a conversation on screen while the app is in use are
//   skipped; the rest play Metro's sound (Settings → Notifications) and,
//   while the app isn't in use, show a system notification (in the web app,
//   a browser notification, once the person allowed them from Settings).
// - What's on screen while the app is in use is marked read on the server.
// - Signing out forgets all of it, removes the app's notifications and
//   clears the icon's count.

import { batch, computed, effect, lifecycle, Notifications, signal, Sound, untracked } from "nsh";
import type { NotificationPermission } from "nsh";
import notifySound from "../assets/sounds/notify.wav";
import { DEFAULT_NOTIFY_PREFS } from "./api/notifications";
import type { MuteTarget, NotifyItem, NotifyPlace, NotifyPrefs, NotifySummary } from "./api/notifications";
import { isWebApp } from "./platform";
import {
  ApiError, apiClient, isAborted, mainPlace, me, onScreen, onSessionEnd, openLocation, readHostedAccess, settingsOpen,
} from "./store";
import { activeDm, dms, openDm, openMessages } from "./features/dms/state";

export type { NotifyPrefs };

const ACTIVE_MS = 5_000;
const BACKGROUND_MS = 15_000;
/** System notifications per read; more become one summary. */
const MAX_SHOWN = 3;
const MAX_TITLE = 80;

export const notifySummary = signal<NotifySummary | null>(null);
/** The server has no notifications API (an older one answered 404). */
export const notifyUnsupported = signal(false);
export const notifyPrefs = computed<NotifyPrefs>(() => notifySummary()?.prefs ?? DEFAULT_NOTIFY_PREFS);
/** Whether this app may show notifications (`unknown` until asked). */
export const notifyPermission = signal<NotificationPermission | "unknown">("unknown");

let cursor: string | null = null;
let reading: Promise<void> | null = null;
let generation = 0;
const sentRead = new Map<string, number>();

// ------------------------------------------------------------------ counts

export type Unread = { count: number; mention: boolean };
const none: Unread = { count: 0, mention: false };

export const spaceUnread = (spaceId: string): Unread & { muted: boolean } => {
  const s = notifySummary()?.spaces.find(x => x.id === spaceId);
  return s ? { count: s.unread, mention: s.mentions > 0, muted: s.muted } : { ...none, muted: false };
};
/** A room or thread: `muted` is its own mute; a muted Space shows no count for its rooms either. */
export const roomUnread = (spaceId: string, roomId: string): Unread & { muted: boolean } => {
  const s = notifySummary()?.spaces.find(x => x.id === spaceId);
  const r = s?.rooms.find(x => x.id === roomId);
  const silent = !!r?.muted || !!s?.muted;
  return { count: silent ? 0 : r?.unread ?? 0, mention: !silent && (r?.mentions ?? 0) > 0, muted: !!r?.muted };
};
/** The main Chat; with `withThreads`, its threads too (shown while they are hidden). */
export const chatUnread = (withThreads: boolean): Unread & { muted: boolean } => {
  const c = notifySummary()?.chat;
  const count = c ? (withThreads ? c.total : c.muted ? 0 : c.unread) : 0;
  return { count, mention: false, muted: !withThreads && !!c?.muted };
};
export const chatThreadUnread = (threadId: string): Unread & { muted: boolean } => {
  const t = notifySummary()?.chat.threads.find(x => x.id === threadId);
  return { count: t?.unread ?? 0, mention: false, muted: !!t?.muted };
};
export const dmMuted = (dmId: string) => !!notifySummary()?.dms.find(x => x.id === dmId)?.muted;
/** Direct messages not muted (from the DM list, which marks the open one read). */
export const dmUnreadUnmuted = computed(() => dms().reduce((sum, dm) => sum + (dmMuted(dm.id) ? 0 : dm.unread), 0));
/** Everything unread and not muted, for the app icon. */
export const totalUnread = computed(() => {
  const s = notifySummary();
  if (!s) return 0;
  return s.spaces.reduce((n, x) => n + x.unread, 0) + s.chat.total + dmUnreadUnmuted();
});

// ------------------------------------------------------------------ reads

function placeKey(place: NotifyPlace): string {
  if (place.kind === "room") return JSON.stringify(["room", place.spaceId, place.roomId]);
  if (place.kind === "chat") return JSON.stringify(["chat", place.threadId]);
  return JSON.stringify(["dm", place.dmId]);
}

function parseKey(key: string): NotifyPlace | null {
  try {
    const v = JSON.parse(key) as unknown[];
    const str = (x: unknown) => typeof x === "string" && x.length > 0 && x.length <= 256;
    if (v[0] === "room" && str(v[1]) && str(v[2])) return { kind: "room", spaceId: v[1] as string, roomId: v[2] as string };
    if (v[0] === "chat" && (v[1] === null || str(v[1]))) return { kind: "chat", threadId: v[1] as string | null };
    if (v[0] === "dm" && str(v[1])) return { kind: "dm", dmId: v[1] as string };
  } catch {
    /* not one of ours */
  }
  return null;
}

/** Someone is looking at `place` in this app now. */
function looking(place: NotifyPlace): boolean {
  if (lifecycle() !== "active" || settingsOpen()) return false;
  if (place.kind === "dm") return mainPlace() === "dm" && activeDm()?.id === place.dmId;
  return onScreen().some(v => v.kind === "room"
    ? place.kind === "room" && v.spaceId === place.spaceId && v.roomId === place.roomId
    : place.kind === "chat" && v.threadId === place.threadId);
}

/** A read just sent: show it as read now, before the next summary says so. */
function clearLocally(place: NotifyPlace) {
  const s = notifySummary();
  if (!s) return;
  if (place.kind === "room") {
    notifySummary.set({
      ...s,
      spaces: s.spaces.map(x => {
        if (x.id !== place.spaceId) return x;
        const room = x.rooms.find(r => r.id === place.roomId);
        if (!room || !room.unread) return x;
        const counted = !room.muted && !x.muted;
        return {
          ...x,
          unread: counted ? Math.max(0, x.unread - room.unread) : x.unread,
          mentions: counted ? Math.max(0, x.mentions - room.mentions) : x.mentions,
          rooms: x.rooms.map(r => r.id === place.roomId ? { ...r, unread: 0, mentions: 0 } : r),
        };
      }),
    });
  } else if (place.kind === "chat") {
    const before = place.threadId ? s.chat.threads.find(t => t.id === place.threadId) : { unread: s.chat.unread, muted: s.chat.muted };
    if (!before?.unread) return;
    notifySummary.set({
      ...s,
      chat: {
        ...s.chat,
        unread: place.threadId ? s.chat.unread : 0,
        total: before.muted ? s.chat.total : Math.max(0, s.chat.total - before.unread),
        threads: s.chat.threads.map(t => t.id === place.threadId ? { ...t, unread: 0 } : t),
      },
    });
  }
}

async function poll() {
  const api = apiClient();
  if (!api || notifyUnsupported() || reading) return reading ?? undefined;
  const gen = generation;
  const after = cursor;
  const current = () => apiClient() === api && gen === generation;
  reading = (async () => {
    try {
      const summary = await readHostedAccess(api, () => api.notificationSummary(after ?? undefined));
      if (!current()) return;
      cursor = summary.cursor;
      batch(() => {
        notifySummary.set(summary);
        // Shown on screen now: read, whatever the server counted a moment ago.
        for (const v of onScreen()) if (lifecycle() === "active" && !settingsOpen()) clearLocally(v.kind === "room" ? v : { kind: "chat", threadId: v.threadId });
      });
      if (after) deliver(summary.items, summary.prefs);
    } catch (error) {
      if (!current() || isAborted(error)) return;
      if (error instanceof ApiError && error.kind === "not_found") notifyUnsupported.set(true);
    } finally {
      reading = null;
    }
  })();
  return reading;
}

/** Ask for a summary now (after a mute, a send, a new conversation). */
export function refreshNotifications() {
  void poll();
}

// ------------------------------------------------------------------ delivery

let sound: Promise<Sound | null> | undefined;
let lastSound = 0;
function playSound() {
  const now = Date.now();
  if (now - lastSound < 1500) return;
  lastSound = now;
  sound ??= Sound.load(notifySound).catch(() => null);
  void sound.then(s => {
    try {
      s?.play({ volume: 0.7 });
    } catch {
      /* a sound that can't play is silence */
    }
  });
}

/** Plays Metro's notification sound once (Settings' preview). */
export function previewSound() {
  lastSound = 0;
  playSound();
}

const bound = (text: string, max: number) => text.length > max ? `${text.slice(0, max - 1)}…` : text;

/** What a system notification says: who and where, and the start of the message. */
export function notificationText(item: NotifyItem): { title: string; body: string } {
  const where = item.context ? ` · ${item.context}` : "";
  return { title: bound(`${item.author || "Metro"}${where}`, MAX_TITLE), body: bound(item.preview, 140) };
}

function show(id: string, title: string, body: string) {
  try {
    // Silent: Metro's own sound plays (or not) by the person's setting.
    void Notifications.show({ id, title, body, silent: true }).catch(() => {});
  } catch {
    /* not available here */
  }
}

/** Exported for tests: what one read's new items lead to. */
export function deliver(items: readonly NotifyItem[], prefs: NotifyPrefs) {
  const fresh = items.filter(i => !looking(i.place));
  if (!fresh.length) return;
  if (prefs.sound) playSound();
  if (!prefs.system || lifecycle() === "active" || notifyPermission() !== "granted") return;
  if (fresh.length > MAX_SHOWN) {
    show("metro:summary", "Metro", `${fresh.length} new messages`);
    return;
  }
  for (const item of fresh) {
    const { title, body } = notificationText(item);
    show(placeKey(item.place), title, body);
  }
}

async function openFromNotification(id: string) {
  const place = parseKey(id);
  if (!place || !apiClient()) return;
  if (place.kind === "room") await openLocation({ spaceId: place.spaceId, roomId: place.roomId });
  else if (place.kind === "chat") await openLocation({ spaceId: null, roomId: place.threadId });
  else {
    const dm = dms().find(d => d.id === place.dmId);
    if (dm) openDm(dm);
    else openMessages();
  }
}

// ------------------------------------------------------------------ permission, mute, preferences

export async function loadPermission() {
  try {
    notifyPermission.set(await Notifications.permission());
  } catch {
    notifyPermission.set("unavailable");
  }
}

/** Only from the person's own action (Settings): browsers refuse anything else. */
export async function requestPermission() {
  try {
    notifyPermission.set(await Notifications.requestPermission());
  } catch {
    notifyPermission.set("unavailable");
  }
}

export const prefsSaving = signal(false);
export const prefsError = signal("");
export async function saveNotifyPrefs(change: Partial<NotifyPrefs>) {
  const api = apiClient();
  if (!api || prefsSaving()) return;
  const next = { ...notifyPrefs(), ...change };
  prefsSaving.set(true);
  prefsError.set("");
  try {
    const saved = await readHostedAccess(api, () => api.saveNotifyPrefs(next));
    if (apiClient() !== api) return;
    const s = notifySummary();
    if (s) notifySummary.set({ ...s, prefs: saved });
  } catch (error) {
    if (apiClient() === api && !isAborted(error)) prefsError.set("Couldn't save. Try again.");
  } finally {
    if (apiClient() === api) prefsSaving.set(false);
  }
}

export const muteError = signal("");
export async function setMuted(target: MuteTarget, muted: boolean) {
  const api = apiClient();
  if (!api) return;
  muteError.set("");
  try {
    await readHostedAccess(api, () => api.setMuted(target, muted));
    if (apiClient() === api) await poll();
  } catch (error) {
    if (apiClient() === api && !isAborted(error)) muteError.set(muted ? "Couldn't mute. Try again." : "Couldn't unmute. Try again.");
  }
}

/** Menu entries to mute or unmute a conversation. */
export function muteItem(id: string, target: MuteTarget, muted: boolean, what: string) {
  return { id, label: muted ? `Unmute ${what}` : `Mute ${what}`, onPress: () => void setMuted(target, !muted) };
}

/** The system-notification setting's name here. */
export const systemNotificationsName = () => isWebApp() ? "Browser notifications" : "System notifications";

// ------------------------------------------------------------------ wiring

function markRead() {
  const api = apiClient();
  if (!api || notifyUnsupported()) return;
  for (const v of onScreen()) {
    if (!v.last) continue;
    const key = v.kind === "room" ? `room\u0001${v.spaceId}\u0001${v.roomId}` : `chat\u0001${v.threadId ?? ""}`;
    if ((sentRead.get(key) ?? 0) >= v.last) continue;
    sentRead.set(key, v.last);
    clearLocally(v.kind === "room" ? v : { kind: "chat", threadId: v.threadId });
    const send = v.kind === "room" ? () => api.readRoom(v.spaceId, v.roomId, v.last) : () => api.readChat(v.threadId, v.last);
    void readHostedAccess(api, send).catch(() => {
      // Retried with the next event shown; a deleted event is simply skipped.
      if (sentRead.get(key) === v.last) sentRead.delete(key);
    });
  }
}

let wired = false;
/**
 * Read counts and deliver notifications while the caller (the signed-in
 * Shell) is mounted. The sign-out cleanup and the press listener are set
 * up once.
 */
export function watchNotifications() {
  if (!wired) wireOnce();
  void loadPermission();
  effect(() => {
    const active = lifecycle() === "active";
    if (!me()) return;
    untracked(() => void poll());
    const timer = setInterval(() => void poll(), active ? ACTIVE_MS : BACKGROUND_MS);
    return () => clearInterval(timer);
  });
  effect(() => {
    onScreen();
    if (lifecycle() !== "active" || settingsOpen()) return;
    untracked(markRead);
  });
  let badge = -1;
  effect(() => {
    const n = me() ? totalUnread() : 0;
    if (n === badge) return;
    badge = n;
    try {
      void Notifications.setBadge(Math.min(n, 99)).catch(() => {});
    } catch {
      /* no badge here */
    }
  });
}

function wireOnce() {
  wired = true;
  onSessionEnd(() => {
    generation++;
    cursor = null;
    sentRead.clear();
    notifySummary.set(null);
    notifyUnsupported.set(false);
    prefsError.set("");
    muteError.set("");
    try {
      void Notifications.closeAll().catch(() => {});
      void Notifications.setBadge(0).catch(() => {});
    } catch {
      /* not available here */
    }
  });
  try {
    Notifications.on("press", press => void openFromNotification(press.id));
  } catch {
    /* no notifications here */
  }
}
