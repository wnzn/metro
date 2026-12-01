import type { RequestFn } from "./client";

const record = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);
const text = (v: unknown, max: number) => typeof v === "string" ? v.slice(0, max) : null;
const integer = (v: unknown): number | null => typeof v === "number" && Number.isSafeInteger(v) ? v : null;
const count = (v: unknown) => Math.max(0, integer(v) ?? 0);
const enc = encodeURIComponent;
export const isBackgroundTaskId = (id: unknown): id is string => typeof id === "string" && /^tk-[a-f0-9]{16}$/.test(id);

export type TaskSupport = "supported" | "unsupported" | "unknown";
export const parseTaskSupport = (v: unknown): TaskSupport => v === "supported" || v === "unsupported" ? v : "unknown";

export type RunnerPlatform = {
  os: "linux" | "macos" | "windows" | "other";
  osVersion: string | null;
  arch: string | null;
  shell: "/bin/sh" | "cmd.exe" | null;
  sandbox: "none" | "docker" | null;
};

export function parseRunnerPlatform(v: unknown): RunnerPlatform | null {
  if (!record(v)) return null;
  const { os, shell, sandbox } = v;
  if (os !== "linux" && os !== "macos" && os !== "windows" && os !== "other") return null;
  return {
    os, osVersion: text(v.os_version, 64), arch: text(v.arch, 16),
    shell: shell === "/bin/sh" || shell === "cmd.exe" ? shell : null,
    sandbox: sandbox === "none" || sandbox === "docker" ? sandbox : null,
  };
}

const STATES = ["starting", "running", "stopping", "exited", "stopped", "lost"] as const;
export type TaskState = typeof STATES[number];
export const taskIsLive = (state: TaskState) => state === "starting" || state === "running" || state === "stopping";
type TaskAgent = { id: string; handle: string | null; name: string | null };
export type BackgroundTask = {
  id: string;
  label: string | null;
  command: string;
  roomId: string;
  roomName: string | null;
  thread: boolean;
  startedBy: { name: string; member: boolean } | null;
  agent: TaskAgent | null;
  runId: string | null;
  state: TaskState;
  runnerOffline: boolean;
  exitCode: number | null;
  signal: number | null;
  stopReason: string | null;
  stoppedBy: { kind: "person"; name: string | null } | { kind: "agent"; agent: TaskAgent | null } | null;
  createdAt: string | null;
  startedAt: string | null;
  endedAt: string | null;
  outputBytes: number;
  tail: string | null;
};
export type TaskPage = {
  runner: { tasks: TaskSupport; online: boolean; lastReportAt: string | null } | null;
  counts: { running: number; runningHere: number };
  tasks: BackgroundTask[];
  nextCursor: string | null;
};

function agent(v: unknown): TaskAgent | null {
  return record(v) && typeof v.id === "string" && v.id.length > 0
    ? { id: v.id, handle: text(v.handle, 64), name: text(v.name, 120) } : null;
}

function task(v: unknown): BackgroundTask | null {
  if (!record(v) || !isBackgroundTaskId(v.id) ||
    typeof v.room_id !== "string" || !v.room_id || typeof v.command !== "string" || !STATES.includes(v.state as TaskState)) return null;
  const starter = record(v.started_by) ? v.started_by : null;
  const stopper = record(v.stopped_by) ? v.stopped_by : null;
  return {
    id: v.id, label: text(v.label, 120), command: v.command.slice(0, 16_384),
    roomId: v.room_id, roomName: text(v.room_name, 200), thread: v.thread === true,
    startedBy: starter ? { name: text(starter.name, 200) || text(starter.id, 200) || "Unknown member", member: starter.member !== false } : null,
    agent: agent(v.agent), runId: text(v.run_id, 200) || null,
    state: v.state as TaskState, runnerOffline: v.runner_offline === true,
    exitCode: integer(v.exit_code), signal: integer(v.signal), stopReason: text(v.stop_reason, 64),
    stoppedBy: stopper?.kind === "person" ? { kind: "person", name: text(stopper.name, 200) }
      : stopper?.kind === "agent" ? { kind: "agent", agent: agent(stopper.agent) } : null,
    createdAt: text(v.created_at, 64), startedAt: text(v.started_at, 64), endedAt: text(v.ended_at, 64),
    outputBytes: count(v.output_bytes), tail: text(v.tail, 4096),
  };
}

export function parseTaskPage(v: unknown): TaskPage | null {
  if (!record(v) || !record(v.counts) || !Array.isArray(v.tasks) ||
    (v.runner !== null && !record(v.runner)) ||
    (v.next_cursor !== null && (typeof v.next_cursor !== "string" || !v.next_cursor))) return null;
  const running = integer(v.counts.running), runningHere = integer(v.counts.running_here);
  if (running === null || runningHere === null || running < 0 || runningHere < 0 || runningHere > running) return null;
  return {
    runner: v.runner ? { tasks: parseTaskSupport(v.runner.tasks), online: v.runner.online === true, lastReportAt: text(v.runner.last_report_at, 64) } : null,
    counts: { running, runningHere },
    tasks: v.tasks.flatMap(row => { const parsed = task(row); return parsed ? [parsed] : []; }),
    nextCursor: v.next_cursor,
  };
}

export function tasksApi(request: RequestFn) {
  return {
    async listTasks(spaceId: string, roomId: string, signal?: AbortSignal,
      options: { state?: "running" | "ended" | "all"; limit?: number; cursor?: string } = {}): Promise<TaskPage> {
      const q = [`room_id=${enc(roomId)}`];
      if (options.state) q.push(`state=${options.state}`);
      if (options.limit !== undefined) q.push(`limit=${options.limit}`);
      if (options.cursor) q.push(`cursor=${enc(options.cursor)}`);
      const page = parseTaskPage(await request("GET", `/v1/spaces/${enc(spaceId)}/tasks?${q.join("&")}`, undefined, signal));
      if (!page) throw new Error("Metro sent a task list this app can't read.");
      return page;
    },
    async stopTask(spaceId: string, taskId: string): Promise<void> {
      const reply = await request("POST", `/v1/spaces/${enc(spaceId)}/tasks/${enc(taskId)}/stop`, {});
      if (!record(reply) || reply.state !== "stopping") throw new Error("Metro didn't confirm the stop request.");
    },
  };
}
