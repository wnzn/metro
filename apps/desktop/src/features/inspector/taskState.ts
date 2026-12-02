import { announce, batch, cleanup, computed, effect, signal, untracked } from "nsh";
import { ApiError } from "../../api/client";
import { isBackgroundTaskId, taskIsLive } from "../../api/tasks";
import type { BackgroundTask, TaskPage } from "../../api/tasks";
import { CHAT_SCOPE } from "../../api/chatRunner";
import { apiClient, isAborted, readHostedAccess, sessionGuard, spaceGone } from "../../store";
import { appInUse, problemOf, targetKey } from "./state";
import type { InspectorTarget, Problem } from "./state";
import type { TaskInspectorTarget } from "./taskNavigation";

/** A Space room or thread, or the personal Chat (the main Chat or one of its threads). */
export type TaskTarget = Extract<InspectorTarget, { kind: "room" | "chat" }>;
type Room = TaskTarget;
/** The id the server lists a conversation's tasks under: the room, a Chat thread, or `main`. */
export const taskRoomId = (t: TaskTarget) => t.kind === "room" ? t.roomId : t.thread ?? "main";
/** The Space, or the Chat's own scope (a Space id never holds a colon). */
export const taskScopeId = (t: TaskTarget) => t.kind === "room" ? t.spaceId : CHAT_SCOPE;
type Mode = "tab" | "strip";
type Scope = { key: string; room: Room; valid: () => boolean; access: number; needsRecheck: boolean };
type Stop = { pending: boolean; accepted?: boolean; reconciling?: boolean; problem?: Problem };
type Reveal = { target: TaskInspectorTarget; state: "searching" | "found" | "missing" };

/** Group by the task's own room and state, not by where it fell in a server page. */
export function taskGroups(tasks: readonly BackgroundTask[], roomId: string) {
  const here: BackgroundTask[] = [], elsewhere: BackgroundTask[] = [], ended: BackgroundTask[] = [];
  for (const task of tasks) {
    (taskIsLive(task.state) ? task.roomId === roomId ? here : elsewhere : ended).push(task);
  }
  const latest = (field: "createdAt" | "endedAt") => (a: BackgroundTask, b: BackgroundTask) =>
    (Date.parse(b[field] ?? "") || 0) - (Date.parse(a[field] ?? "") || 0) || a.id.localeCompare(b.id);
  here.sort(latest("createdAt"));
  elsewhere.sort(latest("createdAt"));
  ended.sort(latest("endedAt"));
  return { here, elsewhere, ended };
}

const accessDenied = (p: Problem) => p.status === 401 || p.status === 403 || p.status === 404;
const recheck = (sid: string) => void spaceGone(sid, "You no longer have access to this Space.");

