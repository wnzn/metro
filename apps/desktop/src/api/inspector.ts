// What the inspector reads: a conversation's context breakdown, a Space's
// runner capabilities (MCP servers and skills), its runner workspace (list,
// read and save one file) and token usage. Every read is the caller's own: the server checks
// access on each request, and nothing here calls a model.

import type { RequestFn } from "./client";
import { reasonLabel } from "./runnerReasons";
import { readRunnerPlatform } from "./runnerPlatform";
import type { RunnerPlatform } from "./runnerPlatform";
import { parseTaskSupport } from "./tasks";
import type { TaskSupport } from "./tasks";

const isRecord = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);
const count = (v: unknown): number | null => typeof v === "number" && Number.isFinite(v) && v >= 0 ? Math.round(v) : null;
const text = (v: unknown, max = 2000): string | null => typeof v === "string" ? v.slice(0, max) : null;
const enc = encodeURIComponent;

// ---------------------------------------------------------------- context

/** What one part of the prompt is, as the server labels it. */
export type ContextLabel = "core" | "base" | "agent" | "space_context" | "project_instructions" | "tools" | "summary" | "history" | "turn";
const CONTEXT_LABELS: readonly ContextLabel[] = ["core", "base", "agent", "space_context", "project_instructions", "tools", "summary", "history", "turn"];

export type ContextBreakdown = {
  /** The model a run started now would use; null when routing picks per message, or nothing can answer. */
  model: { connectionId: string | null; modelId: string | null } | null;
  contextTokens: number | null;
  budgetTokens: number | null;
  compaction: { auto: boolean; atPercent: number; budgetTokens: number };
  segments: { label: ContextLabel; tokens: number }[];
  totalTokens: number;
};

export function parseContext(v: unknown): ContextBreakdown | null {
  if (!isRecord(v) || !Array.isArray(v.segments) || !isRecord(v.compaction)) return null;
  const segments = v.segments.flatMap(s => isRecord(s) && CONTEXT_LABELS.includes(s.label as ContextLabel) && count(s.tokens) !== null
    ? [{ label: s.label as ContextLabel, tokens: count(s.tokens)! }] : []);
  const c = v.compaction;
  const budget = count(c.budget_tokens);
  const at = count(c.at_percent);
  if (typeof c.auto !== "boolean" || budget === null || at === null) return null;
  const m = isRecord(v.model) ? v.model : null;
  return {
    model: m ? { connectionId: text(m.connection_id, 200), modelId: text(m.model_id, 200) } : null,
    contextTokens: count(v.context_tokens),
    budgetTokens: count(v.budget_tokens),
    compaction: { auto: c.auto, atPercent: Math.min(100, at), budgetTokens: budget },
    segments,
    totalTokens: count(v.total_tokens) ?? segments.reduce((n, s) => n + s.tokens, 0),
  };
}

// ---------------------------------------------------------------- capabilities

export type McpStatus = "configured" | "ok" | "error" | "disabled";
export type McpServer = { name: string; enabled: boolean; status: McpStatus; toolCount: number; reason: string | null };
export type Skill = { name: string; description: string; enabled: boolean };
/** Why the assigned folder's project instructions and skills can't be read now (Metro 0.7.7). */
export type ProjectReason = "no_runner" | "runner_offline" | "runner_unsupported" | "timeout" | "error";
const PROJECT_REASONS: readonly ProjectReason[] = ["no_runner", "runner_offline", "runner_unsupported", "timeout", "error"];
/**
 * What the runner found in the assigned folder: the root AGENTS.md (or
 * CLAUDE.md) and `.agents/skills/*`, each on unless the owner turned it off.
 * Never the instructions' text: only which file, its size and whether it's cut.
 */
export type ProjectState = {
  instructionsEnabled: boolean;
  available: boolean;
  reason: ProjectReason | null;
  instructions: { file: "AGENTS.md" | "CLAUDE.md"; bytes: number; truncated: boolean } | null;
  skills: Skill[];
  /** Entries left out, each with one of the runner's fixed reason codes. */
  skipped: { name: string; reason: string }[];
};

export function parseProject(v: unknown): ProjectState | null {
  if (!isRecord(v)) return null;
  const i = isRecord(v.instructions) ? v.instructions : null;
  return {
    instructionsEnabled: v.instructions_enabled !== false,
    available: v.available === true,
    reason: PROJECT_REASONS.includes(v.reason as ProjectReason) ? v.reason as ProjectReason : v.available === true ? null : "error",
    instructions: i && (i.file === "AGENTS.md" || i.file === "CLAUDE.md")
      ? { file: i.file, bytes: count(i.bytes) ?? 0, truncated: i.truncated === true } : null,
    skills: Array.isArray(v.skills) ? v.skills.flatMap(s => isRecord(s) && typeof s.name === "string" && s.name ? [{
      name: s.name.slice(0, 64), description: text(s.description, 600) ?? "", enabled: s.enabled !== false,
    }] : []) : [],
    skipped: Array.isArray(v.skipped) ? v.skipped.flatMap(s => isRecord(s) && typeof s.name === "string" && s.name ? [{
      name: s.name.slice(0, 64), reason: typeof s.reason === "string" ? s.reason.slice(0, 40) : "unreadable",
    }] : []).slice(0, 100) : [],
  };
}

