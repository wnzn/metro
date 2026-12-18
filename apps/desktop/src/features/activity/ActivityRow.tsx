// One agent turn's activity in the transcript, as one block.
//
// Collapsed (the default) it is a single summary line: the agent's name (and
// picture, once events carry one), then "thought 12s · 2 tools · Routed: …",
// and a pill only when the turn failed. While the turn is live the line says
// what it is doing now ("Reading README.md…") with a working indicator and,
// when the run is known, Stop; once it ends it settles into the summary.
//
// Opened, it is a vertical timeline: the route the turn took (which model
// answered and why), then each tool call with its short arguments and its
// output in a bounded code view that can be copied whole, the reasoning
// summaries the model provider shared as plain text, and any failure as one
// sentence with the technical text folded under "Details".
//
// Opened with a press, Space or Return; the open state lives in the
// disclosure store under the group's stable key, so polls never reset it.

import { sentence } from "../../ui/titleCase";
import { Clipboard, announce, signal } from "nsh";
import type { JSX } from "nsh";
import { activeRoom, activeSpaceId, canRetryRun, isActiveRun, mainPlace, me, retryRun, runActionError, runBusy, runRetryBusy, runs, stopRun } from "../../store";
import { webSearchSettingsAction } from "../../webSearch";
import { WEB_PROVIDERS } from "../../api/webSearch";
import { visibleCommand } from "../../api/shell";
import type { WebToolNote } from "../../api/webSearch";
import { Action, Badge, Column, InlineLink, Label, Row } from "../../ui";
import { AgentMark, CodeOutput, DisclosureToggle, SummaryParts, ThinkingIndicator, TimelineEntry } from "../../ui/activity";
import { stepPhase } from "./classify";
import { disclosureKey, disclosureScope, isOpen, toggle } from "./disclosure";
import { failureText } from "./failure";
import type { ActivityGroup, Step, TimelineItem } from "./group";
import { COMPACTION_MISS, groupAccessibleLabel, liveTitle, groupOutcomeText, routeText, splitCall, summaryParts, timeline } from "./group";
import { FOLD_LINES, outputView } from "./output";
import { webAttemptRows, webFailureText } from "./web";

/** Old events without the server's durable attribution never get a shortcut. */
const ownWebFailure = (note: WebToolNote) => !!note.starterId && note.starterId === me();