export function taskInspector(opts: {
  room: () => Room | null;
  mode: () => Mode | null;
  events: () => readonly { id: number; kind: string }[];
  runsEnded: () => number;
}) {
  const key = computed(() => targetKey(opts.room()));
  const scope = signal<Scope | null>(null);
  const current = () => {
    const s = scope();
    return s && s.key === key() && s.valid() ? s : null;
  };
  const mode = computed(opts.mode);
  const page = signal<TaskPage | null>(null);
  const count = signal<TaskPage["counts"] | null>(null);
  const problem = signal<Problem | null>(null);
  const busy = signal(false);
  const stops = signal<ReadonlyMap<string, Stop>>(new Map());
  const reveal = signal<Reveal | null>(null);
  let loadedPages = 0;
  let reading: AbortController | null = null;
  let pending: ReturnType<typeof setTimeout> | undefined;
  let lastReadAt = 0;
  let needsRead = true;
  let checkedDenial = false;
  let focused: TaskInspectorTarget | null = null;

  function cancelRead() {
    reading?.abort();
    reading = null;
    busy.set(false);
    clearTimeout(pending);
    pending = undefined;
  }

  effect(() => {
    const k = key();
    const room = untracked(opts.room);
    untracked(() => {
      cancelRead();
      loadedPages = 0;
      page.set(null);
      count.set(null);
      problem.set(null);
      checkedDenial = false;
      stops.set(new Map());
      reveal.set(null);
      focused = null;
      scope.set(k && room ? { key: k, room, valid: sessionGuard(room.kind === "room" ? room.spaceId : undefined), access: 0, needsRecheck: false } : null);
    });
  });

  const canRead = () => untracked(() => appInUse() && mode());
  const same = (s: Scope, access: number) => untracked(current) === s && s.access === access;
  function recheckAccess(s: Scope) {
    // Your own Chat has no Space whose membership could have ended.
    if (s.room.kind === "chat") return;
    s.needsRecheck = !untracked(appInUse);
    if (!s.needsRecheck) recheck(s.room.spaceId);
  }
  effect(() => {
    const s = current();
    if (appInUse() && s?.needsRecheck) untracked(() => recheckAccess(s));
  });
  function deny(s: Scope, status: number | null, checkAccess = true) {
    s.access++;
    cancelRead();
    page.set(null);
    count.set(null);
    stops.set(new Map());
    reveal.set(null);
    focused = null;
    loadedPages = 0;
    if (checkAccess && (untracked(problem)?.status !== status || !checkedDenial)) recheckAccess(s);
    checkedDenial = checkAccess;
  }

  async function read(more = false) {
    const s = untracked(current), showing = canRead(), c = apiClient();
    if (!s || !showing || !c || reading) return;
    const prev = untracked(page);
    if (more && (showing !== "tab" || !prev?.nextCursor)) return;
    const requested = showing === "tab" ? untracked(reveal) : null;
    const seek = requested?.state === "searching" ? requested : null;
    const reconciling = [...untracked(stops).values()].some(stop => stop.reconciling);
    // A failed seek or stop reconciliation leaves the old pages on screen.
    // A later page cannot reverify those rows or resolve either operation.
    const append = more && !seek && !reconciling;
    const mine = new AbortController();
    const access = s.access;
    reading = mine;
    lastReadAt = Date.now();
    needsRead = false;
    busy.set(true);
    const valid = () => reading === mine && same(s, access) && canRead() === showing;
    const cursors = new Set<string>();
    const rows = new Map<string, BackgroundTask>();
    if (append) for (const row of prev!.tasks) rows.set(row.id, row);
    let cursor = append ? prev!.nextCursor! : undefined;
    let data: TaskPage;
    // Rebuild only the already-open depth, with fresh cursors. Never keep an
    // old later page (it could contain pruned, changed or newly unreadable rows).
    const depth = append || showing === "strip" ? 1 : Math.max(loadedPages, 1) + (more ? 1 : 0);
    let pages = 0;
    const found = () => seek && rows.get(seek.target.taskId)?.roomId === seek.target.roomId;
    try {
      do {
        if (cursor) cursors.add(cursor);
        const options = showing === "strip" ? { state: "running" as const, limit: 1 } : { state: "all" as const, cursor };
        data = await readHostedAccess(c, () => s.room.kind === "chat"
          ? c.listChatTasks(taskRoomId(s.room), mine.signal, options)
          : c.listTasks(s.room.spaceId, s.room.roomId, mine.signal, options));
        if (!valid()) return;
        pages++;
        if (showing === "tab") for (const row of data.tasks) rows.set(row.id, row);
        cursor = data.nextCursor ?? undefined;
        if (cursor && cursors.has(cursor)) throw new Error("Metro repeated a task page cursor.");
      } while (cursor && (pages < depth || seek && !found()));
      batch(() => {
        if (showing === "tab") {
          const next = new Map(untracked(stops));
          for (const [id, stop] of next) {
            const row = rows.get(id);
            if (!stop.pending && (stop.reconciling || !row || row.state === "stopping" || !taskIsLive(row.state))) next.delete(id);
          }
          stops.set(next);
          loadedPages = append ? loadedPages + pages : pages;
          page.set({ ...data, tasks: [...rows.values()], nextCursor: cursor ?? null });
          if (seek && untracked(reveal) === seek) reveal.set({ target: seek.target, state: found() ? "found" : "missing" });
        }
        count.set(data.runner?.tasks === "supported" ? data.counts : null);
        checkedDenial = false;
        problem.set(null);
      });
    } catch (error) {
      if (!valid() || isAborted(error)) return;
      const p = problemOf(error);
      if (accessDenied(p)) deny(s, p.status, !(error instanceof ApiError && error.details === "task_route_missing"));
      problem.set(p);
    } finally {
      if (reading === mine) { reading = null; busy.set(false); }
    }
  }

  // The strip has no interval. Returning to the app or reopening a tab starts
  // a fresh read only when due. Hiding it aborts any list read/cursor walk.
  let visibleGeneration = 0;
  let previous: { scope: Scope | null; mode: Mode | null } | undefined;
  effect(() => {
    const s = current(), showing = mode(), active = appInUse();
    if (previous?.scope !== s || previous?.mode !== showing) needsRead = true;
    if (previous?.mode === "tab" && showing !== "tab") reveal.set(null);
    previous = { scope: s, mode: showing };
    if (!s || !showing || !active) return;
    if (needsRead || Date.now() - lastReadAt >= 30_000) untracked(() => void read());
    const timer = showing === "tab" ? setInterval(() => void read(), 3_000) : undefined;
    return () => {
      visibleGeneration++;
      clearInterval(timer);
      if (reading || pending !== undefined) needsRead = true;
      cancelRead();
    };
  });
  let observed: { s: Scope | null; showing: Mode | null; marker: unknown; ends: number } | undefined;
  effect(() => {
    const s = current(), showing = mode(), events = opts.events(), ends = opts.runsEnded();
    const marker = showing === "strip" ? events : events.filter(e => e.kind === "task_ended" || e.kind === "tool_result").at(-1)?.id;
    const before = observed;
    observed = { s, showing, marker, ends };
    if (!s || !showing || !before || before.s !== s || before.showing !== showing) return;
    if (marker === before.marker && (showing !== "strip" || ends === before.ends)) return;
    if (!canRead()) { needsRead = true; return; }
    if (pending !== undefined) return;
    pending = setTimeout(() => {
      pending = undefined;
      void read();
    }, showing === "tab" || ends !== before.ends ? 1_200 : 5_000);
  });
  cleanup(() => { cancelRead(); scope.set(null); });

  function setStop(id: string, stop: Stop | null) {
    const next = new Map(untracked(stops));
    if (stop) next.set(id, stop);
    else next.delete(id);
    stops.set(next);
  }

  async function stop(id: string) {
    const s = untracked(current), c = apiClient();
    const row = untracked(page)?.tasks.find(t => t.id === id);
    const before = untracked(stops).get(id);
    if (!s || !c || canRead() !== "tab" || !row || !taskIsLive(row.state) ||
      row.state === "stopping" || before?.pending || before?.accepted || before?.reconciling) return;
    const access = s.access;
    setStop(id, { pending: true });
    try {
      await readHostedAccess(c, () => s.room.kind === "chat" ? c.stopChatTask(id) : c.stopTask(s.room.spaceId, id));
      if (!same(s, access)) return;
      setStop(id, { pending: false, accepted: true });
    } catch (error) {
      if (!same(s, access)) return;
      const p = problemOf(error);
      if (p.status === 409) {
        setStop(id, { pending: false, reconciling: true });
      } else if (p.status === 404) {
        // The same 404 is used for an absent task and lost membership.
        // Nothing from this snapshot can stay visible until a fresh list.
        deny(s, p.status);
        if (canRead() === "tab") announce("That task is gone.");
      } else if (accessDenied(p)) {
        deny(s, p.status);
        problem.set(p);
        needsRead = true;
        return;
      } else {
        setStop(id, { pending: false, problem: p });
        return;
      }
    }
    // A pre-stop list response can't replace the acknowledgement or restore
    // a gone card. If hidden now, the next open will do this read instead.
    cancelRead();
    needsRead = true;
    void read();
  }

  return {
    page: () => current() ? page() : null,
    count: () => current() ? count() : null,
    problem: () => current() ? problem() : null,
    stops: () => current() ? stops() : new Map<string, Stop>(),
    busy, stop,
    refresh: () => void read(),
    loadMore: () => void read(true),
    reveal: () => current() && mode() === "tab" ? reveal() : null,
    requestReveal: (target: TaskInspectorTarget) => {
      const s = untracked(current);
      if (!s || target.spaceId !== taskScopeId(s.room) || target.roomId !== taskRoomId(s.room) || !isBackgroundTaskId(target.taskId)) return false;
      reveal.set({ target: { ...target }, state: "searching" });
      if (canRead() === "tab") {
        cancelRead();
        void read();
      }
      return true;
    },
    /** One focus per request, even if the card later mounts in another group. */
    claimTaskFocus: (target: TaskInspectorTarget) => {
      const request = untracked(reveal);
      if (!untracked(current) || canRead() !== "tab" || request?.state !== "found" || request.target !== target || focused === target) return false;
      focused = target;
      return true;
    },
    /** For task links, a late lookup may not take the user out of a newer view. */
    actionGuard: () => {
      const s = untracked(current);
      const access = s?.access;
      const generation = visibleGeneration;
      return () => s && access !== undefined && same(s, access) && canRead() === "tab" && generation === visibleGeneration;
    },
  };
}
