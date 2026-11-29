import { BridgeError, scrub } from "../../device/bridge";
import { localRunnerCall } from "../localtools/localTools";

export const configPath = "/v1/local-tools/runner/config";
export const serverName = /^[a-z0-9_-]{1,40}$/;
export const envName = /^(?!METRO_)[a-z_][a-z0-9_]{0,127}$/i;

export type McpServer = {
  name: string; argv: string[]; timeout: number | null; envKeys: string[];
  status: string; count: number | null; reason: string | null;
};
export type RunnerConfig = {
  error: string | null; note: string; servers: McpServer[]; skillsDir: string | null;
  skills: { name: string; description: string }[]; issues: string[];
  defaultTimeout: number; maxTimeout: number;
};
export type ServerBody = { argv: string[]; timeout_secs?: number; env?: Record<string, string> };
export type ConfigCall = (method: "GET" | "PUT" | "DELETE", path: string, body?: ServerBody | { path: string }) => Promise<unknown>;
export const runnerConfigCall = (): ConfigCall | null => localRunnerCall();

const obj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const string = (v: unknown) => typeof v === "string" ? v : null;
const strings = (v: unknown): v is string[] => Array.isArray(v) && v.every(x => typeof x === "string");
const safe = (v: unknown) => typeof v === "string" ? scrub(v) : null;
const count = (v: unknown): number | null => typeof v === "number" && Number.isSafeInteger(v) && v >= 0 ? v : null;

// The runner reports only these fixed categories, never the server's own text.
const REASONS: Record<string, string> = {
  start_failed: "The server couldn’t be started.",
  initialize_failed: "The server failed to initialize.",
  protocol_version: "The server negotiated an unsupported MCP protocol version.",
  timed_out: "The server timed out.",
  exited: "The server exited before answering.",
  list_failed: "Listing its tools failed.",
  call_failed: "A tool call failed.",
  invalid_output: "The server sent output that isn’t valid MCP.",
  stopped: "Stopped when the runner stopped.",
  failed: "The last session failed.",
  sandbox_required: "Needs METRO_SANDBOX=docker on this runner.",
  disabled: "This runner won’t start it.",
};

function statusReason(value: unknown): string | null {
  if (typeof value !== "string") return null;
  if (Object.hasOwn(REASONS, value)) return REASONS[value];
  const line = value.split(/\r?\n/, 1)[0];
  // Protocol errors can contain free text supplied by the MCP process.
  // Keep the method and code; the process's message is not configuration.
  const rpc = /^MCP (initialize|tools\/list|tools\/call) failed: \[-?\d+\]/.exec(line);
  if (rpc) return rpc[0];
  if (line.startsWith("server negotiated unsupported MCP protocol version")) {
    return "The server negotiated an unsupported MCP protocol version.";
  }
  return scrub(line);
}

export function parseRunnerConfig(value: unknown): RunnerConfig {
  const bad = () => new BridgeError("protocol", "Metro’s helper sent runner configuration this app doesn’t understand.");
  if (!obj(value) || !Array.isArray(value.mcp_servers) || !Array.isArray(value.skills) || !strings(value.skill_issues)) throw bad();
  const defaultTimeout = count(value.default_timeout_secs), maxTimeout = count(value.max_timeout_secs);
  if (!defaultTimeout || !maxTimeout || defaultTimeout > maxTimeout) throw bad();
  const servers = value.mcp_servers.map((s: unknown): McpServer => {
    if (!obj(s) || typeof s.name !== "string" || !serverName.test(s.name) || !strings(s.argv) || !s.argv.length || !strings(s.env_keys)) throw bad();
    return {
      name: s.name, argv: s.argv, envKeys: s.env_keys, timeout: count(s.timeout_secs),
      status: s.status === "ok" ? "Ready" : s.status === "error" ? "Error" : s.status === "disabled" ? "Disabled" : "Configured",
      count: count(s.tool_count), reason: statusReason(s.reason),
    };
  });
  const skills = value.skills.map((s: unknown) => {
    if (!obj(s) || typeof s.name !== "string" || typeof s.description !== "string") throw bad();
    return { name: s.name, description: s.description };
  });
  return {
    servers, skills, skillsDir: string(value.skills_dir), issues: value.skill_issues.map(scrub),
    error: safe(value.error), defaultTimeout, maxTimeout,
    note: safe(value.mcp_note) ?? "MCP works only while this runner serves exactly one Space.",
  };
}
