// The Context tab: how full the model's context would be for a run started
// now in this conversation, part by part, against the budget compaction
// uses; the model; the auto-compact setting; and Compact now (the composer's
// /compact command, without a focus). Estimates come from the server, which
// builds the same prompt a run would build. Nothing here calls a model
// except Compact now, which says whose connection it uses.

import { signal } from "nsh";
import type { ContextBreakdown, ContextLabel, SpaceCapabilities } from "../../api/inspector";
import { compactConversation, compacting } from "../../store";
import { Action, Chip, Column, Label, Row } from "../../ui";
import { InspectorBody, InspectorNote, InspectorSection, MetricRow, SegmentBar } from "../../ui/inspector";
import { spaceAgents } from "../space/agents";
import { formatTokens, groupDigits, percent } from "./format";
import type { InspectorTarget, Loaded } from "./state";

export const SEGMENT_LABELS: Record<ContextLabel, { label: string; hint: string; series: number }> = {
  core: { label: "Metro's Rules", hint: "Who's speaking, safety and honesty. Always first; can't be edited.", series: 0 },
  base: { label: "Base Prompt", hint: "How Metro behaves here. Org admins can change it.", series: 1 },
  agent: { label: "Agent", hint: "The agent's name, description and instructions.", series: 2 },
  space_context: { label: "Space and Room", hint: "Names, description, members and agents.", series: 3 },
  project_instructions: { label: "Project Instructions", hint: "AGENTS.md or CLAUDE.md from the runner folder. Anyone who can write there can change it.", series: 8 },
  tools: { label: "Tools", hint: "What the offered tools do, skills and MCP servers.", series: 4 },
  summary: { label: "Earlier Summary", hint: "Older messages, compacted.", series: 5 },
  history: { label: "Messages", hint: "The recent conversation, word for word.", series: 6 },
  turn: { label: "This Turn", hint: "The time and the turn's key.", series: 7 },
};

/** How much of the compaction budget the context would use (whole percent). */
export const contextPercent = (c: ContextBreakdown) => percent(c.totalTokens, c.compaction.budgetTokens);

export function ContextTab(props: {
  target: InspectorTarget;
  context: Loaded<ContextBreakdown> | null;
  caps: Loaded<SpaceCapabilities> | null;
  agentId: string | null;
  onAgent: (id: string | null) => void;
  onRetry: () => void;
  onTools: () => void;
}) {
  const compactError = signal<string | null>(null);
  const room = () => props.target.kind === "room" ? props.target : null;
  const agents = () => { const r = room(); return r ? spaceAgents(r.spaceId) : []; };
  const data = () => props.context?.data;
  const compact = async () => {
    compactError.set(null);
    compactError.set(await compactConversation());
    props.onRetry();
  };
  return (
    <InspectorBody testID="inspector-context">
      <If when={agents().length > 1}>
        <Column gap={1}>
          <Label variant="caption" color="muted">For which agent</Label>
          <Row gap={1} wrap testID="context-agents">
            <Each of={[...agents()]} key={a => a.id}>
              {a => <Chip testID={`context-agent:${a().id}`} label={a().isDefault ? `${a().name} (default)` : a().name}
                selected={(props.agentId ?? agents().find(x => x.isDefault)?.id) === a().id}
                onPress={() => props.onAgent(a().isDefault ? null : a().id)} />}
            </Each>
          </Row>
        </Column>
      </If>
      <If when={data()} else={<ContextProblem context={props.context} onRetry={props.onRetry} />}>
        {c => <Breakdown context={c()} target={props.target} caps={props.caps} onTools={props.onTools} />}
      </If>
      <If when={data()}>
        <InspectorSection title="Compaction" testID="context-compaction">
          <Label variant="caption" color="muted" testID="context-auto">
            {data()!.compaction.auto
              ? `Older messages are summarized automatically at ${data()!.compaction.atPercent}%. The line on the bar marks it.`
              : "Automatic summaries are off. You can still compact now."}
          </Label>
          <Row gap={2} align="center" wrap>
            <Action compact testID="context-compact" label="Compact Now" busy={compacting()} busyLabel="Summarizing…"
              accessibilityLabel="Compact now: summarize earlier messages of this conversation" onPress={() => void compact()} />
          </Row>
          <Label variant="caption" color="muted">
            {props.target.kind === "chat"
              ? "Uses your Chat connection. A shared connection's owner can see the request."
              : "Uses your connection for this Space's default agent. If it's shared, its owner can see the request. Members can read the summary."}
          </Label>
          <If when={compactError()}>
            {message => <Label variant="caption" color="danger" testID="context-compact-error">{message()}</Label>}
          </If>
        </InspectorSection>
      </If>
    </InspectorBody>
  );
}

