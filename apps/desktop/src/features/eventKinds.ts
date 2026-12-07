// How event kinds and actors are presented: domain mapping only, no styling.
// Unknown kinds fall back to "neutral" so new server event types still render.

import { sentence } from "../ui/titleCase";
import type { Tone } from "../ui";
import type { TaskEnd } from "./activity/taskActivity";

export function toneForEvent(kind: string, actor: string, task?: TaskEnd | null): Tone {
  const k = kind.toLowerCase();
  const a = actor.toLowerCase();
  if (k === "space_post") return "agent";
  if (k === "shell_mode_changed") return "system";
  if (k === "task_ended") {
    if (task?.state === "lost" || (task?.state === "stopped" && (task.reason === "runner_changed" || task.reason === "runner_shutdown"))) return "warning";
    if (task?.state === "exited" && task.signal === null && task.exitCode !== null) return task.exitCode === 0 ? "success" : "danger";
    return "neutral";
  }
  if (/(error|fail|denied|reject)/.test(k)) return "danger";
  if (/(runner|tool|workspace|demo|check|mcp)/.test(k) || a === "runner" || a.startsWith("runner:")) return "runner";
  if (/(agent|assistant|model)/.test(k) || a === "agent" || a === "assistant") return "agent";
  if (/(system|join|leave|presence|room|info|status)/.test(k) || a === "system") return "system";
  if (/(ok|done|success|complete)/.test(k)) return "success";
  return "neutral";
}

/** A short, readable label for a kind like "runner.result" or "agent_message". */
export function kindLabel(kind: string): string {
  const label = kind.trim().replace(/[_]+/g, " ");
  return label || sentence("event");
}

export type MentionLike = { kind: "agent"; addressedBy?: "classifier" | "schedule" | "reply" | "metro" } | { kind: "user"; id: string };

/** "@agent", "@you" for the signed-in user, else "@<user id>". */
export function mentionText(m: MentionLike, myId: string | null): string {
  // Not typed by the sender, so never shown as an "@agent" they wrote. An
  // agent the classifier picked shows like any agent recipient.
  if (m.kind === "agent" && m.addressedBy === "schedule") return "Agent · Scheduled Prompt";
  if (m.kind === "agent" && m.addressedBy === "reply") return "Agent · Reply";
  if (m.kind === "agent" && m.addressedBy === "metro") return "Agent · Via Metro";
  if (m.kind === "agent") return "@agent";
  return m.id === myId ? "@you" : `@${m.id}`;
}

/** A short phrase for a message's audience; null when it addresses the whole room. */
export function audienceText(audience: string | undefined): string | null {
  switch (audience) {
    case "agent":
      return "to the agent";
    case "users":
      return "to people";
    case "mixed":
      return "to the agent and people";
    default:
      return null;
  }
}

export function mentionsMe(mentions: readonly MentionLike[] | undefined, myId: string | null): boolean {
  return !!myId && !!mentions?.some((m) => m.kind === "user" && m.id === myId);
}

/**
 * Who reacted with one emoji: reactor keys are "user:<id>" or "agent:<id>".
 * `count` counts people (the agent is shown separately), `description` is for
 * screen readers. `who` looks names up (never ids): a person reads as their
 * display name ("Someone" when unavailable), an agent by its name ("an agent"
 * when unknown).
 */
export function reactionSummary(
  reactors: readonly string[],
  myId: string | null,
  who: { person: (id: string) => string; agent: (id: string) => string },
) {
  const people = reactors.filter((r) => r.startsWith("user:")).map((r) => r.slice(5));
  const agents = reactors.filter((r) => r.startsWith("agent:")).map((r) => r.slice(6));
  const agent = agents.length > 0;
  const mine = !!myId && people.includes(myId);
  const others = people.filter((p) => p !== myId).map((p) => who.person(p));
  const agentNames = [...new Set(agents.map((a) => who.agent(a)))];
  const names = [...(mine ? ["you"] : []), ...others, ...agentNames];
  const description = names.length === 0 ? "no reactions" : `reacted by ${names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}` : names[0]}`;
  return { count: people.length, mine, agent, description };
}
