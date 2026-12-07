// The inspector's Runs tab (it replaced the Chat's Agent runs panel): run
// cards with Open, Follow up, Stop and Retry, and in the Chat the task form
// for a Space's agent. The task form stays folded behind "New task" until
// the user opens it (or presses Follow up), and it scrolls with the runs, so
// it never covers them. In a Space the tab lists that Space's runs, this
// room's first; tasks there are just messages, so it has no task form.

import { announce, cleanup, computed, effect, signal } from "nsh";
import type { ViewRef } from "nsh";
import {
  activeEvents,
  canRetryRun,
  dispatchDraft,
  dispatchError,
  dispatching,
  dispatchNotice,
  dispatchRoomCheck,
  dispatchTarget,
  followUp,
  isActiveRun,
  me,
  openRun,
  place,
  retryRun,
  roomsOf,
  runBusy,
  runRetryBusy,
  runs,
  runScope,
  runsError,
  runsLoaded,
  sendDispatch,
  setDispatchDraft,
  setDispatchRoom,
  setDispatchSpace,
  spaces,
  stopRun,
} from "../../store";
import type { RoomEvent, Run } from "../../store";
import { Action, ActionBar, Badge, Chip, Column, Field, Icon, Label, Modal, Row, Spacer, Surface } from "../../ui";
import { InspectorBody, InspectorSection } from "../../ui/inspector";
import { runStatusLabel, runTitle, runTone } from "../activity/runs";
import { roomTree } from "../Sidebar";
import { nameOf } from "../profile/profileState";
import { formatTokens } from "./format";
import { inspectorTarget } from "./state";
import type { InspectorTarget } from "./state";

/** The task form is open (folded behind "New task" otherwise). Kept while the inspector closes. */
const dispatchOpen = signal(false);

/** The runs a Space's inspector lists: that Space's, this room's first. */
export function spaceRuns(spaceId: string, roomId: string) {
  const all = runs().filter(r => r.spaceId === spaceId);
  return { here: all.filter(r => r.roomId === roomId), elsewhere: all.filter(r => r.roomId !== roomId) };
}

const ENDED = new Set(["completed", "failed", "cancelled", "interrupted"]);

/** Agent turns started in these events that haven't ended (by their activity lifecycle). */
export function activeTurns(events: readonly RoomEvent[]): number {
  const open = new Set<string>();
  for (const e of events) {
    const a = e.activity;
    if (e.kind !== "activity" || !a || a.source !== "agent") continue;
    if (a.phase === "started") open.add(a.id);
    else if (a.phase && ENDED.has(a.phase)) open.delete(a.id);
  }
  return open.size;
}

/** A room's active runs as `/v1/runs` last said (the inspector reads it for the room it describes). */
export const roomRunCount = signal<{ key: string; count: number } | null>(null);

/**
 * Active runs the strip and the toggle count: in the Chat, every Space's
 * (the Chat reads the runs list); in a room, this conversation's: the
 * larger of what its loaded activity shows (quick) and what the room's runs
 * list last said (which also counts a run started before the loaded events).
 */
export function activeRunCount(target: InspectorTarget | null) {
  if (target?.kind !== "room") return runs().filter(isActiveRun).length;
  const listed = roomRunCount();
  const key = `${target.spaceId}:${target.roomId}`;
  return Math.max(activeTurns(activeEvents()), listed?.key === key ? listed.count : 0);
}

/** The count for the conversation the inspector describes, worked out once for the toggle, strip and tab. */
export const activeRuns = computed(() => activeRunCount(inspectorTarget()));

