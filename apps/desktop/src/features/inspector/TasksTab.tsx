import { announce, computed, effect, signal, untracked } from "nsh";
import type { JSX, ViewRef } from "nsh";
import type { BackgroundTask } from "../../api/tasks";
import { taskIsLive } from "../../api/tasks";
import type { RunnerPlatform } from "../../api/runnerPlatform";
import { apiClient, openChatThread, openExactRoom, openRun, readHostedAccess } from "../../store";
import { Action, Column, Disclosure, Label, Row, StatusSummary } from "../../ui";
import type { Tone } from "../../ui";
import { BackgroundTaskCard, InspectorBody, InspectorNote, InspectorSection, PresenceDot } from "../../ui/inspector";
import type { BackgroundTaskCardAction } from "../../ui/inspector";
import { runnerPlatformLabel } from "../runnerPlatformLabel";
import { agentById } from "../space/agents";
import { SpaceAgentAvatar } from "../space/SpaceAgentAvatar";
import { formatBytes } from "./format";
import { appInUse, targetKey } from "./state";
import { taskGroups, taskRoomId } from "./taskState";
import type { TaskTarget } from "./taskState";
import type { taskInspector } from "./taskState";
import type { TaskInspectorTarget } from "./taskNavigation";

export function taskStatus(task: BackgroundTask, accepted = false): { label: string; tone: Tone } {
  const { state, stopReason, stoppedBy } = task;
  if (accepted && taskIsLive(state) || state === "stopping") return { label: "Stopping…", tone: "neutral" };
  switch (state) {
    case "starting": return { label: "Starting…", tone: "neutral" };
    case "running": return task.runnerOffline ? { label: "Runner offline", tone: "warning" } : { label: "Running", tone: "runner" };
    case "exited": return task.signal !== null ? { label: `Ended · signal ${task.signal}`, tone: "neutral" }
      : task.exitCode === 0 ? { label: "Finished · exit 0", tone: "success" }
      : task.exitCode !== null ? { label: `Failed · exit ${task.exitCode}`, tone: "danger" }
      : { label: "Ended", tone: "neutral" };
    case "stopped": {
      if (stopReason === "runner_changed") return { label: "Stopped · runner changed", tone: "warning" };
      if (stopReason === "runner_shutdown") return { label: "Stopped · runner shut down", tone: "warning" };
      const who = stoppedBy?.kind === "person" ? stoppedBy.name
        : stoppedBy?.agent?.handle ? `@${stoppedBy.agent.handle}` : stoppedBy?.agent?.name;
      return { label: who ? `Stopped by ${who}` : "Stopped", tone: "neutral" };
    }
    case "lost": return { label: stopReason === "runner_restarted" ? "Lost · runner restarted"
      : stopReason === "runner_unreachable" ? "Lost · runner stopped responding" : "Lost · runner no longer has it", tone: "warning" };
  }
}

