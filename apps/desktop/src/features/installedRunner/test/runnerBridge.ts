// The fake desktop bridge extended with the `/v1/local-tools/runner…` routes
// the launcher forwards to desktop_tools: this computer's runner, its Space
// folders and its runner config (MCP servers and skills). Shared by
// InstalledRunner.test.tsx and the screenshot capture's fixture shots
// (dev/screenshots/fixture-shots.tsx.in). Fake tokens only.

import { header, world } from "../../../../test/fakeServer";
import { BRIDGE, BRIDGE_TOKEN, fakeBridge } from "../../../device/test/fakeBridge";

export type F = ReturnType<typeof world>;
type Req = { method: string; url: string; headers: Record<string, string>; body?: string | null };

export const ROOT = "/home/me/.config/metro-desktop/local-tools/runner/0123456789abcdef/spaces";

export type Opts = {
  /** MCP servers and a skills folder already in the runner config. */
  config?: { mcp?: Record<string, { argv: string[]; timeout_secs?: number; env?: Record<string, string> }>; skillsDir?: string; skills?: { name: string; description: string }[] };
  requested?: boolean; available?: boolean; state?: string; canReconnect?: boolean; legacy?: boolean; unavailableFor?: string; unconfirmedName?: string; detail?: string };

/** The fake bridge plus the personal runner routes. */
export function bridgeWithRunner(f: F, runnerId: string | null, name: string, opts: Opts = {}) {
  const b = fakeBridge(f);
  const log: { method: string; path: string; body: string | null | undefined }[] = [];
  const t = { log };
  const folders = new Map<string, string>();
  const problems = new Map<string, string>();
  const configRoot = "/v1/local-tools/runner/config";
  const mcp = new Map<string, { argv: string[]; timeout_secs?: number; env?: Record<string, string> }>();
  const configLive = { reason: null as string | null };
  let skillsDir: string | null = opts.config?.skillsDir ?? null;
  for (const [name, server] of Object.entries(opts.config?.mcp ?? {})) mcp.set(name, server);
  const config = () => ({
    error: null, path: "/mock/config.json",
    mcp_note: "MCP works only while this runner serves exactly one Space.",
    default_timeout_secs: 60, max_timeout_secs: 90, skills_dir: skillsDir,
    skills: skillsDir ? opts.config?.skills ?? [{ name: "pdf", description: "Read PDFs." }] : [],
    skill_issues: skillsDir && !opts.config?.skills ? ["broken: No SKILL.md."] : [],
    mcp_servers: [...mcp].map(([name, s]) => ({
      name, argv: s.argv, timeout_secs: s.timeout_secs ?? null, env_keys: Object.keys(s.env ?? {}),
      status: configLive.reason ? "error" : "ok", tool_count: 2, reason: configLive.reason,
    })),
  });
  const st = { state: opts.state ?? "online", canReconnect: opts.canReconnect ?? false, runnerId, delay: 0, status: 200, available: opts.available ?? true };
  const status = () => ({
    marker: opts.requested === false ? "absent" : "accepted",
    marker_detail: null,
    available: st.available,
    state: !st.available ? "unavailable" : st.state,
    detail: opts.detail ?? (st.state === "revoked" ? "This computer's runner is no longer accepted by the local Metro server." : null),
    runner: !st.available || !st.runnerId ? null : { id: st.runnerId, name },
    ...(opts.unconfirmedName && !st.runnerId ? { unconfirmed_name: opts.unconfirmedName } : {}),
    spaces_folder: !st.available ? null : ROOT,
    tools: ["workspace.list", "workspace.read"],
    can_set_up: st.state === "not_set_up",
    can_reconnect: st.canReconnect,
  });
  const handle = (req: Req) => {
    const path = new URL(req.url).pathname;
    log.push({ method: req.method, path, body: req.body });
    if (header(req as any, "authorization") !== `Bearer ${BRIDGE_TOKEN}`) return { status: 401, body: { error: { code: "unauthorized", message: "Unauthorized." } } };
    if (opts.legacy && path.startsWith("/v1/local-tools/runner")) return { status: 404, body: { error: { code: "not_found", message: "unknown path" } } };
    if (req.method === "GET" && path === configRoot) return { status: 200, body: config() };
    if (path.startsWith(`${configRoot}/`) && (req.method === "PUT" || req.method === "DELETE")) {
      if (req.method === "DELETE" && req.body?.trim()) return { status: 422, body: { error: { code: "invalid", message: "No body expected." } } };
      const body = JSON.parse(req.body ?? "{}");
      const name = path.split("/").at(-1)!;
      if (path === `${configRoot}/skills`) skillsDir = body.path ?? null;
      else if (req.method === "DELETE") mcp.delete(name);
      else mcp.set(name, { ...body, env: body.env ?? mcp.get(name)?.env });
      return { status: 200, body: config() };
    }
    if (path === "/v1/local-tools/runner" && req.method === "GET") {
      if (opts.unavailableFor && b.state.session?.account_id === opts.unavailableFor) {
        return { status: 200, body: { ...status(), available: false, runner: null, state: "unavailable" } };
      }
      const body = st.status === 200 ? status() : { error: { code: "unavailable", message: "try again" } };
      return { status: st.status, body, ...(st.delay ? { delay: st.delay } : {}) };
    }
    if (path === "/v1/local-tools/runner/setup" && req.method === "POST" && st.state === "not_set_up") {
      st.runnerId = f.addRunner(name, "personal", b.state.session!.account_id).id;
      st.state = "online";
      return { status: 200, body: status() };
    }
    if (path === "/v1/local-tools/runner/forget" && req.method === "POST") {
      if (JSON.parse(req.body ?? "{}").runner_id !== st.runnerId) return { status: 409, body: { error: { code: "runner_changed", message: "changed" } } };
      st.runnerId = null;
      st.state = "not_set_up";
      return { status: 200, body: status() };
    }
    if (path === "/v1/local-tools/runner/reconnect" && req.method === "POST") {
      st.state = "online";
      st.canReconnect = false;
      return { status: 200, body: status() };
    }
    const m = /^\/v1\/local-tools\/runner\/spaces\/([^/]+)\/folder$/.exec(path);
    if (m && ["POST", "PUT", "DELETE"].includes(req.method)) {
      const sid = m[1]!;
      const attached = f.state.attached.get(sid) === st.runnerId;
      if (req.method === "PUT") {
        if (!attached) return { status: 409, body: { error: { code: "not_attached", message: "This runner is no longer attached." } } };
        const body = JSON.parse(req.body ?? "{}");
        if (!body.path?.startsWith("/")) return { status: 422, body: { error: { code: "folder_not_absolute", message: "Enter an absolute folder path." } } };
        if (body.path === "/home/me/overlap") return { status: 422, body: { error: { code: "folder_overlaps", message: "That folder overlaps another Space’s folder." } } };
        folders.set(sid, body.path);
      }
      if (req.method === "DELETE") folders.delete(sid);
      const defaultFolder = `${ROOT}/${sid}`;
      return { status: 200, body: {
        space_id: sid, folder: folders.get(sid) ?? defaultFolder, default_folder: defaultFolder,
        custom: folders.has(sid), folder_problem: folders.has(sid) ? problems.get(sid) ?? null : null, ...(req.method === "DELETE" ? {} : { attached }),
        tools: ["workspace.list", "workspace.read", "workspace.write", "workspace.shell"],
      } };
    }
    if (path === "/v1/local-tools/runner/folders" && req.method === "GET") {
      return { status: 200, body: { folders: [...folders].map(([space_id, folder]) => ({ space_id, folder })) } };
    }
    if (path === "/v1/local-tools") return { status: 200, body: { available: true, reason: null, spaces: [] } };
    return { status: 404, body: { error: { code: "not_found", message: "unknown path" } } };
  };
  const network: Record<string, (req: Req) => unknown> = {};
  for (const method of ["GET", "POST", "PUT", "DELETE"]) {
    const inner = (b.network as any)[`${method} ${BRIDGE}/v1/*`];
    network[`${method} ${BRIDGE}/v1/*`] = (req: Req) => (new URL(req.url).pathname.startsWith("/v1/local-tools") ? handle(req) : inner(req));
  }
  return { log, network, st, folders, problems, configLive };
}

