// The Usage tab: tokens your agent runs used in this conversation, today and
// this month (in this device's time zone), and for a Space's owner the
// Space's total and each member's, as one table (periods as columns). Only
// counters a provider reported are shown as numbers; the rest show "—" (a
// member's or a run's total says "not reported"). Prompts and outputs are
// never part of usage.

import type { PersonalUsage, SpaceUsage, UsageTotals } from "../../api/inspector";
import { me, runs } from "../../store";
import { Action, Column, DataTable, Label } from "../../ui";
import { InspectorBody, InspectorNote, InspectorSection, MetricRow } from "../../ui/inspector";
import { runTitle } from "../activity/runs";
import { profileName } from "../profile/profileState";
import { formatTokens, groupDigits } from "./format";
import type { InspectorTarget, Loaded } from "./state";

export const tokensText = (t: UsageTotals) => t.totalTokens === null ? (t.modelCalls ? "not reported" : "0") : formatTokens(t.totalTokens);

type Field = "totalTokens" | "inputTokens" | "outputTokens" | "cachedInputTokens" | "reasoningTokens";

/** One cell: a period without model calls is 0; a counter the provider didn't report is "—". */
const cell = (t: UsageTotals | undefined, field: Field | "modelCalls"): string | undefined => {
  if (!t) return undefined;
  if (field === "modelCalls") return String(t.modelCalls);
  if (t.modelCalls === 0) return "0";
  const v = t[field];
  return v === null ? "—" : groupDigits(v);
};

/**
 * Every period in one table: rows are the counters (Tokens, Input, Output,
 * then Cached input and Reasoning where any period has them, and Model
 * calls), columns the periods (this conversation, today, this month and,
 * for the Space's owner, the whole Space).
 */
function UsageTable(props: { usage: PersonalUsage; space?: UsageTotals }) {
  const periods = () => [
    ...(props.usage.conversation ? [{ key: "conversation", label: "Here", spoken: "This conversation", totals: props.usage.conversation.total }] : []),
    { key: "today", label: "Today", spoken: undefined, totals: props.usage.today },
    { key: "month", label: "This month", spoken: undefined, totals: props.usage.month },
    ...(props.space ? [{ key: "space", label: "This Space", spoken: undefined, totals: props.space }] : []),
  ];
  const any = (field: Field) => periods().some(p => p.totals.modelCalls > 0 && p.totals[field] !== null);
  const rows = () => {
    const out: { key: string; label: string; field: Field | "modelCalls" }[] = [
      { key: "total", label: "Tokens", field: "totalTokens" },
      { key: "input", label: "Input", field: "inputTokens" },
      { key: "output", label: "Output", field: "outputTokens" },
    ];
    if (any("cachedInputTokens")) out.push({ key: "cached", label: "Cached input", field: "cachedInputTokens" });
    if (any("reasoningTokens")) out.push({ key: "reasoning", label: "Reasoning", field: "reasoningTokens" });
    out.push({ key: "calls", label: "Model calls", field: "modelCalls" });
    return out.map(r => ({
      key: r.key, label: r.label, testID: `usage-row:${r.key}`,
      values: Object.fromEntries(periods().map(p => [p.key, cell(p.totals, r.field) ?? "—"])),
    }));
  };
  return (
    <DataTable testID="usage-table" accessibilityLabel="Token usage" rowHeader=""
      columns={periods().map(p => ({ key: p.key, label: p.label, accessibilityLabel: p.spoken, numeric: true }))} rows={rows()} />
  );
}

export function UsageTab(props: {
  target: InspectorTarget;
  usage: Loaded<PersonalUsage> | null;
  spaceUsage: Loaded<SpaceUsage> | null;
  onRetry: () => void;
}) {
  const data = () => props.usage?.data;
  const problem = () => props.usage?.state === "error" ? props.usage.problem : null;
  const owner = () => props.target.kind === "room" && props.target.owner;
  const space = () => owner() ? props.spaceUsage?.data : undefined;
  const runTask = (id: string) => runs().find(r => r.id === id);
  // Manual /compact records under `compact:<id>`: a summary, not a run.
  const runLabel = (id: string) => id.startsWith("compact:") ? "Compaction" : runTask(id) ? runTitle(runTask(id)!.task) : "Earlier run";
  return (
    <InspectorBody testID="inspector-usage">
      <If when={data()} else={
        <If when={problem()} else={<InspectorNote testID="usage-loading" title="Adding up tokens…" />}>
          {p => (
            <InspectorNote testID="usage-error" tone={p().status === 404 ? "muted" : "danger"}
              title={p().status === 404 ? "Not available here" : "Couldn't load usage"}
              text={p().status === 404 ? "This server doesn't record token usage, or this conversation is gone." : "Try again in a moment."}>
              <Action compact testID="usage-retry" label="Try again" onPress={props.onRetry} />
            </InspectorNote>
          )}
        </If>
      }>
        {u => (
          <Column gap={4}>
            <InspectorSection title="Totals" testID="usage-totals">
              <UsageTable usage={u()} space={space()?.total} />
              <Label variant="caption" color="muted" testID="usage-zone">
                {`Your runs here (this conversation), today and this month${space() ? "; This Space counts everyone's" : ""}. Days start at midnight, ${u().timeZone}.`}
              </Label>
            </InspectorSection>
            <If when={u().conversation?.runs.length ? u().conversation!.runs : null}>
              {runsHere => (
                <InspectorSection title="Latest runs here" testID="usage-runs">
                  <Each of={runsHere().slice(0, 5)} key={r => r.runId}>
                    {r => <MetricRow testID={`usage-run:${r().runId}`} label={runLabel(r().runId)} value={tokensText(r().usage)} />}
                  </Each>
                </InspectorSection>
              )}
            </If>
          </Column>
        )}
      </If>
      <If when={owner()}>
        <SpaceMembers value={props.spaceUsage} />
      </If>
      <Label variant="caption" color="muted">Counts what providers reported for agent runs and summaries. A dash means the provider didn't send that number.</Label>
    </InspectorBody>
  );
}

/** The owner's view of who used what in the Space (the Space's total is the table's last column). */
function SpaceMembers(props: { value: Loaded<SpaceUsage> | null }) {
  const data = () => props.value?.data;
  const name = (id: string) => id === me() ? "You" : profileName(id) ?? id;
  return (
    <If when={data()} else={
      <If when={props.value?.state === "error"}>
        <Label variant="caption" color="danger" testID="usage-space-error">Couldn't load this Space's usage.</Label>
      </If>
    }>
      {s => (
        <If when={s().members.length > 0}>
          <InspectorSection title="By member" testID="usage-members">
            <Each of={s().members} key={m => m.userId}>
              {m => <MetricRow testID={`usage-member:${m().userId}`} label={name(m().userId)} value={tokensText(m().usage)}
                hint={`${m().usage.modelCalls} model ${m().usage.modelCalls === 1 ? "call" : "calls"}`} />}
            </Each>
            <Label variant="caption" color="muted">Only you, the owner, see the Space's totals.</Label>
          </InspectorSection>
        </If>
      )}
    </If>
  );
}
