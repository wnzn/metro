// The personal Chat's runner (Metro 0.7.5): its attachment, chosen folder,
// tool switches, background tasks, files and shell approvals. Every route is
// the Chat owner's alone (it's their Chat); the server never lets an admin or
// a runner's owner stand in. A Chat works in its own default folder on its
// runner until a folder is chosen; a chosen folder that can't be used is said
// so, never replaced by the default.
//
// - GET /v1/chat/runner (+ attach, detach, folder, folders/browse)
// - GET|PATCH /v1/chat/runner/tools and /v1/chat/runner/capabilities
// - GET /v1/chat/tasks, POST /v1/chat/tasks/{id}/stop
// - GET /v1/chat/files, GET|PUT /v1/chat/files/content
// - GET /v1/chat/shell-approvals, POST /v1/chat/shell-approvals/{id}

import { CAPABILITIES_DEADLINE_MS, parseListing, parsePreview, parseSaved } from "./inspector";
import type { CapabilityChange, FileListing, FilePreview, FileSaved } from "./inspector";
import { ApiError } from "./client";
import type { RequestFn } from "./client";
import { folderRoutes } from "./spaces";
import type { FolderRoutes } from "./spaces";
import { readRunnerPlatform } from "./runnerPlatform";
import type { RunnerPlatform } from "./runnerPlatform";
import { isApprovalId, readShellRequest } from "./shell";
import type { ShellDecision, ShellPerson, ShellResolution, ShellApprovalRequest } from "./shell";
import { parseTaskPage } from "./tasks";
import type { TaskPage } from "./tasks";

const record = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);
const text = (v: unknown, max: number): string | null => typeof v === "string" ? v.slice(0, max) : null;
const enc = encodeURIComponent;
const RUNNER_DEADLINE_MS = 20_000;

/** The Chat's place for the app's keyed state (a Space id never holds a colon). */
export const CHAT_SCOPE = "chat:";

// ---------------------------------------------------------------- the runner view

export type ChatFolder =
  | { kind: "default" }
  | { kind: "chosen"; path: string }
  | { kind: "stale"; problem: string };

export type ChatFolderSupport = "supported" | "unsupported" | "unknown" | "none";

/** Why the Chat's workspace can or can't be used right now. */
export type ChatWorkspaceState = "ready" | "no_runner" | "stale_folder" | "update_required" | "waiting_for_runner";
const WORKSPACE_STATES: readonly ChatWorkspaceState[] = ["ready", "no_runner", "stale_folder", "update_required", "waiting_for_runner"];

export type ChatTool = { id: string; label: string; enabled: boolean; available: boolean; reason: string | null };
export type ChatWorkspace = {
  state: ChatWorkspaceState;
  reason: string | null;
  tools: ChatTool[];
  shell: { mode: string; runnerName: string; approver: "you" } | null;
  sandbox: { docker: boolean } | null;
  withheld: { tools: string[]; reason: string }[] | null;
};

export type ChatRunner = {
  id: string;
  name: string;
  visibility: "personal" | "organization" | string;
  builtIn: boolean;
  online: boolean;
  platform: RunnerPlatform | null;
};

export type ChatRunnerView = {
  runner: ChatRunner | null;
  folder: ChatFolder;
  folderSupport: ChatFolderSupport;
  /** Decimal string; send it back to change or detach exactly this assignment. */
  assignmentRevision: string;
  workspace: ChatWorkspace;
  /** The runner can refuse a save of a file that changed (`files_check`); null when the server didn't say. */
  filesCheck: boolean | null;
};

function parseTool(v: unknown): ChatTool | null {
  if (!record(v) || typeof v.id !== "string" || !v.id) return null;
  return { id: v.id, label: text(v.label, 120) ?? v.id, enabled: v.enabled !== false, available: v.available === true, reason: text(v.reason, 600) };
}

export function parseChatWorkspace(v: unknown): ChatWorkspace | null {
  if (!record(v) || !WORKSPACE_STATES.includes(v.state as ChatWorkspaceState) || !Array.isArray(v.tools)) return null;
  const shell = record(v.shell) ? v.shell : null;
  const sandbox = record(v.sandbox) ? v.sandbox : null;
  return {
    state: v.state as ChatWorkspaceState,
    reason: text(v.reason, 600),
    tools: v.tools.flatMap(t => { const p = parseTool(t); return p ? [p] : []; }),
    shell: shell && typeof shell.mode === "string" ? { mode: shell.mode, runnerName: text(shell.runner_name, 200) ?? "", approver: "you" } : null,
    sandbox: sandbox ? { docker: sandbox.docker === true } : null,
    withheld: Array.isArray(v.withheld)
      ? v.withheld.flatMap(w => record(w) && Array.isArray(w.tools) && typeof w.reason === "string"
        ? [{ tools: w.tools.filter((t): t is string => typeof t === "string"), reason: w.reason.slice(0, 600) }] : [])
      : null,
  };
}

