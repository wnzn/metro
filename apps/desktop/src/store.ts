// App state and the sync loop. Pages read these signals and call these
// functions.
//
// Model
// - A user signs in to a server with a bearer token, sees the Spaces they own
//   or belong to (GET /v1/spaces) and works in one Space at a time. Each Space
//   has its own rooms (one is its lobby) and its own optional paired runner.
//   There is no shared server-wide lobby: an account with no Space sees how to
//   create one or get added.
//
// Sync
// - One loop per connection ("session"). Each tick refreshes the Space list
//   and the active Space's rooms now and then, and polls the active room with
//   ?after=<cursor>.
// - Everything cached is keyed by Space + room (every Space's lobby is called
//   "lobby"), and every request checks on return that its session is current
//   and its Space was not purged meanwhile (a per-Space epoch), so a late
//   answer never lands in another Space or after access was lost.
// - Only event ids above a room's cursor are accepted, so repeated or
//   overlapping responses never duplicate events.
// - 401: the session ends and the connect screen says why. 403/404 on a
//   Space's endpoints: the Space list is reloaded; a Space we lost access to is
//   purged (rooms, events, cursors, in-flight work) and we move elsewhere.
// - Network errors, timeouts, 5xx and 429 back off exponentially (1s .. 30s)
//   and keep what is on screen.
//
// Secrets
// - The access token lives in this module's memory only (never Storage, logs
//   or UI) and is dropped on disconnect.
// - A runner token is shown once, right after the owner issues it, and is
//   cleared when the owner hides it, leaves the management view, switches
//   Space or room, or disconnects. The same holds for registered runner and
//   device tokens shown in Settings (src/settings.ts registers its clearers
//   here with onTransientClear / onSessionEnd).

import { announce, batch, computed, effect, signal, Storage, untracked } from "nsh";
import { ApiError, createClient, isCanonicalMessageRow, parseChatCleared, parseDeletion, parseReaction, parseRoomDeleted } from "./api/client";
import type { ChatDelivery, ChatThread, Client, Deletion, Me, Member, Mention, ReplyAddress, Room, RoomEvent, Run, Space, SpaceMessageBody, TurnModelChoice } from "./api/client";
export { ApiError };
import { DEFAULT_SERVER_URL, parseServerUrl, serverHost } from "./api/serverUrl";
import { plainHttpAccepted } from "./plainHttp";
import { webOrigin } from "./platform";
import { inspectorCoversConversation } from "./conversationLayout";
import { commandError, isCommandDraft, parseCommand } from "./features/commands/registry";
import type { CommandConfirmation, CommandPlace } from "./features/commands/registry";
import { resolveSkillDraft } from "./features/commands/skillCommands";
import type { SkillListState } from "./features/commands/skillCommands";
import type { SkillInvocation, SkillList } from "./api/skills";
import { isRoomCompactionMiss } from "./features/activity/group";
import { acceptSpaceRunnerSummary, clearSpaceRunnerOrder } from "./spaceRunnerOrder";
import {
  captureTypedMentions, editMentionDraft, mentionIdentityKey, pickMention, prepareMentionSend, scanMentionDraft, updateMentionDraft,
} from "./features/mentions/draft";
import type { MentionDirectory, MentionDraft, MentionRecipient, MentionSelection, MentionSend } from "./features/mentions/draft";
import { confirmChangedAutomaticMentions } from "./features/mentions/preflight";
import { EMPTY_REF_DRAFT, updateRefDraft, wireRefs } from "./features/refs/draft";
import type { RefDraft } from "./features/refs/draft";
import type { PostedSenderNotes, SenderNoticeDetails } from "./features/senderNotices/response";
import { renderedRecipientsKey } from "./features/senderNotices/response";

export type { ChatThread, Member, Mention, Room, RoomEvent, Run, Space };

export const LOBBY = "lobby";
export const POLL_MS = 1500;
const LISTS_REFRESH_MS = 10_000;
const RUNS_REFRESH_MS = 3000;
const CHAT = "chat"; // the personal Chat's cache key (room keys always contain \u0001)
/** The cache key of the main Chat (no thread) or one of its threads. */
const chatScopeOf = (thread: string | null | undefined) => thread ? `${CHAT}\u0002${thread}` : CHAT;
const isChatScope = (key: string) => key === CHAT || key.startsWith(`${CHAT}\u0002`);
const MAX_BACKOFF_MS = 30_000;
const MAX_EVENTS_PER_ROOM = 2000;
const SERVER_URL_KEY = "metro.serverUrl"; // not secret: remembered between launches
const LAST_SPACE_KEY = "metro.lastSpace"; // not secret: { server, space }

export type Status =
  | { phase: "signedOut" }
  | { phase: "connecting" }
  | { phase: "online" }
  | { phase: "retrying"; attempt: number; retryInMs: number; message: string };

export type View = "room";
/**
 * What the user is looking at: the personal Chat, the active Space, the
 * user's own Search, Library (Documents & media) and Scheduled tasks (all
 * outside every Space), or Settings, which opens as a modal over whichever of
 * those is underneath.
 */
export type Place = "chat" | "space" | "settings" | "search" | "library" | "pages" | "schedules" | "archive" | "dm";
/** Where the main panel is under any modal: never Settings. */
export type MainPlace = Exclude<Place, "settings">;
/** The pages of Settings. Reachable with or without any Space. */
export type SettingsExtension = "websearch" | "about";
export type SettingsSection = "profile" | "runners" | "connections" | "models" | "chat" | "browser" | "notifications" | "monitoring" | "appearance"
  | "speech-to-text" | "text-to-speech" | SettingsExtension;
type SettingsAlias = "providers" | "routing" | "metro-chat";
const settingsExtensions = signal<readonly SettingsExtension[]>([]);
export const settingsExtensionAvailable = (section: SettingsExtension) => settingsExtensions().includes(section);
/** Called by the Settings shell when a real extension page is installed. */
export function enableSettingsExtension(section: SettingsExtension) {
  if (!settingsExtensionAvailable(section)) settingsExtensions.set([...settingsExtensions(), section]);
}

// ------------------------------------------------------------------ state

// Declared before the computeds below: NSH evaluates computeds eagerly.
const EMPTY_EVENTS: readonly RoomEvent[] = [];
const EMPTY_REACTIONS: Reactions = {};

/** Reactions folded per event: emoji -> reactor keys ("user:<id>" | "agent:<id>"), in order of arrival. */
export type Reactions = Record<number, Record<string, readonly string[]>>;
export const REACTION_EMOJI = ["👍", "👀", "✅", "🙏", "❤️", "🎉"] as const;
const EMPTY_ROOMS: readonly Room[] = [];

export const status = signal<Status>({ phase: "signedOut" });
/** Why the last connect attempt or session ended; shown on the connect screen. */
export const connectError = signal<string | null>(null);
/** The last failed `connect` was the server refusing the token (HTTP 401), not an outage. */
export let connectRefused = false;
export const serverUrlInput = signal(DEFAULT_SERVER_URL);
export const connectedTo = signal<string | null>(null);
/** The signed-in user's id, which others use to add them to a Space. */
export const me = signal<string | null>(null);
/** The signed-in user is an admin of the server's one organization (METRO_ORG_ADMINS). */
export const orgAdmin = signal(false);

// The main panel's place, kept while Settings is open over it, so closing
// Settings returns to the same Chat, Space, room, view and draft.
const basePlace = signal<MainPlace>("chat");
/** Settings is open as a modal over the main panel. */
export const settingsOpen = signal(false);
/** What the user is looking at: "settings" while the Settings modal is open, else the main panel's place. */
export const place = computed<Place>(() => (settingsOpen() ? "settings" : basePlace()));
/** The main panel's place, under the Settings modal too. */
export const mainPlace = computed<MainPlace>(() => basePlace());
export const settingsSection = signal<SettingsSection>("profile");
export const settingsAnchor = signal<"privacy" | "agent-browser" | null>(null);
export const spaces = signal<Space[]>([]);
export const activeSpaceId = signal<string | null>(null);
export const activeSpace = computed(() => spaces().find((s) => s.id === activeSpaceId()) ?? null);
export const switchingSpace = signal(false);

const roomsBySpace = signal<Record<string, readonly Room[]>>({});
export const rooms = computed(() => roomsBySpace()[activeSpaceId() ?? ""] ?? EMPTY_ROOMS);
/** The active Space returned a room list, possibly an empty one. */
export const roomsLoaded = computed(() => roomsBySpace()[activeSpaceId() ?? ""] !== undefined);
export const activeRoomId = signal<string | null>(null);
export const activeRoom = computed(() => rooms().find((r) => r.id === activeRoomId()) ?? null);

const eventsByScope = signal<Record<string, readonly RoomEvent[]>>({});
const loadedScopes = signal<Record<string, true>>({});
type ReplyPane = { parentId: string; roomId: string; anchorId: number };
const openedReply = signal<ReplyPane | null>(null);
/** Which composer is active while a Space reply thread pane is open side-by-side. */
const composerTarget = signal<"room" | "thread">("thread");
export const replyPane = computed(() => {
  const pane = openedReply();
  return pane && basePlace() === "space" && pane.parentId === activeRoomId() &&
    rooms().some(r => r.id === pane.roomId && r.parentRoomId === pane.parentId && r.anchorEventId === pane.anchorId) ? pane : null;
});
/** Whether the reply thread pane's composer is the active destination. */
export const replyComposerActive = computed(() => !!replyPane() && composerTarget() === "thread");
export const replyAnchor = signal<RoomEvent | null>(null);
export const openingReply = signal(false);
const replySelections = signal<Record<string, { event: RoomEvent; muted: boolean }>>({});
const composerRoomId = () => (replyComposerActive() ? replyPane()!.roomId : activeRoomId());

/** The threads of the personal Chat, most recently active first. */
export const chatThreads = signal<readonly ChatThread[]>([]);
/** The server has Chat threads (an older one answers 404). */
export const chatThreadsSupported = signal(true);
/** The Chat thread open in the Chat; null is the main Chat. */
export const activeChatThreadId = signal<string | null>(null);
export const activeChatThread = computed(() => chatThreads().find(t => t.id === activeChatThreadId()) ?? null);
const activeChatScope = () => chatScopeOf(activeChatThreadId());
/** Where a Chat message goes now: the main Chat or the open thread. */
const chatDestination = (): SendDestination => {
  const thread = activeChatThreadId();
  return thread ? { kind: "chat", thread } : { kind: "chat" };
};

const activeScope = computed(() => {
  if (basePlace() === "chat") return activeChatScope();
  if (basePlace() === "dm") return "";
  const sid = activeSpaceId();
  const rid = composerRoomId();
  return sid && rid ? scopeKey(sid, rid) : "";
});
export const activeEvents = computed(() => eventsByScope()[activeScope()] ?? EMPTY_EVENTS);
/** Events of the open Chat: the main Chat or the open thread. */
export const chatEvents = computed(() => eventsByScope()[activeChatScope()] ?? EMPTY_EVENTS);

/** Events of the main Chat, wherever the Chat is. */
export const mainChatEvents = computed(() => eventsByScope()[CHAT] ?? EMPTY_EVENTS);
/** Chat turns this session started, by id and their message, before their `started` (or `steered`) marker arrives. */
export const pendingChatTurns = signal<readonly { id: string; eventId: number; delivery?: ChatDelivery; steerTarget?: string }[]>([]);
/** Messages sent with Steer while a Chat reply ran that arrived after it finished and started their own run. */
export const steerFallbackEvents = signal<ReadonlySet<number>>(new Set());
/** The running Chat turn id in `events` (if any), used to know whether a Steer was sent into a live reply. */
function activeChatTurnId(): string | null {
  const events = chatEvents();
  const done = new Set<string>();
  const seen = new Set<string>();
  for (const e of events) if (e.kind === "activity" && e.activity?.id) seen.add(e.activity.id);
  for (let i = events.length - 1; i >= 0; i--) {
    const e = events[i]!, a = e.activity;
    if (e.kind !== "activity" || a?.source !== "agent" || !a.id.startsWith("chat_") || !a.phase || done.has(a.id)) continue;
    if (a.phase === "started") return a.id;
    done.add(a.id);
  }
  const pending = pendingChatTurns();
  for (let i = pending.length - 1; i >= 0; i--) {
    const p = pending[i]!;
    if (done.has(p.id) || seen.has(p.id)) continue;
    if (!events.some((e) => e.id === p.eventId) || events.some((e) => e.kind === "error" && e.turnId === p.id)) continue;
    return p.id;
  }
  return null;
}
const CHAT_DELIVERY_KEY = "metro.chatDelivery";
/** What a Chat message sent while Metro replies does. Device-local; Queue unless the user chose Steer. */
export const chatDelivery = signal<ChatDelivery>("queue");
let chatDeliveryChosen = false;
void Promise.resolve().then(() => Storage.getItem(CHAT_DELIVERY_KEY)).then((saved) => {
  if (!chatDeliveryChosen && (saved === "queue" || saved === "steer")) chatDelivery.set(saved);
}).catch(() => { /* storage unavailable: Queue */ });
export function setChatDelivery(next: ChatDelivery) {
  chatDeliveryChosen = true;
  chatDelivery.set(next);
  Storage.setItem(CHAT_DELIVERY_KEY, next).catch(() => {});
}
const steeredCache = new WeakMap<readonly RoomEvent[], ReadonlySet<number>>();
/** The messages in `events` that were delivered into a running agent turn (their `steered` markers). */
export function steeredIn(events: readonly RoomEvent[]): ReadonlySet<number> {
  let ids = steeredCache.get(events);
  if (!ids) {
    ids = new Set(events.flatMap((e) => (e.kind === "steered" && e.activity?.steered ? [e.activity.steered] : [])));
    steeredCache.set(events, ids);
  }
  return ids;
}
/**
 * A backstop only: a pending turn its server never settles stops offering
 * Stop after this long. Long, so a turn waiting for System One under load
 * keeps its Stop.
 */
export const PENDING_TURN_MS = 600_000;
function dropPendingTurn(id: string) {
  if (pendingChatTurns().some((p) => p.id === id)) pendingChatTurns.set(pendingChatTurns().filter((p) => p.id !== id));
}
export const activeLoaded = computed(() => !!loadedScopes()[activeScope()]);
/** An empty, access-checked refresh is the end of a transcript's catch-up.
 * A returning reader uses one started after its return as history. */
let transcriptAttempt = 0;
export const transcriptAttemptNow = () => transcriptAttempt;
export const activeTranscriptCheck = signal<{ scope: string; attempt: number } | null>(null);
const transcriptRefused = signal<string | null>(null);
export const activeTranscriptRefused = computed(() => transcriptRefused() === activeScope());
const reactionsByScope = signal<Record<string, Reactions>>({});
export const activeReactions = computed(() => reactionsByScope()[activeScope()] ?? EMPTY_REACTIONS);
const roomScope = (roomId: string) => scopeKey(activeSpaceId() ?? "", roomId);
export const eventsInRoom = (roomId: string) => eventsByScope()[roomScope(roomId)] ?? EMPTY_EVENTS;
export const roomEventsLoaded = (roomId: string) => !!loadedScopes()[roomScope(roomId)];
export const reactionsInRoom = (roomId: string) => reactionsByScope()[roomScope(roomId)] ?? EMPTY_REACTIONS;
export const roomEventScope = (roomId: string) => roomScope(roomId);

export const canReplyTo = (e: RoomEvent) => e.kind === "message" || e.kind === "agent" || e.kind === "thread";
/** A deleted message that anchors a thread still opens it, but takes no reply. */
export const canOpenThread = (e: RoomEvent) => canReplyTo(e) || e.kind === "deleted";
export const replyTarget = computed(() => {
  const selection = replySelections()[activeScope()];
  if (selection) return selection;
  if (!replyComposerActive() || !replyAnchor()) return null;
  const events = activeEvents();
  for (let i = events.length - 1; i >= 0; i--) {
    if (events[i]!.kind === "agent") return { event: events[i]!, muted: false };
  }
  return canReplyTo(replyAnchor()!) ? { event: replyAnchor()!, muted: false } : null;
});
export function chooseReplyTarget(event: RoomEvent) {
  if (!inSpaceComposer() || !canReplyTo(event) || (!activeRoom()?.parentRoomId && !replyPane())) return;
  const pane = replyPane();
  if (pane && (eventsInRoom(pane.roomId).includes(event) || replyAnchor() === event)) {
    activateComposer("thread");
  }
  if (!activeEvents().includes(event) && replyAnchor() !== event) return;
  replySelections.set({ ...replySelections(), [activeScope()]: { event, muted: false } });
}
export function muteReplyAgent() {
  const target = replyTarget();
  if (target) replySelections.set({ ...replySelections(), [activeScope()]: { ...target, muted: true } });
}
function forgetReplySelection(scope: string) {
  const { [scope]: old, ...remaining } = replySelections();
  if (old) replySelections.set(remaining);
}
/** `${eventId}|${emoji}` while the user's toggle is on its way. */
export const reactionPending = signal<string | null>(null);

export const view = signal<View>("room");

export type OnScreen =
  | { kind: "room"; spaceId: string; roomId: string; last: number }
  | { kind: "chat"; threadId: string | null; last: number };
/**
 * The Space rooms, threads or Chat conversation shown in the main panel
 * (under Settings too, but excluding the transcript replaced by the narrow
 * Linux inspector), each with its newest loaded event (0: none yet).
 */
export const onScreen = computed<readonly OnScreen[]>(() => {
  const last = (scope: string) => (eventsByScope()[scope] ?? EMPTY_EVENTS).at(-1)?.id ?? 0;
  if (basePlace() === "chat") {
    if (inspectorCoversConversation()) return [];
    const thread = activeChatThreadId();
    return [{ kind: "chat", threadId: thread, last: last(chatScopeOf(thread)) }];
  }
  const sid = activeSpaceId(), rid = activeRoomId();
  if (basePlace() !== "space" || view() !== "room" || !sid || !rid) return [];
  const pane = replyPane();
  const visible = inspectorCoversConversation() ? [] : [rid];
  if (pane) visible.push(pane.roomId); // The separate reply pane is not covered by the inspector.
  return visible.map(roomId => ({ kind: "room" as const, spaceId: sid, roomId, last: last(scopeKey(sid, roomId)) }));
});
/** Whether the transcript for activeEvents (the composer's destination) is shown. */
export function activeTranscriptOnScreen(): boolean {
  const scope = activeScope();
  return onScreen().some(v => scope === (v.kind === "chat" ? chatScopeOf(v.threadId) : scopeKey(v.spaceId, v.roomId)));
}
/** Why personal Chat is unavailable, until a newer check can read or post to it. */
export const chatUnavailable = signal<string | null>(null);

// Runs and dispatch (meta controls in the Chat)
export const runs = signal<Run[]>([]);
export const runsLoaded = signal(false);
export const runsError = signal<string | null>(null);
/** Error from the last Stop or Retry action, keyed by run id so the feed's activity row can show it inline. */
export const runActionError = signal<{ runId: string; message: string } | null>(null);
export const runBusy = signal<string | null>(null);
export const runRetryBusy = signal<string | null>(null);

/** Merge a room's fetched runs into `runs()` without overwriting other rooms' entries. */
export function recordRoomRuns(spaceId: string, roomId: string, list: readonly Run[]) {
  const others = runs().filter((r) => !(r.spaceId === spaceId && r.roomId === roomId));
  runs.set([...list, ...others]);
}
/** Where a task from the Chat goes: an explicit Space and room, never implied. */
export const dispatchTarget = signal<{ spaceId: string; roomId: string | null } | null>(null);
export const dispatchDraft = signal("");
export const dispatching = signal(false);
export const dispatchError = signal<string | null>(null);
export const dispatchNotice = signal<string | null>(null);
export const draft = signal("");
export const sending = signal<null | "message" | "agent">(null);
const commandsRunning = signal<ReadonlySet<string>>(new Set());
export const compacting = computed(() => commandsRunning().has(activeScope()));
export const commandHint = signal<string | null>(null);
/** A command waiting for the person to confirm it (`/clear`): where it was typed, and what it asks. */
export const pendingCommand = signal<(CommandConfirmation & { scope: string; text: string }) | null>(null);
export const demoPending = signal(false);
export const creatingRoom = signal(false);
export const creatingSpace = signal(false);
/** The last failed action (send, demo, create), shown near where it happened. */
export const actionError = signal<string | null>(null);
/** A short confirmation or explanation of something that just happened. */
export const notice = signal<string | null>(null);

// Members per Space (any member may list them; owners manage them)
const membersBySpace = signal<Record<string, Member[]>>({});
export const members = computed(() => membersBySpace()[activeSpaceId() ?? ""] ?? null);
const memberFailures = signal<Record<string, string | null>>({});
export const membersError = computed(() => memberFailures()[activeSpaceId() ?? ""] ?? null);
const memberRequests = new Map<string, Promise<void>>();
const memberVersions = new Map<string, number>();
const memberEvidence = signal<Record<string, { version: number; roster: object }>>({});
type MentionVisit = { sid: string; scope: string; navigation: number; token: object; verified: boolean };
const mentionVisit = signal<MentionVisit | null>(null);
type MemberAlias = { order: number; displayName: string | null };
const aliasVisit = computed(() => {
  const visit = mentionVisit();
  return visit?.verified && currentMentionVisit(visit) ? visit.token : null;
});
const aliasRoster = computed(() => {
  const sid = activeSpaceId();
  return sid && !memberFailures()[sid] && members()?.some(m => m.userId === me()) ? memberEvidence()[sid]?.roster : null;
});
// Only the current verified visit and roster can share name evidence. Identical
// roster replies preserve the scope; cached profiles from elsewhere cannot seed it.
const memberAliasScope = computed(() => aliasVisit() && aliasRoster()
  ? { entries: signal<ReadonlyMap<string, MemberAlias>>(new Map()), next: 0 } : null);

const EMPTY_DIRECTORY: MentionDirectory = { members: [], agents: [] };
const EMPTY_MENTION_DRAFT: MentionDraft = { text: "", anchors: [] };
export const mentionDraft = signal<MentionDraft>(EMPTY_MENTION_DRAFT);
/** The active place's tagged items (`#`), bound to the draft's text (src/features/refs). */
export const refDraft = signal<RefDraft>(EMPTY_REF_DRAFT);
/** `refDraft` for the current draft text: any edit since it was last written keeps only untouched tags. */
export const currentRefDraft = () => updateRefDraft(refDraft(), draft());
const editDirectory = signal<MentionDirectory | null>(null);
type MentionConfirmation = { directory: MentionDirectory; current: () => boolean };
const mentionConfirmation = signal<MentionConfirmation | null>(null);
export const mentions = computed(() =>
  [...new Map(mentionDraft().anchors.map(a => [mentionIdentityKey(a.mention), a])).values()]);