export function ActivityGroupRow(props: {
  group: ActivityGroup;
  roomId?: string;
  showWake?: () => void;
  /** The agent working this turn, once events name one per agent; else the group's own name. */
  agentName?: string;
  /** Its picture (an avatar element); else the agent glyph. */
  agentAvatar?: JSX.Element;
}) {
  const g = () => props.group;
  const key = () => disclosureKey(disclosureScope(), g().key);
  const expanded = () => isOpen(key());
  const id = () => g().key;
  const name = () => (g().source === "agent" ? props.agentName || g().name : "Runner Activity");
  /** Something to open: its steps, or the route it took. */
  const hasDetails = () => g().steps.length > 0 || !!g().route || !!privateCompactionReason();
  /** Still working, and nothing has failed: the live line shows. */
  const working = () => g().outcome === "live" && !g().failed;
  const failed = () => groupOutcomeText(g()) === "failed";
  const title = () => working() ? liveTitle(g(), name()) : name();
  const parts = () => {
    if (working()) return [];
    const p = summaryParts(g());
    return [
      p.duration && { text: p.duration },
      p.tools && { text: p.tools, testID: `activity-tools:${id()}` },
      p.route && { text: p.route, testID: `activity-route-badge:${id()}` },
      p.stopped && { text: p.stopped, testID: `activity-outcome:${id()}` },
    ].filter((x): x is { text: string; testID?: string } => !!x);
  };
  // While live, a route still shows: it says which model is answering.
  const liveRoute = () => (working() ? summaryParts(g()).route : null);
  /** The Space run behind this turn, while it can still be stopped. */
  const run = () => {
    const aid = g().activityId;
    return working() && aid ? runs().find((r) => r.id === aid && isActiveRun(r)) ?? null : null;
  };
  /** Initiator-only Retry for a failed or cancelled Space run right in the feed. */
  const retryable = () => {
    const aid = g().activityId;
    if (working() || !aid) return null;
    const r = runs().find((item) => item.id === aid);
    return r && canRetryRun(r) ? r : null;
  };
  /** Inline error from Stop or Retry on this run. */
  const actionError = () => {
    const aid = g().activityId;
    const err = runActionError();
    return aid && err?.runId === aid ? err.message : null;
  };
  const label = () => groupAccessibleLabel(g(), name());
  const mark = () => (g().source === "agent" ? <AgentMark picture={props.agentAvatar} /> : undefined);
  const webFailure = () => g().steps.find((s) => s.activity.web?.note.failure)?.activity.web;
  const privateCompactionReason = () => g().compactionMiss && mainPlace() === "space" && runs().find(r =>
    r.id === g().activityId && r.actor === me() && r.spaceId === activeSpaceId() &&
    r.roomId === (props.roomId ?? activeRoom()?.id))?.compactionFailure;
  return (
    <Column gap={2} padY={1} testID={`activity:${id()}`}>
      <Row align="center" gap={2}>
        <If
          when={hasDetails()}
          else={
            <Row align="center" gap={2}>
              {mark()}
              <Label variant="caption" color="muted" testID={`activity-title:${id()}`} accessibilityLabel={label()}>
                {title()}
              </Label>
              <SummaryParts parts={parts()} />
            </Row>
          }
        >
          <DisclosureToggle
            testID={`activity-toggle:${id()}`}
            label={title()}
            leading={mark()}
            expanded={expanded()}
            accessibilityLabel={`${expanded() ? "Hide" : "Show"} details: ${label()}`}
            onPress={() => toggle(key())}
          >
            <SummaryParts parts={parts()} />
            <If when={liveRoute()}>{(r) => <SummaryParts parts={[{ text: r(), testID: `activity-route-badge:${id()}` }]} />}</If>
          </DisclosureToggle>
        </If>
        <If when={working()}>
          <Row testID={`activity-live:${id()}`}>
            <ThinkingIndicator tone={g().source === "agent" ? "agent" : "runner"} testID={`activity-live-dots:${id()}`} />
          </Row>
        </If>
        <If when={failed()}>
          <Badge testID={`activity-outcome:${id()}`} tone="danger" label="Failed" />
        </If>
        <If when={run()}>
          {(r) => (
            <Action
              testID={`activity-stop:${id()}`}
              label="Stop"
              busyLabel="Stopping…"
              busy={runBusy() === r().id}
              variant="destructive"
              accessibilityLabel={`Stop ${name()}`}
              onPress={() => void stopRun(r())}
            />
          )}
        </If>
        <If when={retryable()}>
          {(r) => (
            <Action
              compact
              testID={`activity-retry:${id()}`}
              label="Retry"
              busyLabel="Retrying…"
              busy={runRetryBusy() === r().id}
              disabled={!!runRetryBusy() && runRetryBusy() !== r().id}
              accessibilityLabel={`Retry ${name()}`}
              onPress={() => {
                void retryRun(r()).then((ok) => {
                  if (ok) announce("Retried as a new run");
                });
              }}
            />
          )}
        </If>
      </Row>
      <If when={actionError()}>
        {(message) => (
          <Label variant="caption" color="danger" testID={`activity-error:${id()}`}>
            {message()}
          </Label>
        )}
      </If>
      <If when={g().wokenBy?.length && (mainPlace() === "space" || mainPlace() === "chat")}>
        <If when={props.showWake} else={<Label variant="caption" color="muted">Woken by a background task</Label>}>
          {(show) => <InlineLink label={sentence("Woken by a background task")} testID={`activity-wake:${id()}`} onPress={() => show()()} />}
        </If>
      </If>
      <If when={g().compactionMiss}>
        <Label variant="caption" color="muted" testID={`activity-compaction:${id()}`}>{COMPACTION_MISS}</Label>
      </If>
      <If when={expanded() ? null : webFailure()}>
        {(f) => <Label variant="caption" color="danger" testID={`activity-web-failure:${id()}`}>
          {webFailureText(f().note, ownWebFailure(f().note), f().offlineOwner)}
        </Label>}
      </If>
      <If when={hasDetails() && expanded()}>
        <Column gap={0} selectable testID={`activity-details:${id()}`}>
          <If when={privateCompactionReason()}>
            {reason => <Label variant="caption" color="muted" testID={`activity-compaction-private:${id()}`}>{reason()}</Label>}
          </If>
          <If when={g().route}>
            {(r) => (
              <TimelineEntry phase="progress" last={g().steps.length === 0}>
                <Label variant="caption" color="muted" testID={`activity-route:${id()}`}>
                  {routeText(r())}
                </Label>
              </TimelineEntry>
            )}
          </If>
          <Each of={timeline(g())} key={(item) => item.key}>
            {(item, index) => <TimelineView groupKey={id()} item={item()} last={index() === timeline(g()).length - 1} />}
          </Each>
        </Column>
      </If>
    </Column>
  );
}