function parseFolder(v: unknown): ChatFolder | null {
  if (!record(v)) return null;
  if (v.custom !== true) return { kind: "default" };
  if (v.stale === true) return { kind: "stale", problem: text(v.problem, 600) ?? "The chosen folder can't be used." };
  return typeof v.path === "string" && v.path ? { kind: "chosen", path: v.path } : null;
}

export function parseChatRunnerView(v: unknown): ChatRunnerView | null {
  if (!record(v)) return null;
  const folder = parseFolder(v.folder);
  const workspace = parseChatWorkspace(v.workspace);
  if (!folder || !workspace || typeof v.assignment_revision !== "string" || !/^\d{1,20}$/.test(v.assignment_revision)) return null;
  let runner: ChatRunner | null = null;
  if (v.runner !== null && v.runner !== undefined) {
    const r = v.runner;
    if (!record(r) || typeof r.id !== "string" || !r.id) return null;
    const presence = record(r.presence) ? r.presence : null;
    runner = {
      id: r.id, name: text(r.name, 200) || "Runner", visibility: typeof r.visibility === "string" ? r.visibility : "personal",
      builtIn: r.built_in === true, online: presence?.online === true, platform: readRunnerPlatform(r.platform),
    };
  }
  const support = v.folder_support;
  return {
    runner, folder, workspace, assignmentRevision: v.assignment_revision,
    filesCheck: typeof v.files_check === "boolean" ? v.files_check : null,
    folderSupport: support === "supported" || support === "unsupported" || support === "unknown" ? support : "none",
  };
}

// ---------------------------------------------------------------- the folder browser

export type FolderEntry = { name: string; usable: boolean };
export type FolderListing = { path: string; parent: string | null; truncated: boolean; entries: FolderEntry[] };

export function parseFolderListing(v: unknown): FolderListing | null {
  if (!record(v) || typeof v.path !== "string" || !Array.isArray(v.entries)) return null;
  return {
    path: v.path, parent: typeof v.parent === "string" ? v.parent : null, truncated: v.truncated === true,
    entries: v.entries.flatMap(e => record(e) && typeof e.name === "string" && e.name ? [{ name: e.name, usable: e.usable === true }] : []),
  };
}

// ---------------------------------------------------------------- shell approvals

export type ChatPendingApproval = ShellApprovalRequest & {
  /** `main` or a Chat thread id. */
  conversation: string;
  background: boolean;
  /** Only false when the runner's assignment changed since the request (the server rechecks). */
  canDecide: boolean;
};

function parseChatApprovals(v: unknown): ChatPendingApproval[] {
  if (!record(v) || !Array.isArray(v.approvals)) throw new ApiError("protocol", "GET /v1/chat/shell-approvals did not return { approvals }.");
  const out: ChatPendingApproval[] = [];
  for (const a of v.approvals) {
    const fields = record(a) ? readShellRequest(a) : null;
    if (!fields || !record(a) || typeof a.conversation !== "string") continue;
    out.push({ ...fields, conversation: a.conversation, background: a.background === true, canDecide: a.can_decide === true });
  }
  return out;
}

function person(v: unknown): ShellPerson | null {
  return record(v) && typeof v.id === "string" && v.id ? { id: v.id, name: typeof v.name === "string" && v.name.trim() ? v.name : v.id } : null;
}

// ---------------------------------------------------------------- requests