// The composer supplies the locally verified names and handles; the store
// independently verifies stable recipients before the POST.
let directoryForMentions: (sid: string) => MentionDirectory | null = () => null;
let verifiedMentionAgents: (sid: string) => MentionDirectory["agents"] | null = () => null;
let refreshAgentsForMentions: ((sid: string, live: () => boolean) => Promise<MentionDirectory["agents"] | null>) | undefined;
export function registerMentionDirectory(
  get: (sid: string) => MentionDirectory | null,
  refreshAgents: NonNullable<typeof refreshAgentsForMentions>,
  getAgents: typeof verifiedMentionAgents,
) {
  directoryForMentions = get;
  refreshAgentsForMentions = refreshAgents;
  verifiedMentionAgents = getAgents;
}

// ------------------------------------------------------------------ session internals

let client: Client | null = null;
let noticeSenderId: string | null = null; // canonical raw /me id, not a legacy coercion
let abort: AbortController | null = null;
let session = 0;
let navigationGeneration = 0;
let roomEntryNavigation: number | undefined;
let timer: number | undefined;
let ticking = false;
let tickAgain = false;
let failures = 0;
let lastListsRefresh = 0;
let lastRunsRefresh = 0;
let compactionRunRefresh = false;
/** A Space's inspector shows its runs: read them in Spaces too (the Chat always does). */
let runsWatchers = 0;
/** The inspector shows runs (or their count) in a Space; returns the undo. */
export function watchRuns(): () => void {
  runsWatchers++;
  lastRunsRefresh = 0; // at the next poll, never an extra one
  let done = false;
  return () => {
    if (!done) runsWatchers--;
    done = true;
  };
}
const cursors = new Map<string, number>();
const inflight = new Map<string, Promise<void>>();
const pollAgain = new Set<string>();
const lastRoomBySpace = new Map<string, string>();
const spaceEpoch = new Map<string, number>();

// Order Space membership, room access and Chat availability by request start.
let accessSequence = 0;
const verifiedAccess = new Map<string, number>();
export const nextAccessRequest = () => ++accessSequence;
const newerAccess = (key: string, request: number) => (verifiedAccess.get(key) ?? 0) > request;
function verifyAccess(key: string, request: number) {
  if (!newerAccess(key, request)) verifiedAccess.set(key, request);
}
const pendingAccessReads = new Map<string, Map<number, Promise<void>>>();
// A complete list observes every Space, including ids unknown at dispatch.
const pendingMembershipReads = new Map<number, Promise<void>>();
const spaceDenials = new Map<string, number>();
// Keep tombstones after cache eviction and rejoin to fence older replies.
const deniedRoomAccess = new Map<string, number>();
const accessProbes = new Map<string, { request: number }>();
let chatAvailabilityRequest = 0;
let chatProbeAfter = 0;
const roomListRequests = new Map<string, number>();
// A newer complete snapshot also supersedes older discoveries of unknown ids.
let lastMembershipRequest = 0;
// An in-flight list is still useful access evidence, but cannot undo a
// newer acknowledged Archive change.
const roomArchiveWatermarks = new Map<string, number>();
let spaceArchiveWatermark = 0;

function keepArchiveFlags<T extends { id: string; archived?: boolean }>(list: readonly T[], previous: readonly T[]) {
  const flags = new Map(previous.map(item => [item.id, item.archived]));
  return list.map(item => flags.has(item.id) ? { ...item, archived: flags.get(item.id) } : item);
}

function trackAccessRead(reads: Map<number, Promise<void>>, request: number) {
  let resolve!: () => void;
  reads.set(request, new Promise<void>(done => { resolve = done; }));
  return () => {
    reads.delete(request);
    resolve();
  };
}

function trackScopedAccessRead(key: string, request: number) {
  const reads = pendingAccessReads.get(key) ?? new Map<number, Promise<void>>();
  pendingAccessReads.set(key, reads);
  const settle = trackAccessRead(reads, request);
  return () => {
    settle();
    if (!reads.size && pendingAccessReads.get(key) === reads) pendingAccessReads.delete(key);
  };
}

function newerPendingRead(key: string, request: number) {
  for (const [id, done] of pendingAccessReads.get(key) ?? []) {
    if (id > request) return done;
  }
}

function newerSpaceDenial(sid: string, request: number) {
  return (spaceDenials.get(sid) ?? 0) > request;
}

// Assignment success proves access to the Space, not to any room. Keep its
// source distinguishable so an assignment denial can withdraw just that proof.
const runnerAccessKey = (sid: string) => scopeKey(sid, "\u0000runner");
const verifiedSpaceRequest = (sid: string) => Math.max(
  verifiedAccess.get(scopeKey(sid, "")) ?? 0, verifiedAccess.get(runnerAccessKey(sid)) ?? 0,
);

function currentSpaceEvidence(sid: string, request: number) {
  return verifiedSpaceRequest(sid) <= request && !newerSpaceDenial(sid, request);
}

const roomDeniedAtOrAfter = (key: string, request: number) => (deniedRoomAccess.get(key) ?? 0) >= request;

function verifyRoomAccess(sid: string, rid: string, request: number) {
  if (newerSpaceDenial(sid, request)) return;
  verifyAccess(scopeKey(sid, ""), request);
  const key = scopeKey(sid, rid);
  if (!roomDeniedAtOrAfter(key, request)) verifyAccess(key, request);
}

function keepNewerRooms(sid: string, list: readonly Room[], request: number, keepActiveOtherThan?: string): Room[] {
  const listed = new Set(list.map(r => r.id));
  return [...list, ...roomsOf(sid).filter(r => {
    const key = scopeKey(sid, r.id);
    return !listed.has(r.id) && (newerAccess(key, request) || newerPendingRead(key, request) ||
      (keepActiveOtherThan !== undefined && r.id !== keepActiveOtherThan &&
        activeSpaceId() === sid && activeRoomId() === r.id));
  })];
}

/** Room lists and transcripts are also evidence for their Space. */
function beginSpaceRead(sid: string, request = nextAccessRequest()) {
  const key = scopeKey(sid, "");
  const valid = guard(sid);
  const settle = trackScopedAccessRead(key, request);
  function finish(verified = false) {
    if (verified && valid() && !newerSpaceDenial(sid, request)) verifyAccess(key, request);
    settle();
  }
  return {
    valid,
    request,
    finish,
    finishRooms(list: readonly Room[]) {
      finish(true);
      if (!valid() || newerSpaceDenial(sid, request) || (roomListRequests.get(sid) ?? 0) > request) return;
      roomListRequests.set(sid, request);
      return list.filter(room => {
        if (roomDeniedAtOrAfter(scopeKey(sid, room.id), request)) return false;
        verifyRoomAccess(sid, room.id, request);
        return true;
      });
    },
    publishRooms(list: readonly Room[], keepActiveOtherThan?: string) {
      if (request < (roomArchiveWatermarks.get(sid) ?? 0)) list = keepArchiveFlags(list, roomsOf(sid));
      roomsBySpace.set({ ...roomsBySpace(), [sid]: keepNewerRooms(sid, list, request, keepActiveOtherThan) });
    },
    async deny(apply: () => void) {
      finish();
      if (!valid() || !currentSpaceEvidence(sid, request) || spaceDenials.get(sid) === request) return false;
      spaceDenials.set(sid, request);
      while (valid() && verifiedSpaceRequest(sid) <= request && spaceDenials.get(sid) === request) {
        const newer = newerPendingRead(key, request) ??
          [...pendingMembershipReads].find(([id]) => id > request)?.[1];
        if (!newer) {
          apply(); // stamp/epoch and cache change together, without an intervening await
          return true;
        }
        // A newer attempt isn't a grant. If inconclusive, this refusal still stands.
        await newer;
      }
      return false;
    },
  };
}

/** Track a hosted assignment read without treating an unavailable runner endpoint as loss of membership. */
export function beginRunnerAccessRead(sid: string) {
  const request = nextAccessRequest();
  const scope = guard(sid);
  const valid = () => scope() && !newerSpaceDenial(sid, request);
  const settle = trackScopedAccessRead(scopeKey(sid, ""), request);
  const key = runnerAccessKey(sid);
  let settled = false;
  return {
    request,
    valid,
    finish(verified = false) {
      // Batch publication can come later than the response, after a newer
      // denial has already withdrawn its proof. Never replay that proof.
      if (settled) return;
      settled = true;
      if (verified && valid()) verifyAccess(key, request);
      settle();
    },
    withdraw() {
      if (settled) return;
      settled = true;
      if (valid() && !newerAccess(key, request)) verifiedAccess.delete(key);
      settle();
    },
  };
}

// A successful but older POST may retire its draft, not undo a newer denial.
function observeChatAvailability(request: number, problem: string | null) {
  if (request < chatAvailabilityRequest) return;
  chatAvailabilityRequest = request;
  chatProbeAfter = problem ? Date.now() + LISTS_REFRESH_MS : 0;
  batch(() => {
    if (problem) forgetSenderNotices(CHAT);
    chatUnavailable.set(problem);
  });
}

// Other state modules (src/settings.ts) hook into the session's lifecycle
// here instead of this module importing them.
const transientClearers: ((keepReply: boolean) => void)[] = [];
const sessionEnders: (() => void)[] = [];
const spacePurgers: ((spaceId: string) => void)[] = [];
const manageOpeners: ((spaceId: string, section: "members" | "runner") => void)[] = [];
/** Drop transient UI on navigation. An overlay may keep the conversation underneath. */
export function onTransientClear(fn: (keepReply: boolean) => void) {
  transientClearers.push(fn);
}
/** Called when the session ends (disconnect, 401): drop everything of the session. */
export function onSessionEnd(fn: () => void) {
  sessionEnders.push(fn);
}
export function onSpacePurged(fn: (spaceId: string) => void) {
  spacePurgers.push(fn);
}
const sessionStarters: ((session: { baseUrl: string; token: string }) => void)[] = [];
/**
 * Called once a session is online. Only src/device uses it: it hands the
 * token straight to the packaged launcher's loopback bridge (POST /v1/session)
 * and keeps no copy.
 */
export function onSessionStart(fn: (session: { baseUrl: string; token: string }) => void) {
  sessionStarters.push(fn);
}
/** Registers the Space settings destination for legacy management links. */
export function onManageOpen(fn: (spaceId: string, section: "members" | "runner") => void) {
  manageOpeners.push(fn);
}

/** The session's client, or null when signed out. Never exposes the token. */
export function apiClient(): Client | null {
  return client;
}

/** A hosted access read can invalidate its session even if its view or result is stale. */
export async function readHostedAccess<T>(c: Client, read: () => Promise<T>): Promise<T> {
  const current = guard();
  try {
    return await read();
  } catch (error) {
    if (current() && client === c && error instanceof ApiError && error.kind === "auth" && error.status === 401) {
      disconnect(error.message);
    }
    throw error;
  }
}

/** A guard for async work started now: still the same session (and Space, when given). */
export function sessionGuard(spaceId?: string) {
  return guard(spaceId);
}

function scopeKey(spaceId: string, roomId: string) {
  return `${spaceId}\u0001${roomId}`;
}
const epochOf = (spaceId: string) => spaceEpoch.get(spaceId) ?? 0;

/** A guard for async work: still the same session, and the space not purged since. */
function guard(spaceId?: string) {
  const sess = session;
  const epoch = spaceId ? epochOf(spaceId) : 0;
  return () => sess === session && (!spaceId || epochOf(spaceId) === epoch);
}

// ------------------------------------------------------------------ skill commands

/**
 * The skills the composer offers with /, per conversation's runner scope:
 * the Chat (its threads share its runner) or a Space (its rooms and threads
 * share it). Read when the person starts a / draft, kept 30 s (a failure
 * 10 s), never on a timer and never blocking typing.
 */
type SkillListEntry = { state: "loading" } | { state: "ready"; list: SkillList; at: number } | { state: "error"; at: number };
const skillLists = signal<Readonly<Record<string, SkillListEntry>>>({});
const SKILL_LIST_TTL_MS = 30_000;
const SKILL_LIST_RETRY_MS = 10_000;

function skillListKey(): string | null {
  if (basePlace() === "chat") return "chat";
  const sid = activeSpaceId();
  return sid ? `space:${sid}` : null;
}

function setSkillList(key: string, entry: SkillListEntry | null) {
  const { [key]: _old, ...rest } = untracked(skillLists);
  skillLists.set(entry ? { ...rest, [key]: entry } : rest);
}

/** The active composer's skill list as the composer sees it. */
export function composerSkillList(): SkillListState {
  const key = skillListKey();
  const entry = key ? skillLists()[key] : undefined;
  if (!entry) return null;
  return entry.state === "ready" ? { state: "ready", list: entry.list } : { state: entry.state };
}

const skillReads = new Map<string, Promise<void>>();
/** Bumped when a list is invalidated: a read started before it never stores its answer. */
const skillListGenerations = new Map<string, number>();

/**
 * Forgets the skill list of the Chat or a Space, so the next / reads it
 * again: after its skill or project switches are saved, or its runner,
 * folder or assignment changed.
 */
export function invalidateComposerSkills(scope: { chat: true } | { spaceId: string }) {
  const key = "chat" in scope ? "chat" : `space:${scope.spaceId}`;
  skillListGenerations.set(key, (skillListGenerations.get(key) ?? 0) + 1);
  skillReads.delete(key);
  if (untracked(skillLists)[key]) setSkillList(key, null);
}

/**
 * Reads the active conversation's skills unless a fresh read is kept; `force`
 * reads again. Resolves when the read running for it (if any) ends.
 */
export function loadComposerSkills(force = false): Promise<void> {
  const c = client;
  const key = skillListKey();
  if (!c || !key) return Promise.resolve();
  const running = skillReads.get(key);
  if (running) return running;
  const old = untracked(skillLists)[key];
  if (!force && old && old.state !== "loading" && Date.now() - old.at < (old.state === "ready" ? SKILL_LIST_TTL_MS : SKILL_LIST_RETRY_MS)) return Promise.resolve();
  const sid = key === "chat" ? undefined : key.slice("space:".length);
  const generation = skillListGenerations.get(key) ?? 0;
  const same = guard(sid);
  const ok = () => same() && (skillListGenerations.get(key) ?? 0) === generation;
  if (old?.state !== "ready") setSkillList(key, { state: "loading" });
  let read: Promise<void> | undefined;
  read = (async () => {
    try {
      const list = sid ? await c.spaceSkills(sid) : await c.chatSkills();
      if (ok()) setSkillList(key, { state: "ready", list, at: Date.now() });
    } catch (error) {
      if (!ok()) return;
      if (error instanceof ApiError && error.kind === "auth") { disconnect(error.message); return; }
      // A server older than 0.7.7 has no skill commands (or the place is gone): nothing to offer.
      if (error instanceof ApiError && error.status === 404) {
        setSkillList(key, { state: "ready", list: { skills: [], project: { available: false, reason: null } }, at: Date.now() });
        return;
      }
      // A kept list stays usable; the server rechecks every skill on send anyway.
      setSkillList(key, old?.state === "ready" ? { ...old, at: Date.now() - SKILL_LIST_TTL_MS + SKILL_LIST_RETRY_MS } : { state: "error", at: Date.now() });
    } finally {
      if (skillReads.get(key) === read) skillReads.delete(key);
    }
  })();
  skillReads.set(key, read);
  return read;
}

/** The skill the active draft invokes, when it's one that can be sent. */
export function composerSkillDraft() {
  const text = draft();
  return isCommandDraft(text) ? resolveSkillDraft(text, composerCommandPlace(), composerSkillList()) : null;
}

onSessionEnd(() => { skillReads.clear(); skillLists.set({}); });
onSpacePurged((spaceId) => setSkillList(`space:${spaceId}`, null));

/** Loads the remembered server URL (never the token). */
export async function restorePreferences(mayRestore: () => boolean = () => true) {
  try {
    const saved = await Storage.getItem(SERVER_URL_KEY);
    if (saved && mayRestore() && status().phase === "signedOut") serverUrlInput.set(saved);
  } catch {
    /* storage unavailable: keep the default */
  }
}

// ------------------------------------------------------------------ connect / disconnect

/** A pending startup read is reusable only during the same verified navigation. */
export function startupReadGuard(spaceId?: string) {
  const valid = guard(spaceId);
  const navigation = navigationGeneration;
  return () => valid() && navigation === navigationGeneration;
}

export type PreparedConnection = Readonly<{ baseUrl: string }>;
const candidates = new WeakMap<PreparedConnection, {
  token: string; who: Me; list: Space[]; remembered: string | null; signal: AbortSignal;
}>();

function credentials(urlInput: string, tokenInput: string) {
  const parsed = parseServerUrl(urlInput);
  if (!parsed.ok) throw new Error(parsed.error);
  // Plain HTTP to a host that is neither loopback nor Tailscale: only once the
  // person confirmed it for this exact address (the screens ask first). The
  // web app's own origin needs no question: the browser already chose it.
  if (parsed.needsConsent && !untracked(() => plainHttpAccepted(parsed.baseUrl)) && parsed.baseUrl !== webOrigin()) {
    throw new Error(`Confirm the unencrypted connection to ${serverHost(parsed.baseUrl)} first.`);
  }
  const token = tokenInput.trim();
  if (!token) throw new ApiError("auth", "Enter your access token (a dev token or a JWT from your identity provider).");
  if (/\s/.test(token)) throw new ApiError("auth", "The access token contains spaces or line breaks; paste only the token itself.");
  return { baseUrl: parsed.baseUrl, token };
}

function verifyConnection(c: Client, baseUrl: string) {
  return Promise.all([c.me(), c.listSpaces(), rememberedSpace(baseUrl)]);
}

/** Probe a candidate without touching the live session, including on failure. */
export async function prepareConnection(baseUrl: string, token: string, signal: AbortSignal): Promise<PreparedConnection> {
  const target = credentials(baseUrl, token);
  const c = createClient({ baseUrl: target.baseUrl, token: () => target.token, signal });
  const [who, list, remembered] = await verifyConnection(c, target.baseUrl);
  if (signal.aborted) throw new ApiError("aborted", "Cancelled");
  const prepared = Object.freeze({ baseUrl: target.baseUrl });
  candidates.set(prepared, { token: target.token, who, list, remembered, signal });
  return prepared;
}

function beginSession(baseUrl: string, token: string) {
  endSession();
  const sess = ++session;
  abort = new AbortController();
  client = createClient({ baseUrl, token: () => (sess === session ? token : ""), signal: abort.signal });
  return { sess, c: client };
}

/** Publish the verified identity, membership and destination together. */
function publishSession(baseUrl: string, token: string, who: Me, list: Space[], remembered: string | null, remember?: boolean) {
  noticeSenderId = who.canonicalId;
  return batch(() => {
    me.set(who.id);
    orgAdmin.set(who.isOrgAdmin);
    spaces.set(list);
    connectedTo.set(baseUrl);
    if (remember !== false) Storage.setItem(SERVER_URL_KEY, baseUrl).catch(() => {});

    const initial = list.find((s) => s.id === remembered);
    let hydration: Promise<void> | undefined;
    if (initial) {
      // Set the Space before exposing the Shell. Chat must not mount while
      // we wait for the selected Space's rooms.
      const current = guard();
      const entering = enterSpace(initial.id, { place: "chat", spaceId: null });
      const navigation = navigationGeneration; // enterSpace starts navigation before its first await
      hydration = entering.then(() => {
        // A running tick reads the active destination after any refreshLists await.
        if (current() && !ticking && navigation === navigationGeneration) kick();
      });
    }
    lastListsRefresh = Date.now();
    failures = 0;
    status.set({ phase: "online" });
    // Membership sync belongs to the session, not to a room entry or transcript.
    kick();
    for (const fn of sessionStarters) fn({ baseUrl, token });
    return hydration;
  });
}

/** Consume a verified candidate synchronously. Subsequent requests have their own session lifetime. */
export function adoptConnection(prepared: PreparedConnection, opts: { remember?: boolean } = {}): void {
  const candidate = candidates.get(prepared);
  if (!candidate) throw new Error("Connection was not prepared or was already adopted.");
  candidates.delete(prepared);
  if (candidate.signal.aborted) throw new ApiError("aborted", "Cancelled");
  batch(() => {
    beginSession(prepared.baseUrl, candidate.token);
    connectError.set(null);
    void publishSession(prepared.baseUrl, candidate.token, candidate.who, candidate.list, candidate.remembered, opts.remember);
  });
}

/**
 * `remember: false` (the desktop-hosted local workspace): don't save this URL
 * as the server to offer next time, so the remote choice stays as it was.
 */
export async function connect(urlInput: string, tokenInput: string, opts: { remember?: boolean } = {}): Promise<boolean> {
  let target: ReturnType<typeof credentials>;
  try {
    target = credentials(urlInput, tokenInput);
  } catch (error) {
    connectError.set((error as Error).message);
    return false;
  }
  const { baseUrl, token } = target;
  connectRefused = false;
  const { sess, c } = beginSession(baseUrl, token);
  batch(() => {
    connectError.set(null);
    status.set({ phase: "connecting" });
  });

  try {
    const [who, list, remembered] = await verifyConnection(c, baseUrl);
    if (sess !== session) return false;
    // The Shell can mount immediately, but don't offer to keep the token if
    // room hydration lost the session or the person switched in the meantime.
    await publishSession(baseUrl, token, who, list, remembered, opts.remember);
    return sess === session;
  } catch (error) {
    if (sess === session) {
      endSession();
      connectRefused = error instanceof ApiError && error.kind === "auth";
      connectError.set(describe(error, "Could not connect"));
    }
    return false;
  }
}

export function disconnect(reason?: string) {
  endSession();
  connectError.set(reason ?? null);
}

/** Retry now instead of waiting for the backoff. */
export function retryNow() {
  if (status().phase === "retrying") kick();
}

// ------------------------------------------------------------------ spaces

function supersedeRoomEntry() {
  // The read can still settle as access evidence, but no longer owns navigation.
  roomEntryNavigation = undefined;
  switchingSpace.set(false);
}

export function openChat() {
  openChatThread(null);
}

