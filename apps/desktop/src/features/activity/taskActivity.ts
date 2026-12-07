import type { RoomEvent } from "../../api/client";
import type { ShellMode } from "../../api/shell";

const object = (v: unknown): Record<string, unknown> | null =>
  v && typeof v === "object" && !Array.isArray(v) ? v as Record<string, unknown> : null;

function parse(text: string) {
  try { return object(JSON.parse(text)); } catch { return null; }
}

const name = (v: unknown) => typeof v === "string" ? v.trim().replace(/[\x00-\x1f\x7f]/g, " ").slice(0, 200) : "";
const integer = (v: unknown): number | null => typeof v === "number" && Number.isSafeInteger(v) ? v : null;
const handle = (v: unknown) => typeof v === "string" && /^[a-z0-9_-]{1,32}$/.test(v) ? `@${v}` : "";
const utf8 = new TextEncoder();
const withinBytes = (v: string, max: number) => v.length <= max && utf8.encode(v).length <= max;

// L4 caps command/tail at 2,000/2,048 UTF-8 bytes. Their JSON escaping
// costs at most six bytes per input byte (<24 KiB combined). Leave >8 KiB
// for the two actor records (including OIDC's 255-byte subject and
// 512-byte display name), task label, agent metadata and fixed fields.
export const MAX_TASK_END_EVENT_BYTES = 32 * 1024;

function printable(v: unknown, max: number): v is string {
  return typeof v === "string" && !!v && v.trim() === v && withinBytes(v, max) &&
    !/[\p{Cc}\u200b-\u200f\u202a-\u202e\u2066-\u2069\ud800-\udfff\ufeff]/u.test(v);
}

function taskStopper(v: Record<string, unknown>): string {
  if (v.state !== "stopped") return "";
  const who = object(v.stopped_by);
  if (v.stop_reason === "person" && who?.kind === "person" && printable(who.id, 255) && printable(who.name, 512)) {
    return who.name;
  }
  if (v.stop_reason === "agent" && who?.kind === "agent" && typeof who.run_id === "string" && /^run_[a-f0-9]{32}$/.test(who.run_id)) {
    const agent = object(who.agent);
    if (typeof agent?.id === "string" && /^ag-[a-f0-9]{16}$/.test(agent.id) &&
        printable(agent.name, 256) && [...agent.name].length <= 64) return handle(agent.handle);
  }
  // Null/deleted agents and unknown or malformed actors have no attribution.
  return "";
}

export type TaskEnd = {
  id: string;
  label: string;
  state: "exited" | "lost" | "stopped";
  exitCode: number | null;
  signal: number | null;
  reason: unknown;
  stoppedBy: string;
  runtimeMs: number | null;
  tail: string;
};

export function readTaskEnd(text: string): TaskEnd | null {
  if (!withinBytes(text, MAX_TASK_END_EVENT_BYTES)) return null;
  const v = parse(text);
  if (!v || typeof v.task_id !== "string" || !/^tk-[a-f0-9]{16}$/.test(v.task_id)) return null;
  if (v.state !== "exited" && v.state !== "lost" && v.state !== "stopped") return null;
  const ms = integer(v.runtime_ms);
  const tail = typeof v.tail === "string" && withinBytes(v.tail, 2048) ? v.tail : "";
  return {
    id: v.task_id, label: name(v.label) || "Shell Command", state: v.state, exitCode: integer(v.exit_code),
    signal: integer(v.signal), reason: v.stop_reason,
    stoppedBy: taskStopper(v),
    runtimeMs: ms !== null && ms >= 0 ? ms : null, tail,
  };
}

export const taskActivityKind = (kind: string) => kind === "task_ended" || kind === "shell_mode_changed";
export const systemTaskActivity = (e: RoomEvent) => taskActivityKind(e.kind) && e.actor === "system" && !e.actorId;

/** Live delivery is signaled by the marker, not by `task_ended.wake`. */
export function taskDeliveries(events: readonly RoomEvent[]): ReadonlyMap<number, string> {
  const byId = new Map<number, string>();
  for (const e of events) {
    const target = e.activity?.steered;
    if (e.kind === "steered" && e.actor === "agent" && !e.actorId && e.activity?.source === "agent" &&
        target !== undefined && !byId.has(target)) {
      byId.set(target, handle(e.activity.agent?.handle) || "the agent");
    }
  }
  return byId;
}

export function taskEndSummary(task: TaskEnd): string {
  let status: string;
  if (task.state === "exited") {
    status = task.signal !== null ? `ended · signal ${task.signal}` : task.exitCode === null ? "ended"
      : `${task.exitCode === 0 ? "finished" : "failed"} · exit ${task.exitCode}`;
  } else if (task.state === "lost") {
    status = `lost · ${task.reason === "runner_restarted" ? "the runner restarted" :
      task.reason === "runner_unreachable" ? "the runner stopped responding" : "the runner no longer has it"}`;
  } else {
    status = task.stoppedBy ? `stopped by ${task.stoppedBy}` : task.reason === "runner_changed" ? "stopped · runner changed" :
      task.reason === "runner_shutdown" ? "stopped · runner shut down" : "stopped";
  }
  if (task.runtimeMs === null) return status;
  const seconds = Math.floor(task.runtimeMs / 1000);
  return `${status} · ran ${seconds < 60 ? `${seconds} sec` : `${Math.floor(seconds / 60)} min`}`;
}

const mode = (v: unknown): ShellMode | null => v === "off" || v === "approve" || v === "classify" || v === "allow" ? v : null;
export function readShellModeChange(text: string) {
  const v = parse(text);
  const to = mode(v?.to);
  const effective = mode(v?.effective);
  const by = name(object(v?.by)?.name);
  return to && effective && by ? { to, effective, by, reason: v?.downgraded_reason } : null;
}

/** Older approval events omit the flag. No other truthy value means background. */
export const isBackgroundApproval = (text: string) => parse(text)?.background === true;