/** The runs list and, in the Chat, the task form. `onLeave`: opening a run leaves this view (close a sheet first). */
export function RunsTab(props: { target: InspectorTarget; visible: boolean; onLeave?: () => void }) {
  const chat = () => props.target.kind === "chat";
  const retried = signal(false);
  type Move = NonNullable<ReturnType<typeof followUp>>;
  const choice = signal<{ run: Run; decision: Move; opener?: ViewRef } | null>(null);
  const resolving = signal<Move | null>(null);
  const moving = signal<Move | null>(null);
  const cancelMove = () => { choice.set(null); resolving.set(null); moving.set(null); };
  const visibleForm = () => props.visible && place() === "chat" && dispatchOpen();
  const activeChoice = () => {
    const item = choice();
    return visibleForm() && item?.decision.current() && runDestination(item.run) ? item : null;
  };
  const verification = () => moving()?.moveCurrent() ? "Checking the new destination…"
    : resolving()?.current() ? "Looking up the room or thread…"
    : dispatchRoomCheck() === "checking" ? "Checking the selected destination…" : null;
  effect(() => { if (!props.visible || place() !== "chat") cancelMove(); });
  cleanup(cancelMove);
  const follow = async (run: Run, opener?: ViewRef) => {
    cancelMove();
    dispatchOpen.set(true);
    const decision = followUp(run);
    if (!decision) return;
    if (!runDestination(run)) {
      resolving.set(decision);
      const stillHere = () => resolving() === decision && visibleForm();
      try {
        if (!await decision.lookup(stillHere) || !stillHere()) return;
      } finally {
        if (resolving() === decision) resolving.set(null);
      }
    }
    if (visibleForm() && decision.current() && runDestination(run)) choice.set({ run, decision, opener });
  };
  const closeChoice = () => {
    const opener = choice()?.opener;
    choice.set(null);
    if (opener) void opener.measure().then(layout => {
      if (layout && props.visible && !choice()) opener.focus();
    });
  };
  const move = async (decision: Move) => {
    if (activeChoice()?.decision !== decision) return;
    closeChoice();
    moving.set(decision);
    try {
      await decision.move(() => moving() === decision && visibleForm());
    } finally {
      if (moving() === decision) moving.set(null);
    }
  };
  const retry = async (next: Run) => {
    retried.set(false);
    if (await retryRun(next)) {
      retried.set(true);
      announce("Retried as a new run");
    }
  };
  const card = (run: () => Run) => <RunCard run={run} chat={chat()} onFollow={(next, opener) => void follow(next, opener)} onLeave={props.onLeave} onRetry={next => void retry(next)} />;
  const room = () => props.target.kind === "room" ? props.target : null;
  const lists = () => { const r = room(); return r ? spaceRuns(r.spaceId, r.roomId) : null; };
  const spaceName = () => spaces().find(s => s.id === room()?.spaceId)?.name ?? "this Space";
  return (
    <Column grow>
      <Column padX={3} padY={2} gap={1}>
        <Row align="center" gap={2}>
          <Column grow>
            <Label variant="caption" color="muted">
              {chat() ? "Active and recent, in Spaces you belong to." : `Active and recent in ${spaceName()}.`}
            </Label>
          </Column>
          <If when={chat() && !dispatchOpen()}>
            <Action compact testID="dispatch-new" icon="plus" label="New task" accessibilityLabel="New task for a Space's agent" onPress={() => dispatchOpen.set(true)} />
          </If>
        </Row>
      </Column>
      <InspectorBody testID="runs-list">
        <If when={chat() && dispatchOpen()}>
          <Dispatch verification={verification()} onEdit={cancelMove} onClose={() => {
            cancelMove();
            dispatchOpen.set(false);
          }} />
        </If>
        <If when={runsError()}>
          {(message) => <Label variant="caption" color="danger" testID="runs-error">{message()}</Label>}
        </If>
        <If when={retried()}><Label variant="caption" color="muted">Retried as a new run</Label></If>
        <If when={lists()} else={
          <Column gap={2}>
            <Each of={runs()} key={(run) => run.id}>{card}</Each>
            <If when={runsLoaded() && runs().length === 0 && !runsError()}>
              <RunsEmpty />
            </If>
          </Column>
        }>
          {l => (
            <Column gap={4}>
              <InspectorSection title="This conversation" testID="runs-here">
                <Each of={l().here} key={(run) => run.id}>{card}</Each>
                <If when={runsLoaded() && l().here.length === 0}>
                  <Label variant="caption" color="muted" testID="runs-here-empty">No runs here yet. Ask an agent in this conversation to start one.</Label>
                </If>
              </InspectorSection>
              <If when={l().elsewhere.length > 0}>
                <InspectorSection title={`Elsewhere in ${spaceName()}`} testID="runs-elsewhere">
                  <Each of={l().elsewhere} key={(run) => run.id}>{card}</Each>
                </InspectorSection>
              </If>
            </Column>
          )}
        </If>
      </InspectorBody>
      <If when={activeChoice()}>
        {item => (
          <Modal open size="compact" title="Move task draft" testID="dispatch-move-confirm" onClose={closeChoice}>
            <Column pad={4} gap={3}>
              <Label heading variant="title">Move this draft?</Label>
              <Label>{`Follow up in ${runDestination(item().run)} instead? Your draft text stays the same. Nothing is sent.`}</Label>
              <Label variant="caption" color="muted">{dispatchRecipient()}</Label>
              <ActionBar>
                <Action label="Keep draft" testID="dispatch-keep-draft" onPress={closeChoice}
                  viewRef={node => {
                    const active = choice();
                    void node.measure().then(layout => {
                      if (layout && active && choice() === active && props.visible && active.decision.current()) node.focus();
                    });
                  }} />
                <Action label="Move draft" testID="dispatch-move-draft" variant="primary" disabled={dispatching()} onPress={() => void move(item().decision)} />
              </ActionBar>
            </Column>
          </Modal>
        )}
      </If>
    </Column>
  );
}

