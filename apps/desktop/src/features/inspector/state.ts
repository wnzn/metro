// The inspector's state: which tabs and strip facts this device shows (saved
// with Storage, never sent anywhere), the conversation it describes, and a
// small loader for the reads each tab makes. Reads run only while their tab
// (or strip fact) is shown, refresh only while the app is in use, and each
// answer is kept only for the conversation it was asked for.

import { cleanup, computed, effect, lifecycle, localeSettings, signal, Storage, untracked, WebView } from "nsh";
import { ApiError } from "../../api/client";
import type { Client } from "../../api/client";
import {
  activeChatThreadId,
  activeLoaded,
  activeRoomId,
  activeSpace,
  activeSpaceId,
  apiClient,
  isAborted,
  mainPlace,
  onSessionEnd,
  onSpacePurged,
  replyPane,
  rooms,
  sessionGuard,
} from "../../store";
import { isWebApp } from "../../platform";
import { chatTabAvailable } from "../chatRunner/state";
import { inspectorPanel } from "../../ui/panels";
import { pickDeviceZone } from "../discovery/time";

export type InspectorTab = "context" | "tools" | "web" | "files" | "tasks" | "usage" | "runs";
export type StripFactKey = "context" | "runs" | "tasks" | "tokens" | "presence";
export type InspectorPlace = "chat" | "space";

export const TABS: readonly { value: InspectorTab; label: string; places: readonly InspectorPlace[] }[] = [
  { value: "context", label: "Context", places: ["chat", "space"] },
  { value: "tools", label: "Tools", places: ["chat", "space"] },
  { value: "web", label: "Web", places: ["chat", "space"] },
  { value: "files", label: "Files", places: ["chat", "space"] },
  { value: "tasks", label: "Tasks", places: ["chat", "space"] },
  { value: "usage", label: "Usage", places: ["chat", "space"] },
  { value: "runs", label: "Runs", places: ["chat", "space"] },
];

export const STRIP_FACTS: readonly { value: StripFactKey; label: string; places: readonly InspectorPlace[] }[] = [
  { value: "context", label: "Context Used", places: ["chat", "space"] },
  { value: "runs", label: "Active Runs", places: ["chat", "space"] },
  { value: "tasks", label: "Running Tasks", places: ["chat", "space"] },
  { value: "tokens", label: "Tokens Today", places: ["chat", "space"] },
  { value: "presence", label: "Runner or Web Device Online", places: ["chat", "space"] },
];

export type InspectorConfig = {
  tabs: Record<InspectorTab, boolean>;
  facts: Record<StripFactKey, boolean>;
  /** The tab each place opens on. */
  chatTab: InspectorTab;
  spaceTab: InspectorTab;
};

export const DEFAULT_CONFIG: InspectorConfig = {
  tabs: { context: true, tools: true, web: true, files: true, tasks: true, usage: true, runs: true },
  facts: { context: true, runs: true, tasks: true, tokens: true, presence: true },
  // The Chat opens where its old Agent runs panel was; a room on its context.
  chatTab: "runs",
  spaceTab: "context",
};

export const CONFIG_KEY = "metro.inspector";

const isTab = (v: unknown): v is InspectorTab => TABS.some(t => t.value === v);

/** A saved configuration, with anything missing or unreadable at its default. */
export function readConfig(raw: string | null): InspectorConfig {
  let v: unknown = null;
  try { v = raw ? JSON.parse(raw) : null; } catch { v = null; }
  const o = v && typeof v === "object" && !Array.isArray(v) ? v as Record<string, unknown> : {};
  const flags = <K extends string>(saved: unknown, defaults: Record<K, boolean>): Record<K, boolean> => {
    const s = saved && typeof saved === "object" ? saved as Record<string, unknown> : {};
    const out = { ...defaults };
    for (const k of Object.keys(defaults) as K[]) if (typeof s[k] === "boolean") out[k] = s[k] as boolean;
    return out;
  };
  return {
    tabs: flags(o.tabs, DEFAULT_CONFIG.tabs),
    facts: flags(o.facts, DEFAULT_CONFIG.facts),
    chatTab: isTab(o.chatTab) ? o.chatTab : DEFAULT_CONFIG.chatTab,
    spaceTab: isTab(o.spaceTab) ? o.spaceTab : DEFAULT_CONFIG.spaceTab,
  };
}