function ContextProblem(props: { context: Loaded<ContextBreakdown> | null; onRetry: () => void }) {
  const problem = () => props.context?.state === "error" ? props.context.problem : null;
  return (
    <If when={problem()} else={<InspectorNote testID="context-loading" title="Estimating the context…" />}>
      {p => (
        <InspectorNote testID="context-error" tone={p().status === 404 ? "muted" : "danger"}
          title={p().status === 404 ? "Not available here" : "Couldn't estimate the context"}
          text={p().status === 404 ? "This server doesn't report context sizes, or this conversation is gone." : p().offline ? "Metro didn't answer. Check your connection." : "Try again in a moment."}>
          <Action compact testID="context-retry" label="Try Again" onPress={props.onRetry} />
        </InspectorNote>
      )}
    </If>
  );
}

function Breakdown(props: { context: ContextBreakdown; target: InspectorTarget; caps: Loaded<SpaceCapabilities> | null; onTools: () => void }) {
  const c = () => props.context;
  const shown = () => c().segments.filter(s => s.tokens > 0 || s.label === "history");
  const used = () => contextPercent(c());
  const model = () => c().model?.modelId;
  const caps = () => props.caps?.data;
  return (
    <Column gap={4}>
      <InspectorSection title="Context" testID="context-budget">
        <Row align="end" gap={2}>
          <Label variant="heading" tabular testID="context-percent">{`${used()}%`}</Label>
          <Label variant="caption" color="muted" testID="context-totals">
            {`of the input budget · ${formatTokens(c().totalTokens)} of ${formatTokens(c().compaction.budgetTokens)} tokens`}
          </Label>
        </Row>
        <SegmentBar testID="context-bar" max={c().compaction.budgetTokens}
          accessibilityLabel={`${used()}% of the input budget used`}
          marker={c().compaction.auto ? c().compaction.atPercent : null}
          parts={shown().map(s => ({ value: s.tokens, series: SEGMENT_LABELS[s.label].series }))} />
        <Label variant="caption" color="muted" testID="context-model">
          {model()
            ? `${model()}${c().contextTokens ? ` · ${formatTokens(c().contextTokens!)} context` : " · context size unknown, estimated with Metro's default"}`
            : "No fixed model: routing picks one per message, or none is set up yet."}
        </Label>
      </InspectorSection>
      <InspectorSection title="What's in It" testID="context-segments">
        <Each of={shown()} key={s => s.label}>
          {s => <MetricRow testID={`context-segment:${s().label}`} series={SEGMENT_LABELS[s().label].series}
            label={SEGMENT_LABELS[s().label].label} hint={SEGMENT_LABELS[s().label].hint} value={groupDigits(s().tokens)} />}
        </Each>
        <Label variant="caption" color="muted">Estimates: about four characters per token.</Label>
      </InspectorSection>
      <If when={props.target.kind === "room" ? caps() : undefined}>
        {k => (
          <Row align="center" gap={2} testID="context-tools">
            <Column grow>
              <Label variant="caption" color="muted">
                {`${countLabel(k().skills.filter(s => s.enabled).length, "skill")} · ${countLabel(k().mcp.available ? k().mcpServers.filter(s => s.enabled && s.status !== "disabled").length : 0, "MCP server")} in use`}
              </Label>
            </Column>
            <Action compact variant="ghost" testID="context-manage-tools" label={k().canManage ? "Manage" : "Details"} onPress={props.onTools} />
          </Row>
        )}
      </If>
    </Column>
  );
}

export const countLabel = (n: number, noun: string) => `${n} ${noun}${n === 1 ? "" : "s"}`;