/** Opens the Chat on thread `id`, or on the main Chat when null. */
export function openChatThread(id: string | null) {
  if (basePlace() === "chat" && !settingsOpen() && activeChatThreadId() === id) return;
  navigationGeneration++;
  batch(() => {
    supersedeRoomEntry();
    clearTransient();
    view.set("room");
    settingsOpen.set(false);
    basePlace.set("chat");
    activeChatThreadId.set(id);
    actionError.set(null);
    notice.set(null);
  });
  lastRunsRefresh = 0;
  kick();
}

/** Open a destination outside a Space. Explicit sub-route moves also supersede old navigation intents. */
export function openPlace(where: "search" | "library" | "pages" | "schedules" | "archive" | "dm", { subrouteChanged = false } = {}) {
  if (basePlace() === where && !settingsOpen()) {
    if (subrouteChanged) {
      navigationGeneration++;
      if (where === "dm") clearTransient();
    }
    return;
  }
  navigationGeneration++;
  batch(() => {
    supersedeRoomEntry();
    clearTransient();
    view.set("room");
    settingsOpen.set(false);
    basePlace.set(where);
    actionError.set(null);
    notice.set(null);
  });
}

/** Deep links must land on the exact room or stay where they are. Validate
 * with a fresh membership-checked list before changing navigation. */
export async function openExactRoom(spaceId: string, roomId: string, stillHere: () => boolean, eventId?: number): Promise<boolean> {
  return openVerifiedRoom(spaceId, roomId, stillHere, eventId);
}

export function openVerifiedSpace(spaceId: string, stillHere: () => boolean): Promise<boolean> {
  return openVerifiedRoom(spaceId, null, stillHere);
}

async function openVerifiedRoom(spaceId: string, target: string | null, stillHere: () => boolean, eventId?: number): Promise<boolean> {
  const c = client;
  if (!c || switchingSpace() || target === "" || !spaces().some(s => s.id === spaceId)) return false;
  const generation = navigationGeneration;
  const read = beginSpaceRead(spaceId);
  let result: Room[];
  try {
    result = await c.listRooms(spaceId);
  } catch (error) {
    if (isAccessDenial(error)) void read.deny(() => dropLostSpace(spaceId));
    else read.finish();
    throw error;
  }
  const list = read.finishRooms(result);
  const roomId = target ?? pickRoom(spaceId, list ?? EMPTY_ROOMS);
  const room = list?.find(r => r.id === roomId);
  if (switchingSpace() || generation !== navigationGeneration || !stillHere() || !roomId || !room) return false;
  navigationGeneration++;
  lastRoomBySpace.set(spaceId, room.anchorEventId && room.parentRoomId ? room.parentRoomId : roomId);
  batch(() => {
    clearTransient();
    read.publishRooms(list!);
    activeSpaceId.set(spaceId);
    showRoom(room, roomId);
    view.set("room");
    settingsOpen.set(false);
    basePlace.set("space");
    actionError.set(null);
    notice.set(null);
    if (eventId !== undefined) focusTarget.set({ scope: scopeKey(spaceId, roomId), eventId });
  });
  rememberSpace(spaceId);
  kick();
  return true;
}

/** Check an Archive link against a fresh Chat thread list before navigating. */
export async function openExactChatThread(id: string, stillHere: () => boolean): Promise<boolean> {
  const current = startupReadGuard();
  if (!await refreshChatThreads(true) || !current() || !stillHere() || !chatThreads().some(t => t.id === id)) return false;
  openChatThread(id);
  return true;
}

/** Update visible lists after the server confirms a personal archive change.
 * The normal polling loop still owns the authoritative snapshots. */
export function applyArchiveFlag(kind: "space" | "room" | "thread" | "chat_thread", id: string, spaceId: string | undefined, archived: boolean) {
  const flag = <T extends { id: string }>(item: T) => item.id === id ? { ...item, archived } : item;
  if (kind === "chat_thread") {
    setChatThreads(chatThreads().map(flag));
    lastChatThreadsRefresh = 0;
  } else if (kind === "space") {
    spaceArchiveWatermark = nextAccessRequest();
    spaces.set(spaces().map(flag));
    lastListsRefresh = 0;
  } else if (spaceId) {
    roomArchiveWatermarks.set(spaceId, nextAccessRequest());
    const cached = roomsBySpace();
    if (cached[spaceId]) roomsBySpace.set({ ...cached, [spaceId]: cached[spaceId].map(flag) });
    lastListsRefresh = 0;
  }
  kick();
}

/**
 * Where a search result (or anything else) points: the personal Chat when
 * `spaceId` is null, otherwise a room or thread of a Space.
 */
export type Location = { spaceId: string | null; roomId: string | null; eventId?: number };

/**
 * The event to bring into view after `openLocation`, keyed by where it is
 * (`chat` or `<space>\u0001<room>`). Conversations may read it; it is cleared
 * on any move and at sign-out.
 */
export const focusTarget = signal<{ scope: string; eventId: number } | null>(null);

/**
 * Opens what a location points at. Only Spaces the user is a member of now
 * can be opened; a room or thread that isn't visible says so instead of
 * opening something else. Resolves to whether it got there.
 */
export async function openLocation(target: Location): Promise<boolean> {
  if (!client) return false;
  if (target.spaceId === null) {
    // A Chat result's room is its Chat thread; none is the main Chat.
    const thread = target.roomId ?? null;
    if (thread && !chatThreads().some(t => t.id === thread)) await refreshChatThreads();
    if (thread && !chatThreads().some(t => t.id === thread)) {
      notice.set("That Chat thread isn't available any more.");
      return false;
    }
    openChatThread(thread);
    if (target.eventId !== undefined) focusTarget.set({ scope: chatScopeOf(thread), eventId: target.eventId });
    return true;
  }
  const sid = target.spaceId;
  if (!spaces().some((s) => s.id === sid)) {
    notice.set("That Space isn't available to you any more.");
    return false;
  }
  const rid = target.roomId;
  if (rid && !roomsOf(sid).find(r => r.id === rid)?.anchorEventId) lastRoomBySpace.set(sid, rid);
  await selectSpace(sid);
  if (activeSpaceId() !== sid || basePlace() !== "space") return false;
  if (!rid) return true;
  if (!rooms().some((r) => r.id === rid)) {
    try {
      await refreshLists(true); // a thread created moments ago
    } catch {
      /* the loop reports connection problems */
    }
  }
  if (activeSpaceId() !== sid) return false;
  if (!rooms().some((r) => r.id === rid)) {
    notice.set("That room or thread isn't visible to you (yet).");
    return false;
  }
  selectRoom(rid);
  if (target.eventId !== undefined) focusTarget.set({ scope: scopeKey(sid, rid), eventId: target.eventId });
  return true;
}

/**
 * Opens Settings at `section`, as a modal over the main panel, or moves the
 * open modal to that section. Works with no Space at all. What is underneath
 * (place, Space, room, view, drafts, scroll) is kept for closeSettings; only
 * what is shown once (tokens, confirmations) is dropped, as on any move.
 */
export function openSettings(section: SettingsSection | SettingsAlias | "about-privacy" | "websearch-browser" = settingsSection()) {
  const page = section === "providers" ? "connections" : section === "routing" ? "models"
    : section === "metro-chat" ? "chat"
    : section === "about-privacy" ? "about" : section === "websearch-browser" ? "browser" : section;
  if ((page === "about" || page === "websearch") && !settingsExtensionAvailable(page)) return;
  batch(() => {
    settingsAnchor.set(section === "about-privacy" ? "privacy" : null);
    if (settingsOpen() && settingsSection() === page) return;
    clearTransient(true);
    settingsSection.set(page);
    settingsOpen.set(true);
  });
}

/** Closes the Settings modal and returns to what was underneath, as it was. */
export function closeSettings() {
  if (!settingsOpen()) return;
  batch(() => {
    clearTransient(true);
    settingsOpen.set(false);
    settingsAnchor.set(null);
  });
}

export async function selectSpace(spaceId: string): Promise<void> {
  if (!client || !spaces().some(s => s.id === spaceId)) return;
  if (spaceId === activeSpaceId() && basePlace() === "space") {
    // Repeated clicks on the pending target aren't a new entry. Clicking any
    // other Space is deliberate navigation, even during startup hydration.
    if (roomEntryNavigation === navigationGeneration) {
      if (settingsOpen()) closeSettings();
      return;
    }
    if (roomsBySpace()[spaceId] && !settingsOpen()) return;
  }
  const current = guard();
  const entering = enterSpace(spaceId, { place: basePlace(), spaceId: activeSpaceId() });
  const navigation = navigationGeneration;
  await entering;
  if (current() && navigation === navigationGeneration) kick();
}

/** Publish an acknowledged Create without replacing newer access evidence. */
function publishCreatedSpace(space: Space, request: number): boolean {
  if (newerSpaceDenial(space.id, request)) return false;
  const key = scopeKey(space.id, "");
  const listed = spaces();
  const previous = listed.find(s => s.id === space.id);
  if (verifiedSpaceRequest(space.id) > request) return !!previous;
  // The POST proves access even if the first room read is inconclusive.
  verifyAccess(key, request);
  spaces.set([...listed.filter(s => s.id !== space.id), mergeSpaceRunnerHint(space, previous, request)]);
  return true;
}

type CreateSpaceOptions = {
  formIsCurrent?: () => boolean;
  attachRunner?: (space: Space, scope: {
    mayAttach: () => boolean;
    mayShowOutcome: () => boolean;
  }) => Promise<void>;
  onError?: (message: string) => void;
};

// Also catches a modal opened and closed while creating or checking the runner.
let createSpaceContext = 0;
onTransientClear(() => { createSpaceContext++; });

export async function createSpace(nameInput: string, options?: CreateSpaceOptions): Promise<boolean> {
  const name = nameInput.trim();
  const c = client;
  if (!c || creatingSpace()) return false;
  if (!name) {
    const message = "Space name can't be empty.";
    if (options?.onError) options.onError(message);
    else actionError.set(message);
    return false;
  }
  const ok = guard();
  const origin = navigationGeneration;
  const originPlace = place(), originView = view();
  const stillHere = () => origin === navigationGeneration && originPlace === place() && originView === view();
  const source = createSpaceContext;
  let created = false;
  let fromOriginalForm = false;
  const captureForm = () => {
    // Publishing the first Space can unmount onboarding. Check the actual
    // submitting form before that expected transition, not after the read.
    fromOriginalForm = stillHere() && source === createSpaceContext && !!options?.formIsCurrent?.();
  };
  batch(() => {
    creatingSpace.set(true);
    actionError.set(null);
  });
  try {
    const request = nextAccessRequest();
    const space = await c.createSpace(name);
    if (!ok()) return false;
    created = true;
    if (newerSpaceDenial(space.id, request)) return true;
    if (lastMembershipRequest > request && !spaces().some(s => s.id === space.id)) {
      // The newer list may have been taken before the POST committed, or
      // after the Space disappeared. Only a fresh read can distinguish them.
      // A failed check doesn't undo the accepted POST or make it safe to retry.
      const checked = await refreshMembership(c, { beforePublish: captureForm }).catch(error => {
        if (ok() && error instanceof ApiError && error.kind === "auth") disconnect(error.message);
        return undefined;
      });
      if (!ok()) return false;
      const verified = verifiedSpaceRequest(space.id);
      if (checked === undefined || verified < checked || newerSpaceDenial(space.id, verified) ||
        !spaces().some(s => s.id === space.id)) return true;
    } else {
      captureForm();
      if (!publishCreatedSpace(space, request)) return true;
    }
    if (!stillHere()) return true; // the sidebar may update, but don't override navigation
    const confirmed = spaces().find(s => s.id === space.id);
    if (!confirmed) return true;
    const expectedContext = createSpaceContext + 1; // enterSpace clears transients once
    const spaceOK = guard(space.id);
    const entering = enterSpace(confirmed.id, { place: basePlace(), spaceId: activeSpaceId() });
    const navigation = navigationGeneration;
    await entering;
    if (!ok()) return false;
    if (navigation === navigationGeneration) kick();
    // Returning to the same Space can show a missing attachment, but cannot
    // revive consent invalidated by a move or dialog.
    const mayShowOutcome = () => spaceOK() && basePlace() === "space" && view() === "room" && activeSpaceId() === space.id;
    if (options?.attachRunner && mayShowOutcome()) {
      await options.attachRunner(confirmed, {
        mayAttach: () => fromOriginalForm && navigation === navigationGeneration && createSpaceContext === expectedContext &&
          mayShowOutcome() && !newerSpaceDenial(space.id, verifiedSpaceRequest(space.id)),
        mayShowOutcome,
      });
    }
    return ok();
  } catch (error) {
    if (!ok()) return false;
    if (error instanceof ApiError && error.kind === "auth") disconnect(error.message);
    else if (created) return true; // a follow-up failure doesn't undo the POST
    else if (stillHere()) {
      if (options?.onError) options.onError(describe(error, "Could not create the Space"));
      else handleActionError(error, "Could not create the Space");
    }
    return false;
  } finally {
    if (ok()) creatingSpace.set(false);
  }
}

/**
 * Makes `spaceId` active: loads its rooms if needed and opens its last room,
 * else its lobby. If the Space can't be opened, purges it on 403/404 and
 * returns to where the user was.
 */
async function enterSpace(spaceId: string, previous: { place: MainPlace; spaceId: string | null }): Promise<void> {
  const c = client;
  if (!c) return;
  const navigation = ++navigationGeneration;
  roomEntryNavigation = navigation;
  const currentSession = guard();
  const ok = guard(spaceId);
  const read = !roomsBySpace()[spaceId] ? beginSpaceRead(spaceId) : undefined;
  batch(() => {
    clearTransient();
    view.set("room");
    settingsOpen.set(false);
    basePlace.set("space");
    activeSpaceId.set(spaceId);
    activeRoomId.set(pickRoom(spaceId, roomsBySpace()[spaceId] ?? EMPTY_ROOMS));
    actionError.set(null);
    notice.set(null);
    switchingSpace.set(true);
  });
  try {
    if (read) {
      const list = read.finishRooms(await c.listRooms(spaceId));
      if (!ok() || navigation !== navigationGeneration) return;
      batch(() => {
        if (list) read.publishRooms(list);
        if (activeSpaceId() === spaceId) activeRoomId.set(pickRoom(spaceId, roomsBySpace()[spaceId] ?? EMPTY_ROOMS));
      });
    }
    if (activeSpaceId() === spaceId) rememberSpace(spaceId);
  } catch (error) {
    if (!ok() || isAborted(error)) { read?.finish(); return; }
    if (error instanceof ApiError && error.kind === "auth") {
      read?.finish();
      disconnect(error.message);
      return;
    }
    const failed = (unlist: boolean) => {
      if (navigation !== navigationGeneration) {
        if (unlist) dropLostSpace(spaceId);
        return;
      }
      const name = spaces().find(s => s.id === spaceId)?.name ?? spaceId;
      const back = previous.spaceId && previous.spaceId !== spaceId &&
        spaces().some(s => s.id === previous.spaceId) && roomsBySpace()[previous.spaceId] ? previous.spaceId : null;
      batch(() => {
        if (unlist) purgeSpace(spaceId, true);
        activeSpaceId.set(back);
        activeRoomId.set(back ? pickRoom(back, roomsBySpace()[back] ?? EMPTY_ROOMS) : null);
        basePlace.set(back && previous.place === "space" ? "space" : "chat");
        actionError.set(`Couldn't open ${name}: ${describe(error, "error")}`);
      });
    };
    if (read && isAccessDenial(error)) {
      if (await read.deny(() => failed(true))) return;
    } else {
      read?.finish();
    }
    if (!ok() || navigation !== navigationGeneration) return;
    const verifiedRooms = roomsBySpace()[spaceId];
    if (verifiedRooms) {
      activeRoomId.set(pickRoom(spaceId, verifiedRooms));
      rememberSpace(spaceId);
      return;
    }
    failed(false);
  } finally {
    if (currentSession() && roomEntryNavigation === navigation) {
      roomEntryNavigation = undefined;
      switchingSpace.set(false);
    }
  }
}

/** Loads a Space's rooms into the cache if they aren't there (for dispatch and runs). */
async function ensureRooms(spaceId: string): Promise<readonly Room[]> {
  const cached = roomsBySpace()[spaceId];
  if (cached) return cached;
  const c = client;
  if (!c) return EMPTY_ROOMS;
  const read = beginSpaceRead(spaceId);
  try {
    const list = read.finishRooms(await c.listRooms(spaceId));
    if (list) read.publishRooms(list);
    return read.valid() ? roomsBySpace()[spaceId] ?? EMPTY_ROOMS : EMPTY_ROOMS;
  } catch (error) {
    if (read.valid() && isAccessDenial(error)) {
      const dropped = await read.deny(() => dropLostSpace(spaceId));
      if (!dropped && read.valid() && roomsBySpace()[spaceId]) return roomsBySpace()[spaceId]!;
    } else {
      read.finish();
    }
    throw error;
  }
}

function pickRoom(spaceId: string, list: readonly Room[]): string | null {
  list = list.filter(r => r.anchorEventId === undefined);
  const last = lastRoomBySpace.get(spaceId);
  if (last && list.some((r) => r.id === last)) return last;
  return (
    list.find((r) => r.id === LOBBY)?.id ??
    list.find((r) => r.name.trim().toLowerCase() === LOBBY)?.id ??
    list[0]?.id ??
    null
  );
}

/** Forgets everything cached for a Space; `unlist` also removes it from the list. */
function purgeSpace(spaceId: string, unlist: boolean) {
  clearSpaceRunnerOrder(spaceId);
  spaceEpoch.set(spaceId, epochOf(spaceId) + 1);
  releaseDelete();
  // Keep denial evidence for the session. A complete list may still be on
  // the wire from before the denial, even if this id was unknown to it.
  roomListRequests.delete(spaceId);
  roomArchiveWatermarks.delete(spaceId);
  const prefix = scopeKey(spaceId, "");
  for (const key of pendingAccessReads.keys()) if (key.startsWith(prefix)) pendingAccessReads.delete(key);
  for (const key of [...cursors.keys()]) if (key.startsWith(prefix)) cursors.delete(key);
  for (const key of [...inflight.keys()]) if (key.startsWith(prefix)) inflight.delete(key);
  for (const key of [...pollAgain]) if (key.startsWith(prefix)) pollAgain.delete(key);
  for (const key of noticeEpochs.keys()) if (key.startsWith(prefix)) noticeEpochs.delete(key);
  for (const key of verifiedAccess.keys()) if (key.startsWith(prefix)) verifiedAccess.delete(key);
  for (const key of accessProbes.keys()) if (key.startsWith(prefix)) accessProbes.delete(key);
  for (const [key, receipt] of pendingSenderNotices) {
    if (receipt.destination.kind === "room" && receipt.destination.spaceId === spaceId) pendingSenderNotices.delete(key);
  }
  lastRoomBySpace.delete(spaceId);
  const strip = <T,>(record: Record<string, T>) => {
    const next: Record<string, T> = {};
    for (const key of Object.keys(record)) if (!key.startsWith(prefix)) next[key] = record[key];
    return next;
  };
  batch(() => {
    for (const purge of spacePurgers) purge(spaceId);
    if (activeSpaceId() === spaceId) clearReplyPane();
    replySelections.set(strip(replySelections()));
    stashedDrafts.set(strip(stashedDrafts()));
    const { [spaceId]: _gone, ...restRooms } = roomsBySpace();
    roomsBySpace.set(restRooms);
    eventsByScope.set(strip(eventsByScope()));
    loadedScopes.set(strip(loadedScopes()));
    reactionsByScope.set(strip(reactionsByScope()));
    senderNotices.set(strip(senderNotices()));
    if (unlist) spaces.set(spaces().filter((s) => s.id !== spaceId));
    if (dispatchTarget()?.spaceId === spaceId) dispatchTarget.set(null);
    clearDispatchRoomChecks(prefix);
    const { [spaceId]: _members, ...restMembers } = membersBySpace();
    membersBySpace.set(restMembers);
    const { [spaceId]: _error, ...restErrors } = memberFailures();
    memberFailures.set(restErrors);
    const { [spaceId]: _evidence, ...restEvidence } = memberEvidence();
    memberEvidence.set(restEvidence);
    memberRequests.delete(spaceId);
    memberVersions.delete(spaceId);
    if (activeScope().startsWith(prefix)) writeMentionDraft(EMPTY_MENTION_DRAFT, null);
    if (basePlace() === "space" && !settingsOpen() && activeSpaceId() === spaceId) clearTransient();
  });
}

/** Remove only the scope of a verified refusal, not the user's newer destination. */
function dropLostSpace(spaceId: string, show = true) {
  const name = spaces().find(s => s.id === spaceId)?.name;
  batch(() => {
    purgeSpace(spaceId, true);
    if (activeSpaceId() !== spaceId) return;
    activeSpaceId.set(null);
    activeRoomId.set(null);
    if (basePlace() === "space") {
      view.set("room");
      actionError.set(null);
      notice.set(show && name ? `You no longer have access to ${name}.` : null);
      basePlace.set("chat");
      if (!ticking) kick();
    }
  });
}

async function rememberedSpace(server: string): Promise<string | null> {
  try {
    const raw = await Storage.getItem(LAST_SPACE_KEY);
    const saved = raw ? JSON.parse(raw) : null;
    return saved && saved.server === server && typeof saved.space === "string" ? saved.space : null;
  } catch {
    return null;
  }
}

function rememberSpace(spaceId: string) {
  const server = connectedTo();
  if (server) Storage.setItem(LAST_SPACE_KEY, JSON.stringify({ server, space: spaceId })).catch(() => {});
}

// ------------------------------------------------------------------ rooms

export function selectRoom(roomId: string) {
  const sid = activeSpaceId();
  if (!sid || (roomId === activeRoomId() && !replyPane() && !openingReply() && view() === "room" && basePlace() === "space" && !settingsOpen())) return;
  const room = rooms().find(r => r.id === roomId);
  navigationGeneration++;
  lastRoomBySpace.set(sid, room?.anchorEventId && room.parentRoomId ? room.parentRoomId : roomId);
  batch(() => {
    clearTransient();
    view.set("room");
    settingsOpen.set(false);
    basePlace.set("space");
    showRoom(room, roomId);
    actionError.set(null);
    notice.set(null);
  });
  kick();
}