export const inspectorConfig = signal<InspectorConfig>(DEFAULT_CONFIG);
let configEdited = false;
let configWrites = Promise.resolve();
void Storage.getItem(CONFIG_KEY).then(raw => {
  if (!configEdited && raw) inspectorConfig.set(readConfig(raw));
}).catch(() => {});

/**
 * Metro 0.6 had an Agent runs panel beside the Chat (`metro.layout.runs`).
 * Whoever had it open (saved as open, or resized and never closed) finds
 * the inspector open on Runs the first time they're in the Chat; everyone
 * else starts minimized. It runs once: the old keys are removed.
 */
const OLD_RUNS_KEY = "metro.layout.runs";
const openOnChat = signal(false);
void Promise.all([Storage.getItem(OLD_RUNS_KEY), Storage.getItem(`${OLD_RUNS_KEY}.width`), Storage.getItem("metro.layout.inspector")]).then(([state, width, inspector]) => {
  if (state === null && width === null) return;
  const wasOpen = state === "expanded" || state === null && width !== null;
  if (wasOpen && inspector === null) openOnChat.set(true);
  void Storage.removeItem(OLD_RUNS_KEY).catch(() => {});
  void Storage.removeItem(`${OLD_RUNS_KEY}.width`).catch(() => {});
}).catch(() => {});
effect(() => {
  if (!openOnChat() || mainPlace() !== "chat" || !activeLoaded()) return;
  untracked(() => {
    openOnChat.set(false);
    const config = inspectorConfig();
    if (config.chatTab !== "runs" && config.tabs.runs) saveConfig({ ...config, chatTab: "runs" });
    inspectorPanel.expand();
  });
});

function saveConfig(next: InspectorConfig) {
  configEdited = true;
  inspectorConfig.set(next);
  const text = JSON.stringify(next);
  configWrites = configWrites.then(() => Storage.setItem(CONFIG_KEY, text)).catch(() => {});
}

/** The tabs a place offers, in order, as this device shows them. */
export function visibleTabs(where: InspectorPlace, config = inspectorConfig()) {
  return TABS.filter(t => t.places.includes(where) && tabOffered(t.value, where) && config.tabs[t.value]);
}

/**
 * Files and Tasks in the Chat exist only while the Chat has a runner (and,
 * for Tasks, the tasks tool or tasks already listed); a Space always offers them.
 */
export function tabOffered(tab: InspectorTab, where: InspectorPlace): boolean {
  return where !== "chat" || (tab !== "files" && tab !== "tasks") || chatTabAvailable(tab);
}

/** Shows or hides a tab. The last tab a place shows stays (there'd be nothing to open). */
export function setTabShown(tab: InspectorTab, shown: boolean, where: InspectorPlace) {
  const config = untracked(inspectorConfig);
  if (!shown && visibleTabs(where, config).every(t => t.value === tab)) return;
  saveConfig({ ...config, tabs: { ...config.tabs, [tab]: shown } });
}

export function setFactShown(fact: StripFactKey, shown: boolean) {
  const config = untracked(inspectorConfig);
  saveConfig({ ...config, facts: { ...config.facts, [fact]: shown } });
}

/** The tab open in a place: the one last chosen there, or the first it shows. */
export function currentTab(where: InspectorPlace, config = inspectorConfig()): InspectorTab | null {
  const tabs = visibleTabs(where, config);
  const chosen = where === "chat" ? config.chatTab : config.spaceTab;
  return tabs.find(t => t.value === chosen)?.value ?? tabs[0]?.value ?? null;
}

export function chooseTab(where: InspectorPlace, tab: InspectorTab) {
  const config = untracked(inspectorConfig);
  saveConfig(where === "chat" ? { ...config, chatTab: tab } : { ...config, spaceTab: tab });
}

