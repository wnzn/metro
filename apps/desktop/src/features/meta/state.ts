import { announce, batch, computed, signal } from "nsh";
import type { SpacesAccess } from "../../api/meta";
import { ApiError, apiClient, chatEvents, chatUnavailable, describe, mainPlace, onSessionEnd, pendingChatTurns, readHostedAccess, refreshChatEvents, sessionGuard, spaces, steerFallbackEvents, steeredIn } from "../../store";

export const spaceAccess = signal<SpacesAccess | null>(null);
export const spaceAccessBusy = signal(false);
export const spaceAccessError = signal("");
export const spaceAccessUnsupported = signal(false);
export const spaceAccessSaved = signal(false);

export const NOTICE_BODY = "When you ask, Metro reads the Spaces you're in, as you, and can post for you, marked 'via Metro'. The Space content it reads goes to your Chat model connection. If someone shared that connection with you, they can see those requests.";

export async function loadSpaceAccess() {
  const c = apiClient();
  if (!c || spaceAccessBusy() || spaceAccessUnsupported()) return;
  const current = sessionGuard();
  batch(() => {
    spaceAccessBusy.set(true);
    spaceAccessError.set("");
    spaceAccessSaved.set(false);
  });
  try {
    const next = await readHostedAccess(c, c.getSpacesAccess);
    if (current()) spaceAccess.set(next);
  } catch (error) {
    if (!current()) return;
    if (error instanceof ApiError && error.kind === "not_found") {
      spaceAccess.set(null);
      spaceAccessUnsupported.set(true);
    } else spaceAccessError.set(describe(error, "Could not load Chat Space access"));
  } finally {
    if (current()) spaceAccessBusy.set(false);
  }
}

export async function saveSpaceAccess(patch: Partial<SpacesAccess>) {
  const c = apiClient();
  if (!c || !spaceAccess() || spaceAccessBusy()) return false;
  const current = sessionGuard();
  batch(() => {
    spaceAccessBusy.set(true);
    spaceAccessError.set("");
    spaceAccessSaved.set(false);
  });
  try {
    const next = await readHostedAccess(c, () => c.setSpacesAccess(patch));
    if (!current()) return false;
    spaceAccess.set(next);
    if (patch.enabled !== undefined || patch.excluded_space_ids !== undefined) {
      spaceAccessSaved.set(true);
      announce("Saved");
    }
    return true;
  } catch (error) {
    if (current()) {
      const changedMembership = !!patch.excluded_space_ids && error instanceof ApiError && error.kind === "not_found";
      spaceAccessError.set(changedMembership ? "Your Space access changed. Nothing was saved."
        : describe(error, "Could not save Chat Space access"));
      if (changedMembership) refreshChatEvents(true);
    }
    return false;
  } finally {
    if (current()) spaceAccessBusy.set(false);
  }
}

export function setSpaceIncluded(id: string, included: boolean) {
  const access = spaceAccess();
  const members = new Set(spaces().map(s => s.id));
  if (!access?.enabled || !members.has(id)) return;
  const excluded = new Set(access.excluded_space_ids.filter(s => members.has(s)));
  if (included) excluded.delete(id);
  else excluded.add(id);
  void saveSpaceAccess({ excluded_space_ids: [...excluded] });
}

const acknowledgedStops = signal<ReadonlySet<string>>(new Set());
export const chatStopBusy = signal<string | null>(null);
export const chatStopError = signal("");

/**
 * Use the most recent unfinished turn; ordinary notes and tool failures
 * aren't lifecycle markers. A turn this session sent that hasn't started
 * yet (it waits for routing or an earlier turn) counts too, so Stop works
 * before its `started` marker arrives.
 */
export const runningChatTurn = computed(() => {
  if (!spaceAccess() || chatUnavailable()) return null;
  const done = new Set(acknowledgedStops());
  const events = chatEvents();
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
    // Not shown yet, or ended by the Chat error that names this turn.
    if (!events.some(e => e.id === p.eventId) || events.some(e => e.kind === "error" && e.turnId === p.id)) continue;
    return p.id;
  }
  return null;
});

/**
 * Queued Chat turns this session sent, by message id: sent with Queue while
 * another turn runs, not started, stopped or ended yet. A Steer the turn it
 * was sent into never took waits in the queue too: the turn running now
 * started after it was sent (or hasn't started).
 */
export const queuedChatTurns = computed(() => {
  const queued = new Map<number, string>();
  const running = runningChatTurn();
  if (!running) return queued;
  const events = chatEvents();
  const done = new Set(acknowledgedStops());
  for (const e of events) {
    if (e.kind === "activity" && e.activity?.id) done.add(e.activity.id);
    if (e.kind === "error" && e.turnId) done.add(e.turnId);
  }
  const started = events.find(e => e.kind === "activity" && e.activity?.id === running && e.activity.phase === "started")?.id;
  for (const p of pendingChatTurns()) {
    const waits = p.delivery === "queue" || (p.delivery === "steer" && (started === undefined || started > p.eventId));
    if (waits && p.id !== running && !done.has(p.id) && events.some(e => e.id === p.eventId)) queued.set(p.eventId, p.id);
  }
  return queued;
});