function showRoom(room: Room | undefined, roomId: string) {
  if (room?.anchorEventId && room.parentRoomId) {
    activeRoomId.set(room.parentRoomId);
    composerTarget.set("thread");
    openedReply.set({ parentId: room.parentRoomId, roomId, anchorId: room.anchorEventId });
  } else activeRoomId.set(roomId);
}

let replyOpenRequest = 0;
function clearReplyPane() {
  replyOpenRequest++;
  openingReply.set(false);
  openedReply.set(null);
  composerTarget.set("thread");
  replyAnchor.set(null);
}

export function closeReplyPane() {
  batch(() => {
    clearReplyPane();
    replySummaryAfter = 0;
    focusTarget.set(null);
    actionError.set(null);
    notice.set(null);
  });
  kick();
}

/** Open exactly this parent event. Never infer a destination from a reply-room name. */
export async function openReplyThread(event: RoomEvent): Promise<boolean> {
  const c = client, parent = activeRoom(), sid = activeSpaceId();
  if (!c || !parent || parent.parentRoomId || !sid || !inSpaceComposer() || !canOpenThread(event) ||
    !eventsInRoom(parent.id).includes(event)) return false;
  const pane = replyPane();
  if (pane?.anchorId === event.id) {
    activateComposer("thread");
    return true;
  }
  const ticket = ++replyOpenRequest;
  const valid = guard(sid);
  const here = () => valid() && replyOpenRequest === ticket && activeRoomId() === parent.id && inSpaceComposer();
  const request = nextAccessRequest();
  openingReply.set(true);
  try {
    const thread = await c.replyThread(sid, parent.id, event.id);
    if (!here() || newerSpaceDenial(sid, request) || roomDeniedAtOrAfter(scopeKey(sid, parent.id), request) ||
      roomDeniedAtOrAfter(scopeKey(sid, thread.id), request)) return false;
    verifyRoomAccess(sid, thread.id, request);
    batch(() => {
      const rows = roomsOf(sid);
      const archived = rows.find(r => r.id === thread.id)?.archived;
      roomsBySpace.set({ ...roomsBySpace(), [sid]: [...rows.filter(r => r.id !== thread.id), { ...thread, archived }] });
      replyAnchor.set(event);
      composerTarget.set("thread");
      openedReply.set({ parentId: parent.id, roomId: thread.id, anchorId: event.id });
      focusTarget.set(null);
      actionError.set(null);
      notice.set(null);
    });
    kick();
    return true;
  } catch (error) {
    if (valid() && error instanceof ApiError && error.kind === "auth") disconnect(error.message);
    if (!here()) return false;
    if (isAccessDenial(error)) void lostAccess(sid, parent.id);
    handleActionError(error, "Could not open the thread");
    return false;
  } finally {
    if (replyOpenRequest === ticket) openingReply.set(false);
  }
}

export async function createRoom(nameInput: string, options?: { onError?: (message: string) => void }): Promise<boolean> {
  const name = nameInput.trim();
  const c = client;
  const sid = activeSpaceId();
  if (!c || !sid || creatingRoom()) return false;
  if (!name) {
    const message = "Room name can't be empty.";
    if (options?.onError) options.onError(message);
    else actionError.set(message);
    return false;
  }
  const ok = guard(sid);
  batch(() => {
    creatingRoom.set(true);
    actionError.set(null);
  });
  try {
    const request = nextAccessRequest();
    const room = await c.createRoom(sid, name);
    if (!ok()) return false;
    if (roomDeniedAtOrAfter(scopeKey(sid, room.id), request)) return true;
    verifyRoomAccess(sid, room.id, request);
    const list = roomsBySpace()[sid] ?? EMPTY_ROOMS;
    batch(() => {
      if (!list.some((r) => r.id === room.id)) roomsBySpace.set({ ...roomsBySpace(), [sid]: [...list, room] });
    });
    if (activeSpaceId() === sid) selectRoom(room.id);
    lastListsRefresh = 0; // pick up rooms others created, in server order
    kick();
    return true;
  } catch (error) {
    if (ok()) {
      if (options?.onError && !(error instanceof ApiError && error.kind === "auth") && !isAccessDenial(error)) {
        options.onError(describe(error, "Could not create the room"));
      } else {
        handleActionError(error, "Could not create the room", sid);
      }
    }
    return false;
  } finally {
    if (ok()) creatingRoom.set(false);
  }
}

// ------------------------------------------------------------------ attachments (hook)

/**
 * Where a message goes: the personal Chat (files to the sender's personal
 * library) or a Space's room or thread (files to that Space's library).
 */
export type SendDestination = { kind: "chat"; thread?: string } | { kind: "room"; spaceId: string; roomId: string };

// Only the initiating POST writes here. Not an event cache: it is never
// merged into a transcript, persisted, or used for model/search history.
export type SenderNotice = SenderNoticeDetails & { destination: SendDestination };
type ConfirmedSenderNotice = { note: SenderNotice; row: RoomEvent };
type PendingSenderNotice = PostedSenderNotes & { destination: SendDestination };
const senderNotices = signal<Record<string, ReadonlyMap<number, ConfirmedSenderNotice | null>>>({});
const pendingSenderNotices = new Map<string, PendingSenderNotice>();
// FIFO across the session: only uncorroborated receipts hold a copy of the
// text (at most 16k code units each), and an idle room can't block a new one.
const MAX_PENDING_SENDER_NOTICES = 32;
const noticeEpochs = new Map<string, number>();
const noticeEpoch = (scope: string) => noticeEpochs.get(scope) ?? 0;
const destinationScope = (to: SendDestination) => to.kind === "chat" ? chatScopeOf(to.thread) : scopeKey(to.spaceId, to.roomId);
const pendingKey = (scope: string, id: number) => JSON.stringify([scope, id]);

function noticeDestinationVisible(to: SendDestination) {
  return to.kind === "chat" ? !chatUnavailable() && (!to.thread || chatThreads().some(t => t.id === to.thread)) :
    spaces().some(s => s.id === to.spaceId) && !!roomsBySpace()[to.spaceId]?.some(r => r.id === to.roomId);
}

function forgetSenderNotices(scope: string) {
  noticeEpochs.set(scope, noticeEpoch(scope) + 1);
  for (const [key, receipt] of pendingSenderNotices) {
    if (destinationScope(receipt.destination) === scope) pendingSenderNotices.delete(key);
  }
  const { [scope]: removed, ...rest } = senderNotices();
  if (removed) senderNotices.set(rest);
}

/** The POST belongs to this principal and destination even after navigation. */
function captureSendOrigin(c: Client, to: SendDestination) {
  const scope = destinationScope(to);
  const sender = me();
  const privateSender = noticeSenderId;
  const valid = guard(to.kind === "room" ? to.spaceId : undefined);
  const sameAccount = () => !!sender && me() === sender && client === c && valid();
  const canRetireDraft = () => sameAccount() && (to.kind === "chat" || noticeDestinationVisible(to));
  const request = nextAccessRequest();
  const epoch = noticeEpoch(scope);
  const after = cursors.get(scope) ?? 0;
  const wasVisible = noticeDestinationVisible(to);
  const current = () => sameAccount() && noticeEpoch(scope) === epoch;
  return {
    current,
    canRetireDraft,
    acknowledge(posted: PostedSenderNotes | null): boolean {
      if (!sameAccount()) return false;
      if (to.kind === "room" && noticeDestinationVisible(to)) verifyRoomAccess(to.spaceId, to.roomId, request);
      else if (to.kind === "chat") {
        verifyAccess(CHAT, request);
        observeChatAvailability(request, null);
      }
      if (!posted || posted.senderId !== privateSender || posted.eventId <= after ||
        !wasVisible || !current() || !noticeDestinationVisible(to)) return false;
      const notes = senderNotices()[scope];
      const key = pendingKey(scope, posted.eventId);
      if (notes?.has(posted.eventId) || pendingSenderNotices.has(key)) return false;
      const receipt = { ...posted, destination: to };
      if (posted.eventId <= (cursors.get(scope) ?? 0)) {
        const confirmed = corroborateSenderNotice(receipt, eventsByScope()[scope] ?? EMPTY_EVENTS);
        if (!confirmed) return false;
        senderNotices.set({ ...senderNotices(), [scope]: new Map(notes).set(posted.eventId, confirmed) });
      } else {
        if (pendingSenderNotices.size >= MAX_PENDING_SENDER_NOTICES) {
          pendingSenderNotices.delete(pendingSenderNotices.keys().next().value!);
        }
        pendingSenderNotices.set(key, receipt);
      }
      return true;
    },
    deny() {
      if (!current() || newerAccess(scope, request)) return;
      forgetSenderNotices(scope);
      if (to.kind === "room") {
        closeDeniedReply(to.spaceId, to.roomId);
        void recheckRoomAccess(c, to, sameAccount, false);
      }
    },
  };
}

function corroborateSenderNotice(receipt: PendingSenderNotice, rows: readonly RoomEvent[]): ConfirmedSenderNotice | null {
  const { text, recipientsKey, replyTo, ...note } = receipt;
  const row = rows.find(e => e.id === note.eventId);
  return row && row.actorId === note.senderId && isCanonicalMessageRow(row) &&
    row.createdAt === note.createdAt && row.text === text && row.replyTo === replyTo &&
    renderedRecipientsKey(row.mentions) === recipientsKey ? { note, row } : null;
}

/** Resolve POST evidence once, when polling reaches the id. Polls create no receipts. */
function reconcileSenderNotices(scope: string, through: number, rows: readonly RoomEvent[]) {
  const saved = senderNotices()[scope];
  let next: Map<number, ConfirmedSenderNotice | null> | undefined;
  if (saved && rows.length) {
    for (const id of saved.keys()) if (id < rows[0]!.id) (next ??= new Map(saved)).delete(id);
  }
  for (const [key, receipt] of pendingSenderNotices) {
    if (receipt.eventId > through || destinationScope(receipt.destination) !== scope) continue;
    pendingSenderNotices.delete(key);
    const confirmed = corroborateSenderNotice(receipt, rows);
    if (confirmed) (next ??= new Map(saved)).set(receipt.eventId, confirmed);
  }
  if (next) senderNotices.set({ ...senderNotices(), [scope]: next });
}

export function activeSenderNotice(event: RoomEvent): SenderNotice | null {
  if (event.kind !== "message" || !event.actorId || event.actorId !== me()) return null;
  if (basePlace() !== "chat" && (basePlace() !== "space" || view() !== "room" || switchingSpace())) return null;
  const entry = senderNotices()[activeScope()]?.get(event.id);
  if (entry?.row !== event || !noticeDestinationVisible(entry.note.destination) || !activeEvents().includes(event)) return null;
  return entry.note;
}

/** A delayed UI callback must not act on a notice from a place already left. */
export function senderNoticeIsCurrent(note: SenderNotice) {
  const scope = destinationScope(note.destination);
  const entry = senderNotices()[scope]?.get(note.eventId);
  return me() === note.senderId && !settingsOpen() && scope === activeScope() &&
    (note.destination.kind === "chat" ? basePlace() === "chat" : inSpaceComposer()) &&
    noticeDestinationVisible(note.destination) && entry?.note === note && !!eventsByScope()[scope]?.includes(entry.row);
}

export function dismissSenderNotice(note: SenderNotice) {
  if (!senderNoticeIsCurrent(note)) return;
  const scope = destinationScope(note.destination);
  const notes = new Map(senderNotices()[scope]);
  notes.set(note.eventId, null);
  senderNotices.set({ ...senderNotices(), [scope]: notes });
}

/** Prepare a bound generic mention only in an empty Space draft. */
export function prepareSenderNoticeDraft(note: SenderNotice): number | null {
  if (note.addressing?.kind !== "classification_failed" || note.destination.kind !== "room" ||
    !senderNoticeIsCurrent(note) || sending()) return null;
  if (draft() || attachments?.pending(activeScope())) return draft().length; // focus the existing draft
  return addMention({ kind: "agent" });
}

/**
 * Files staged in the composer, uploaded on submission. Registered by
 * src/features/attachments so this module needs no library code. `upload`
 * puts every staged file of `scope` in the destination's library (reusing
 * ids a failed attempt already got) and resolves to their ids, or to the
 * message to show when one failed, naming the action to retry (nothing is
 * posted then, the draft and files stay). `sent` drops the files a message carried.
 */
export type AttachmentHook = {
  pending(scope: string): boolean;
  upload(scope: string, to: SendDestination, retryAction: "Send" | "Save Note", ok: () => boolean): Promise<{ ids: string[]; keys: string[] } | { error: string }>;
  sent(scope: string, keys: string[], to: SendDestination): void;
};
let attachments: AttachmentHook | null = null;
export function registerAttachments(hook: AttachmentHook) {
  attachments = hook;
}
/** The active place's key for staged files ("chat", or a room's); "" when none is open. */
export function composerScope(): string {
  return activeScope();
}

export function composerCommandPlace(): CommandPlace {
  return basePlace() === "chat" ? "chat" : replyComposerActive() || activeRoom()?.parentRoomId ? "thread" : "room";
}

/** Commands never enter the message path, including Save note and Ask agent. */
export async function runComposerCommand(confirmed = false): Promise<void> {
  const c = client;
  const scope = activeScope();
  const text = draft();
  const submitted = mentionDraft();
  const sid = activeSpaceId(), rid = composerRoomId();
  const where = composerCommandPlace();
  const chat = where === "chat";
  const pane = replyPane();
  const inReply = replyComposerActive();
  if (!c || sending() || compacting() || !scope || settingsOpen() ||
    (chat ? !!chatUnavailable() : !sid || !rid || !inSpaceComposer() ||
      inReply && (!replyAnchor() || !activeLoaded()))) return;
  const parsed = parseCommand(text, where);
  if (!parsed) return;
  actionError.set(null);
  notice.set(null);
  const skillDraft = parsed.command ? null : resolveSkillDraft(text, where, composerSkillList());
  if (skillDraft?.kind === "problem" && !composerSkillList()) void loadComposerSkills();
  const hint = attachments?.pending(scope) && skillDraft?.kind !== "problem" ? "Commands can't include files."
    : skillDraft?.kind === "problem" ? skillDraft.hint
    : !parsed.command ? (parsed.name ? `Unknown command /${parsed.name.slice(0, 48)}. To send text that starts with /, begin with //.`
      : "Choose a command, or begin with // to send a literal slash.")
    : parsed.command.validate(parsed.args);
  commandHint.set(hint);
  if (hint || !parsed.command) return;

  const to: SendDestination = chat ? chatDestination() : { kind: "room", spaceId: sid!, roomId: rid! };
  // An irreversible command asks first; the draft stays as typed until it ran.
  const confirmation = parsed.command.confirm?.(to);
  if (confirmation && !confirmed) {
    pendingCommand.set({ ...confirmation, scope, text });
    return;
  }
  const origin = captureSendOrigin(c, to);
  const sameSession = guard();
  const navigation = navigationGeneration;
  const here = () => origin.current() && navigation === navigationGeneration && activeScope() === scope && replyPane() === pane &&
    !settingsOpen() && (chat ? !chatUnavailable() : inSpaceComposer());
  const unchanged = () => chat ? draft() === text : mentionDraft() === submitted;
  commandsRunning.set(new Set(commandsRunning()).add(scope));
  try {
    const result = await parsed.command.run(c, to, parsed.args);
    if (!origin.current() || !origin.canRetireDraft()) return;
    // Read through the regular event cursor: inserting the POST result first
    // could skip another event that arrived while the summary was running.
    // A command that removes everything older may apply its events now.
    if (parsed.command.immediate && Array.isArray(result)) merge(scope, result);
    if (here()) {
      if (unchanged()) setDraft("");
      const done = parsed.command.done(to);
      notice.set(done);
      announce(done);
    } else if (chat ? stashedDrafts()[scope]?.text === text : stashedDrafts()[scope]?.mention === submitted) {
      const { [scope]: _sent, ...rest } = stashedDrafts();
      stashedDrafts.set(rest);
    }
    kick();
  } catch (error) {
    if (sameSession() && error instanceof ApiError && error.kind === "auth") {
      disconnect(error.message);
      return;
    }
    if (here() && unchanged()) commandHint.set(commandError(error, parsed.command.name));
    if (isAccessDenial(error)) origin.deny();
  } finally {
    if (sameSession()) {
      const running = new Set(commandsRunning());
      running.delete(scope);
      commandsRunning.set(running);
    }
  }
}

/** The person confirmed the waiting command (`/clear`): runs it if they are still where they typed it. */
export async function confirmPendingCommand(): Promise<void> {
  const waiting = pendingCommand();
  if (!waiting) return;
  try {
    if (activeScope() === waiting.scope && draft() === waiting.text) await runComposerCommand(true);
  } finally {
    pendingCommand.set(null);
  }
}

export function dismissPendingCommand(): void {
  pendingCommand.set(null);
}

/**
 * Compact now (the inspector's Context tab): the composer's /compact command
 * for the conversation the composer writes to, without a focus and without
 * touching the draft. Resolves with an error to show where the button is,
 * or null (done, or nothing to do here any more).
 */
export async function compactConversation(): Promise<string | null> {
  const c = client;
  const scope = activeScope();
  const sid = activeSpaceId(), rid = composerRoomId();
  const where = composerCommandPlace();
  const chat = where === "chat";
  const pane = replyPane();
  const inReply = replyComposerActive();
  if (!c || sending() || compacting() || !scope || settingsOpen() ||
    (chat ? !!chatUnavailable() : !sid || !rid || !inSpaceComposer() ||
      inReply && (!replyAnchor() || !activeLoaded()))) return null;
  const command = parseCommand("/compact", where)?.command;
  if (!command) return null;
  const to: SendDestination = chat ? chatDestination() : { kind: "room", spaceId: sid!, roomId: rid! };
  const origin = captureSendOrigin(c, to);
  const sameSession = guard();
  const navigation = navigationGeneration;
  const here = () => origin.current() && navigation === navigationGeneration && activeScope() === scope && replyPane() === pane &&
    !settingsOpen() && (chat ? !chatUnavailable() : inSpaceComposer());
  commandsRunning.set(new Set(commandsRunning()).add(scope));
  try {
    await command.run(c, to, "");
    if (here()) {
      notice.set("Conversation summarized");
      announce("Conversation summarized");
    }
    kick();
    return null;
  } catch (error) {
    if (sameSession() && error instanceof ApiError && error.kind === "auth") {
      disconnect(error.message);
      return null;
    }
    if (isAccessDenial(error)) origin.deny();
    return here() ? commandError(error) : null;
  } finally {
    if (sameSession()) {
      const running = new Set(commandsRunning());
      running.delete(scope);
      commandsRunning.set(running);
    }
  }
}

/**
 * The sender-only notes of a message whose System One decisions came after it
 * was posted, bound to the same origin as its POST. True when one was kept.
 */
async function collectDecisions(c: Client, origin: ReturnType<typeof captureSendOrigin>, spaceId: string, roomId: string,
  eventId: number, sent: SpaceMessageBody, reply?: ReplyAddress): Promise<boolean> {
  try {
    for (let attempt = 0; attempt < 3 && origin.current(); attempt++) {
      const notes = await c.messageDecisions(spaceId, roomId, eventId, sent, reply);
      if (notes === undefined) continue;
      return origin.acknowledge(notes);
    }
  } catch (error) {
    if (error instanceof ApiError && error.kind === "auth" && client === c) disconnect(error.message);
    // Otherwise the message is posted; only a private note is missing.
  }
  return false;
}

// ------------------------------------------------------------------ deleting messages

/** The message waiting for a confirmed Delete, and the one being deleted. */
export const deletePending = signal<number | null>(null);
/** The delete request that owns `deletePending`; only it releases it, and a lost session or Space clears it. */
let deleteOwner: object | null = null;
function releaseDelete(owner: object | null = deleteOwner) {
  if (owner !== deleteOwner) return;
  deleteOwner = null;
  deletePending.set(null);
}

/**
 * Whether the signed-in person may delete `event` here: their own message
 * anywhere; in a Space they own, any message or agent reply; in their own
 * Chat, any message or reply. The server checks again.
 */
export function canDelete(event: RoomEvent, place: "space" | "chat" | "dm" = basePlace() === "chat" ? "chat" : "space"): boolean {
  const k = event.kind;
  if (k !== "message" && k !== "agent") return false;
  const mine = k === "message" && !!event.actorId && event.actorId === me();
  if (place === "dm") return mine;
  if (place === "chat") return true;
  return mine || activeSpace()?.role === "owner";
}

/** Deletes `event` from the open Chat, or room `roomId` (default: the active one), after the person confirmed. */
export async function deleteMessage(event: RoomEvent, roomId?: string): Promise<boolean> {
  const c = client;
  const chat = basePlace() === "chat";
  const sid = activeSpaceId();
  const rid = roomId ?? activeRoomId();
  if (!c || deletePending() !== null || !canDelete(event)) return false;
  if (!chat && (!sid || !rid)) return false;
  const scope = chat ? activeChatScope() : scopeKey(sid!, rid!);
  const ok = chat ? guard() : guard(sid!);
  const owner = {};
  deleteOwner = owner;
  deletePending.set(event.id);
  actionError.set(null);
  try {
    const markers = await c.deleteEvent(chat ? { chat: true } : { spaceId: sid!, roomId: rid! }, event.id);
    if (!ok()) return false;
    applyDeletions(scope, markers.map(parseDeletion).filter((d): d is Deletion => !!d));
    // Its turn, if it was still waiting, won't start.
    if (chat) {
      pendingChatTurns.set(pendingChatTurns().filter((p) => p.eventId !== event.id));
      if (steerFallbackEvents().has(event.id)) {
        const next = new Set(steerFallbackEvents());
        next.delete(event.id);
        steerFallbackEvents.set(next);
      }
    }
    announce("Message deleted");
    kick();
    return true;
  } catch (error) {
    if (!ok()) return false;
    handleActionError(error, "Could not delete the message", chat ? undefined : sid!);
    return false;
  } finally {
    releaseDelete(owner);
  }
}

// ------------------------------------------------------------------ Chat threads

let lastChatThreadsRefresh = 0;
/** Bumped by every local change to the list, so an older list read can't undo it. */
let chatThreadsVersion = 0;
/** A thread is being created, opened, renamed or deleted. */
export const chatThreadBusy = signal(false);