function runtime(task: BackgroundTask, now: number) {
  const start = Date.parse(task.startedAt ?? task.createdAt ?? "");
  const end = task.endedAt ? Date.parse(task.endedAt) : now;
  if (!Number.isFinite(start) || !Number.isFinite(end) || !task.endedAt && !taskIsLive(task.state)) return null;
  const seconds = Math.max(0, Math.floor((end - start) / 1000));
  if (seconds < 60) return `${seconds} s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  return `${Math.floor(minutes / 60)} h${minutes % 60 ? ` ${minutes % 60} min` : ""}`;
}

const titleOf = (task: BackgroundTask) => task.label || task.command.split(/\r?\n/, 1)[0] || "Background command";
const roomLabel = (task: BackgroundTask, chat = false) => chat ? task.roomName || "Chat"
  : task.roomName ? (task.thread ? `Thread: ${task.roomName}` : `# ${task.roomName}`) : "Room or thread unavailable";

export function TasksTab(props: {
  target: TaskTarget;
  store: ReturnType<typeof taskInspector>;
  /** The runner's name and host, for the header (a Space's capabilities or the Chat's runner). */
  runner?: { name: string; platform: RunnerPlatform | null } | null;
  visible: boolean;
  onLeave?: () => void;
}) {
  const { store } = props;
  const endedOpen = signal(false);
  const navigationError = signal<string | null>(null);
  const key = computed(() => targetKey(props.target));
  const chat = () => props.target.kind === "chat";
  /** Where tasks of this conversation are, in words: "Space" or "Chat". */
  const where = () => chat() ? "Chat" : "Space";
  effect(() => { key(); endedOpen.set(false); navigationError.set(null); });
  const now = signal(Date.now());
  effect(() => {
    if (!props.visible || !appInUse()) return;
    now.set(Date.now());
    const timer = setInterval(() => now.set(Date.now()), 60_000);
    return () => clearInterval(timer);
  });
  const page = store.page;
  const groups = computed(() => taskGroups(page()?.tasks ?? [], taskRoomId(props.target)));
  const status = (task: BackgroundTask) => taskStatus(task, store.stops().get(task.id)?.accepted);
  const runner = () => page()?.runner;
  const revealed = () => {
    const request = store.reveal();
    return props.visible && request?.state === "found" ? request.target : null;
  };
  let openedFor: TaskInspectorTarget | null = null;
  effect(() => {
    const target = revealed();
    if (!target || openedFor === target) return;
    const row = page()?.tasks.find(task => task.id === target.taskId && task.roomId === target.roomId);
    if (!row) return;
    openedFor = target;
    if (!taskIsLive(row.state)) endedOpen.set(true);
  });

  // A card can move to another group (and remount) on completion, so compare
  // statuses by id for the entire visible list rather than inside each card.
  let previous = new Map<string, string>();
  let previousKey: string | null = null;
  effect(() => {
    const k = key();
    if (previousKey !== k || !props.visible || !appInUse()) previous = new Map();
    previousKey = k;
    if (!props.visible || !appInUse()) return;
    const next = new Map<string, string>();
    for (const task of page()?.tasks ?? []) {
      const label = status(task).label;
      next.set(task.id, label);
      if (previous.has(task.id) && previous.get(task.id) !== label) untracked(() => announce(`${titleOf(task)}: ${label}`));
    }
    previous = next;
  });

  const navigate = async (task: BackgroundTask, runLink: boolean) => {
    const target = props.target;
    const c = apiClient(), current = store.actionGuard();
    if (!c || !current()) return;
    if (target.kind === "chat") {
      // Another conversation of your own Chat: the main Chat or one of its threads.
      if (!current()) return;
      openChatThread(task.roomId === "main" ? null : task.roomId);
      props.onLeave?.();
      return;
    }
    const sid = target.spaceId;
    navigationError.set(null);
    try {
      if (runLink && task.runId) {
        const run = await readHostedAccess(c, () => c.getRun(task.runId!));
        if (!current()) return;
        if (run.spaceId !== sid || run.roomId !== task.roomId) throw new Error("That run belongs to another conversation.");
        const onLeave = props.onLeave;
        if (await openRun(run, () => !!current())) onLeave?.();
        return;
      }
      if (await readHostedAccess(c, () => openExactRoom(sid, task.roomId, () => !!current()))) {
        props.onLeave?.();
        return;
      }
      if (current()) navigationError.set("That room or thread is no longer available.");
    } catch {
      if (current()) navigationError.set(runLink ? "That run is no longer available." : "Couldn't open that room or thread.");
    }
  };

  const card = (task: () => BackgroundTask, elsewhere = false) => {
    const id = () => task().id;
    const title = () => titleOf(task());
    const stop = () => store.stops().get(id());
    const stopping = () => task().state === "stopping" || !!stop()?.pending || !!stop()?.accepted;
    const starter = () => chat() ? "" : task().startedBy
      ? `started by ${task().startedBy!.name}${task().startedBy!.member ? "" : " (left the Space)"}` : "starter unknown";
    const avatar = () => {
      const a = task().agent, target = props.target;
      if (target.kind === "chat") return null;
      return agentById(target.spaceId, a?.id) ?? (a?.name ? { id: a.id, name: a.name, color: "slate" } : null);
    };
    const time = () => runtime(task(), now());
    const cardLabel = () => ["Background task " + title(), status(task()).label, time(), starter()].filter(Boolean).join(", ");
    const focus = () => {
      const request = revealed();
      return request && request.taskId === id() && request.roomId === task().roomId ? request : null;
    };
    const tail = () => {
      const full = task().tail || "Output not available.";
      const last = full.replace(/\r?\n$/, "").split(/\r?\n/).slice(-6).join("\n");
      return {
        text: last, fullText: full.replace(/\r?\n$/, "") === last ? undefined : full,
        folded: !taskIsLive(task().state), total: `Output ${formatBytes(task().outputBytes)} in total`,
      };
    };
    const actions = (): BackgroundTaskCardAction[] => {
      const out: BackgroundTaskCardAction[] = [];
      if (taskIsLive(task().state)) out.push({
        id: "stop", kind: "stop", label: "Stop", busyLabel: "Stopping…",
        accessibilityLabel: `Stop background task ${title()}`, busy: stopping(),
        disabled: !appInUse() || !!stop()?.reconciling, onPress: () => void store.stop(id()),
      });
      if (elsewhere) out.push({
        id: "open", kind: "open", label: "Open", accessibilityLabel: `Open ${roomLabel(task(), chat())}`,
        onPress: () => void navigate(task(), false),
      });
      if (task().runId && !chat()) out.push({
        id: "run", kind: "run", label: "Show run", onPress: () => void navigate(task(), true),
      });
      return out;
    };
    return (
      <Column gap={1}>
        <TaskFocusRegion target={focus()} claim={store.claimTaskFocus} label={cardLabel()}>
          <BackgroundTaskCard testID={`task:${id()}`} title={title()} command={task().command} status={status(task())}
            accessibilityLabel={cardLabel()}
            meta={[task().agent?.handle ? `@${task().agent!.handle}` : task().agent?.name ?? "", starter(),
              elsewhere ? roomLabel(task(), chat()) : "", time(), formatBytes(task().outputBytes)].filter((v): v is string => !!v)}
            metaLeading={<If when={avatar()}>{a => <SpaceAgentAvatar spaceId={props.target.kind === "room" ? props.target.spaceId : ""} agent={a()} size="xs" />}</If>}
            tail={tail()} actions={actions()} />
        </TaskFocusRegion>
        <If when={stop()?.problem}>
          {p => (
            <Row align="center" wrap gap={2} testID={`task-stop-error:${id()}`}>
              <Label color="danger" variant="caption">{p().offline ? "Metro didn’t answer the stop request." : "Couldn’t stop this task."}</Label>
              <Action compact label="Try again" disabled={!appInUse()} testID={`task-stop-retry:${id()}`} onPress={() => void store.stop(id())} />
            </Row>
          )}
        </If>
      </Column>
    );
  };

  return (
    <Column grow testID="inspector-tasks">
      <If when={runner()}>
        {r => (
          <Column padX={3} padY={2} gap={1} testID="tasks-runner">
            <Row align="center" wrap gap={2}>
              <PresenceDot tone={r().online ? "success" : "neutral"} />
              <Label variant="strong">{props.runner?.name ?? "Runner"}</Label>
              <Label variant="caption" color="muted">{r().online ? "Online" : "Offline"}</Label>
            </Row>
            <If when={props.runner}>
              {host => <Label variant="caption" color="muted">
                {runnerPlatformLabel(host().platform)}{host().platform?.sandbox === "docker" ? " · tasks have network access" : ""}
              </Label>}
            </If>
          </Column>
        )}
      </If>
      <InspectorBody testID="tasks-list">
        <If when={store.problem()}>
          {p => (
            <InspectorNote testID="tasks-error" title="Couldn’t load background tasks" tone="danger"
              text={p().status === 403 || p().status === 404 ? `Background tasks aren’t available in this ${where()}.` : p().message}>
              <Action compact label="Try again" disabled={store.busy() || !appInUse()} onPress={store.refresh} />
            </InspectorNote>
          )}
        </If>
        <If when={navigationError()}>{text => <Label variant="caption" color="danger">{text()}</Label>}</If>
        <If when={store.reveal()?.state === "searching" && !store.problem()}>
          <InspectorNote title="Looking for that task…" testID="tasks-seeking" />
        </If>
        <If when={store.reveal()?.state === "missing"}>
          <InspectorNote title="That task isn’t in the list." text="It may no longer be retained." testID="tasks-target-missing" />
        </If>
        <If when={!page() && !store.problem() && !store.reveal()}><InspectorNote title="Loading background tasks…" /></If>
        <If when={page()}>
          <If when={!runner()}><InspectorNote title={chat() ? "Your Chat has no runner." : "This Space has no runner."} /></If>
          <If when={runner()?.tasks === "unsupported"}>
            <InspectorNote title={chat() ? "Your Chat's runner can't run background tasks." : "This Space's runner can't run background tasks."} text="It needs Metro 0.7.4 or later." />
          </If>
          <If when={runner()?.tasks === "unknown"}><InspectorNote title={chat() ? "Checking what your Chat's runner supports…" : "Checking what this Space's runner supports…"} /></If>
          <If when={runner()?.tasks === "supported" && !page()?.tasks.length && !page()?.nextCursor}>
            <InspectorNote title="No background tasks." text="Agents can start commands that keep running, like dev servers, builds or test watchers." />
          </If>
          <If when={groups().here.length || groups().elsewhere.length || page()?.counts.running}>
            <InspectorSection title="Running here" testID="tasks-here">
              <Each of={groups().here} key={t => t.id}>{t => card(t)}</Each>
              <If when={!groups().here.length}>
                <Label variant="caption" color="muted">{page()?.counts.runningHere ? "More tasks are on later pages." : "No running tasks here."}</Label>
              </If>
            </InspectorSection>
            <InspectorSection title={chat() ? "Running elsewhere in your Chat" : "Running elsewhere in this Space"} testID="tasks-elsewhere">
              <Each of={groups().elsewhere} key={t => t.id}>{t => card(t, true)}</Each>
              <If when={!groups().elsewhere.length}>
                <Label variant="caption" color="muted">{(page()?.counts.running ?? 0) > (page()?.counts.runningHere ?? 0)
                  ? "More tasks are on later pages." : "No running tasks elsewhere."}</Label>
              </If>
            </InspectorSection>
          </If>
          <If when={groups().ended.length}>
            <Disclosure title={`Ended (${groups().ended.length}${page()?.nextCursor ? "+" : ""})`}
              testID="tasks-ended" open={endedOpen()} onToggle={endedOpen.set}>
              <Each of={groups().ended} key={t => t.id}>{t => card(t)}</Each>
            </Disclosure>
          </If>
          <If when={page()?.nextCursor}>
            <Action compact label="Load more" testID="tasks-more" disabled={store.busy() || !appInUse()} onPress={store.loadMore} />
          </If>
        </If>
      </InspectorBody>
    </Column>
  );
}

/** A transcript link makes just the matching card a reveal/focus destination. */
function TaskFocusRegion(props: { target: TaskInspectorTarget | null; claim: (target: TaskInspectorTarget) => boolean; label: string; children?: JSX.Element }) {
  const node = signal<ViewRef | null>(null);
  const reached = signal<TaskInspectorTarget | null>(null);
  effect(() => {
    const target = props.target, view = node();
    if (!target || !view || untracked(reached) === target || !appInUse()) return;
    let active = true;
    void view.measure().then(layout => {
      if (!active || !layout || props.target !== target || !props.claim(target)) return;
      view.reveal({ vertical: "center", animated: false });
      view.focus();
      reached.set(target);
    });
    return () => { active = false; };
  });
  return (
    <StatusSummary viewRef={node.set} focusable={!!props.target} accessibilityLabel={props.target ? props.label : undefined}
      testID={props.target && reached() === props.target ? `task-focus:${props.target.taskId}` : undefined}>
      {props.children}
    </StatusSummary>
  );
}