// ---------------------------------------------------------------- what it describes

/** The conversation the inspector describes: the one the composer writes to. */
export type InspectorTarget =
  | { kind: "chat"; thread: string | null }
  | { kind: "room"; spaceId: string; roomId: string; thread: boolean; owner: boolean };

export const inspectorTarget = computed<InspectorTarget | null>(() => {
  const where = mainPlace();
  // Only a conversation the store has read (so verified) here: startup and
  // access checks decide first, and the inspector never reads ahead of them.
  if (!activeLoaded()) return null;
  if (where === "chat") return { kind: "chat", thread: activeChatThreadId() };
  if (where !== "space") return null;
  const space = activeSpace(), sid = activeSpaceId();
  const pane = replyPane();
  const rid = pane?.roomId ?? activeRoomId();
  if (!space || !sid || !rid) return null;
  const room = rooms().find(r => r.id === rid);
  return { kind: "room", spaceId: sid, roomId: rid, thread: pane ? true : !!room?.parentRoomId, owner: space.role === "owner" };
});

export const targetKey = (t: InspectorTarget | null) =>
  !t ? null : t.kind === "chat" ? `chat:${t.thread ?? ""}` : `room:${t.spaceId}:${t.roomId}`;

/** The device's IANA time zone ("UTC" when this runtime can't use it). */
export const deviceTimeZone = () => pickDeviceZone(localeSettings().timeZone);

// ---------------------------------------------------------------- loading

/** Why a read failed, as the tabs explain it: its HTTP status, if any. */
/** `code` is the server's stable error code, when it sent one (409 on the Chat's files, for one). */
export type Problem = { status: number | null; message: string; offline: boolean; code?: string | null };

export function problemOf(error: unknown): Problem {
  if (error instanceof ApiError) {
    const d = error.details;
    const code = d && typeof d === "object" && "code" in d && typeof (d as { code?: unknown }).code === "string" ? (d as { code: string }).code : null;
    return { status: error.status, message: error.message, offline: error.kind === "network" || error.kind === "timeout", ...(code ? { code } : {}) };
  }
  return { status: null, message: error instanceof Error ? error.message : "Something went wrong.", offline: false };
}

export type Loaded<T> =
  | { key: string; state: "loading"; data?: T }
  | { key: string; state: "ready"; data: T }
  | { key: string; state: "error"; problem: Problem; data?: T };

/** The app is in use: in the foreground with the focus. Reads that only refresh what's shown wait for it. */
export const appInUse = () => lifecycle() === "active";

/** A reason to read again: `on()` changed. The read follows `delayMs` after the first change, and later changes until then join it. */
export type Trigger = { on: () => unknown; delayMs: () => number };

/**
 * Reads `load` for `key()` (no read while it's null), quietly: what was
 * shown stays until the new answer comes. It reads when the key changes,
 * every `refreshMs()` (null: never), and after a trigger, but timers and
 * triggers only while the app is in use; a trigger or a due refresh missed
 * meanwhile (or, with `returnMs`, an answer that old) reads once when it's
 * back. A late answer for another key, or
 * from another session, is dropped. Call it while a component renders.
 */