/** The switches a capabilities PATCH takes (Space owner, or the Chat's owner). */
export type CapabilityChange = {
  mcp_servers?: Record<string, boolean>;
  skills?: Record<string, boolean>;
  project_instructions?: boolean;
  project_skills?: Record<string, boolean>;
};

export type SpaceCapabilities = {
  runner: {
    kind: "registered" | "dedicated"; name: string; builtIn: boolean; online: boolean; platform: RunnerPlatform | null; tasks: TaskSupport;
    /** The runner can refuse a save of a file that changed since it was opened (`files_v1`; older runners can't). */
    filesCheck: boolean;
  } | null;
  /** When the runner last reported; null when it never did (older than 0.7.0). */
  reportedAt: string | null;
  mcp: { available: boolean; reason: string | null };
  mcpServers: McpServer[];
  skills: Skill[];
  skillIssues: number;
  /** Why the runner's config file can't be used (its servers and skills are off); null when it can. */
  configError: string | null;
  canManage: boolean;
  /** The assigned folder's instructions and skills; null from a server older than 0.7.7. */
  project: ProjectState | null;
};

const MCP_STATUSES: readonly McpStatus[] = ["configured", "ok", "error", "disabled"];

export function parseCapabilities(v: unknown): SpaceCapabilities | null {
  if (!isRecord(v) || !isRecord(v.mcp) || !Array.isArray(v.mcp_servers) || !Array.isArray(v.skills)) return null;
  const r = isRecord(v.runner) ? v.runner : null;
  return {
    runner: r && (r.kind === "registered" || r.kind === "dedicated")
      ? { kind: r.kind, name: text(r.name, 120) || "Runner", builtIn: r.built_in === true, online: r.online === true,
        platform: readRunnerPlatform(r.platform), tasks: parseTaskSupport(r.tasks), filesCheck: r.files_check === true } : null,
    reportedAt: text(v.reported_at, 64),
    mcp: { available: v.mcp.available === true, reason: text(v.mcp.reason, 400) },
    mcpServers: v.mcp_servers.flatMap(s => isRecord(s) && typeof s.name === "string" ? [{
      name: s.name.slice(0, 64),
      enabled: s.enabled !== false,
      status: MCP_STATUSES.includes(s.status as McpStatus) ? s.status as McpStatus : "configured",
      toolCount: count(s.tool_count) ?? (Array.isArray(s.tools) ? s.tools.length : 0),
      // A fixed reason code (the server normalizes anything else), shown as its sentence.
      reason: typeof s.reason === "string" && s.reason ? reasonLabel(s.reason) : null,
    }] : []),
    skills: v.skills.flatMap(s => isRecord(s) && typeof s.name === "string" ? [{
      name: s.name.slice(0, 64), description: text(s.description, 600) ?? "", enabled: s.enabled !== false,
    }] : []),
    skillIssues: Array.isArray(v.skill_issues) ? v.skill_issues.length : 0,
    configError: text(v.config_error, 400)?.split(/\r?\n/, 1)[0] || null,
    canManage: v.can_manage === true,
    project: parseProject(v.project),
  };
}

// ---------------------------------------------------------------- files

export type FileEntry = {
  name: string; type: "file" | "dir" | "symlink" | "other" | "unknown"; size: number | null;
  /** Last change, in milliseconds since the epoch; null when the runner didn't say (older than 0.7.5). */
  modified: number | null;
};
export type FileListing = { path: string; entries: FileEntry[]; truncated: boolean };
export type FilePreview = {
  path: string; text: string; truncated: boolean;
  /** Bytes of `text` (a whole file). */
  size: number | null;
  /** SHA-256 of the whole file as read: what a save sends back as the version it opened. Null for a cut file. */
  sha256: string | null;
  /** The file is whole, UTF-8 and fits what can be saved. */
  editable: boolean;
};
export type FileSaved = { path: string; bytes: number; sha256: string };
/** Why a save failed, where the server says so. */
export type SaveFailure = "file_changed" | "conflict_check_unsupported" | "file_too_large" | "runner_changed" | "runner_not_configured" | "workspace_path_unavailable";
export const SAVE_FAILURES: readonly SaveFailure[] = ["file_changed", "conflict_check_unsupported", "file_too_large", "runner_changed", "runner_not_configured", "workspace_path_unavailable"];
const SHA256 = /^[0-9a-f]{64}$/;
const ENTRY_TYPES: readonly FileEntry["type"][] = ["file", "dir", "symlink", "other", "unknown"];

