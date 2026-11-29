// The Usage tab: tokens your agent runs used in this conversation, today and
// this month (in this device's time zone), and for a Space's owner the
// Space's total and each member's. Only counters a provider reported are
// shown as numbers; the rest say "not reported". Prompts and outputs are
// never part of usage.

import type { PersonalUsage, SpaceUsage, UsageTotals } from "../../api/inspector";
import { me, runs } from "../../store";
import { Action, Column, Label } from "../../ui";
import { InspectorBody, InspectorNote, InspectorSection, MetricRow } from "../../ui/inspector";
import { runTitle } from "../activity/runs";
import { profileName } from "../profile/profileState";
import { counter, formatTokens } from "./format";
import type { InspectorTarget, Loaded } from "./state";

export const tokensText = (t: UsageTotals) => t.totalTokens === null ? (t.modelCalls ? "not reported" : "0") : formatTokens(t.totalTokens);

function Totals(props: { totals: UsageTotals; testID: string; title: string }) {
  const t = () => props.totals;
  return (
    <InspectorSection title={props.title} testID={props.testID}>
      <MetricRow strong label="Tokens" value={t().modelCalls === 0 ? "0" : counter(t().totalTokens)} testID={`${props.testID}:total`} />
      <If when={t().modelCalls > 0}>
        <MetricRow label="Input" value={counter(t().inputTokens)} />
        <MetricRow label="Output" value={counter(t().outputTokens)} />
        <If when={t().cachedInputTokens !== null}><MetricRow label="Cached input" value={counter(t().cachedInputTokens)} /></If>
        <If when={t().reasoningTokens !== null}><MetricRow label="Reasoning" value={counter(t().reasoningTokens)} /></If>
      </If>
      <MetricRow label="Model calls" value={String(t().modelCalls)} />
    </InspectorSection>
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
            <If when={u().conversation}>
              {c => (
                <Column gap={2}>
                  <Totals title="This conversation (you)" testID="usage-conversation" totals={c().total} />
                  <If when={c().runs.length > 0}>
                    <Column gap={1} testID="usage-runs">
                      <Label variant="caption" color="muted">Latest runs</Label>
                      <Each of={c().runs.slice(0, 5)} key={r => r.runId}>
                        {r => <MetricRow testID={`usage-run:${r().runId}`} label={runLabel(r().runId)}
                          value={tokensText(r().usage)} />}
                      </Each>
                    </Column>
                  </If>
                </Column>
              )}
            </If>
            <Totals title="You today" testID="usage-today" totals={u().today} />
            <Totals title="You this month" testID="usage-month" totals={u().month} />
            <Label variant="caption" color="muted" testID="usage-zone">{`Days start at midnight, ${u().timeZone}.`}</Label>
          </Column>
        )}
      </If>
      <If when={props.target.kind === "room" && props.target.owner}>
        <SpaceTotals value={props.spaceUsage} />
      </If>
      <Label variant="caption" color="muted">Counts what providers reported for agent runs and summaries. "Not reported" means a provider didn't send that number.</Label>
    </InspectorBody>
  );
}

function SpaceTotals(props: { value: Loaded<SpaceUsage> | null }) {
  const data = () => props.value?.data;
  const name = (id: string) => id === me() ? "You" : profileName(id) ?? id;
  return (
    <If when={data()} else={
      <If when={props.value?.state === "error"}>
        <Label variant="caption" color="danger" testID="usage-space-error">Couldn't load this Space's usage.</Label>
      </If>
    }>
      {s => (
        <Column gap={2}>
          <Totals title="This Space (everyone)" testID="usage-space" totals={s().total} />
          <If when={s().members.length > 0}>
            <InspectorSection title="By member" testID="usage-members">
              <Each of={s().members} key={m => m.userId}>
                {m => <MetricRow testID={`usage-member:${m().userId}`} label={name(m().userId)} value={tokensText(m().usage)}
                  hint={`${m().usage.modelCalls} model ${m().usage.modelCalls === 1 ? "call" : "calls"}`} />}
              </Each>
            </InspectorSection>
          </If>
          <Label variant="caption" color="muted">Only you, the owner, see the Space's totals.</Label>
        </Column>
      )}
    </If>
  );
}