/**
 * Steer messages sent while another Chat reply runs, waiting for its next
 * model call (not yet delivered, queued behind a later turn, or settled).
 */
export const steeringChatTurns = computed((): ReadonlySet<number> => {
  const steering = new Set<number>();
  const running = runningChatTurn();
  if (!running) return steering;
  const events = chatEvents();
  const done = new Set(acknowledgedStops());
  for (const e of events) {
    if (e.kind === "activity" && e.activity?.id) done.add(e.activity.id);
    if (e.kind === "error" && e.turnId) done.add(e.turnId);
  }
  const steered = steeredIn(events);
  const started = events.find(e => e.kind === "activity" && e.activity?.id === running && e.activity.phase === "started")?.id;
  if (started === undefined) return steering;
  for (const p of pendingChatTurns()) {
    if (p.delivery === "steer" && !!p.steerTarget && p.id !== running && started < p.eventId
        && !done.has(p.id) && !steered.has(p.eventId) && events.some(e => e.id === p.eventId)) {
      steering.add(p.eventId);
    }
  }
  return steering;
});

/**
 * Steer messages whose target reply finished before taking them, so they
 * started (or are starting) as their own separate run.
 */
export const steerFallbackChatTurns = computed((): ReadonlySet<number> => {
  const events = chatEvents();
  const steered = steeredIn(events);
  const fallback = new Set<number>();
  for (const id of steerFallbackEvents()) {
    if (!steered.has(id)) fallback.add(id);
  }
  const ended = new Set<string>();
  const errors = new Set<string>();
  for (const e of events) {
    if (e.kind === "activity" && e.activity?.id && e.activity.phase && e.activity.phase !== "started") ended.add(e.activity.id);
    if (e.kind === "error" && e.turnId) errors.add(e.turnId);
  }
  const queued = queuedChatTurns();
  const stopped = acknowledgedStops();
  for (const p of pendingChatTurns()) {
    if (p.steerTarget && ended.has(p.steerTarget) && !steered.has(p.eventId) && !stopped.has(p.id)
        && !errors.has(p.id) && !queued.has(p.eventId) && events.some(e => e.id === p.eventId)) {
      fallback.add(p.eventId);
    }
  }
  return fallback;
});

/** Take a queued turn out of the queue: its message stays, and it never starts. */
export async function cancelQueuedTurn(id: string) {
  const c = apiClient();
  if (!c || chatStopBusy() || mainPlace() !== "chat") return false;
  const current = sessionGuard();
  chatStopBusy.set(id);
  chatStopError.set("");
  try {
    await readHostedAccess(c, () => c.stopChatTurn(id));
  } catch (error) {
    if (!current()) return false;
    // Not found: it started or ended meanwhile, and the Chat will show it.
    if (error instanceof ApiError && error.kind === "not_found") refreshChatEvents();
    else chatStopError.set(describe(error, "Could not remove it from the queue"));
    return false;
  } finally {
    if (current()) chatStopBusy.set(null);
  }
  if (!current()) return false;
  acknowledgedStops.set(new Set([...acknowledgedStops(), id]));
  announce("Removed from the queue.");
  return true;
}

export async function stopChatReply(id: string) {
  const c = apiClient();
  if (!c || chatStopBusy() || mainPlace() !== "chat" || runningChatTurn() !== id) return false;
  const current = sessionGuard();
  chatStopBusy.set(id);
  chatStopError.set("");
  let stopped = false;
  try {
    await readHostedAccess(c, () => c.stopChatTurn(id));
    stopped = current();
  } catch (error) {
    if (!current()) return false;
    if (error instanceof ApiError && error.kind === "not_found") {
      // It may have completed before the request arrived.
      acknowledgedStops.set(new Set([...acknowledgedStops(), id]));
      announce("This Chat turn is no longer running.");
    } else chatStopError.set(describe(error, "Could not stop Metro's reply"));
  } finally {
    if (current()) {
      if (stopped) acknowledgedStops.set(new Set([...acknowledgedStops(), id]));
      chatStopBusy.set(null);
      refreshChatEvents();
    }
  }
  if (stopped) announce("Stopped Metro's reply.");
  return stopped;
}

onSessionEnd(() => {
  spaceAccess.set(null);
  spaceAccessBusy.set(false);
  spaceAccessError.set("");
  spaceAccessUnsupported.set(false);
  spaceAccessSaved.set(false);
  chatStopBusy.set(null);
  chatStopError.set("");
  acknowledgedStops.set(new Set());
});