export function chatRunnerApi(request: RequestFn) {
  const view = (data: unknown, what: string): ChatRunnerView => {
    const parsed = parseChatRunnerView(data);
    if (!parsed) throw new ApiError("protocol", `${what} did not return the Chat's runner.`);
    return parsed;
  };
  const workspace = (data: unknown, what: string): ChatWorkspace => {
    const parsed = parseChatWorkspace(data);
    if (!parsed) throw new ApiError("protocol", `${what} did not return the Chat's tools.`);
    return parsed;
  };
  return {
    async getChatRunner(signal?: AbortSignal): Promise<ChatRunnerView> {
      return view(await request("GET", "/v1/chat/runner", undefined, signal), "GET /v1/chat/runner");
    },
    /** `null` attaches only to an empty Chat; a revision replaces exactly that assignment. */
    async attachChatRunner(runnerId: string, assignmentRevision: string | null): Promise<ChatRunnerView> {
      return view(await request("POST", "/v1/chat/runner/attach", { runner_id: runnerId, assignment_revision: assignmentRevision }), "POST …/runner/attach");
    },
    async detachChatRunner(assignmentRevision: string): Promise<ChatRunnerView> {
      return view(await request("POST", "/v1/chat/runner/detach", { assignment_revision: assignmentRevision }), "POST …/runner/detach");
    },
    async setChatRunnerFolder(folder: string, assignmentRevision: string): Promise<ChatRunnerView> {
      return view(await request("POST", "/v1/chat/runner/folder", { folder, assignment_revision: assignmentRevision }), "POST …/runner/folder");
    },
    async browseChatRunnerFolders(path?: string, signal?: AbortSignal): Promise<FolderListing> {
      const data = parseFolderListing(await request("POST", "/v1/chat/runner/folders/browse", path === undefined ? {} : { path }, signal, RUNNER_DEADLINE_MS));
      if (!data) throw new ApiError("protocol", "The folder list this app got can't be read.");
      return data;
    },
    /** The Change Folder… dialog's routes for the Chat's runner; Use Default clears the choice. */
    chatFolderRoutes(): FolderRoutes {
      return folderRoutes(request, "/v1/chat/runner", { clear: true });
    },
    async getChatRunnerTools(signal?: AbortSignal): Promise<ChatWorkspace> {
      return workspace(await request("GET", "/v1/chat/runner/tools", undefined, signal), "GET …/runner/tools");
    },
    async setChatRunnerTools(tools: Record<string, boolean>): Promise<ChatWorkspace> {
      return workspace(await request("PATCH", "/v1/chat/runner/tools", { tools }), "PATCH …/runner/tools");
    },
    /** Raw: the per-server and per-skill switches (the Settings page reads them). */
    async getChatRunnerCapabilities(signal?: AbortSignal): Promise<unknown> {
      return request("GET", "/v1/chat/runner/capabilities", undefined, signal, CAPABILITIES_DEADLINE_MS);
    },
    async setChatRunnerCapabilities(change: CapabilityChange): Promise<unknown> {
      return request("PATCH", "/v1/chat/runner/capabilities", change, undefined, CAPABILITIES_DEADLINE_MS);
    },

    // Background tasks: `conversation` is `main` or a Chat thread id.
    async listChatTasks(conversation: string, signal?: AbortSignal,
      options: { state?: "running" | "ended" | "all"; limit?: number; cursor?: string } = {}): Promise<TaskPage> {
      const q = [`conversation=${enc(conversation)}`];
      if (options.state) q.push(`state=${options.state}`);
      if (options.limit !== undefined) q.push(`limit=${options.limit}`);
      if (options.cursor) q.push(`cursor=${enc(options.cursor)}`);
      const page = parseTaskPage(await request("GET", `/v1/chat/tasks?${q.join("&")}`, undefined, signal));
      if (!page) throw new Error("Metro sent a task list this app can't read.");
      return page;
    },
    async stopChatTask(taskId: string): Promise<void> {
      const reply = await request("POST", `/v1/chat/tasks/${enc(taskId)}/stop`, {});
      if (!record(reply) || reply.state !== "stopping") throw new Error("Metro didn't confirm the stop request.");
    },

    // Files in the Chat's chosen folder (the same bodies and errors as a Space's).
    async chatFiles(path: string, signal?: AbortSignal): Promise<FileListing> {
      const data = parseListing(await request("GET", `/v1/chat/files?path=${enc(path)}`, undefined, signal, RUNNER_DEADLINE_MS));
      if (!data) throw new ApiError("protocol", "The folder listing this app got can't be read.");
      return data;
    },
    async chatFileContent(path: string, signal?: AbortSignal): Promise<FilePreview> {
      const data = parsePreview(await request("GET", `/v1/chat/files/content?path=${enc(path)}`, undefined, signal, RUNNER_DEADLINE_MS));
      if (!data) throw new ApiError("protocol", "The file preview this app got can't be read.");
      return data;
    },
    async saveChatFile(path: string, content: string, expectedSha256: string | null, signal?: AbortSignal): Promise<FileSaved> {
      const body = { path, content, ...(expectedSha256 ? { expected_sha256: expectedSha256 } : {}) };
      const data = parseSaved(await request("PUT", "/v1/chat/files/content", body, signal, RUNNER_DEADLINE_MS));
      if (!data) throw new ApiError("protocol", "The saved file this app got can't be read.");
      return data;
    },

    // Commands (and background tasks) waiting for the owner's approval.
    async listChatShellApprovals(): Promise<ChatPendingApproval[]> {
      return parseChatApprovals(await request("GET", "/v1/chat/shell-approvals"));
    },
    async decideChatShellApproval(approvalId: string, decision: ShellDecision): Promise<ShellResolution> {
      if (!isApprovalId(approvalId)) throw new ApiError("protocol", "Not a shell approval id.");
      const data = await request("POST", `/v1/chat/shell-approvals/${enc(approvalId)}`, { decision });
      const by = record(data) ? person(data.by) : null;
      if (!record(data) || data.approval_id !== approvalId || data.decision !== decision || !by) {
        throw new ApiError("protocol", "The server did not confirm the decision.");
      }
      return { approvalId, decision, by };
    },
  };
}