/** Puts each thread's reply summary on its main-Chat anchor. */
function applyThreadSummaries() {
  const rows = eventsByScope()[CHAT];
  if (!rows || !chatThreadsSupported()) return;
  const byAnchor = new Map(chatThreads().filter(t => t.anchorEventId !== undefined).map(t => [t.anchorEventId!, t]));
  let changed = false;
  const next = rows.map(e => {
    const t = byAnchor.get(e.id);
    const old = e.replies;
    if (!t) {
      if (!old) return e;
      changed = true;
      const { replies: _gone, ...rest } = e;
      return rest;
    }
    if (old && old.roomId === t.id && old.count === t.count && old.lastAt === t.lastAt) return e;
    changed = true;
    return { ...e, replies: { roomId: t.id, count: t.count, ...(t.lastAt ? { lastAt: t.lastAt } : {}), participantIds: [] } };
  });
  if (changed) eventsByScope.set({ ...eventsByScope(), [CHAT]: next });
}

function setChatThreads(list: readonly ChatThread[]) {
  chatThreadsVersion++;
  batch(() => {
    chatThreads.set(list);
    applyThreadSummaries();
  });
}

function upsertChatThread(thread: ChatThread) {
  setChatThreads([thread, ...chatThreads().filter(t => t.id !== thread.id)]);
}

async function refreshChatThreads(reportError = false) {
  const c = client;
  if (!c || !chatThreadsSupported()) return;
  lastChatThreadsRefresh = Date.now();
  const ok = guard();
  const version = chatThreadsVersion;
  try {
    const list = await c.listChatThreads();
    if (!ok() || version !== chatThreadsVersion) return;
    const open = activeChatThreadId();
    setChatThreads(list);
    // Deleted elsewhere (another device): leave it.
    if (open && !list.some(t => t.id === open)) forgetChatThread(open, true);
    return true;
  } catch (error) {
    if (!ok()) return;
    if (error instanceof ApiError && error.kind === "not_found") chatThreadsSupported.set(false);
    if (reportError) throw error;
  }
}

/**
 * Forgets everything cached for Chat thread `id`; leaves it for the main Chat
 * if it is open. Deleted `elsewhere` (not by this app), its unsent draft moves
 * to the main Chat's and a notice says why.
 */
function forgetChatThread(id: string, elsewhere = false) {
  const key = chatScopeOf(id);
  cursors.delete(key);
  inflight.delete(key);
  pollAgain.delete(key);
  batch(() => {
    forgetSenderNotices(key);
    // Its draft: in the composer while it's on screen, else stashed.
    const live = activeScope() === key;
    const left = live ? { text: draft(), mention: mentionDraft(), directory: editDirectory() } : stashedDrafts()[key];
    if (elsewhere && left?.text.trim()) {
      const main = stashedDrafts()[CHAT];
      const both = !!main?.text.trim();
      stashedDrafts.set({ ...stashedDrafts(), [CHAT]: both
        ? { text: `${main!.text}\n\n${left.text}`, mention: EMPTY_MENTION_DRAFT, directory: null }
        : left });
    }
    if (activeChatThreadId() === id) {
      if (elsewhere && live) notice.set("That thread was deleted.");
      // Moved to the main Chat (above), or it goes with the thread.
      if (live) draft.set("");
      navigationGeneration++;
      activeChatThreadId.set(null);
    }
    const { [key]: _e, ...events } = eventsByScope();
    eventsByScope.set(events);
    const { [key]: _l, ...loaded } = loadedScopes();
    loadedScopes.set(loaded);
    const { [key]: _r, ...reactions } = reactionsByScope();
    reactionsByScope.set(reactions);
    const { [key]: _d, ...drafts } = stashedDrafts();
    stashedDrafts.set(drafts);
    if (chatThreads().some(t => t.id === id)) setChatThreads(chatThreads().filter(t => t.id !== id));
  });
}

/** Runs one thread action, reporting its failure where the Chat shows errors. */
async function chatThreadAction<T>(what: string, act: (c: Client) => Promise<T>): Promise<T | null> {
  const c = client;
  if (!c || chatThreadBusy()) return null;
  const ok = guard();
  batch(() => {
    chatThreadBusy.set(true);
    actionError.set(null);
  });
  try {
    const result = await act(c);
    return ok() ? result : null;
  } catch (error) {
    if (ok()) handleActionError(error, what);
    return null;
  } finally {
    if (ok()) chatThreadBusy.set(false);
  }
}

/** Creates a Chat thread named `title` and opens it. */
export async function createChatThread(title: string): Promise<boolean> {
  const name = title.trim();
  if (!name) return false;
  const thread = await chatThreadAction("Could not create the thread", c => c.createChatThread(name));
  if (!thread) return false;
  upsertChatThread(thread);
  openChatThread(thread.id);
  announce(`Opened thread ${thread.title}`);
  return true;
}

/** Opens the reply thread of a main-Chat message, creating it the first time. */
export async function openChatReplyThread(event: RoomEvent): Promise<boolean> {
  if (basePlace() !== "chat" || activeChatThreadId() !== null || !canOpenThread(event) || openingReply()) return false;
  const known = event.replies?.roomId ?? chatThreads().find(t => t.anchorEventId === event.id)?.id;
  if (known && chatThreads().some(t => t.id === known)) {
    openChatThread(known);
    return true;
  }
  if (event.kind === "deleted") return false;
  const navigation = navigationGeneration;
  openingReply.set(true);
  try {
    const thread = await chatThreadAction("Could not open the thread", c => c.chatReplyThread(event.id));
    if (!thread) return false;
    upsertChatThread(thread);
    // Only if the person is still where they asked.
    if (navigation === navigationGeneration && basePlace() === "chat" && activeChatThreadId() === null) openChatThread(thread.id);
    return true;
  } finally {
    openingReply.set(false);
  }
}

export async function renameChatThread(id: string, title: string): Promise<boolean> {
  const name = title.trim();
  if (!name) return false;
  const thread = await chatThreadAction("Could not rename the thread", c => c.renameChatThread(id, name));
  if (!thread) return false;
  setChatThreads(chatThreads().map(t => (t.id === id ? { ...thread, archived: t.archived } : t)));
  announce("Thread renamed");
  return true;
}

/** Deletes Chat thread `id` and everything in it, after the person confirmed. */
export async function deleteChatThread(id: string): Promise<boolean> {
  const markers = await chatThreadAction("Could not delete the thread", c => c.deleteChatThread(id));
  if (!markers) return false;
  batch(() => {
    forgetChatThread(id);
    // A deleted anchor that only stayed for this thread goes too.
    applyDeletions(CHAT, markers.map(parseDeletion).filter((d): d is Deletion => !!d));
  });
  announce("Thread deleted");
  kick();
  return true;
}

/** A deleted thread anchor: no text, recipients, files or metadata; its replies stay. */
function tombstoneOf(e: RoomEvent): RoomEvent {
  return { id: e.id, kind: "deleted", actor: e.actor, text: "", ...(e.actorId ? { actorId: e.actorId } : {}),
    ...(e.createdAt ? { createdAt: e.createdAt } : {}), ...(e.replies ? { replies: e.replies } : {}) };
}

/**
 * Threads of `scope` were deleted: their anchors lose the reply summary, and
 * a tombstone kept only for one of them goes too (the server removed it).
 */
function detachThreads(scope: string, gone: ReadonlySet<string>, rows: readonly RoomEvent[]): readonly RoomEvent[] {
  if (!gone.size || !rows.some(row => row.replies && gone.has(row.replies.roomId))) return rows;
  const next = rows.filter(row => {
    if (!row.replies || !gone.has(row.replies.roomId)) return true;
    if (row.kind === "deleted") return false;
    // Keep the canonical row identity used to bind private sender notices.
    delete row.replies;
    return true;
  });
  eventsByScope.set({ ...eventsByScope(), [scope]: next });
  return next;
}

/** What a `chat_cleared` event removes from `rows`: all before it, tombstoning the listed anchors; a tombstone stays. */
function clearedBy(clear: { id: number; tombstones: readonly number[] }, rows: readonly RoomEvent[]): Deletion[] {
  const stones = new Set(clear.tombstones);
  return rows.filter(row => row.id < clear.id && row.kind !== "deleted")
    .map(row => ({ targetEventId: row.id, tombstone: stones.has(row.id) }));
}

/** Removes (or tombstones) deleted events of `scope` and drops their reactions; the rows after. */
function applyDeletions(scope: string, deletions: readonly Deletion[], rows: readonly RoomEvent[] = eventsByScope()[scope] ?? EMPTY_EVENTS): readonly RoomEvent[] {
  if (!deletions.length) return rows;
  const byId = new Map(deletions.map(d => [d.targetEventId, d]));
  let changed = false;
  const next: RoomEvent[] = [];
  for (const row of rows) {
    const d = byId.get(row.id);
    if (!d || row.kind === "deleted" && d.tombstone) { next.push(row); continue; }
    changed = true;
    if (!d.tombstone) continue;
    const stone = tombstoneOf(row);
    next.push(stone);
    if (replyAnchor() === row) replyAnchor.set(stone);
  }
  const reactions = reactionsByScope()[scope];
  const stale = reactions && deletions.some(d => reactions[d.targetEventId]);
  batch(() => {
    if (changed) eventsByScope.set({ ...eventsByScope(), [scope]: next });
    if (stale) {
      const kept = { ...reactions };
      for (const d of deletions) delete kept[d.targetEventId];
      reactionsByScope.set({ ...reactionsByScope(), [scope]: kept });
    }
    const selection = replySelections()[scope];
    if (selection && byId.has(selection.event.id)) forgetReplySelection(scope);
  });
  return changed ? next : rows;
}

/** Asking the agent needs a typed question: files alone are saved to the Library, not sent to a model. */
export const ASK_NEEDS_TEXT = "Type a question to ask the agent. Attached files are saved to the Library; they aren't sent to the agent.";

type ModelChoice = () => { choice?: TurnModelChoice; error?: string | null };

/**
 * Posts the draft (and any staged files) to the active place; `invokeAgent`
 * asks the agent to answer. Files are uploaded to the destination's library
 * first; if one fails nothing is posted and the draft and files stay. A
 * message may be files only, unless it asks an agent in a Space.
 */
export async function send(invokeAgent: boolean, choice?: TurnModelChoice | ModelChoice, agentId?: string, replyAgentId?: string): Promise<void> {
  await sendDraft({ kind: "message", invokeAgent, choice, agentId, replyAgentId });
}

export async function saveChatNote(): Promise<void> {
  await sendDraft({ kind: "chat-note" });
}

type DraftSend =
  | { kind: "message"; invokeAgent: boolean; choice?: TurnModelChoice | ModelChoice; agentId?: string; replyAgentId?: string }
  | { kind: "chat-note" };

const TAG_CHANGED = "A tagged item changed while you edited it. Tag it again with #. Nothing was sent.";
const TAG_REFUSED = "An item you tagged isn't available here any more, or was renamed. Remove it or tag it again with #. Nothing was sent.";

async function sendDraft(intent: DraftSend): Promise<void> {
  const chat = basePlace() === "chat";
  const saveNote = intent.kind === "chat-note";
  if (saveNote && !chat) return;
  const retryAction = saveNote ? "Save Note" : "Send";
  const { invokeAgent, choice: pickModel, agentId } = saveNote ? { invokeAgent: false } : intent;
  let submittedText = draft();
  // A / draft that may name a skill waits for the skill list (read once per conversation, bounded).
  if (isCommandDraft(submittedText) && !composerSkillList()?.state.startsWith("ready") && !parseCommand(submittedText, composerCommandPlace())?.command) {
    const scope = activeScope();
    await loadComposerSkills();
    if (activeScope() !== scope || draft() !== submittedText) return;
    submittedText = draft();
  }
  // A skill command is a message (sent as typed, with its skill); every other / draft is a command.
  const skillDraft = composerSkillDraft();
  if (isCommandDraft(submittedText) && skillDraft?.kind !== "skill") return runComposerCommand();
  const skill: SkillInvocation | undefined = skillDraft?.kind === "skill" ? skillDraft.skill : undefined;
  if (skill && saveNote) {
    batch(() => { actionError.set("Save Note can't run a skill. Send it to your agent, or begin with // to save the text as a note."); notice.set(null); });
    return;
  }
  const escaped = submittedText.startsWith("//");
  const unescaped = escaped ? submittedText.slice(1) : submittedText;
  const text = unescaped.trim();
  const submittedRefs = currentRefDraft();
  // Tags of what is sent: Chat sends the trimmed text; a Space the text as typed.
  const refsFor = (sent: string, from: number) => submittedRefs.anchors.length ? wireRefs(submittedRefs, from, sent) : [];
  const sid = activeSpaceId();
  const rid = composerRoomId();
  const c = client;
  const scope = activeScope();
  if (!c || sending() || compacting() || !scope || (!chat && (!sid || !rid || !inSpaceComposer()))) return;
  if (replyComposerActive() && (!replyAnchor() || !activeLoaded())) return;
  const target = chat ? null : replyTarget();
  const reply = target ? {
    eventId: target.event.id,
    askAgent: !!text && target.event.kind === "agent" && !target.muted,
    agentId: target.event.activity?.agent?.id ?? (saveNote ? undefined : intent.replyAgentId),
  } : undefined;
  const files = !!attachments?.pending(scope);
  if (!text && !files) return;
  if (!chat && invokeAgent && !text) {
    batch(() => {
      actionError.set(ASK_NEEDS_TEXT);
      notice.set(null);
    });
    return;
  }
  const to: SendDestination = chat ? chatDestination() : { kind: "room", spaceId: sid!, roomId: rid! };
  const thread = to.kind === "chat" ? to.thread : undefined;
  const sameSession = guard();
  const ok = chat ? sameSession : guard(sid!);
  const navigation = navigationGeneration;
  // Feedback only where it happened: never in a place the user moved to.
  const here = () => ok() && navigation === navigationGeneration && activeScope() === scope &&
    (chat ? basePlace() === "chat" : inSpaceComposer());
  let address: SpaceMessageBody | null = null;
  let submittedDraft: MentionDraft | undefined;
  if (!chat) {
    const askAgent = invokeAgent ? { agentId } : undefined;
    const directory = editDirectory();
    submittedDraft = captureForDirectory(mentionDraft(), directory, { finalize: true });
    writeMentionDraft(submittedDraft, directory);
    // Finalize against the draft's directory. The fresh roster after any
    // uploads can require confirmation, but never replaces a binding.
    const bound = submittedDraft.anchors.map(a => a.mention);
    const people = new Set((directory?.members ?? []).map(m => m.id));
    const named = new Set((directory?.agents ?? []).map(a => a.id));
    for (const recipient of bound) {
      if (recipient.kind === "user") people.add(recipient.id);
      else if (recipient.agentId) named.add(recipient.agentId);
    }
    if (askAgent?.agentId) named.add(askAgent.agentId);
    const result = prepareMentionSend(submittedDraft, {
      members: [...people].map(id => ({ id })),
      agents: [...named].map(id => ({ id, handle: "", name: "" })),
    }, { askAgent });
    if (!result.ok) {
      setMentionSendError(result);
      return;
    }
    address = result.body;
  }
  const chatRefs = chat ? refsFor(text, (escaped ? 1 : 0) + unescaped.length - unescaped.trimStart().length) : [];
  if (!chatRefs) {
    actionError.set(TAG_CHANGED);
    return;
  }
  const willAsk = invokeAgent || !!skill || reply?.askAgent || address?.mentions?.some(m => m.kind === "agent");
  const selected = typeof pickModel === "function" ? (willAsk ? pickModel() : {}) : { choice: pickModel };
  if (selected.error) {
    actionError.set(selected.error);
    return;
  }
  batch(() => {
    sending.set(invokeAgent || skill ? "agent" : "message");
    actionError.set(null);
    notice.set(null);
  });
  const mayPost = () => here() && mentionDraft() === submittedDraft &&
    replyTarget()?.event.id === target?.event.id && replyTarget()?.muted === target?.muted;
  let origin: ReturnType<typeof captureSendOrigin> | undefined;
  try {
    let ids: string[] = [];
    let keys: string[] = [];
    if (files && attachments) {
      const up = await attachments.upload(scope, to, retryAction, ok);
      if (!ok()) return;
      if ("error" in up) {
        if (here()) actionError.set(up.error);
        return;
      }
      ids = up.ids;
      keys = up.keys;
    }
    if (chat) {
      origin = captureSendOrigin(c, to);
      if (saveNote) {
        await c.saveChatNote(text, ids, thread, chatRefs);
        origin.acknowledge(null);
      } else {
        const delivery = chatDelivery();
        const steerTarget = delivery === "steer" ? activeChatTurnId() ?? undefined : undefined;
        const sent = await c.sendChatMessage(text, ids, selected.choice, delivery, thread, chatRefs, skill);
        origin.acknowledge(sent.notes);
        if (sent.turn && sameSession()) {
          const turn = { ...sent.turn, delivery, ...(steerTarget && steerTarget !== sent.turn.id ? { steerTarget } : {}) };
          pendingChatTurns.set([...pendingChatTurns().filter((p) => p.id !== turn.id), turn].slice(-20));
          const sess = session;
          setTimeout(() => { if (sess === session) dropPendingTurn(turn.id); }, PENDING_TURN_MS);
        }
      }
    } else {
      if (!mayPost()) {
        if (here()) actionError.set("The draft or destination changed. Nothing was sent; review the draft and send again.");
        return;
      }
      const body = address!;
      const verified = await verifySpaceRecipients(c, sid!, body, submittedDraft!, files, mayPost);
      if (verified?.kind === "confirmation" && mayPost() && verified.confirmation.current()) {
        batch(() => {
          mentionConfirmation.set(verified.confirmation);
          writeMentionDraft(verified.draft, verified.confirmation.directory);
          actionError.set("A mention no longer has the same recipient. Pick who you mean. Nothing was sent.");
        });
        return;
      }
      if (verified?.kind !== "ok" || !mayPost() || !verified.current()) {
        if (here()) actionError.set(mayPost()
          ? verified?.kind !== "stale"
            ? "Could not verify the current recipient list. Nothing was sent."
            : "A recipient is no longer in this Space. Remove their mention or choose someone else. Nothing was sent."
          : "The draft or destination changed. Nothing was sent; review the draft and send again.");
        return;
      }
      origin = captureSendOrigin(c, to);
      // The literal escape removes one ASCII byte at the start, not any of
      // the verified recipient text. Keep the same recipients and shift spans.
      const outgoing = escaped ? {
        ...body, text: body.text.slice(1),
        ...(body.spans ? { spans: body.spans.map(s => ({ ...s, start: s.start - 1, end: s.end - 1 })) } : {}),
      } : body;
      const spaceRefs = refsFor(outgoing.text, escaped ? 1 : 0);
      if (!spaceRefs) {
        if (here()) actionError.set(TAG_CHANGED);
        return;
      }
      const sent = await c.sendMessage(sid!, rid!, outgoing, ids, selected.choice, reply, spaceRefs, skill);
      origin.acknowledge(sent.notes);
      // Shown already; System One's sender-only notes follow without holding the composer.
      if (sent.decisionsPending !== null) void collectDecisions(c, origin, sid!, rid!, sent.decisionsPending, outgoing, reply);
    }
    // Accepted files are identified by immutable staging keys, not by the
    // current room epoch. Never leave them staged for a duplicate send after
    // rejoin, and never touch a replacement account's staging.
    if (!sameSession()) return;
    if (keys.length) attachments?.sent(scope, keys, to);
    if (!origin.canRetireDraft()) return;
    if (activeScope() === scope && (chat ? draft() === submittedText : mentionDraft() === submittedDraft)) {
      // unless the user typed something new meanwhile
      batch(() => {
        if (chat) draft.set("");
        else {
          writeMentionDraft(EMPTY_MENTION_DRAFT, null);
          forgetReplySelection(scope);
        }
      });
    } else if (chat ? stashedDrafts()[scope]?.text === submittedText : stashedDrafts()[scope]?.mention === submittedDraft) {
      // Sent from a place the user has since left: its stashed draft is gone too.
      const { [scope]: _sent, ...rest } = stashedDrafts();
      stashedDrafts.set(rest);
      forgetReplySelection(scope);
    }
    if (chat) lastRunsRefresh = 0;
    kick();
  } catch (error) {
    if (sameSession() && error instanceof ApiError && error.kind === "auth") {
      disconnect(error.message);
      return;
    }
    if (origin && !origin.current()) return;
    if (origin && isAccessDenial(error)) origin.deny();
    if (!here()) return;
    handleActionError(error, saveNote ? "Could not save the note" : invokeAgent ? (chat ? "Could not ask your agent" : "Could not ask the agent") : "Could not send the message", origin || chat ? undefined : sid!);
    // The server refused a tag: it changed since it was picked. Never retargeted; the draft stays.
    if (error instanceof ApiError && error.status === 409 && /item you tagged/.test(error.message)) actionError.set(TAG_REFUSED);
    // The skill was turned off or removed since the list was read: nothing was stored, the draft stays.
    if (skill && error instanceof ApiError && error.status === 409 && skillUnavailable(error)) {
      actionError.set(`The ${skill.name} skill isn't available here now. It may have been turned off or removed. Nothing was sent; your draft was kept.`);
      void loadComposerSkills(true);
    }
    const shown = actionError();
    if (files && shown) actionError.set(chat
      ? `${shown} Its files are already in the Library; ${retryAction} again won't upload them twice.`
      : `${shown} The uploaded files remain in the Library.`);
  } finally {
    if (sameSession()) sending.set(null);
  }
}

const skillUnavailable = (error: ApiError) => {
  const d = error.details;
  return d !== null && typeof d === "object" && (d as { code?: unknown }).code === "skill_unavailable";
};

// ------------------------------------------------------------------ runs and dispatch (Chat meta controls)

/** Opens the room or thread a run works in. */
export async function openRun(run: Run, stillHere?: () => boolean): Promise<boolean> {
  if (stillHere && !stillHere()) return false;
  const space = spaces().find((s) => s.id === run.spaceId);
  if (!space) {
    runsError.set("That run belongs to a Space you're no longer a member of.");
    return false;
  }
  // A scoped link starts in its verified Space. Don't update its remembered
  // room (or start a second navigation) before the exact destination wins.
  if (!stillHere) {
    lastRoomBySpace.set(run.spaceId, run.roomId);
    await selectSpace(run.spaceId);
  }
  if (activeSpaceId() !== run.spaceId) return false;
  const generation = navigationGeneration;
  if (!rooms().some((r) => r.id === run.roomId)) {
    try {
      await refreshLists(true); // a thread created moments ago
    } catch {
      /* the loop reports connection problems */
    }
  }
  if (stillHere && (!stillHere() || generation !== navigationGeneration || activeSpaceId() !== run.spaceId)) return false;
  if (rooms().some((r) => r.id === run.roomId)) {
    selectRoom(run.roomId);
    return true;
  }
  notice.set("That room or thread isn't visible to you (yet).");
  return false;
}