/** Task drafts the empty runs list suggests. Nothing names a Space or room: the user picks those. */
export const TASK_SUGGESTIONS: readonly { label: string; draft: string }[] = [
  { label: "Summarize a room", draft: "Summarize what happened in this room recently." },
  { label: "List open work", draft: "List the open tasks here and anything that's blocked." },
];

/**
 * No runs yet: what this list is for, and two task drafts. A suggestion opens
 * the task form and fills its draft only when the draft is empty. It never
 * chooses a Space or room, never touches the Chat's message box, and never
 * sends. Without a Space there is nowhere to send a task, so the suggestions
 * are disabled and say why.
 */
function RunsEmpty() {
  const noSpace = () => spaces().length === 0;
  const suggest = (text: string) => {
    if (noSpace()) return;
    dispatchOpen.set(true);
    if (dispatchDraft().trim() === "") setDispatchDraft(text);
  };
  return (
    <Column gap={2} padY={3} align="center" testID="runs-empty">
      <Icon name="runner" color="muted" size={20} />
      <Label variant="caption" color="muted" testID="runs-empty-text">
        {noSpace()
          ? "No runs yet. Join or create a Space to send its agent a task."
          : "No runs yet. Tasks you send to a Space's agent show up here."}
      </Label>
      <Row gap={2} wrap justify="center">
        <Each of={[...TASK_SUGGESTIONS]} key={(s) => s.label}>
          {(s) => (
            <Action
              compact
              variant="secondary"
              icon="plus"
              testID={`runs-suggestion:${TASK_SUGGESTIONS.indexOf(s())}`}
              label={s().label}
              disabled={noSpace()}
              accessibilityLabel={
                noSpace()
                  ? `${s().label}: unavailable, you're not in any Space yet`
                  : dispatchDraft().trim() !== ""
                    ? `${s().label}: open the task form (your draft is kept)`
                    : `${s().label}: open the task form with this draft`
              }
              onPress={() => suggest(s().draft)}
            />
          )}
        </Each>
      </Row>
    </Column>
  );
}

function runDestination(run: Run) {
  const { space, room } = runScope(run);
  return space && room ? `${space} › #${room}` : undefined;
}

/** A run's token counters, as its card says them; null when none were recorded. */
export function runUsageText(run: Run): string | null {
  const u = run.usage;
  if (!u) return null;
  const calls = `${u.modelCalls} model ${u.modelCalls === 1 ? "call" : "calls"}`;
  return u.totalTokens === null ? `${calls} · tokens not reported` : `${formatTokens(u.totalTokens)} tokens · ${calls}`;
}

function RunCard(props: { run: () => Run; chat: boolean; onFollow: (run: Run, opener?: ViewRef) => void; onRetry: (run: Run) => void; /** Opening the run leaves this view: close a sheet first. */ onLeave?: () => void }) {
  const run = () => props.run();
  const scope = () => runScope(run());
  const destination = () => runDestination(run());
  const lookupScope = () => scope().space ? ` in ${scope().space}` : "";
  let followButton: ViewRef | undefined;
  return (
    <Surface variant="card" pad={3} gap={2} testID={`run:${run().id}`}>
      <Row align="center" gap={2}>
        <Badge tone={runTone(run().status)} label={runStatusLabel(run().status)} />
        <Column grow>
          <Label variant="caption" color="muted" lines={1}>
            {destination() ?? (scope().space ? `${scope().space} › Room or thread not loaded` : "Destination unavailable")}
          </Label>
        </Column>
      </Row>
      <Label variant="body" lines={2} testID={`run-title:${run().id}`}>
        {runTitle(run().task)}
      </Label>
      <Label variant="caption" color="muted">
        {`Started by ${run().actor === me() ? "you" : nameOf(run().actor)}`}
      </Label>
      <If when={runUsageText(run())}>
        {text => <Label variant="meta" testID={`run-usage:${run().id}`}>{text()}</Label>}
      </If>
      <Row gap={2} align="center" wrap>
        <Action
          compact
          testID={`run-open:${run().id}`}
          label="Open"
          accessibilityLabel={destination() ? `Open ${destination()}` : `Open run destination${lookupScope()}`}
          onPress={() => {
            props.onLeave?.();
            void openRun(run());
          }}
        />
        <If when={props.chat}>
          <Action
            compact
            testID={`run-follow:${run().id}`}
            label="Follow up"
            accessibilityLabel={destination() ? `Follow up in ${destination()}` : `Look up the follow-up destination${lookupScope()}`}
            viewRef={node => { followButton = node; }}
            onPress={() => props.onFollow(run(), followButton)}
          />
        </If>
        <Spacer />
        <If when={isActiveRun(run())}>
          <Action
            compact
            testID={`run-stop:${run().id}`}
            label="Stop"
            busyLabel="Stopping…"
            busy={runBusy() === run().id}
            variant="destructive"
            accessibilityLabel="Stop this run"
            onPress={() => void stopRun(run())}
          />
        </If>
        <If when={canRetryRun(run())}>
          <Action compact testID={`run-retry:${run().id}`} label="Retry" accessibilityLabel="Retry this run"
            busyLabel="Retrying…" busy={runRetryBusy() === run().id}
            disabled={!!runRetryBusy() && runRetryBusy() !== run().id}
            onPress={() => props.onRetry(run())} />
        </If>
      </Row>
    </Surface>
  );
}