export function parseListing(v: unknown): FileListing | null {
  if (!isRecord(v) || !Array.isArray(v.entries)) return null;
  return {
    path: text(v.path, 4096) ?? ".",
    truncated: v.truncated === true,
    entries: v.entries.flatMap(e => isRecord(e) && typeof e.name === "string" && e.name ? [{
      name: e.name.slice(0, 255),
      type: ENTRY_TYPES.includes(e.type as FileEntry["type"]) ? e.type as FileEntry["type"] : "unknown",
      size: count(e.size),
      modified: typeof e.modified === "number" && Number.isFinite(e.modified) && e.modified > 0 ? Math.round(e.modified * 1000) : null,
    }] : []),
  };
}

export function parsePreview(v: unknown): FilePreview | null {
  if (!isRecord(v) || typeof v.text !== "string") return null;
  const sha256 = typeof v.sha256 === "string" && SHA256.test(v.sha256) ? v.sha256 : null;
  const truncated = v.truncated === true;
  return {
    path: text(v.path, 4096) ?? "", text: v.text, truncated,
    size: count(v.size),
    sha256: truncated ? null : sha256,
    // An older server sends neither: the file can only be read there.
    editable: v.editable === true && !truncated && sha256 !== null,
  };
}

export function parseSaved(v: unknown): FileSaved | null {
  if (!isRecord(v) || typeof v.path !== "string" || typeof v.sha256 !== "string" || !SHA256.test(v.sha256)) return null;
  return { path: v.path.slice(0, 4096), bytes: count(v.bytes) ?? 0, sha256: v.sha256 };
}

// ---------------------------------------------------------------- usage

/** Token counters; null when no provider reported that counter. */
export type UsageTotals = {
  modelCalls: number;
  inputTokens: number | null;
  outputTokens: number | null;
  totalTokens: number | null;
  cachedInputTokens: number | null;
  reasoningTokens: number | null;
};

export function parseTotals(v: unknown): UsageTotals | null {
  if (!isRecord(v)) return null;
  const calls = count(v.model_calls);
  if (calls === null) return null;
  return {
    modelCalls: calls, inputTokens: count(v.input_tokens), outputTokens: count(v.output_tokens),
    totalTokens: count(v.total_tokens), cachedInputTokens: count(v.cached_input_tokens), reasoningTokens: count(v.reasoning_tokens),
  };
}

/** Which conversation's usage to read (its scope as `/v1/usage` takes it). */
export type UsageConversation =
  | { scope: "chat" }
  | { scope: "chat_thread"; threadId: string }
  | { scope: "room" | "thread"; spaceId: string; roomId: string };

export type PersonalUsage = {
  timeZone: string;
  today: UsageTotals;
  month: UsageTotals;
  conversation: { total: UsageTotals; runs: { runId: string; usage: UsageTotals }[] } | null;
};

export function parsePersonalUsage(v: unknown): PersonalUsage | null {
  if (!isRecord(v)) return null;
  const today = parseTotals(v.today), month = parseTotals(v.month);
  if (!today || !month) return null;
  const c = isRecord(v.conversation) ? v.conversation : null;
  const total = c ? parseTotals(c.total) : null;
  return {
    timeZone: text(v.time_zone, 64) ?? "UTC",
    today, month,
    conversation: c && total ? {
      total,
      runs: (Array.isArray(c.runs) ? c.runs : []).flatMap(r => {
        const usage = isRecord(r) ? parseTotals(r.usage) : null;
        return isRecord(r) && typeof r.run_id === "string" && usage ? [{ runId: r.run_id, usage }] : [];
      }),
    } : null,
  };
}

export type SpaceUsage = { total: UsageTotals; members: { userId: string; usage: UsageTotals }[] };

export function parseSpaceUsage(v: unknown): SpaceUsage | null {
  const total = isRecord(v) ? parseTotals(v.total) : null;
  if (!isRecord(v) || !total) return null;
  return {
    total,
    members: (Array.isArray(v.members) ? v.members : []).flatMap(m => {
      const usage = isRecord(m) ? parseTotals(m.usage) : null;
      return isRecord(m) && typeof m.user_id === "string" && usage ? [{ userId: m.user_id, usage }] : [];
    }),
  };
}

// ---------------------------------------------------------------- web

export type WebDevices = { paired: boolean; online: boolean };

export function parseWebDevices(v: unknown): WebDevices | null {
  if (!isRecord(v) || !Array.isArray(v.devices)) return null;
  return { paired: v.devices.length > 0, online: v.devices.some(d => isRecord(d) && d.online === true) };
}