// This epoch records user intent, not cache/permission cleanup of the selected target.
let dispatchIntent = 0;
let dispatchDraftRevision = 0;
type DispatchRoomCheck = { phase: "checking" | "retry" };
// Leave failures on the exact room: selecting away and back is not a recheck.
const dispatchRoomChecks = signal(new Map<string, DispatchRoomCheck>());

export function dispatchRoomCheck() {
  const target = dispatchTarget();
  return target?.roomId ? dispatchRoomChecks().get(scopeKey(target.spaceId, target.roomId))?.phase : undefined;
}

function setDispatchRoomCheck(key: string, check?: DispatchRoomCheck) {
  const checks = dispatchRoomChecks();
  if (!check && !checks.has(key)) return;
  const next = new Map(checks);
  if (check) next.set(key, check);
  else next.delete(key);
  dispatchRoomChecks.set(next);
}

function clearDispatchRoomChecks(prefix: string) {
  const checks = dispatchRoomChecks();
  const next = new Map([...checks].filter(([key]) => !key.startsWith(prefix)));
  if (next.size !== checks.size) dispatchRoomChecks.set(next);
}

export function setDispatchDraft(text: string) {
  if (text === dispatchDraft()) return;
  dispatchDraftRevision++;
  dispatchDraft.set(text);
}

/** A draft with a different destination needs an explicit, one-use move decision. */
export function followUp(run: Run) {
  const { spaceId, roomId } = run;
  const intent = ++dispatchIntent;
  const original = dispatchTarget();
  const text = dispatchDraft();
  const revision = dispatchDraftRevision;
  const c = client;
  if (!c) return;
  if (!spaces().some(s => s.id === spaceId)) {
    dispatchError.set("That run's Space is no longer available.");
    return;
  }
  const ok = guard(spaceId);
  const navigation = navigationGeneration;
  const sameVisit = () => ok() && basePlace() === "chat" && navigation === navigationGeneration;
  const latest = () => sameVisit() && intent === dispatchIntent;
  if (original?.spaceId === spaceId && original.roomId === roomId) {
    // Check in place without replacing the selected target's identity.
    void verifyDispatchRoom(c, spaceId, roomId, () => latest() && dispatchTarget() === original);
    return;
  }
  const selectExactRoom = () => dispatchTarget.set({ spaceId, roomId });
  if (!text) {
    const pending = { spaceId, roomId: null };
    dispatchTarget.set(pending);
    void verifyDispatchRoom(c, spaceId, roomId, () => latest() && dispatchTarget() === pending, selectExactRoom);
    return;
  }
  // Once confirmed, a revocation can clear the old recipient without changing
  // the user's move. A subsequent explicit selection still advances the epoch.
  const moveCurrent = () => latest() && dispatchDraft() === text &&
    dispatchDraftRevision === revision && spaces().some(s => s.id === spaceId);
  const current = () => moveCurrent() && dispatchTarget() === original;
  let used = false;
  return {
    current,
    moveCurrent,
    lookup(stillHere: () => boolean) {
      return current() && stillHere() && verifyDispatchRoom(c, spaceId, roomId, () => current() && stillHere());
    },
    async move(stillHere: () => boolean) {
      if (used || !current() || !stillHere() || dispatching()) return;
      used = true;
      await verifyDispatchRoom(c, spaceId, roomId, () => moveCurrent() && stillHere(), selectExactRoom);
    },
  };
}

export async function setDispatchSpace(spaceId: string): Promise<void> {
  if (!client || !spaces().some((s) => s.id === spaceId)) return;
  // Re-clicking the selected Space is not permission to fall back from an
  // unverified exact room to its lobby. The room choices are already visible.
  if (dispatchTarget()?.spaceId === spaceId && dispatchRoomCheck()) return;
  const intent = ++dispatchIntent;
  const ok = guard(spaceId);
  const sameSession = guard();
  const navigation = navigationGeneration;
  const pending = { spaceId, roomId: null };
  const here = () => basePlace() === "chat" && navigation === navigationGeneration &&
    intent === dispatchIntent && dispatchTarget() === pending;
  dispatchError.set(null);
  dispatchNotice.set(null);
  dispatchTarget.set(pending);
  try {
    const list = await ensureRooms(spaceId);
    if (ok() && here()) dispatchTarget.set({ spaceId, roomId: pickRoom(spaceId, list) });
  } catch (error) {
    if (sameSession() && error instanceof ApiError && error.kind === "auth") disconnect(error.message);
    else if (ok() && here()) dispatchError.set(describe(error, "Could not load that Space's rooms"));
  }
}

async function verifyDispatchRoom(c: Client, spaceId: string, roomId: string, here: () => boolean, select?: () => void): Promise<boolean> {
  const sameSession = guard();
  const read = beginSpaceRead(spaceId);
  const key = scopeKey(spaceId, roomId);
  const check: DispatchRoomCheck = { phase: "checking" };
  const latestCheck = () => read.valid() && dispatchRoomChecks().get(key) === check;
  setDispatchRoomCheck(key, check);
  dispatchError.set(null);
  dispatchNotice.set(null);
  const unverified = "Couldn't verify that destination. Follow up again or choose another room.";
  try {
    // Verify the exact destination from this read, never from a cached fallback.
    const list = read.finishRooms(await c.listRooms(spaceId));
    if (!read.valid()) return false;
    const found = list?.some(r => r.id === roomId) === true;
    const stale = !list || (!found && (roomDeniedAtOrAfter(key, read.request) || newerAccess(key, read.request)));
    const show = latestCheck() && here();
    batch(() => {
      // A current exact access observation can settle the room's guard even
      // if the panel closed or the user picked another target. That evidence
      // is separate from permission to apply the original UI intent.
      if (found && latestCheck()) setDispatchRoomCheck(key);
      if (list && !stale) {
        // Still settle access evidence and exact denials for superseded reads,
        // but don't repaint a newer Dispatch choice with their positive data.
        if (show) read.publishRooms(list, roomId);
        if (!found) void dropLostRoom(spaceId, roomId, read.request, false);
      }
      if (found && show) select?.();
      else if (!found && show) dispatchError.set(stale ? unverified
        : "That room or thread is no longer available. Choose another destination.");
    });
    return found && show;
  } catch (error) {
    if (sameSession() && error instanceof ApiError && error.kind === "auth") {
      read.finish();
      disconnect(error.message);
    } else if (isAccessDenial(error)) {
      const applied = await read.deny(() => batch(() => {
        const show = latestCheck() && here();
        dropLostSpace(spaceId, false);
        if (show) dispatchError.set(describe(error, "Could not load that Space's rooms"));
      }));
      if (!applied && latestCheck() && here()) dispatchError.set(unverified);
    } else {
      read.finish();
      if (latestCheck() && here()) dispatchError.set(describe(error, "Could not load that Space's rooms"));
    }
    return false;
  } finally {
    if (latestCheck()) setDispatchRoomCheck(key, { phase: "retry" });
  }
}

export function setDispatchRoom(roomId: string) {
  const t = dispatchTarget();
  if (t && roomsBySpace()[t.spaceId]?.some(r => r.id === roomId)) {
    dispatchIntent++;
    dispatchTarget.set({ spaceId: t.spaceId, roomId });
    dispatchError.set(null);
  }
}

/** Sends the dispatch draft to the chosen Space and room and asks that Space's agent. */
export async function sendDispatch(): Promise<void> {
  const text = dispatchDraft();
  const target = dispatchTarget();
  const c = client;
  if (!text.trim() || !target?.roomId || !c || dispatching() || dispatchRoomCheck()) return;
  const space = spaces().find((s) => s.id === target.spaceId);
  const room = roomsBySpace()[target.spaceId]?.find((r) => r.id === target.roomId);
  if (!space || !room) {
    dispatchError.set("Choose a Space and room you belong to first.");
    return;
  }
  const sameSession = guard();
  const navigation = navigationGeneration;
  const here = () => basePlace() === "chat" && navigation === navigationGeneration && dispatchTarget() === target;
  const origin = captureSendOrigin(c, { kind: "room", spaceId: target.spaceId, roomId: target.roomId });
  dispatchIntent++;
  batch(() => {
    dispatching.set(true);
    dispatchError.set(null);
    dispatchNotice.set(null);
  });
  try {
    // Dispatch is an explicit request to the chosen Space's agent, not a
    // mention composer. Its text cannot add recipients implicitly.
    const body = { text, invoke_agent: true as const };
    const sent = await c.sendMessage(target.spaceId, target.roomId, body);
    let hadNotice = origin.acknowledge(sent.notes);
    if (sent.decisionsPending !== null) {
      hadNotice = await collectDecisions(c, origin, target.spaceId, target.roomId, sent.decisionsPending, body) || hadNotice;
    }
    if (!origin.canRetireDraft()) return;
    if (dispatchTarget() === target && dispatchDraft() === text) dispatchDraft.set("");
    if (here()) dispatchNotice.set(hadNotice ? `Posted in ${space.name} › #${room.name}.` :
      `Sent to the agent in ${space.name} › #${room.name}.`);
    lastRunsRefresh = 0;
    kick();
  } catch (error) {
    if (sameSession() && error instanceof ApiError && error.kind === "auth") disconnect(error.message);
    else if (origin.current()) {
      if (isAccessDenial(error)) origin.deny();
      if (here() && !isAborted(error)) dispatchError.set(describe(error, "Could not send the task"));
    }
  } finally {
    if (sameSession()) dispatching.set(false);
  }
}

export async function stopRun(run: Run): Promise<void> {
  const c = client;
  if (!c || runBusy()) return;
  const ok = guard();
  batch(() => {
    runBusy.set(run.id);
    runsError.set(null);
    runActionError.set(null);
  });
  try {
    await c.stopRun(run.id);
    if (!ok()) return;
    lastRunsRefresh = 0;
    kick();
  } catch (error) {
    if (!ok()) return;
    if (error instanceof ApiError && error.kind === "auth") disconnect(error.message);
    else {
      const msg = describe(error, "Could not stop the run");
      batch(() => {
        runsError.set(msg);
        runActionError.set({ runId: run.id, message: msg });
      });
      announce(msg);
    }
  } finally {
    if (ok()) runBusy.set(null);
  }
}

export function canRetryRun(run: Run) {
  if (run.kind !== "room" || run.actor !== me() || !run.triggerEventId || !run.agentId ||
      (run.status !== "failed" && run.status !== "cancelled") || !spaces().some(s => s.id === run.spaceId)) return false;
  // Wake runs don't have a retryable message. Also recognize a loaded wake
  // when the peer still includes its task end as the trigger id.
  const events = eventsByScope()[scopeKey(run.spaceId, run.roomId)] ?? EMPTY_EVENTS;
  return !events.some(e => (e.id === run.triggerEventId && e.kind === "task_ended") ||
    (e.kind === "activity" && e.activity?.id === run.id && e.activity.wokenBy?.length));
}

export async function retryRun(run: Run): Promise<boolean> {
  const c = client;
  if (!c || runRetryBusy() || !canRetryRun(run) || !runs().includes(run)) return false;
  const current = guard();
  const grant = guard(run.spaceId);
  const visible = () => grant() && spaces().some(s => s.id === run.spaceId);
  batch(() => {
    runRetryBusy.set(run.id);
    runsError.set(null);
    runActionError.set(null);
  });
  try {
    await readHostedAccess(c, () => c.retryRun(run.id));
    if (!current()) return false;
    lastRunsRefresh = 0;
    kick();
    return visible();
  } catch (error) {
    if (visible() && !isAborted(error)) {
      const msg = describe(error, "Could not retry the run");
      batch(() => {
        runsError.set(msg);
        runActionError.set({ runId: run.id, message: msg });
      });
      announce(msg);
    }
    if (current() && isAccessDenial(error)) refreshChatEvents(true);
    return false;
  } finally {
    if (current()) runRetryBusy.set(null);
  }
}

export function refreshChatEvents(membershipChanged = false) {
  if (membershipChanged) lastListsRefresh = 0;
  if (client) kick();
}

/** Whether a run is still going (so Stop makes sense). */
export function isActiveRun(run: Run) {
  return /^(queued|pending|running|active|in_progress|started|waiting)$/i.test(run.status);
}

/** Display names for a run's scope, from what is cached. */
export function runScope(run: Run) {
  const space = spaces().find((s) => s.id === run.spaceId)?.name;
  const room = space && roomsOf(run.spaceId).find((r) => r.id === run.roomId)?.name;
  return { space, room };
}

export function roomsOf(spaceId: string): readonly Room[] {
  return roomsBySpace()[spaceId] ?? EMPTY_ROOMS;
}

/** Whether people can react to an event: human and agent messages, not system, tool or runner rows. */
export function isReactable(event: RoomEvent): boolean {
  const k = event.kind.toLowerCase();
  if (k === "message") return true;
  return (k === "agent" || k === "agent_message" || k === "assistant") && !/(tool|runner|system|error|demo|reaction)/.test(k);
}

/** Adds or removes the signed-in user's `emoji` on an event of the active Chat or room. */
export async function toggleReaction(eventId: number, emoji: string, roomId?: string): Promise<void> {
  const c = client;
  const myId = me();
  if (!c || !myId || reactionPending()) return;
  const inChat = basePlace() === "chat";
  const sid = activeSpaceId();
  const rid = roomId ?? composerRoomId();
  if (!inChat && (!sid || !rid)) return;
  const key = inChat ? activeChatScope() : scopeKey(sid!, rid!);
  const mine = (reactionsByScope()[key]?.[eventId]?.[emoji] ?? []).includes(`user:${myId}`);
  const ok = inChat ? guard() : guard(sid!);
  reactionPending.set(`${eventId}|${emoji}`);
  actionError.set(null);
  try {
    await c.react(inChat ? { chat: true } : { spaceId: sid!, roomId: rid! }, eventId, emoji, !mine);
    if (!ok()) return;
    kick(); // the server's reaction event arrives with the next poll
  } catch (error) {
    if (ok()) handleActionError(error, mine ? "Could not remove the reaction" : "Could not add the reaction", inChat ? undefined : sid!);
  } finally {
    if (ok()) reactionPending.set(null);
  }
}

async function refreshRuns() {
  const c = client;
  if (!c) return;
  const ok = guard();
  try {
    const list = await c.listRuns();
    if (!ok()) return;
    compactionRunRefresh = false;
    lastRunsRefresh = Date.now();
    batch(() => {
      runs.set(list);
      runsLoaded.set(true);
      runsError.set(null);
    });
    // Name the rooms of the runs shown (one request per Space, once).
    for (const spaceId of new Set(list.map((r) => r.spaceId))) {
      if (!roomsBySpace()[spaceId] && spaces().some((s) => s.id === spaceId)) void ensureRooms(spaceId).catch(() => {});
    }
  } catch (error) {
    if (!ok()) return;
    lastRunsRefresh = Date.now();
    if (error instanceof ApiError && !error.transient && error.kind !== "auth") {
      compactionRunRefresh = false;
      runsError.set(describe(error, "Could not load runs"));
      return;
    }
    throw error;
  }
}

/**
 * Test runner: asks the server to run the deterministic `workspace.list` on
 * this Space's runner (POST …/demo; no model is used). Its listing is posted
 * in the active room. True once the server took the request.
 */
export async function runDemo(): Promise<boolean> {
  const sid = activeSpaceId();
  const rid = activeRoomId();
  const c = client;
  if (!sid || !rid || !c || demoPending()) return false;
  const ok = guard(sid);
  batch(() => {
    demoPending.set(true);
    actionError.set(null);
    notice.set(null);
  });
  try {
    await c.runDemo(sid, rid);
    if (!ok()) return false;
    kick();
    return true;
  } catch (error) {
    if (ok()) handleActionError(error, "Could not test the runner", sid);
    return false;
  } finally {
    if (ok()) demoPending.set(false);
  }
}

// ------------------------------------------------------------------ Space settings links

/** The old Manage link now opens Members without leaving the room or its draft. */
export function openManage(section: "members" | "runner" = "members") {
  const sid = activeSpaceId();
  if (!sid || !activeSpace()) return;
  for (const fn of manageOpeners) fn(sid, section);
}

/** Start a distinct visit even on re-entry to the same cached Space. */
export function beginMentionVisit(sid: string, scope: string) {
  const visit: MentionVisit = { sid, scope, navigation: navigationGeneration, token: {}, verified: false };
  mentionVisit.set(visit);
  void loadMembersForMentions(true);
  return () => {
    if (mentionVisit()?.token === visit.token) mentionVisit.set(null);
  };
}

function currentMentionVisit(visit: MentionVisit) {
  return visit.navigation === navigationGeneration && activeScope() === visit.scope && inSpaceComposer()
    && mentionVisit()?.token === visit.token;
}

export function mentionVisitVerified(sid: string) {
  const visit = mentionVisit();
  return !!visit?.verified && visit.sid === sid && currentMentionVisit(visit);
}

export function mentionVisitGuard(sid: string) {
  const visit = mentionVisit();
  const ok = guard(sid);
  return () => !!visit && visit.sid === sid && ok() && currentMentionVisit(visit);
}

/** Same key through background cache refreshes, different on navigation or leaving the composer. */
export function mentionVisitKey() {
  const scope = activeScope();
  return scope && inSpaceComposer() ? `${navigationGeneration}:${scope}` : null;
}

/** Read evidence for a current member, shared by preflight and profile refresh. */
export function mentionProfileEvidence(userId: string) {
  const scope = memberAliasScope();
  if (!scope || !members()?.some(m => m.userId === userId)) return null;
  return {
    scope,
    verified: scope.entries().has(userId),
    start: () => {
      if (memberAliasScope() !== scope) return null;
      const order = ++scope.next;
      return (displayName: string | null | undefined) => {
        if (memberAliasScope() !== scope) return;
        const entries = scope.entries();
        if ((entries.get(userId)?.order ?? 0) >= order) return;
        scope.entries.set(new Map(entries).set(userId, { order, displayName: displayName || null }));
      };
    },
  };
}

/** Require every current member, including verified profiles with no readable name. */
export function mentionMemberNames(sid: string): MentionDirectory["members"] | null {
  if (activeSpaceId() !== sid) return null;
  const entries = memberAliasScope()?.entries();
  const list = members();
  if (!entries || !list || !list.every(m => entries.has(m.userId))) return null;
  return list.map(({ userId }) => ({ id: userId, displayName: entries.get(userId)!.displayName }));
}

/** A new visit must not reuse an older visit's in-flight roster request. */
export function loadMembersForMentions(fresh = false): Promise<void> {
  const sid = activeSpaceId();
  const c = client;
  const visit = mentionVisit();
  if (!sid || !c || !visit || visit.sid !== sid || !currentMentionVisit(visit)) return Promise.resolve();
  const existing = memberRequests.get(sid);
  if (existing && !fresh) return existing;
  const ok = guard(sid);
  const version = nextMemberVersion(sid);
  const work = readHostedAccess(c, () => c.listMembers(sid)).then(list => {
    if (ok() && currentMentionVisit(visit)) {
      batch(() => {
        if (adoptMembers(sid, version, list) && !visit.verified) mentionVisit.set({ ...visit, verified: true });
      });
    }
  }, error => {
    if (!ok() || !currentMentionVisit(visit) || isAborted(error)) return;
    if (!markMembersUnverified(sid, version, error)) return;
    if (error instanceof ApiError && (error.kind === "forbidden" || error.kind === "not_found")) void lostAccess(sid, null);
  }).finally(() => {
    if (memberRequests.get(sid) === work) memberRequests.delete(sid);
  });
  memberRequests.set(sid, work);
  return work;
}

// ------------------------------------------------------------------ mentions

function nextMemberVersion(sid: string) {
  const version = (memberVersions.get(sid) ?? 0) + 1;
  memberVersions.set(sid, version);
  return version;
}

function sameMemberIds(a: readonly Member[] | undefined, b: readonly Member[]) {
  const ids = new Set(a?.map(m => m.userId));
  return a?.length === b.length && b.every(m => ids.has(m.userId));
}

function adoptMembers(sid: string, version: number, list: Member[]) {
  const before = memberEvidence()[sid];
  if (before && version < before.version) return false;
  // In-flight requests aren't evidence. Identical successful replies keep
  // the same roster token, including reordering or changes to a role.
  const roster = before && !memberFailures()[sid] && sameMemberIds(membersBySpace()[sid], list) ? before.roster : {};
  batch(() => {
    membersBySpace.set({ ...membersBySpace(), [sid]: list });
    memberEvidence.set({ ...memberEvidence(), [sid]: { version, roster } });
    if (memberFailures()[sid]) memberFailures.set({ ...memberFailures(), [sid]: null });
  });
  return true;
}

function markMembersUnverified(sid: string, version: number, error: unknown) {
  const before = memberEvidence()[sid];
  if (before && version < before.version) return false;
  batch(() => {
    memberEvidence.set({ ...memberEvidence(), [sid]: { version, roster: {} } });
    memberFailures.set({ ...memberFailures(), [sid]: describe(error, "Could not verify members") });
  });
  return true;
}

/** Space settings shares the composer/Dispatch roster order, not its visit. */
export function beginMemberRosterRead(sid: string) {
  const version = nextMemberVersion(sid);
  const current = guard(sid);
  return {
    publish: (list: Member[]) => current() && adoptMembers(sid, version, list),
    fail: (error: unknown) => current() && markMembersUnverified(sid, version, error),
  };
}

/** The visible, permission-scoped room/thread, never the Space left beneath another view. */
export function inSpaceComposer() {
  return basePlace() === "space" && !settingsOpen() && view() === "room" && !!activeSpace() && !!activeRoom() && !switchingSpace();
}