export function resource<T>(opts: {
  key: () => string | null;
  load: (client: Client, signal: AbortSignal) => Promise<T>;
  refreshMs?: () => number | null;
  /** Defer even the first read of a newly shown key while inactive. */
  activeOnly?: boolean;
  /** Back in use, read again if the last read is at least this old (in ms). */
  returnMs?: number;
  triggers?: readonly Trigger[];
}) {
  const value = signal<Loaded<T> | null>(null);
  // Effects below rerun only when the key's text changes, not whenever what it's made of does.
  const key = computed(opts.key);
  let controller: AbortController | null = null;
  let sequence = 0;
  let lastRead = 0;
  let lastKey: string | null = null;
  let missed = false;
  let pending: ReturnType<typeof setTimeout> | null = null;
  const run = (key: string, quiet: boolean) => {
    if (opts.activeOnly && !appInUse()) { missed = true; return; }
    const client = apiClient();
    if (!client) return;
    controller?.abort();
    const mine = new AbortController();
    controller = mine;
    const n = ++sequence;
    const same = sessionGuard();
    const before = untracked(value);
    const kept = before?.key === key ? before.data : undefined;
    lastRead = Date.now();
    lastKey = key;
    missed = false;
    if (!quiet || !before || before.key !== key) value.set({ key, state: "loading", data: kept });
    opts.load(client, mine.signal).then(
      data => { if (n === sequence && same()) value.set({ key, state: "ready", data }); },
      error => {
        if (n !== sequence || !same() || isAborted(error)) return;
        value.set({ key, state: "error", problem: problemOf(error), data: kept });
      },
    );
  };
  const cancelPending = () => { if (pending) clearTimeout(pending); pending = null; };
  effect(() => {
    const current = key();
    cancelPending();
    if (!current) {
      controller?.abort();
      sequence++;
      value.set(null);
      return;
    }
    untracked(() => run(current, false));
  });
  // The timer, while the app is in use; back in use, a refresh that fell due meanwhile.
  effect(() => {
    const current = key();
    const every = opts.refreshMs?.() ?? null;
    if (!current || !appInUse()) return;
    untracked(() => {
      // A new key is read by the effect above.
      const age = Date.now() - lastRead;
      const due = missed || every !== null && age >= every || opts.returnMs !== undefined && age >= opts.returnMs;
      if (due && (lastKey === current || opts.activeOnly && missed)) run(current, true);
    });
    if (every === null) return;
    const timer = setInterval(() => run(current, true), every);
    return () => clearInterval(timer);
  });
  for (const trigger of opts.triggers ?? []) {
    let first = true;
    let seen: string | null = null;
    effect(() => {
      trigger.on();
      // The key too: when it changed (alone or with the trigger), the effect above reads it.
      const current = key();
      const keyChanged = current !== seen;
      seen = current;
      if (first) { first = false; return; }
      if (!current || keyChanged) return;
      untracked(() => {
        if (!appInUse()) { missed = true; return; }
        if (pending) return; // joins the read already on its way
        pending = setTimeout(() => {
          pending = null;
          const now = untracked(key);
          if (!now) return;
          if (untracked(appInUse)) run(now, true);
          else missed = true;
        }, trigger.delayMs());
      });
    });
  }
  cleanup(() => { controller?.abort(); sequence++; cancelPending(); });
  return {
    /** The answer for the current key; null while there is none to ask for. */
    value: () => {
      const v = value();
      return v && v.key === key() ? v : null;
    },
    refresh: () => {
      const current = untracked(key);
      if (current) run(current, true);
    },
    /** Replaces the answer (a write's response), for the current key. */
    set: (data: T) => {
      const current = untracked(key);
      if (current) { sequence++; value.set({ key: current, state: "ready", data }); }
    },
  };
}

const webViewSupported = signal<boolean | null>(null);
let webViewAsked = false;

/**
 * Whether a web view shows pages here (the platform has one and the app may
 * use it); null until known. Never on the web app: there a web view is a
 * frame that the page's CSP and most sites refuse, so pages open in a new
 * browser tab instead.
 */
/**
 * The runner presence the inspector last read for a Space (its strip's
 * "Runner online" fact): `online` is null when the Space has no runner. The
 * room header shows the same answer, so the two never disagree.
 */
export const runnerPresence = signal<{ spaceId: string; online: boolean | null } | null>(null);
onSessionEnd(() => runnerPresence.set(null));
onSpacePurged(sid => { if (runnerPresence()?.spaceId === sid) runnerPresence.set(null); });

export const webViewAvailable = (): boolean | null => isWebApp() ? false : webViewSupported();

/** Tests only: act as if this platform shows web views (true), shows none (false), or ask it (null). */
export function setWebViewForTests(on: boolean | null) {
  webViewAsked = on !== null;
  webViewSupported.set(on);
}

export function askWebView() {
  if (webViewAsked || isWebApp()) return;
  webViewAsked = true;
  void WebView.available().then(ok => webViewSupported.set(ok), () => webViewSupported.set(false));
}