const dispatchSpace = () => spaces().find(s => s.id === dispatchTarget()?.spaceId);
const dispatchRoom = () => roomsOf(dispatchTarget()?.spaceId ?? "").find(r => r.id === dispatchTarget()?.roomId);
function dispatchRecipient() {
  const space = dispatchSpace(), room = dispatchRoom();
  return space && room ? `To: agent in ${space.name} › #${room.name}` : "Choose a Space and a room.";
}

function Dispatch(props: { verification: string | null; onEdit: () => void; onClose: () => void }) {
  const target = () => dispatchTarget();
  const ready = () => !!dispatchSpace() && !!dispatchRoom() && dispatchDraft().trim().length > 0 &&
    !dispatching() && !dispatchRoomCheck() && !props.verification;
  return (
    <Surface variant="card" pad={3} gap={2} testID="dispatch">
      <Row align="center" gap={2}>
        <Column grow>
          <Label variant="strong">Send a task to a Space's agent</Label>
        </Column>
        {/* Folding the form keeps the draft and the chosen Space and room. */}
        <Action compact testID="dispatch-close" label="Close" variant="ghost" accessibilityLabel="Close the task form (your draft is kept)" onPress={props.onClose} />
      </Row>
      <If
        when={spaces().length > 0}
        else={
          <Label variant="caption" color="muted">
            Join or create a Space first.
          </Label>
        }
      >
        <Column gap={2}>
          <Label variant="caption" color="muted">
            Space
          </Label>
          <Row gap={1} wrap>
            <Each of={spaces()} key={(s) => s.id}>
              {(s) => <Chip testID={`dispatch-space:${s().id}`} label={s().name} selected={target()?.spaceId === s().id} onPress={() => {
                props.onEdit();
                void setDispatchSpace(s().id);
              }} />}
            </Each>
          </Row>
          <If when={dispatchSpace()}>
            <Label variant="caption" color="muted">
              Room or thread
            </Label>
            <Row gap={1} wrap>
              <Each of={roomTree(roomsOf(target()?.spaceId ?? ""))} key={(row) => row.room.id}>
                {(row) => (
                  <Chip
                    testID={`dispatch-room:${row().room.id}`}
                    label={`${row().depth > 1 ? "↳ " : "#"}${row().room.name}`}
                    selected={target()?.roomId === row().room.id}
                    onPress={() => {
                      props.onEdit();
                      setDispatchRoom(row().room.id);
                    }}
                  />
                )}
              </Each>
            </Row>
          </If>
          <Field
            testID="dispatch-text"
            accessibilityLabel="Task for the agent"
            value={dispatchDraft()}
            onChange={text => {
              props.onEdit();
              setDispatchDraft(text);
            }}
            placeholder="Describe the task or follow-up"
            multiline
            keepFocusOnSubmit
          />
          <Label variant="caption" color={dispatchRoom() ? "default" : "muted"} testID="dispatch-recipient">
            {dispatchRecipient()}
          </Label>
          <If when={props.verification}>
            {message => <Label variant="caption" color="muted" testID="dispatch-verifying">{message()}</Label>}
          </If>
          <If when={!props.verification && dispatchRoomCheck() === "retry"}>
            <Label variant="caption" color="danger" testID="dispatch-retry-destination">
              Send is blocked for this room. Follow up again to retry, or choose another room.
            </Label>
          </If>
          <Row align="center" gap={2}>
            <Spacer />
            <Action
              testID="dispatch-send"
              label="Send to agent"
              busyLabel="Sending…"
              busy={dispatching()}
              disabled={!ready()}
              variant="primary"
              onPress={() => void sendDispatch()}
            />
          </Row>
          <If when={dispatchError()}>
            {(message) => (
              <Label variant="caption" color="danger" testID="dispatch-error">
                {message()}
              </Label>
            )}
          </If>
          <If when={dispatchNotice()}>
            {(message) => (
              <Label variant="caption" color="muted" testID="dispatch-notice">
                {message()}
              </Label>
            )}
          </If>
        </Column>
      </If>
    </Surface>
  );
}