function captureForDirectory(value: MentionDraft, directory: MentionDirectory | null, options?: { finalize?: boolean; caret?: number }): MentionDraft {
  const captured = captureTypedMentions(value, directory ?? EMPTY_DIRECTORY, options);
  if (directory || captured === value) return captured;
  // Without a verified directory even the reserved generic token could be
  // a prefix of a longer label. Only an explicit pick may bind it now.
  const asPlain = ({ start, end, literal }: MentionSelection) => ({ start, end, literal, kind: "unresolved" as const });
  const decisions = [
    ...(captured.decisions ?? []).map(d => d.kind === "ambiguous" && !value.decisions?.includes(d) ? asPlain(d) : d),
    ...captured.anchors.filter(a => !value.anchors.includes(a)).map(asPlain),
  ];
  return { text: captured.text, anchors: value.anchors, decisions };
}

function writeMentionDraft(value: MentionDraft, directory: MentionDirectory | null) {
  batch(() => {
    if (!value.decisions?.some(d => d.kind === "ambiguous" && d.preflight)) mentionConfirmation.set(null);
    mentionDraft.set(value);
    editDirectory.set(directory);
    draft.set(value.text);
  });
}

/** Use the same snapshot for preview and finalization; never capture on roster refresh. */
export function previewMentionDraft() {
  return captureForDirectory(mentionDraft(), editDirectory(), { finalize: true });
}

export function previewMentionMatches(value: MentionDraft) {
  return scanMentionDraft(value, editDirectory() ?? EMPTY_DIRECTORY, { finalize: true });
}

/** Never fall back to cached profiles when a send required a fresh confirmation. */
export function verifiedConfirmationDirectory() {
  const confirmation = mentionConfirmation();
  return confirmation?.current() ? confirmation.directory : null;
}

/** Picking can only use current data and the exact literal the chooser showed. */
export function addMention(mention: MentionRecipient, selection?: MentionSelection): number | null {
  const sid = activeSpaceId();
  if (!sid || !inSpaceComposer()) return null;
  const value = mentionDraft();
  const end = value.text.length;
  const range = selection ?? { start: end, end, literal: "" };
  const decision = value.decisions?.find(d => d.start === range.start && d.end === range.end && d.literal === range.literal);
  const directory = decision?.kind === "ambiguous" && decision.preflight ? verifiedConfirmationDirectory() : directoryForMentions(sid);
  if (decision?.kind === "ambiguous" && decision.preflight
    && (!directory || !decision.choices.some(m => mentionIdentityKey(m) === mentionIdentityKey(mention)))) return null;
  const picked = pickMention(value, range, mention, directory ?? EMPTY_DIRECTORY);
  if (!picked) return null;
  writeMentionDraft(picked, editDirectory());
  const caret = range.end + picked.text.length - value.text.length;
  return picked.text[caret] === " " ? caret + 1 : caret;
}

/** Remove only the exact tracked occurrences of this recipient. */
export function removeMention(mention: MentionRecipient) {
  if (!inSpaceComposer()) return;
  const key = mentionIdentityKey(mention);
  let value = mentionDraft();
  for (const a of [...value.anchors].reverse()) {
    if (mentionIdentityKey(a.mention) === key) {
      const end = a.end + (value.text[a.end] === " " ? 1 : 0);
      value = editMentionDraft(value, { start: a.start, end, replacement: "" }) ?? value;
    }
  }
  writeMentionDraft(value, editDirectory());
}

export function setDraft(text: string) {
  if (text !== draft()) commandHint.set(null);
  const sid = activeSpaceId();
  if (basePlace() !== "space" || !sid) {
    draft.set(text);
    return;
  }
  const before = mentionDraft();
  if (before.text === text) return;
  // Don't silently switch recipients if an agent posts while this reply is being written.
  const scope = activeScope();
  const quoted = replyTarget();
  if (quoted && !replySelections()[scope] && text.trim()) {
    replySelections.set({ ...replySelections(), [scope]: quoted });
  }
  // NSH gives us a value snapshot, not a native edit range. The helper
  // conservatively preserves only anchors outside ambiguous edit ranges.
  let caret = text.length;
  for (let i = before.text.length; caret > 0 && i > 0 && before.text[i - 1] === text[caret - 1]; i--) caret--;
  const directory = directoryForMentions(sid);
  writeMentionDraft(captureForDirectory(updateMentionDraft(before, text), directory, { caret }), directory);
}

function setMentionSendError(result: Extract<MentionSend, { ok: false }>) {
  const message = {
    ambiguous: "Pick who you mean before sending.",
    "invalid-text": "The draft contains invalid text. Edit it and try again.",
    "invalid-anchor": "A mention changed. Edit it or choose its recipient again.",
    "stale-recipient": "A recipient could not be verified. Remove their mention or choose someone else.",
    "too-many-spans": "A message can contain up to 64 mentions. Remove some before sending.",
    "too-many-recipients": "A message can address up to 32 recipients. Remove some before sending.",
  }[result.reason];
  batch(() => {
    actionError.set(message);
    notice.set(null);
  });
}

type SpaceRecipientCheck = { kind: "stale" | "unverified" }
  | { kind: "ok"; current: () => boolean }
  | { kind: "confirmation"; draft: MentionDraft; confirmation: MentionConfirmation };

async function verifySpaceRecipients(
  c: Client, sid: string, body: SpaceMessageBody, submitted: MentionDraft, uploaded: boolean, mayPost: () => boolean,
): Promise<SpaceRecipientCheck | null> {
  const people = body.mentions?.flatMap(m => m.kind === "user" ? [m.id] : []) ?? [];
  const agents = body.mentions?.flatMap(m => m.kind === "agent" && m.agent_id ? [m.agent_id] : []) ?? [];
  if (body.agent_id) agents.push(body.agent_id);
  const checkAliases = submitted.anchors.some(a => !a.picked);
  const checkMembers = checkAliases || uploaded || people.length > 0;
  const version = checkMembers ? nextMemberVersion(sid) : 0;
  const visit = mentionVisitGuard(sid);
  const roster = checkMembers ? readHostedAccess(c, () => c.listMembers(sid)).then(list => {
    if (mayPost()) adoptMembers(sid, version, list);
    return { list, evidence: memberEvidence()[sid]?.roster };
  }, error => {
    if (mayPost() && !isAborted(error)) markMembersUnverified(sid, version, error);
    throw error;
  }) : null;
  const readAgents = () => c.spaceAgents(sid).then(list => list.agents.filter(a => a.spaceId === sid));
  const [checked, explicitAgents] = await Promise.all([roster, !checkAliases && agents.length ? readAgents() : null]);
  if (!mayPost()) return null;
  const members = checked?.list;
  let currentAgents: MentionDirectory["agents"] | null = explicitAgents;
  let aliasesCurrent = () => true;
  if (checkAliases) {
    if (!members || !members.some(m => m.userId === me())) return { kind: "unverified" };
    for (let i = 0; i < members.length; i += 8) {
      const read = await Promise.all(members.slice(i, i + 8).map(async ({ userId }) => {
        const complete = mentionProfileEvidence(userId)?.start();
        if (!complete) return false;
        const profile = await c.profileOf(userId);
        if (profile && profile.id !== userId) return false;
        if (mayPost()) complete(profile?.displayName);
        return true;
      }));
      if (!mayPost()) return null;
      if (read.some(ok => !ok)) return { kind: "unverified" };
    }
    currentAgents = await refreshAgentsForMentions?.(sid, mayPost) ?? null;
    if (!mayPost()) return null;
    const rosterCurrent = () => checked?.evidence === memberEvidence()[sid]?.roster
      && !membersError() && sameMemberIds(membersBySpace()[sid], members);
    // Use the newest completed observations, not necessarily the replies
    // from this send: a newer background read may have resolved first.
    const freshPeople = mentionMemberNames(sid);
    if (!currentAgents || !freshPeople || !rosterCurrent()) return { kind: "unverified" };
    const directory = { members: freshPeople, agents: currentAgents };
    const personNames = new Map(freshPeople.map(m => [m.id, m.displayName]));
    const agentNames = new Map(currentAgents.map(a => [a.id, a]));
    aliasesCurrent = () => {
      if (!visit() || !rosterCurrent()) return false;
      const people = mentionMemberNames(sid);
      if (!people || people.length !== personNames.size || !people.every(m => personNames.get(m.id) === m.displayName)) return false;
      const latest = verifiedMentionAgents(sid);
      return !!latest && latest.length === agentNames.size && latest.every(a => {
        const saved = agentNames.get(a.id);
        return saved?.name === a.name && saved.handle === a.handle;
      });
    };
    const confirmed = confirmChangedAutomaticMentions(submitted, directory);
    if (confirmed !== submitted) {
      let expired = false;
      const current = () => {
        if (!expired && !aliasesCurrent()) expired = true;
        return !expired;
      };
      return { kind: "confirmation", draft: confirmed, confirmation: { directory, current } };
    }
  }
  // Require both snapshots to agree on the concrete members in use.
  const ids = [me(), ...people];
  const membersCurrent = () => !checkMembers || !membersError() && ids.every(id =>
    members?.some(m => m.userId === id) && membersBySpace()[sid]?.some(m => m.userId === id));
  if (!membersCurrent() || !agents.every(id => currentAgents?.some(a => a.id === id))) return { kind: "stale" };
  return { kind: "ok", current: () => aliasesCurrent() && membersCurrent() };
}

/** Marks whether anyone serves a Space (a dedicated token or an attached runner). */
export function setRunnerPaired(spaceId: string, paired: boolean | null) {
  spaces.set(spaces().map((s) => (s.id === spaceId ? { ...s, runnerPaired: paired } : s)));
}

function clearTransient(keepReply = false) {
  commandHint.set(null);
  runActionError.set(null);
  if (!keepReply) clearReplyPane();
  else {
    replyOpenRequest++;
    openingReply.set(false);
  }
  focusTarget.set(null);
  for (const fn of transientClearers) fn(keepReply);
}

// Drafts are per place: each room or thread, and the personal Chat, keeps its
// own text and range bindings. `draft` and `mentionDraft` are the active place's;
// switching stashes them under the place left and restores the new one's.
const stashedDrafts = signal<Record<string, { text: string; mention: MentionDraft; directory: MentionDirectory | null; refs?: RefDraft }>>({});
/** Some place other than the active one has a draft not sent yet. */
export const stashedDraftPending = computed(() => Object.values(stashedDrafts()).some((d) => d.text.trim().length > 0));
// A pending Chat turn is settled only by its own `started` marker or by the
// Chat error that names it (`turnId`): another turn's error never clears it.
// Deleting its message here, ending the session and a long backstop do too.
effect(() => {
  const pending = pendingChatTurns();
  if (!pending.length) return;
  const events = chatEvents();
  if (!events.length) return;
  const ownActivity = new Set<string>();
  const ownError = new Set<string>();
  for (const e of events) {
    if (e.kind === "activity" && e.activity?.id) ownActivity.add(e.activity.id);
    if (e.kind === "error" && e.turnId) ownError.add(e.turnId);
  }
  const steered = steeredIn(events);
  const settled = pending.filter((p) => ownActivity.has(p.id) || ownError.has(p.id) || steered.has(p.eventId));
  if (settled.length) {
    const missed = settled.filter((p) => !!p.steerTarget && ownActivity.has(p.id) && !steered.has(p.eventId));
    untracked(() => {
      pendingChatTurns.set(pending.filter((p) => !settled.includes(p)));
      if (missed.length) {
        const next = new Set(steerFallbackEvents());
        for (const p of missed) next.add(p.eventId);
        steerFallbackEvents.set(next);
      }
    });
  }
});
// Tags follow every edit of the draft, one edit at a time.
effect(() => {
  const text = draft();
  untracked(() => {
    const refs = refDraft();
    if (refs.text !== text) refDraft.set(updateRefDraft(refs, text));
  });
});
/**
 * Switches the active Space composer between the parent room and the open
 * reply thread pane, synchronously stashing/restoring the per-scope draft so
 * an immediate edit or send operates on the chosen destination.
 */
export function activateComposer(target: "room" | "thread") {
  if (!replyPane() || composerTarget() === target) return;
  composerTarget.set(target);
  syncActiveDraftScope();
}
/** Read-only view of a scope's draft text (active or stashed), for concurrent composers. */
export function draftForScope(scope: string): string {
  return scope === activeScope() ? draft() : stashedDrafts()[scope]?.text ?? "";
}
/** Read-only view of a scope's mention draft (active or stashed), for concurrent composers. */
export function mentionDraftForScope(scope: string): MentionDraft {
  return scope === activeScope() ? mentionDraft() : stashedDrafts()[scope]?.mention ?? EMPTY_MENTION_DRAFT;
}
/** Read-only view of a scope's tagged-item draft (active or stashed), for concurrent composers. */
export function refDraftForScope(scope: string): RefDraft {
  if (scope === activeScope()) return currentRefDraft();
  const s = stashedDrafts()[scope];
  return s?.refs && s.refs.text === s.text ? s.refs : EMPTY_REF_DRAFT;
}
let mentionScope = "";
function syncActiveDraftScope() {
  const scope = activeScope();
  untracked(() => {
    if (scope === mentionScope) return;
    const left = mentionScope;
    mentionScope = scope;
    commandHint.set(null);
    const stash = { ...stashedDrafts() };
    if (left && draft()) stash[left] = { text: draft(), mention: mentionDraft(), directory: editDirectory(), refs: currentRefDraft() };
    else delete stash[left];
    const back = stash[scope];
    delete stash[scope];
    batch(() => {
      stashedDrafts.set(stash);
      draft.set(back?.text ?? "");
      refDraft.set(back?.refs && back.refs.text === back.text ? back.refs : EMPTY_REF_DRAFT);
      mentionDraft.set(back?.mention ?? EMPTY_MENTION_DRAFT);
      editDirectory.set(back?.directory ?? null);
      mentionConfirmation.set(null);
    });
  });
}
effect(syncActiveDraftScope);

// ------------------------------------------------------------------ loop

function endSession() {
  replySelections.set({});
  pendingChatTurns.set([]);
  steerFallbackEvents.set(new Set());
  lastChatThreadsRefresh = 0;
  session++;
  abort?.abort();
  abort = null;
  client = null;
  noticeSenderId = null;
  if (timer !== undefined) clearTimeout(timer);
  timer = undefined;
  ticking = false;
  tickAgain = false;
  failures = 0;
  lastListsRefresh = 0;
  lastRunsRefresh = 0;
  compactionRunRefresh = false;
  cursors.clear();
  inflight.clear();
  pollAgain.clear();
  lastRoomBySpace.clear();
  spaceEpoch.clear();
  releaseDelete();
  roomEntryNavigation = undefined;
  pendingAccessReads.clear();
  pendingMembershipReads.clear();
  spaceDenials.clear();
  roomListRequests.clear();
  roomArchiveWatermarks.clear();
  spaceArchiveWatermark = 0;
  verifiedAccess.clear();
  lastMembershipRequest = 0;
  noticeEpochs.clear();
  pendingSenderNotices.clear();
  deniedRoomAccess.clear();
  accessProbes.clear();
  chatAvailabilityRequest = 0;
  chatProbeAfter = 0;
  memberRequests.clear();
  memberVersions.clear();
  batch(() => {
    status.set({ phase: "signedOut" });
    connectedTo.set(null);
    me.set(null);
    settingsOpen.set(false);
    basePlace.set("chat");
    activeChatThreadId.set(null);
    chatThreads.set([]);
    chatThreadsSupported.set(true);
    chatThreadBusy.set(false);
    focusTarget.set(null);
    chatUnavailable.set(null);
    runs.set([]);
    runsLoaded.set(false);
    runsError.set(null);
    runActionError.set(null);
    runBusy.set(null);
    runRetryBusy.set(null);
    dispatchTarget.set(null);
    dispatchRoomChecks.set(new Map());
    dispatchDraft.set("");
    dispatching.set(false);
    dispatchError.set(null);
    dispatchNotice.set(null);
    spaces.set([]);
    activeSpaceId.set(null);
    switchingSpace.set(false);
    roomsBySpace.set({});
    activeRoomId.set(null);
    eventsByScope.set({});
    senderNotices.set({});
    loadedScopes.set({});
    activeTranscriptCheck.set(null);
    transcriptRefused.set(null);
    reactionsByScope.set({});
    reactionPending.set(null);
    view.set("room");
    draft.set("");
    stashedDrafts.set({});
    sending.set(null);
    commandsRunning.set(new Set());
    commandHint.set(null);
    pendingCommand.set(null);
    demoPending.set(false);
    creatingRoom.set(false);
    deletingRoom.set(false);
    creatingSpace.set(false);
    actionError.set(null);
    notice.set(null);
    membersBySpace.set({});
    memberFailures.set({});
    memberEvidence.set({});
    mentionVisit.set(null);
    mentionConfirmation.set(null);
    mentionDraft.set(EMPTY_MENTION_DRAFT);
    editDirectory.set(null);
    orgAdmin.set(false);
    settingsSection.set("profile");
    settingsAnchor.set(null);
    for (const fn of sessionEnders) fn();
  });
}

/** Runs a tick now (or right after the running one). */
function kick() {
  if (!client) return;
  if (ticking) {
    tickAgain = true;
    return;
  }
  schedule(session, 0);
}

function schedule(sess: number, delay: number) {
  if (timer !== undefined) clearTimeout(timer);
  timer = setTimeout(() => {
    timer = undefined;
    void tick(sess);
  }, delay);
}

async function tick(sess: number) {
  if (sess !== session || !client) return;
  ticking = true;
  tickAgain = false;
  let delay = POLL_MS;
  try {
    if (Date.now() - lastListsRefresh >= LISTS_REFRESH_MS) await refreshLists();
    if (sess !== session) return;
    if (basePlace() === "chat") {
      // Chat threads are read only while the Chat is open.
      if (Date.now() - lastChatThreadsRefresh >= LISTS_REFRESH_MS) await refreshChatThreads();
      if (sess !== session) return;
      if (Date.now() >= chatProbeAfter) await pollChat();
      if (sess === session && Date.now() - lastRunsRefresh >= RUNS_REFRESH_MS) await refreshRuns();
    } else if (basePlace() === "dm") {
      await dmPoll?.();
    } else if (basePlace() === "space") {
      const sid = activeSpaceId();
      const rid = activeRoomId();
      if (sid && rid && view() === "room") {
        const pane = replyPane();
        await Promise.all([pollRoom(sid, rid), pane ? pollRoom(sid, pane.roomId) : undefined]);
        if (sess === session && (compactionRunRefresh || runsWatchers > 0 && Date.now() - lastRunsRefresh >= RUNS_REFRESH_MS)) await refreshRuns();
        if (sid === activeSpaceId() && rid === activeRoomId() && basePlace() === "space") {
          const current = replyPane();
          const recent = current ? undefined : rooms().filter(r => r.parentRoomId === rid && r.anchorEventId !== undefined);
          if (current) {
            const through = cursors.get(scopeKey(sid, current.roomId)) ?? 0;
            if (refreshedReply?.pane !== current || refreshedReply.through !== through) {
              await refreshReplyAnchors(sid, rid, current.anchorId, current);
              refreshedReply = { pane: current, through };
            }
          } else if (recent?.length && Date.now() >= replySummaryAfter) {
            // The normal cursor never visits old anchors. Rotate through the
            // rendered anchors in bounded pages, querying only known threads.
            const ids = new Set(recent.map(r => r.anchorEventId));
            const anchors = eventsInRoom(rid).filter(e => ids.has(e.id));
            if (anchors.length) {
              const first = anchors[replySummaryOffset % anchors.length]!.id;
              const updated = await refreshReplyAnchors(sid, rid, first);
              replySummaryOffset += Math.max(1, updated);
            }
            replySummaryAfter = Date.now() + LISTS_REFRESH_MS;
          }
        }
      }
    }
    if (sess !== session) return;
    if (failures > 0 || status().phase !== "online") status.set({ phase: "online" });
    failures = 0;
  } catch (error) {
    if (sess !== session || isAborted(error)) return;
    const next = await handleLoopError(error);
    if (next === null || sess !== session) return;
    delay = next;
  } finally {
    if (sess === session) {
      ticking = false;
      schedule(sess, tickAgain ? 0 : delay);
    }
  }
}

let dmPoll: (() => Promise<void>) | undefined;
export function registerDmPoll(poll: () => Promise<void>) { dmPoll = poll; }
export function requestDmPoll() { kick(); }

/** Returns the delay before the next tick, or null when the session ended. */
async function handleLoopError(error: unknown): Promise<number | null> {
  if (error instanceof ApiError && error.kind === "auth") {
    disconnect(error.message);
    return null;
  }
  failures++;
  const retryInMs = Math.min(MAX_BACKOFF_MS, 1000 * 2 ** (failures - 1));
  status.set({ phase: "retrying", attempt: failures, retryInMs, message: describe(error, "Connection problem") });
  return retryInMs;
}

/** A POST or poll denial invalidates the originating room's notes now.
 * Only a scoped, still-current access check may drop its public state. */
async function recheckRoomAccess(c: Client, to: Extract<SendDestination, { kind: "room" }>, valid: () => boolean, show: boolean) {
  const { spaceId, roomId } = to;
  const scope = scopeKey(spaceId, roomId);
  const inProgress = accessProbes.get(scope);
  // A stream of denials must not keep replacing its own slow probe. A
  // denial after fresh positive evidence, however, needs a fresh check.
  if (inProgress && !newerAccess(scope, inProgress.request) && verifiedSpaceRequest(spaceId) <= inProgress.request) return;
  const sameSession = guard();
  const probe = { request: 0 };
  accessProbes.set(scope, probe);
  const current = () => valid() && accessProbes.get(scope) === probe;
  try {
    const spaceRequest = await refreshMembership(c, {
      started: request => { probe.request = request; },
      showLoss: sid => sid !== spaceId || show,
      keepPollCadence: true,
    });
    if (!current() || !spaces().some(s => s.id === spaceId) ||
      (spaceDenials.get(spaceId) ?? 0) >= verifiedSpaceRequest(spaceId)) return;
    // A newer membership snapshot can settle the Space leg, not the room leg.
    // Only newer evidence for this exact room makes the latter redundant.
    if (spaceRequest === undefined && (verifiedSpaceRequest(spaceId) <= probe.request ||
      newerAccess(scope, probe.request) || roomDeniedAtOrAfter(scope, probe.request))) return;
    // The room read is a new observation. Access verified while the Space
    // list was in flight does not outrank a denial on this later leg.
    const read = beginSpaceRead(spaceId);
    const roomRequest = probe.request = read.request;
    try {
      const list = await c.listRooms(spaceId);
      read.finish(current());
      if (!current() || newerSpaceDenial(spaceId, roomRequest)) return;
      if (list.some(r => r.id === roomId)) verifyRoomAccess(spaceId, roomId, roomRequest);
      else void dropLostRoom(spaceId, roomId, roomRequest, show);
    } catch (error) {
      if (current() && isAccessDenial(error)) await read.deny(() => dropLostSpace(spaceId, show));
      else {
        read.finish();
        throw error;
      }
    }
  } catch (error) {
    if (sameSession() && error instanceof ApiError && error.kind === "auth") disconnect(error.message);
  } finally {
    if (accessProbes.get(scope) === probe) accessProbes.delete(scope);
  }
}