function TimelineView(props: { groupKey: string; item: TimelineItem; last: boolean }) {
  const as = <T extends TimelineItem["type"]>(type: T) => (props.item.type === type ? (props.item as Extract<TimelineItem, { type: T }>) : null);
  return (
    <If when={as("tool")} else={<If when={as("thought")} else={<NoteView groupKey={props.groupKey} step={(props.item as Extract<TimelineItem, { type: "note" }>).step} last={props.last} />}>{(t) => <ThoughtView groupKey={props.groupKey} step={t().step} last={props.last} />}</If>}>
      {(t) => <ToolView groupKey={props.groupKey} item={t()} last={props.last} />}
    </If>
  );
}

/** A tool call: its name and short arguments, then its output (or failure) in a bounded code view. */
function ToolView(props: { groupKey: string; item: Extract<TimelineItem, { type: "tool" }>; last: boolean }) {
  const first = () => (props.item.call ?? props.item.result)!;
  const result = () => props.item.result;
  const notRun = () => !props.item.failed && !!result() && stepPhase(result()!.activity) === "stopped";
  const phase = () => (props.item.failed ? "failed" : notRun() ? "stopped" : result() ? "complete" : "called");
  const metaResult = () => props.item.result?.activity.details;
  // A shell command is shown whole and wrapped: the short args line cuts it.
  const command = () => {
    const call = props.item.call?.activity;
    if (!call || call.web || call.meta) return null;
    const { tool, args } = splitCall(call.details);
    if (tool.replace(/^workspace_/, "workspace.") !== "workspace.shell") return null;
    try {
      const v = JSON.parse(args) as unknown;
      return v && typeof v === "object" && typeof (v as { command?: unknown }).command === "string" ? (v as { command: string }).command : null;
    } catch {
      return null;
    }
  };
  const stateKey = (s: Step) => disclosureKey(disclosureScope(), props.groupKey, `all:${s.eventId}`);
  return (
    <TimelineEntry
      phase={phase()}
      iconTestID={`activity-step-icon:${first().eventId}:${phase()}`}
      last={props.last}
      testID={`activity-step:${first().eventId}`}
    >
      <If when={first().activity.meta} else={<If when={first().activity.web} else={<>
      <Row align="center" gap={2} wrap>
        <Label variant="strong">{props.item.name}</Label>
        <If when={!command() && props.item.args}>
          {(a) => (
            <Label variant="mono" color="muted" lines={1} testID={`activity-args:${first().eventId}`}>
              {a()}
            </Label>
          )}
        </If>
        <If when={props.item.failed}>
          <Label variant="caption" color="danger">
            failed
          </Label>
        </If>
        <If when={notRun()}>
          <Label variant="caption" color="muted">
            not run
          </Label>
        </If>
      </Row>
      <If when={command()}>
        {(c) => <Label variant="mono" color="muted" testID={`activity-command:${first().eventId}`}>{visibleCommand(c())}</Label>}
      </If>
      <If when={props.item.result && props.item.call ? props.item.result : null}>
        {(r) => (
          <Column testID={`activity-step:${r().eventId}`}>
            <If when={!r().activity.mono && r().activity.details.length > 0}>
              <Label variant="caption" color="muted" testID={`activity-not-run:${r().eventId}`}>{r().activity.details}</Label>
            </If>
            <If when={r().activity.mono && r().activity.details.length > 0}>
              <StepOutput text={r().activity.details} stateKey={stateKey(r())} testID={`activity-output:${r().eventId}`} />
            </If>
          </Column>
        )}
      </If>
      <If when={!props.item.call && props.item.result && props.item.result.activity.details.length > 0 ? props.item.result : null}>
        {(r) => <StepOutput text={r().activity.details} stateKey={stateKey(r())} testID={`activity-output:${r().eventId}`} />}
      </If>
      </>}>
        <WebToolView item={props.item} groupKey={props.groupKey} />
      </If>}>
        <Label variant="caption" color={props.item.failed ? "danger" : "default"} testID={`activity-meta:${first().eventId}`}>
          {props.item.failed ? `${props.item.name}: ${metaResult() || "failed"}` : metaResult() || props.item.name}
        </Label>
      </If>
    </TimelineEntry>
  );
}