/** The capabilities view may wait up to 10 seconds for the runner's project folder on the server. */
export const CAPABILITIES_DEADLINE_MS = 15_000;
/** The files reads wait up to 12 seconds for the runner on the server. */
const RUNNER_DEADLINE_MS = 20_000;

function parsed<T>(parse: (v: unknown) => T | null, v: unknown, what: string): T {
  const out = parse(v);
  if (out === null) throw new Error(`Metro sent ${what} this app can't read.`);
  return out;
}

export function inspectorApi(request: RequestFn) {
  return {
    async roomContext(spaceId: string, roomId: string, agentId?: string | null, signal?: AbortSignal): Promise<ContextBreakdown> {
      const q = agentId ? `?agent_id=${enc(agentId)}` : "";
      return parsed(parseContext, await request("GET", `/v1/spaces/${enc(spaceId)}/rooms/${enc(roomId)}/context${q}`, undefined, signal), "a context breakdown");
    },
    async chatContext(thread: string | null, signal?: AbortSignal): Promise<ContextBreakdown> {
      const q = thread ? `?thread=${enc(thread)}` : "";
      return parsed(parseContext, await request("GET", `/v1/chat/context${q}`, undefined, signal), "a context breakdown");
    },
    async spaceCapabilities(spaceId: string, signal?: AbortSignal): Promise<SpaceCapabilities> {
      return parsed(parseCapabilities, await request("GET", `/v1/spaces/${enc(spaceId)}/capabilities`, undefined, signal, CAPABILITIES_DEADLINE_MS), "capabilities");
    },
    /** Owner only: turns MCP servers, skills and the project's instructions and skills on or off for this Space. */
    async setSpaceCapabilities(spaceId: string, change: CapabilityChange): Promise<SpaceCapabilities> {
      return parsed(parseCapabilities, await request("PATCH", `/v1/spaces/${enc(spaceId)}/capabilities`, change, undefined, CAPABILITIES_DEADLINE_MS), "capabilities");
    },
    async spaceFiles(spaceId: string, path: string, signal?: AbortSignal): Promise<FileListing> {
      return parsed(parseListing, await request("GET", `/v1/spaces/${enc(spaceId)}/files?path=${enc(path)}`, undefined, signal, RUNNER_DEADLINE_MS), "a folder listing");
    },
    async spaceFileContent(spaceId: string, path: string, signal?: AbortSignal): Promise<FilePreview> {
      return parsed(parsePreview, await request("GET", `/v1/spaces/${enc(spaceId)}/files/content?path=${enc(path)}`, undefined, signal, RUNNER_DEADLINE_MS), "a file preview");
    },
    /**
     * Saves one file on the Space's runner (any member). `expectedSha256` is
     * the version that was opened: the runner refuses (409 `file_changed`)
     * if the file changed since. Null overwrites without the check.
     */
    async saveSpaceFile(spaceId: string, path: string, content: string, expectedSha256: string | null, signal?: AbortSignal): Promise<FileSaved> {
      const body = { path, content, ...(expectedSha256 ? { expected_sha256: expectedSha256 } : {}) };
      return parsed(parseSaved, await request("PUT", `/v1/spaces/${enc(spaceId)}/files/content`, body, signal, RUNNER_DEADLINE_MS), "a saved file");
    },
    async personalUsage(timeZone: string, conversation: UsageConversation | null, signal?: AbortSignal): Promise<PersonalUsage> {
      const q = new URLSearchParamsLite();
      q.add("time_zone", timeZone);
      if (conversation) {
        q.add("scope", conversation.scope);
        if (conversation.scope === "chat_thread") q.add("thread_id", conversation.threadId);
        if (conversation.scope === "room" || conversation.scope === "thread") {
          q.add("space_id", conversation.spaceId);
          q.add("room_id", conversation.roomId);
        }
      }
      return parsed(parsePersonalUsage, await request("GET", `/v1/usage?${q}`, undefined, signal), "usage");
    },
    /** Owner only (members get 403). */
    async spaceUsage(spaceId: string, signal?: AbortSignal): Promise<SpaceUsage> {
      return parsed(parseSpaceUsage, await request("GET", `/v1/spaces/${enc(spaceId)}/usage`, undefined, signal), "Space usage");
    },
    async webDevices(signal?: AbortSignal): Promise<WebDevices> {
      return parsed(parseWebDevices, await request("GET", "/v1/web-devices", undefined, signal), "web devices");
    },
  };
}

/** A query string without relying on URLSearchParams being present in every host. */
class URLSearchParamsLite {
  private parts: string[] = [];
  add(key: string, value: string) { this.parts.push(`${enc(key)}=${enc(value)}`); }
  toString() { return this.parts.join("&"); }
}