function recordRoomDenial(key: string, request: number) {
  if (roomDeniedAtOrAfter(key, request) || newerAccess(key, request)) return false;
  deniedRoomAccess.set(key, request);
  if (key === activeScope()) transcriptRefused.set(key);
  return true;
}

function closeDeniedReply(sid: string, roomId: string, say = true) {
  const pane = openedReply();
  if (activeSpaceId() !== sid || !(pane && (pane.roomId === roomId || pane.parentId === roomId) ||
    openingReply() && activeRoomId() === roomId)) return;
  batch(() => {
    if (pane) forgetReplySelection(scopeKey(sid, pane.roomId));
    clearReplyPane();
    if (say) notice.set("That thread is no longer available.");
  });
}

/** `deleted`: this app deleted it, so nothing needs explaining. */
async function dropLostRoom(spaceId: string, roomId: string, request: number, show: boolean, deleted = false) {
  const key = scopeKey(spaceId, roomId);
  if (!recordRoomDenial(key, request)) return;
  const valid = guard(spaceId);
  // Record the fence now, but don't evict a room with a newer transcript on
  // the wire. An empty successful transcript proves access too.
  for (let pending = newerPendingRead(key, request); pending; pending = newerPendingRead(key, request)) {
    await pending;
    if (!valid() || newerAccess(key, request) || deniedRoomAccess.get(key) !== request) return;
  }
  cursors.delete(key);
  if (lastRoomBySpace.get(spaceId) === roomId) lastRoomBySpace.delete(spaceId);
  const lost = roomsOf(spaceId).find(r => r.id === roomId);
  batch(() => {
    closeDeniedReply(spaceId, roomId, !deleted);
    forgetReplySelection(key);
    forgetSenderNotices(key);
    roomsBySpace.set({ ...roomsBySpace(), [spaceId]: roomsOf(spaceId).filter(r => r.id !== roomId) });
    const target = dispatchTarget();
    if (target?.spaceId === spaceId && target.roomId === roomId) {
      dispatchTarget.set({ spaceId, roomId: null });
    }
    const { [key]: _e, ...events } = eventsByScope();
    eventsByScope.set(events);
    const { [key]: _loaded, ...loaded } = loadedScopes();
    loadedScopes.set(loaded);
    const { [key]: _reactions, ...reactions } = reactionsByScope();
    reactionsByScope.set(reactions);
    if (activeSpaceId() === spaceId && activeRoomId() === roomId) {
      // A thread leaves for the room it came from, if that is still listed.
      const parent = lost?.parentRoomId && roomsOf(spaceId).find(r => r.id === lost.parentRoomId && r.anchorEventId === undefined);
      activeRoomId.set(parent ? parent.id : pickRoom(spaceId, roomsOf(spaceId)));
      if (show && basePlace() === "space") notice.set(lost?.parentRoomId ? "That thread is no longer available." : "That room is no longer available.");
      else if (basePlace() === "space") actionError.set(null);
    }
  });
}

/** A Space room or thread is being deleted. */
export const deletingRoom = signal(false);

/**
 * Deletes a room or thread and its contents after the owner confirmed.
 * Resolves false if the session or access changed meanwhile; throws
 * the server's refusal. A 404 means it is already gone: the list is rechecked.
 */
export async function deleteSpaceRoom(sid: string, rid: string): Promise<boolean> {
  const c = client;
  const room = roomsOf(sid).find(r => r.id === rid);
  if (!c || deletingRoom() || !room || spaces().find(s => s.id === sid)?.role !== "owner") return false;
  const valid = guard(sid);
  const sameSession = guard();
  deletingRoom.set(true);
  try {
    await c.deleteRoom(sid, rid);
    if (!valid()) return false;
    // The server's confirmation outranks every read that started before it.
    const request = nextAccessRequest();
    const children = roomsOf(sid).filter(r => r.parentRoomId === rid);
    await Promise.all([rid, ...children.map(r => r.id)].map(id => dropLostRoom(sid, id, request, false, true)));
    if (!valid()) return false;
    // Its anchor stays, without the reply summary; the parent's `room_deleted` says the same later.
    if (room.anchorEventId !== undefined && room.parentRoomId) {
      const parent = scopeKey(sid, room.parentRoomId);
      detachThreads(parent, new Set([rid]), eventsByScope()[parent] ?? EMPTY_EVENTS);
    }
    announce(room.parentRoomId ? "Thread deleted" : "Room deleted");
    lastListsRefresh = 0;
    kick();
    return true;
  } catch (error) {
    if (sameSession() && error instanceof ApiError && error.kind === "auth") {
      disconnect(error.message);
      return false;
    }
    if (!valid()) return false;
    if (error instanceof ApiError && error.kind === "not_found") void lostAccess(sid, rid);
    else if (error instanceof ApiError && error.kind === "forbidden") void lostAccess(sid, null);
    throw error;
  } finally {
    // A Space purged meanwhile still frees it; a new session reset it already.
    if (sameSession()) deletingRoom.set(false);
  }
}

/**
 * A Space endpoint said 403/404. Reload the Space list to tell "removed from
 * the Space" (purge it, move on) from "this room is gone" (drop the room).
 */
async function lostAccess(spaceId: string | null, roomId: string | null) {
  const c = client;
  if (!spaceId || !c) return;
  if (roomId) {
    forgetSenderNotices(scopeKey(spaceId, roomId));
    await recheckRoomAccess(c, { kind: "room", spaceId, roomId }, guard(spaceId), true);
    return;
  }
  try {
    await refreshLists(true);
  } catch {
    /* the next tick deals with it */
  }
}

/**
 * The user just deleted or left a Space (src/features/space): reload the
 * list, which forgets it and leaves it if it was open, then say what happened.
 */
export async function spaceGone(spaceId: string, message: string): Promise<void> {
  const current = guard();
  await lostAccess(spaceId, null);
  if (current() && !spaces().some((s) => s.id === spaceId)) notice.set(message);
}

/** Space settings saved metadata: show it everywhere at once. */
export function updateSpaceMetadata(spaceId: string, meta: Pick<Space, "name" | "icon">) {
  spaces.set(spaces().map((s) => (s.id === spaceId ? { ...s, ...meta } : s)));
}

/** Update an existing room or thread, never a newly selected destination. */
export async function saveRoomIcon(sid: string, rid: string, icon: string | null): Promise<boolean> {
  return saveRoomMetadata(sid, rid, { icon });
}

export async function saveRoomMetadata(sid: string, rid: string, patch: { name?: string; icon?: string | null }): Promise<boolean> {
  const c = client;
  if (!c || spaces().find(s => s.id === sid)?.role !== "owner" || !roomsOf(sid).some(r => r.id === rid)) return false;
  const valid = guard(sid);
  const request = nextAccessRequest();
  try {
    const saved = await c.updateRoom(sid, rid, patch);
    if (!valid() || newerSpaceDenial(sid, request) || roomDeniedAtOrAfter(scopeKey(sid, rid), request)) return false;
    verifyRoomAccess(sid, rid, request);
    const list = roomsBySpace()[sid];
    if (list) roomsBySpace.set({ ...roomsBySpace(), [sid]: list.map(r => r.id === rid ? {
      ...r, ...(patch.name !== undefined ? { name: saved.name } : {}), ...(patch.icon !== undefined ? { icon: saved.icon } : {}),
    } : r) });
    return true;
  } catch (error) {
    if (valid() && error instanceof ApiError && error.kind === "auth") disconnect(error.message);
    throw error;
  }
}

function mergeSpaceRunnerHint(s: Space, previous: Space | undefined, request: number): Space {
  const accepted = acceptSpaceRunnerSummary(s.id, request);
  return previous && !accepted ? { ...s, runnerPaired: previous.runnerPaired } : s;
}

/** Apply just the ordered membership snapshot, with no room or event reads. */
async function refreshMembership(c: Client, options?: {
  beforePublish?: () => void;
  started?: (request: number) => void;
  showLoss?: (spaceId: string) => boolean;
  keepPollCadence?: boolean;
}): Promise<number | undefined> {
  const ok = guard();
  const request = nextAccessRequest();
  const settle = trackAccessRead(pendingMembershipReads, request);
  try {
    options?.started?.(request);
    const list = await c.listSpaces();
    if (!ok() || request <= lastMembershipRequest) return;
    options?.beforePublish?.();
    lastMembershipRequest = request;
    // A denial-triggered probe is ordered like every snapshot, but must not
    // postpone the regular scan (including rediscovery after a rejoin).
    if (!options?.keepPollCadence) lastListsRefresh = Date.now();
    const listed = new Set(list.map(s => s.id));
    batch(() => {
      const previous = spaces();
      const previousById = new Map(previous.map(s => [s.id, s]));
      const currentFlags = request < spaceArchiveWatermark ? keepArchiveFlags(list, previous) : list;
      const accepted = currentFlags.flatMap(s => {
        if (!currentSpaceEvidence(s.id, request)) return [];
        verifyAccess(scopeKey(s.id, ""), request);
        return [mergeSpaceRunnerHint(s, previousById.get(s.id), request)];
      });
      // Include ids published by an earlier list while this one was in
      // flight. Scope evidence still outranks an older complete snapshot.
      const known = new Set([...spaces().map(s => s.id), ...spaceDenials.keys()]);
      for (const id of known) {
        if (!listed.has(id)) void beginSpaceRead(id, request).deny(() => {
          if (spaces().some(s => s.id === id)) dropLostSpace(id, options?.showLoss?.(id));
        });
      }
      const updated = new Set(accepted.map(s => s.id));
      spaces.set([...accepted, ...spaces().filter(s => !updated.has(s.id))]);
    });
    return request;
  } finally {
    settle();
  }
}

/** Reloads the Space list and the active Space's rooms. */
async function refreshLists(force = false) {
  const c = client;
  if (!c) return;
  if (!force && Date.now() - lastListsRefresh < LISTS_REFRESH_MS) return;
  const ok = guard();
  const request = await refreshMembership(c);
  if (!ok() || request !== lastMembershipRequest) return;
  const active = basePlace() === "space" && !switchingSpace() ? activeSpaceId() : null;
  if (active) {
    const read = beginSpaceRead(active);
    let rooms: Room[];
    try {
      rooms = await c.listRooms(active);
    } catch (error) {
      if (isAccessDenial(error)) {
        void read.deny(() => dropLostSpace(active));
        return;
      }
      read.finish();
      if (!read.valid()) return;
      throw error;
    }
    const snapshotIds = new Set(rooms.map(r => r.id));
    const list = read.finishRooms(rooms);
    if (!list) return;
    const roomRequest = read.request;
    const previous = roomsBySpace()[active] ?? EMPTY_ROOMS;
    const current = activeRoomId();
    batch(() => {
      // Newer room access, including a successful create, wins over an
      // older omission. An authoritative loss must also clear Dispatch.
      read.publishRooms(list);
      for (const r of previous) {
        if (!snapshotIds.has(r.id)) void dropLostRoom(active, r.id, roomRequest, true);
      }
      // An absent room can have an intermediate positive read still in
      // flight. Advance existing tombstones even when no row is cached.
      const prefix = scopeKey(active, "");
      for (const key of deniedRoomAccess.keys()) {
        if (key.startsWith(prefix) && !snapshotIds.has(key.slice(prefix.length))) recordRoomDenial(key, roomRequest);
      }
      if (activeSpaceId() === active && (!current || !roomsBySpace()[active].some((r) => r.id === current))) {
        activeRoomId.set(pickRoom(active, roomsBySpace()[active]));
      }
    });
  }
}

async function pollRoom(spaceId: string, roomId: string): Promise<void> {
  const scope = scopeKey(spaceId, roomId);
  const sameSpace = guard(spaceId);
  const epoch = noticeEpoch(scope);
  const ok = () => sameSpace() && noticeEpoch(scope) === epoch;
  let request = 0;
  try {
    await poll(scope, ok, async (c, after) => {
      const read = beginSpaceRead(spaceId);
      request = read.request;
      const settleRoom = trackScopedAccessRead(scope, request);
      try {
        const events = await c.listEvents(spaceId, roomId, after);
        if (!read.valid() || newerSpaceDenial(spaceId, request)) return null;
        // A notice epoch change fences rendering, not the server's access evidence.
        verifyRoomAccess(spaceId, roomId, request);
        return ok() && !roomDeniedAtOrAfter(scope, request) ? events : null;
      } finally {
        settleRoom();
        read.finish();
      }
    });
  } catch (error) {
    if (!ok()) return;
    if (isAccessDenial(error)) {
      // Do not park the polling loop behind the recheck; fresh room access
      // must be able to supersede a slow denial.
      if (request && !newerAccess(scope, request)) {
        if (scope === activeScope()) transcriptRefused.set(scope);
        closeDeniedReply(spaceId, roomId);
        void lostAccess(spaceId, roomId);
      }
    } else throw error;
  }
}

let replySummaryAfter = 0;
let replySummaryOffset = 0;
let refreshedReply: { pane: ReplyPane; through: number } | undefined;
async function refreshReplyAnchors(sid: string, rid: string, first: number, pane?: ReplyPane): Promise<number> {
  const c = client;
  if (!c) return 0;
  const valid = guard(sid);
  const scope = scopeKey(sid, rid);
  const request = nextAccessRequest();
  const here = () => valid() && basePlace() === "space" && activeSpaceId() === sid && activeRoomId() === rid &&
    (!pane || replyPane() === pane);
  try {
    const fetched = await c.listEvents(sid, rid, first - 1);
    if (!here() || newerSpaceDenial(sid, request) || roomDeniedAtOrAfter(scope, request)) return 0;
    const byId = new Map(fetched.map(e => [e.id, e]));
    let updated = 0, changed = false;
    const rows = eventsByScope()[scope] ?? EMPTY_EVENTS;
    for (const row of rows) {
      const fresh = byId.get(row.id);
      if (!fresh) continue;
      if (fresh.replies) updated++;
      if (JSON.stringify(row.replies) === JSON.stringify(fresh.replies)) continue;
      // Keep the canonical row identity used to bind private sender notices.
      row.replies = fresh.replies;
      changed = true;
    }
    batch(() => {
      if (changed) eventsByScope.set({ ...eventsByScope(), [scope]: [...rows] });
      if (pane) {
        const anchor = byId.get(pane.anchorId);
        if (anchor && canOpenThread(anchor)) {
          if (!replyAnchor() || (anchor.kind === "deleted" && replyAnchor()!.kind !== "deleted")) replyAnchor.set(anchor);
        } else closeDeniedReply(sid, rid);
      }
    });
    return updated;
  } catch (error) {
    if (!here()) return 0;
    if (!isAccessDenial(error)) throw error;
    if (!newerAccess(scope, request)) {
      closeDeniedReply(sid, rid);
      void lostAccess(sid, rid);
    }
    return 0;
  }
}

async function pollChat(): Promise<void> {
  const sameSession = guard();
  const thread = activeChatThreadId();
  const key = chatScopeOf(thread);
  const epoch = noticeEpoch(key);
  const ok = () => sameSession() && noticeEpoch(key) === epoch;
  let request = 0;
  try {
    await poll(key, ok, async (c, after) => {
      request = nextAccessRequest();
      const events = await c.listChatEvents(after, thread ?? undefined);
      if (ok()) {
        verifyAccess(CHAT, request);
        observeChatAvailability(request, null);
      }
      return events;
    });
  } catch (error) {
    if (!ok()) return;
    // A thread deleted elsewhere: only it is gone, never the whole Chat.
    if (thread && error instanceof ApiError && error.kind === "not_found") {
      forgetChatThread(thread, true);
      return;
    }
    if (error instanceof ApiError && (error.kind === "forbidden" || error.kind === "not_found" || error.kind === "protocol")) {
      if (!request || newerAccess(CHAT, request)) return;
      observeChatAvailability(request, `Your Chat isn't available on this server: ${error.message}`);
      return;
    }
    throw error;
  }
}

/** Fetches events after the scope's cursor; one request per scope at a time. */
function poll(key: string, ok: () => boolean, fetch: (c: Client, after: number) => Promise<RoomEvent[] | null>): Promise<void> {
  const running = inflight.get(key);
  if (running) {
    pollAgain.add(key);
    return running;
  }
  const run = (async () => {
    const attempt = ++transcriptAttempt;
    let pages = 0;
    for (;;) {
      pollAgain.delete(key);
      const c = client;
      if (!c || !ok()) return;
      const firstLoad = !loadedScopes()[key];
      const events = await fetch(c, cursors.get(key) ?? 0);
      if (!events || !ok()) return;
      if (transcriptRefused() === key) transcriptRefused.set(null);
      const added = merge(key, events);
      pages++;
      // Catch up a long history in a few quick pages on first load; otherwise
      // poll once more only if someone asked for it while we were busy.
      const more = firstLoad && added > 0 && pages < 20;
      if (!more && !pollAgain.has(key)) {
        if (added === 0 && activeScope() === key) activeTranscriptCheck.set({ scope: key, attempt });
        return;
      }
    }
  })().finally(() => {
    if (inflight.get(key) === run) inflight.delete(key);
  });
  inflight.set(key, run);
  return run;
}

/**
 * Appends events newer than the scope's cursor and folds `reaction` events
 * into the reactions of their target (in id order, so replays are harmless).
 * Returns how many events were new.
 */
function merge(key: string, events: RoomEvent[]): number {
  const cursor = cursors.get(key) ?? 0;
  const seen = new Set<number>();
  const fresh = events
    .filter((e) => e.id > cursor && !seen.has(e.id) && (seen.add(e.id), true))
    .sort((a, b) => a.id - b.id);
  const shown: RoomEvent[] = [];
  let reactions: Reactions | null = null;
  const deletions: Deletion[] = [];
  const clears: { id: number; tombstones: readonly number[] }[] = [];
  const goneThreads = new Set<string>();
  for (const event of fresh) {
    if (event.kind === "chat_cleared") {
      // Never a line: everything of this conversation before it is gone, but the anchors of reply threads.
      clears.push({ id: event.id, tombstones: parseChatCleared(event) ?? [] });
      if (isChatScope(key)) lastChatThreadsRefresh = 0;
      continue;
    }
    if (event.kind === "message_deleted") {
      // Like a reaction: a change to an earlier row, never a line of its own.
      const d = parseDeletion(event);
      if (d) deletions.push(d);
      continue;
    }
    if (event.kind === "room_deleted") {
      // Never a line. Refresh the room list, and detach any reply summaries
      // pointing to a deleted thread of this room.
      const rid = parseRoomDeleted(event);
      if (rid && !isChatScope(key)) {
        goneThreads.add(rid);
        lastListsRefresh = 0;
      }
      continue;
    }
    if (event.kind !== "reaction") {
      shown.push(event);
      // A delegated thread was created or reported: pick up the room list now.
      if (event.kind === "thread") lastListsRefresh = 0;
      if (!isChatScope(key) && isRoomCompactionMiss(event)) compactionRunRefresh = true;
      continue;
    }
    const change = parseReaction(event);
    if (!change) continue; // a malformed reaction is never shown as a line either
    reactions ??= { ...(reactionsByScope()[key] ?? EMPTY_REACTIONS) };
    const reactor = `${change.reactorKind}:${change.reactorId}`;
    const byEmoji = { ...(reactions[change.targetEventId] ?? {}) };
    const list = byEmoji[change.emoji] ?? [];
    const has = list.includes(reactor);
    if (change.present && !has) byEmoji[change.emoji] = [...list, reactor];
    else if (!change.present && has) {
      const rest = list.filter((r) => r !== reactor);
      if (rest.length) byEmoji[change.emoji] = rest;
      else delete byEmoji[change.emoji];
    }
    reactions[change.targetEventId] = byEmoji;
  }
  if (shown.some(e => e.kind === "message" || e.kind === "agent")) {
    // A Chat thread's count and last activity changed, and a room or thread
    // may have been unarchived. Ask the list; don't infer from old events.
    if (key !== CHAT && isChatScope(key)) lastChatThreadsRefresh = 0;
    else if (rooms().some(r => r.archived && key === scopeKey(activeSpaceId() ?? "", r.id))) lastListsRefresh = 0;
  }
  batch(() => {
    if (!loadedScopes()[key]) loadedScopes.set({ ...loadedScopes(), [key]: true });
    if (fresh.length === 0) return;
    const through = fresh[fresh.length - 1].id;
    cursors.set(key, through);
    if (reactions) reactionsByScope.set({ ...reactionsByScope(), [key]: reactions });
    const current = eventsByScope()[key] ?? EMPTY_EVENTS;
    let rows = current;
    if (shown.length) {
      rows = current.concat(shown).slice(-MAX_EVENTS_PER_ROOM);
      eventsByScope.set({ ...eventsByScope(), [key]: rows });
    }
    rows = applyDeletions(key, deletions, rows);
    for (const clear of clears) rows = applyDeletions(key, clearedBy(clear, rows), rows);
    rows = detachThreads(key, goneThreads, rows);
    reconcileSenderNotices(key, through, rows);
  });
  return fresh.length;
}

// ------------------------------------------------------------------ errors

const isAccessDenial = (error: unknown) => error instanceof ApiError &&
  (error.kind === "forbidden" || error.kind === "not_found");

function handleActionError(error: unknown, what: string, spaceId?: string) {
  if (isAborted(error)) return;
  if (error instanceof ApiError && error.kind === "auth") {
    disconnect(error.message);
    return;
  }
  actionError.set(describe(error, what));
  if (spaceId && error instanceof ApiError && (error.kind === "forbidden" || error.kind === "not_found")) {
    void lostAccess(spaceId, activeSpaceId() === spaceId ? activeRoomId() : null);
  } else if (error instanceof ApiError && error.transient) {
    kick();
  }
}

export function isAborted(error: unknown) {
  return error instanceof ApiError && error.kind === "aborted";
}

export function describe(error: unknown, what: string): string {
  if (error instanceof ApiError) return error.message;
  return `${what}: ${String((error as Error)?.message ?? error)}`;
}