function WebToolView(props: { item: Extract<TimelineItem, { type: "tool" }>; groupKey: string }) {
  const call = () => props.item.call;
  const result = () => props.item.result;
  const web = () => (result() ?? call())!.activity.web!;
  const provider = () => web().note.provider;
  const args = () => call()?.activity.details ?? "";
  const own = () => ownWebFailure(web().note);
  const foldKey = () => disclosureKey(disclosureScope(), props.groupKey, `web-args:${call()?.eventId}`);
  return (
    <Column gap={1}>
      <Label variant="strong">{props.item.name}{provider() ? ` · ${WEB_PROVIDERS[provider()!]}` : ""}</Label>
      <If when={args()}>
        <Row>
          <DisclosureToggle label={web().note.name === "web_search" ? "Query Details" : "Page Addresses"}
            testID={`activity-web-args:${call()?.eventId}`} expanded={isOpen(foldKey())} onPress={() => toggle(foldKey())} />
        </Row>
        <If when={isOpen(foldKey())}>
          <Label variant="body" testID={`activity-web-query:${call()?.eventId}`}>{args()}</Label>
        </If>
      </If>
      <If when={result() && !web().note.failure && result()?.activity.details}>
        {(count) => <Label variant="caption" testID={`activity-web-count:${result()?.eventId}`}>{count()}</Label>}
      </If>
      <Each of={webAttemptRows(web().note)} key={(a) => a.index}>
        {(a) => <Label variant="caption" testID={a().switched ? "activity-websearch-rotated" : `activity-web-attempt:${a().index}`}>
          {a().text}
        </Label>}
      </Each>
      <If when={result() && web().note.failure}>
        <Label variant="caption" color="danger" testID={`activity-web-failure:${result()?.eventId}`}>
          {webFailureText(web().note, own(), web().offlineOwner)}
        </Label>
        <If when={own() && web().note.failure === "exhausted" &&
          web().note.attempts.some((a) => a.mode === "keyless" && (a.outcome === "limited" || a.outcome === "out_of_credits"))}>
          <Label variant="caption" color="muted">Check the provider’s terms before configuring an API key in Settings › Web Search.</Label>
        </If>
        <If when={own() && (web().note.failure === "exhausted" || web().note.failure === "no_device")}>
          <If when={webSearchSettingsAction()}>
            {(action) => <Row><Action label="Open Web Search" variant="ghost" testID="activity-open-websearch" onPress={() => { if (own()) action().open(); }} /></Row>}
          </If>
        </If>
      </If>
    </Column>
  );
}

/** A reasoning summary the model provider shared: readable text, never a code box. */
function ThoughtView(props: { groupKey: string; step: Step; last: boolean }) {
  return (
    <TimelineEntry phase="thinking" iconTestID={`activity-step-icon:${props.step.eventId}:thinking`} last={props.last} testID={`activity-step:${props.step.eventId}`}>
      <Label variant="caption" color="muted">
        Reasoning summary from the model provider
      </Label>
      <If when={props.step.activity.details.length > 0}>
        <FoldableText text={props.step.activity.details} mono={false} stateKey={disclosureKey(disclosureScope(), props.groupKey, `all:${props.step.eventId}`)} />
      </If>
    </TimelineEntry>
  );
}

/** Progress and lifecycle notes; a failure says one sentence and folds the rest under Details. */
function NoteView(props: { groupKey: string; step: Step; last: boolean }) {
  const a = () => props.step.activity;
  const phase = () => stepPhase(a());
  const stateKey = () => disclosureKey(disclosureScope(), props.groupKey, `all:${props.step.eventId}`);
  return (
    <TimelineEntry phase={phase()} iconTestID={`activity-step-icon:${props.step.eventId}:${phase()}`} last={props.last} testID={`activity-step:${props.step.eventId}`}>
      <If
        when={a().tone === "danger"}
        else={
          <>
            <Label variant="caption" color="muted">
              {a().summary}
            </Label>
            <If when={a().details.length > 0}>
              <If when={a().mono} else={<FoldableText text={a().details} mono={false} stateKey={stateKey()} />}>
                <StepOutput text={a().details} stateKey={stateKey()} testID={`activity-output:${props.step.eventId}`} />
              </If>
            </If>
          </>
        }
      >
        <FailureBody {...failureText(a().details || a().summary)} stateKey={disclosureKey(disclosureScope(), props.groupKey, `details:${props.step.eventId}`)} testID={`activity-failure:${props.step.eventId}`} />
      </If>
    </TimelineEntry>
  );
}

/** A failure: one plain sentence; the technical text, when there is more, under a "Details" fold. */
export function FailureBody(props: { sentence: string; details: string | null; stateKey: string; testID?: string }) {
  const open = () => isOpen(props.stateKey);
  return (
    <Column gap={1} testID={props.testID}>
      <Label color="danger">{props.sentence}</Label>
      <If when={props.details}>
        {(details) => (
          <Column gap={1}>
            <Row>
              <DisclosureToggle
                label="Details"
                expanded={open()}
                accessibilityLabel={`${open() ? "Hide" : "Show"} the technical details`}
                testID={props.testID ? `${props.testID}:details` : undefined}
                onPress={() => toggle(props.stateKey)}
              />
            </Row>
            <If when={open()}>
              <StepOutput text={details()} stateKey={`${props.stateKey}:all`} testID={props.testID ? `${props.testID}:text` : "failure-details"} />
            </If>
          </Column>
        )}
      </If>
    </Column>
  );
}

/** Tool arguments or output: bounded, folded past a few lines, copied whole. */
function StepOutput(props: { text: string; stateKey: string; testID: string }) {
  const open = () => isOpen(props.stateKey);
  const view = () => outputView(props.text, open());
  const copied = signal(false);
  const copy = () => {
    Clipboard.writeText(props.text)
      .then(() => {
        copied.set(true);
        announce("Copied to the clipboard");
        setTimeout(() => copied.set(false), 1500);
      })
      .catch(() => announce("Couldn't copy"));
  };
  return (
    <CodeOutput
      testID={props.testID}
      text={view().shown}
      lines={view().foldable && !open() ? FOLD_LINES : undefined}
      toggleLabel={view().toggleLabel}
      onToggle={() => toggle(props.stateKey)}
      copyLabel={copied() ? "Copied" : "Copy"}
      onCopy={copy}
      notice={view().notice}
    />
  );
}

/**
 * Text that folds past a few lines (messages and plain step text). Its state
 * lives in the disclosure store under `stateKey`, so it survives rerenders and
 * recycled rows.
 */
export function FoldableText(props: { text: string; mono: boolean; stateKey: string }) {
  const all = () => isOpen(props.stateKey);
  const view = () => outputView(props.text, all(), false);
  return (
    <Column gap={1}>
      <Label variant={props.mono ? "mono" : "body"} lines={view().foldable && !all() ? FOLD_LINES : undefined}>
        {view().shown}
      </Label>
      <If when={view().toggleLabel}>
        {(label) => (
          <Row>
            <Action label={label()} variant="ghost" onPress={() => toggle(props.stateKey)} />
          </Row>
        )}
      </If>
      <If when={view().notice}>
        {(notice) => (
          <Label variant="caption" color="muted">
            {notice()}
          </Label>
        )}
      </If>
    </Column>
  );
}
