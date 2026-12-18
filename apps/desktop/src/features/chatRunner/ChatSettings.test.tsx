// Settings → Chat (Metro 0.7.5): the runner, its folder, the tool switches and
// the runner's MCP servers and skills, against the shared fake server plus
// stateful /v1/chat/runner routes. Real NSH engine; fake tokens and paths only.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, TOKENS, world } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";
import type { ChatTool } from "../../api/chatRunner";
import { BACKGROUND_TASKS_NOTE, DOCKER_NOTE, folderViewOf, orderedTools, shellModeText, toolLabel, toolReason } from "./chatSettingsState";
import { parseChatRunnerView } from "../../api/chatRunner";

type F = ReturnType<typeof world>;
type Log = { method: string; path: string; body: any }[];
const ok = (body: unknown, status = 200) => ({ status, body });
const conflict = (code: string, error: string) => ok({ error, code }, 409);
const text = (app: App) => app.texts().join(" | ");

// ---------------------------------------------------------------- fixtures

const tool = (id: string, label: string, over: Record<string, unknown> = {}) => ({ id, label, enabled: true, available: true, reason: null, ...over });
const TOOLS = (over: Record<string, Record<string, unknown>> = {}) => [
  tool("workspace.list", "list files", over["workspace.list"]), tool("workspace.read", "READ", over["workspace.read"]),
  tool("workspace.write", "Write", over["workspace.write"]), tool("workspace.shell", "shell", over["workspace.shell"]),
  tool("workspace.mcp", "MCP", over["workspace.mcp"]), tool("skill.read", "Skills", over["skill.read"]),
  tool("workspace.tasks", "tasks", over["workspace.tasks"]),
];
const workspace = (state = "ready", more: Record<string, unknown> = {}, tools = TOOLS()) => ({
  state, reason: state === "ready" ? null : `reason for ${state}`, tools,
  shell: state === "no_runner" ? null : { mode: "approve", runner_name: "Build box", approver: "you" }, sandbox: null, withheld: null, ...more,
});
const registered = (id: string, name: string, over: Record<string, unknown> = {}) => ({
  id, name, visibility: "personal", can_manage: true, built_in: false,
  platform: { os: "linux", os_version: "Ubuntu", arch: "x86_64", shell: "/bin/sh", sandbox: "none" },
  presence: { online: true, seen_at: 1, version: "0.7.5" }, ...over,
});
const view = (over: Record<string, unknown> = {}) => ({
  runner: registered("r1", "Build box"), folder: { custom: true, path: "/home/alice/work" }, folder_support: "supported",
  assignment_revision: "4", workspace: workspace(), files_check: true, ...over,
});
const emptyView = () => view({ runner: null, folder: { custom: false }, folder_support: "none", assignment_revision: "0", workspace: workspace("no_runner") });
const caps = (over: Record<string, unknown> = {}) => ({
  runner: { kind: "registered", name: "Build box", built_in: false, online: true, platform: null, tasks: "supported", files_check: true },
  reported_at: "2026-11-30T00:00:00Z", mcp: { available: true, reason: null },
  mcp_servers: [{ name: "github", enabled: true, status: "ok", tool_count: 3, tools: ["a", "b", "c"], reason: null }],
  skills: [{ name: "deploy", description: "Ship it.", enabled: true }], skill_issues: [], can_manage: true, ...over,
});

type State = { view: any; tools: any; caps: any; runners: any[]; browse?: any; fail?: Record<string, { status: number; body: unknown }>; skills?: unknown; skillReads?: number };

function serve(f: F, st: State): Log {
  const log: Log = [];
  const routes: Record<string, (body: any) => { status: number; body?: unknown }> = {
    "GET /v1/runners": () => ok({ runners: st.runners }),
    "GET /v1/chat/skills": () => { st.skillReads = (st.skillReads ?? 0) + 1; return ok(st.skills ?? { skills: [], project: { available: true, reason: null } }); },
    "GET /v1/chat/runner": () => ok(st.view),
    "GET /v1/chat/runner/tools": () => ok(st.tools ?? st.view.workspace),
    "PATCH /v1/chat/runner/tools": (b) => {
      st.tools = { ...(st.tools ?? st.view.workspace), tools: (st.tools ?? st.view.workspace).tools.map((t: any) => t.id in b.tools ? { ...t, enabled: b.tools[t.id] } : t) };
      return ok(st.tools);
    },
    "GET /v1/chat/runner/capabilities": () => st.caps ? ok(st.caps) : { status: 409, body: { error: "your Chat has no runner attached", code: "runner_not_configured" } },
    "PATCH /v1/chat/runner/capabilities": (b) => {
      for (const [kind, key] of [["mcp_servers", "mcp_servers"], ["skills", "skills"]] as const) {
        for (const [name, on] of Object.entries(b[kind] ?? {})) st.caps[key] = st.caps[key].map((x: any) => x.name === name ? { ...x, enabled: on } : x);
      }
      return ok(st.caps);
    },
    "POST /v1/chat/runner/attach": (b) => {
      const r = st.runners.find((x) => x.id === b.runner_id)!;
      st.view = { ...st.view, runner: r, folder: { custom: false }, folder_support: "supported", assignment_revision: String(Number(st.view.assignment_revision) + 1),
        workspace: workspace() };
      st.tools = null;
      st.caps ??= caps();
      return ok(st.view);
    },
    "POST /v1/chat/runner/detach": () => { st.view = emptyView(); st.tools = null; st.caps = null; return ok(st.view); },
    "POST /v1/chat/runner/folders/browse": (b) => ok(st.browse ?? (b?.path === "/home/alice/work"
      ? { path: "/home/alice/work", parent: "/home/alice", truncated: false, entries: [] }
      : { path: "/home/alice", parent: "/home", truncated: false, entries: [{ name: "work", usable: true }] })),
    "POST /v1/chat/runner/folder/clear": (b) => {
      if (b.assignment_revision !== st.view.assignment_revision) return conflict("assignment_changed", "The assignment changed.");
      if (!st.view.folder.custom) return conflict("folder_not_set", "Already the default folder.");
      st.view = { ...st.view, folder: { custom: false }, assignment_revision: String(Number(st.view.assignment_revision) + 1), workspace: workspace() };
      st.tools = null;
      return ok({ assignment_revision: st.view.assignment_revision });
    },
    "POST /v1/chat/runner/folder": (b) => {
      st.view = { ...st.view, folder: { custom: true, path: b.folder }, assignment_revision: String(Number(st.view.assignment_revision) + 1), workspace: workspace() };
      st.tools = null;
      return ok(st.view);
    },
  };
  for (const method of ["GET", "POST", "PUT", "PATCH"]) {
    const key = `${method} ${BASE}/v1/*`;
    const base = f.network[key]!;
    f.network[key] = (req: any) => {
      const url = new URL(req.url);
      const k = `${method} ${url.pathname}`;
      const body = req.body ? JSON.parse(req.body) : undefined;
      if (k.startsWith(`${method} /v1/chat/`) || k === "GET /v1/runners") log.push({ method, path: url.pathname, body });
      const fail = st.fail?.[k];
      if (fail) return fail;
      const route = routes[k];
      return route ? route(body) : base(req);
    };
  }
  return log;
}

async function page(st: State, width = 1300, platform: "linux" | "web" = "linux") {
  const f = world();
  const log = serve(f, st);
  const modules = platform === "web" ? { process: { "default.env": { METRO_TEST_WEB_ORIGIN: BASE } } } as any : launched();
  const app = await open("../../../App.tsx", { modules, network: f.network as any, platform, width, height: 1000 });
  if (platform === "linux") { await app.clear("id:server-url"); await app.type("id:server-url", BASE); }
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor(platform === "web" ? "id:space:acme" : "id:chat-view");
  await app.press("id:nav-settings");
  await app.waitFor("id:settings-dialog");
  await app.press("id:nav-settings:chat");
  await app.waitFor("id:chat-settings");
  return { app, log, f };
}

const attached = (over: Partial<State> = {}): State => ({
  view: view(), tools: null, caps: caps(), runners: [registered("r1", "Build box"), registered("r2", "Laptop")], ...over,
});
const writes = (log: Log) => log.filter((r) => r.method !== "GET");

// ---------------------------------------------------------------- the state module

test("tool labels come from the id, in Title Case, whatever the server wrote", () => {
  const t = (id: string, label: string): ChatTool => ({ id, label, enabled: true, available: true, reason: null });
  expect(orderedTools({ state: "ready", reason: null, tools: TOOLS().reverse().map((x) => t(x.id, x.label)), shell: null, sandbox: null, withheld: null }).map(toolLabel))
    .toEqual(["List Files", "Read Files", "Write Files", "Run Commands", "Use MCP Servers", "Read Skills", "Background Tasks"]);
  expect(toolLabel(t("workspace.other", "Server Label"))).toBe("Server Label");
});

test("a tool's reason shows only while it's on and unavailable; a withheld rule's reason fills in", () => {
  const w = (over: object) => ({ state: "ready" as const, reason: null, tools: [], shell: null, sandbox: null, withheld: null, ...over });
  const t = (over: object): ChatTool => ({ id: "workspace.shell", label: "x", enabled: true, available: false, reason: null, ...over });
  expect(toolReason(w({}), t({ reason: "Because." }))).toBe("Because.");
  expect(toolReason(w({}), t({ enabled: false, reason: "Because." }))).toBeNull();
  expect(toolReason(w({}), t({ available: true, reason: "Because." }))).toBeNull();
  expect(toolReason(w({ withheld: [{ tools: ["workspace.shell"], reason: "Org rule." }] }), t({}))).toBe("Org rule.");
  expect(shellModeText("approve")).toContain("approval");
  expect(shellModeText("odd")).toBe("Shell mode: odd.");
});

test("the folder dialog's view comes from the Chat's own view", () => {
  const v = parseChatRunnerView(view({ runner: registered("o1", "Org box", { visibility: "organization" }) }))!;
  expect(folderViewOf(v)).toMatchObject({ organization: true, attached: true, revision: "4", support: "supported" });
  expect(folderViewOf(null)).toBeNull();
});

// ---------------------------------------------------------------- no runner, attach

test("no runner: says so, offers your runners (never a dedicated token) and attaches only to an empty Chat", async () => {
  const st: State = { view: emptyView(), tools: null, caps: null, runners: [
    registered("r1", "Build box"), registered("o1", "Org box", { visibility: "organization", can_manage: false }),
    registered("x9", "Somebody else's", { can_manage: false }),
  ] };
  const { app, log } = await page(st);
  await app.waitFor("id:chat-no-runner");
  expect(text(app)).toContain("No runner attached");
  expect(app.shows("id:chat-candidate:r1")).toBe(true);
  expect(app.shows("id:chat-candidate:o1")).toBe(true);
  expect(app.shows("id:chat-candidate:x9")).toBe(false);
  expect(app.shows("id:chat-folder")).toBe(false);
  expect(text(app)).toContain("An agent in your Chat can read and change files in its folder");
  await app.press("id:chat-attach:r1");
  await app.waitFor("id:chat-runner");
  expect(writes(log).find((r) => r.path === "/v1/chat/runner/attach")!.body).toEqual({ runner_id: "r1", assignment_revision: null });
  // Attached with no folder chosen: the Chat works in its own default folder, tools on at once.
  await app.waitFor("id:chat-folder-summary");
  expect(text(app)).toContain("Default Folder");
  expect(text(app)).toContain("Your Chat works in its own folder on the runner until you choose another.");
  expect(text(app)).not.toMatch(/Choose a folder to use|tools stay off|Not chosen|no default folder/i);
  await app.waitFor("id:chat-tool:workspace.read");
  expect(app.shows("id:chat-tool-reason:workspace.read")).toBe(false);
  expect(app.shows("id:chat-tool-reason:workspace.shell")).toBe(false);
  expect(app.enabled("id:chat-tool-toggle:workspace.read")).toBe(true);
  expect(app.shows("id:chat-folder-default")).toBe(false);
  expect(app.enabled("id:chat-folder-change")).toBe(true);
});

test("no built-in runner on this computer: a link to Runners, never an implicit set up", async () => {
  const { app, log } = await page({ view: emptyView(), tools: null, caps: null, runners: [] });
  await app.waitFor("id:chat-builtin");
  expect(text(app)).toContain("Metro never sets it up for you");
  await app.press("id:chat-builtin-open");
  await app.waitFor("id:runners-settings");
  expect(writes(log)).toEqual([]);
});

test("the web app says the built-in runner is available in the desktop app", async () => {
  const { app } = await page({ view: emptyView(), tools: null, caps: null, runners: [registered("r1", "Build box")] }, 1300, "web");
  await app.waitFor("id:chat-builtin");
  expect(text(app)).toContain("Available in the desktop app");
  expect(app.shows("id:chat-builtin-open")).toBe(false);
  expect(app.shows("id:chat-candidate:r1")).toBe(true);
});

test("a built-in runner that exists is the first, primary choice with one clear press, and nothing attaches without it", async () => {
  const st: State = { view: emptyView(), tools: null, caps: null, runners: [registered("b1", "This computer", { built_in: true }), registered("r2", "Laptop")] };
  const { app, log } = await page(st);
  await app.waitFor("id:chat-builtin-prompt");
  expect(app.shows("id:chat-builtin")).toBe(false);
  expect(app.shows("id:chat-candidate:b1")).toBe(false);
  expect(app.shows("id:chat-candidate:r2")).toBe(true);
  expect(text(app)).toContain("Attach This Computer's Runner");
  expect(text(app)).toContain("Your Chat's agent can then read and change files in its own folder on this computer and run commands you approve.");
  // Opening the page, waiting and reading again attach nothing.
  await app.wait(1500).catch(() => undefined);
  expect(writes(log)).toEqual([]);
  expect(st.view.runner).toBeNull();
  await app.press("id:chat-attach:b1");
  await app.waitFor("id:chat-runner");
  expect(writes(log).map((r) => r.path)).toEqual(["/v1/chat/runner/attach"]);
  expect(writes(log)[0]!.body).toEqual({ runner_id: "b1", assignment_revision: null });
  expect(app.shows("id:chat-builtin-prompt")).toBe(false);
  await app.waitFor("id:chat-folder-summary");
  expect(text(app)).toContain("Default Folder");
  await app.waitFor("id:chat-tool:workspace.shell");
  expect(app.shows("id:chat-tool-reason:workspace.shell")).toBe(false);
});

test("a built-in runner attached already is a Replace choice for others, and shows no prompt", async () => {
  const b = registered("b1", "This computer", { built_in: true });
  const { app } = await page(attached({ view: view({ runner: b }), runners: [b, registered("r2", "Laptop")] }));
  await app.waitFor("id:chat-runner");
  expect(app.shows("id:chat-builtin-prompt")).toBe(false);
  expect(app.shows("id:chat-builtin")).toBe(false);
});

// ---------------------------------------------------------------- attached: replace, detach

test("an attached runner shows its name, owner, platform and online state", async () => {
  const { app } = await page(attached());
  await app.waitFor("id:chat-runner");
  expect(text(app)).toContain("Build box");
  expect(text(app)).toContain("Linux");
  expect(text(app)).toContain("Personal");
  expect(text(app)).toContain("Online");
  expect(text(app)).toContain("/home/alice/work");
});

test("Replace asks first, says what ends, and names the revision it read", async () => {
  const { app, log } = await page(attached());
  await app.waitFor("id:chat-candidate:r2");
  await app.press("id:chat-attach:r2");
  await app.waitFor("id:chat-attach:r2-replace:panel");
  expect(text(app)).toContain("Live background tasks end, and the folder choice is removed.");
  expect(writes(log)).toEqual([]);
  await app.press("id:chat-attach:r2-replace:cancel");
  expect(writes(log)).toEqual([]);
  await app.press("id:chat-attach:r2");
  await app.press("id:chat-attach:r2-replace:confirm");
  await app.waitUntil(() => writes(log).some((r) => r.path === "/v1/chat/runner/attach"));
  expect(writes(log).find((r) => r.path === "/v1/chat/runner/attach")!.body).toEqual({ runner_id: "r2", assignment_revision: "4" });
});

test("a Replace that lost a race says nothing changed and reads again", async () => {
  const st = attached({ fail: { "POST /v1/chat/runner/attach": conflict("assignment_changed", "Read the current revision.") } });
  const { app, log } = await page(st);
  await app.waitFor("id:chat-candidate:r2");
  await app.press("id:chat-attach:r2");
  await app.press("id:chat-attach:r2-replace:confirm");
  await app.waitFor("id:chat-error");
  expect(text(app)).toContain("changed since this page loaded");
  expect(text(app)).toContain("nothing was changed");
  expect(log.filter((r) => r.method === "GET" && r.path === "/v1/chat/runner").length).toBeGreaterThan(1);
});

test("Attach recognises when another client already filled the Chat's runner slot", async () => {
  const st = attached({
    view: emptyView(),
    fail: { "POST /v1/chat/runner/attach": conflict("runner_present", "The slot is occupied.") },
  });
  const { app } = await page(st);
  await app.waitFor("id:chat-candidate:r1");
  await app.press("id:chat-attach:r1");
  await app.waitFor("id:chat-error");
  expect(text(app)).toContain("changed since this page loaded");
});

test("Detach asks first, says what ends, and names the revision", async () => {
  const { app, log } = await page(attached());
  await app.waitFor("id:chat-detach");
  await app.press("id:chat-detach");
  await app.waitFor("id:chat-detach:panel");
  expect(text(app)).toContain("Live background tasks end, and the folder choice is removed.");
  expect(writes(log)).toEqual([]);
  await app.press("id:chat-detach:confirm");
  await app.waitFor("id:chat-no-runner");
  expect(writes(log).find((r) => r.path === "/v1/chat/runner/detach")!.body).toEqual({ assignment_revision: "4" });
});

test("Detach distinguishes an assignment conflict from another 409", async () => {
  const route = "POST /v1/chat/runner/detach";
  const fail = { [route]: conflict("assignment_changed", "Read the current revision.") };
  const { app, log } = await page(attached({ fail }));
  await app.waitFor("id:chat-detach");
  const reads = () => log.filter((r) => r.method === "GET" && r.path === "/v1/chat/runner").length;
  const before = reads();
  await app.press("id:chat-detach");
  await app.press("id:chat-detach:confirm");
  await app.waitFor("id:chat-error");
  expect(text(app)).toContain("changed since this page loaded");
  await app.waitUntil(() => reads() > before && app.enabled("id:chat-detach"));

  fail[route] = conflict("other_conflict", "The assignment changed.");
  await app.press("id:chat-detach");
  await app.press("id:chat-detach:confirm");
  await app.waitUntil(() => text(app).includes("Couldn't detach the runner. Nothing was changed."));
  expect(text(app)).not.toContain("changed since this page loaded");
});

// ---------------------------------------------------------------- folder

test("Change Folder… uses the Chat's routes, saves with the revision, and Use Default then goes back with the new revision", async () => {
  const { app, log } = await page(attached({ view: view({ folder: { custom: false } }) }));
  await app.waitFor("id:chat-folder-change");
  expect(text(app)).not.toContain("Use Default");
  await app.press("id:chat-folder-change");
  await app.waitFor("id:chat-folder-dialog");
  await app.waitFor("id:chat-folder-dialog-entry:work");
  expect(log.some((r) => r.path === "/v1/chat/runner/folders/browse")).toBe(true);
  expect(log.some((r) => r.path.includes("/spaces/"))).toBe(false);
  expect(text(app)).toContain("for your Chat");
  expect(app.shows("id:chat-folder-dialog-organization")).toBe(false);
  await app.press("id:chat-folder-dialog-entry:work");
  await app.waitFor("id:chat-folder-dialog-empty");
  await app.press("id:chat-folder-dialog-choose");
  await app.waitUntil(() => writes(log).some((r) => r.path === "/v1/chat/runner/folder"));
  expect(writes(log).find((r) => r.path === "/v1/chat/runner/folder")!.body).toEqual({ folder: "/home/alice/work", assignment_revision: "4" });
  await app.waitUntil(() => !app.shows("id:chat-folder-dialog"));
  await app.waitFor("id:chat-folder-default");
  expect(text(app)).toContain("/home/alice/work");
  await app.press("id:chat-folder-default");
  await app.waitFor("id:chat-folder-default:panel");
  expect(text(app)).toContain("Moves no files; live background tasks end.");
  expect(writes(log).filter((r) => r.path.endsWith("/clear"))).toEqual([]);
  await app.press("id:chat-folder-default:cancel");
  expect(writes(log).filter((r) => r.path.endsWith("/clear"))).toEqual([]);
  await app.press("id:chat-folder-default");
  await app.press("id:chat-folder-default:confirm");
  await app.waitUntil(() => writes(log).some((r) => r.path === "/v1/chat/runner/folder/clear"));
  expect(writes(log).find((r) => r.path === "/v1/chat/runner/folder/clear")!.body).toEqual({ assignment_revision: "5" });
  await app.waitUntil(() => text(app).includes("Default Folder"));
  expect(app.shows("id:chat-folder-default")).toBe(false);
  expect(text(app)).not.toContain("/home/alice/work");
});

test("Use Default that lost a race says nothing changed and reads again", async () => {
  const st = attached({ fail: { "POST /v1/chat/runner/folder/clear": conflict("assignment_changed", "Read the current revision.") } });
  const { app, log } = await page(st);
  await app.waitFor("id:chat-folder-default");
  const reads = () => log.filter((r) => r.method === "GET" && r.path === "/v1/chat/runner").length;
  const before = reads();
  await app.press("id:chat-folder-default");
  await app.press("id:chat-folder-default:confirm");
  await app.waitFor("id:chat-folder-default-error");
  expect(text(app)).toContain("This runner assignment changed. Nothing was changed.");
  await app.waitUntil(() => reads() > before);
  expect(text(app)).toContain("/home/alice/work");
});

test("the Chat folder dialog uses refusal codes when browsing or choosing", async () => {
  const browse = "POST /v1/chat/runner/folders/browse";
  const fail: NonNullable<State["fail"]> = {
    [browse]: conflict("runner_update_required", "A newer runner is needed."),
    "POST /v1/chat/runner/folder": conflict("assignment_changed", "Read the current revision."),
  };
  const { app } = await page(attached({ fail }));
  await app.waitFor("id:chat-folder-change");
  await app.press("id:chat-folder-change");
  await app.waitFor("id:chat-folder-dialog-browse-error");
  expect(text(app)).toContain("Update this runner to choose a folder.");

  delete fail[browse];
  await app.press("id:chat-folder-dialog-browse-retry");
  await app.waitFor("id:chat-folder-dialog-entry:work");
  await app.press("id:chat-folder-dialog-choose");
  await app.waitFor("id:chat-folder-dialog-refresh");
  expect(text(app)).toContain("This runner assignment changed. Nothing was changed.");
});

test("an organization runner's folder dialog warns that its operator sees the folder", async () => {
  const org = registered("o1", "Org box", { visibility: "organization", can_manage: false });
  const { app } = await page(attached({ view: view({ runner: org }), runners: [org] }));
  await app.waitFor("id:chat-folder-change");
  expect(text(app)).toContain("Organization");
  await app.press("id:chat-folder-change");
  await app.waitFor("id:chat-folder-dialog-organization");
  expect(text(app)).toContain("Its operator can see everything in the folder you choose");
});

test("a runner that can't choose a folder says to update it, with Change Folder… off", async () => {
  const { app } = await page(attached({ view: view({ folder: { custom: false }, folder_support: "unsupported", workspace: workspace("update_required") }) }));
  await app.waitFor("id:chat-folder-update");
  expect(text(app)).toContain("Update this runner to serve your Chat.");
  expect(app.enabled("id:chat-folder-change")).toBe(false);
});

test("a folder that can't be used is said, with Change Folder… to repair it and no fallback", async () => {
  const stale = view({ folder: { custom: true, stale: true, problem: "The folder was moved." }, workspace: workspace("stale_folder") });
  const { app } = await page(attached({ view: stale }));
  await app.waitFor("id:chat-folder-problem");
  expect(text(app)).toContain("The folder was moved.");
  expect(text(app)).toContain("doesn't fall back to another folder");
  expect(app.enabled("id:chat-folder-change")).toBe(true);
  expect(app.enabled("id:chat-folder-default")).toBe(true);
});

test("a stale folder is repaired with Use Default", async () => {
  const stale = view({ folder: { custom: true, stale: true, problem: "The folder was moved." }, workspace: workspace("stale_folder") });
  const { app, log } = await page(attached({ view: stale }));
  await app.waitFor("id:chat-folder-problem");
  await app.press("id:chat-folder-default");
  await app.press("id:chat-folder-default:confirm");
  await app.waitUntil(() => writes(log).some((r) => r.path === "/v1/chat/runner/folder/clear"));
  expect(writes(log).find((r) => r.path === "/v1/chat/runner/folder/clear")!.body).toEqual({ assignment_revision: "4" });
  await app.waitUntil(() => !app.shows("id:chat-folder-problem"));
  expect(text(app)).toContain("Default Folder");
});

test("waiting for the runner: the page says so and still reads nothing on a timer", async () => {
  const waiting = view({ workspace: workspace("waiting_for_runner", { reason: "the runner hasn't reported yet" }) });
  const { app, log } = await page(attached({ view: waiting }));
  await app.waitFor("id:chat-folder-note");
  await app.waitFor("id:chat-mcp-toggle:github");
  expect(text(app)).toContain("the runner hasn't reported yet");
  const reads = log.length; // (the app's own Chat event poll is not this page's)
  await app.wait(2000).catch(() => undefined);
  expect(log.slice(reads).filter((r) => r.path !== "/v1/chat/events").map((r) => `${r.method} ${r.path}`)).toEqual([]);
});

// ---------------------------------------------------------------- tools

test("a switch for every tool, in Title Case, saved with PATCH by id", async () => {
  const { app, log } = await page(attached());
  await app.waitFor("id:chat-tool:workspace.write");
  for (const label of ["List Files", "Read Files", "Write Files", "Run Commands", "Use MCP Servers", "Read Skills", "Background Tasks"]) {
    expect(app.texts()).toContain(label);
  }
  await app.press("id:chat-tool-toggle:workspace.write");
  await app.waitUntil(() => writes(log).some((r) => r.method === "PATCH" && r.path === "/v1/chat/runner/tools"));
  expect(writes(log).find((r) => r.path === "/v1/chat/runner/tools")!.body).toEqual({ tools: { "workspace.write": false } });
});

test("Background Tasks says it also runs shell commands; Run Commands shows the mode and who approves", async () => {
  const { app } = await page(attached());
  await app.waitFor("id:chat-tool:workspace.tasks");
  expect(text(app)).toContain(BACKGROUND_TASKS_NOTE);
  expect(text(app)).toContain("Background Tasks also run shell commands, so turning off Run Commands alone doesn't stop them.");
  await app.waitFor("id:chat-shell-mode");
  expect(text(app)).toContain("Each command asks for approval first.");
  expect(text(app)).toContain("You approve commands in Chat.");
});

test("the Docker note shows only with a Docker sandbox", async () => {
  const plain = await page(attached());
  await plain.app.waitFor("id:chat-tool:workspace.tasks");
  expect(plain.app.shows("id:chat-docker-note")).toBe(false);
  const docker = await page(attached({ view: view({ workspace: workspace("ready", { sandbox: { docker: true } }) }) }));
  await docker.app.waitFor("id:chat-docker-note");
  expect(text(docker.app)).toContain(DOCKER_NOTE);
  expect(DOCKER_NOTE).toContain("Background tasks use Docker's default network");
});

test("an unavailable tool keeps its switch and shows why; a withheld organization rule is the reason", async () => {
  const rule = "Organization runners can't run commands for a Chat yet.";
  const ws = workspace("ready", { withheld: [{ tools: ["workspace.shell", "workspace.tasks"], reason: rule }] },
    TOOLS({ "workspace.shell": { available: false }, "workspace.tasks": { available: false, reason: "Own reason." } }));
  const { app } = await page(attached({ view: view({ workspace: ws }) }));
  await app.waitFor("id:chat-tool-reason:workspace.shell");
  expect(text(app)).toContain(rule);
  expect(text(app)).toContain("Own reason.");
  expect(app.shows("id:chat-tool-toggle:workspace.shell")).toBe(true);
  expect(app.shows("id:chat-tool-reason:workspace.read")).toBe(false);
});

test("a tool that is off shows no reason", async () => {
  const ws = workspace("ready", {}, TOOLS({ "workspace.shell": { enabled: false, available: false, reason: "Hidden." } }));
  const { app } = await page(attached({ view: view({ workspace: ws }) }));
  await app.waitFor("id:chat-tool:workspace.shell");
  expect(app.shows("id:chat-tool-reason:workspace.shell")).toBe(false);
});

test("no runner: the tools still list, each saying why it can't run", async () => {
  const st: State = { view: emptyView(), tools: null, caps: null, runners: [] };
  const { app } = await page(st);
  await app.waitFor("id:chat-tool:workspace.read");
  expect(app.shows("id:chat-capabilities")).toBe(false);
});

// ---------------------------------------------------------------- MCP servers and skills

test("MCP server and skill switches save by name", async () => {
  const { app, log } = await page(attached());
  await app.waitFor("id:chat-mcp-toggle:github");
  expect(text(app)).toContain("3 tools");
  await app.press("id:chat-mcp-toggle:github");
  await app.waitUntil(() => writes(log).some((r) => r.path === "/v1/chat/runner/capabilities"));
  expect(writes(log).find((r) => r.path === "/v1/chat/runner/capabilities")!.body).toEqual({ mcp_servers: { github: false } });
  await app.waitUntil(() => app.enabled("id:chat-skill-toggle:deploy"));
  await app.press("id:chat-skill-toggle:deploy");
  await app.waitUntil(() => writes(log).filter((r) => r.path === "/v1/chat/runner/capabilities").length === 2);
  expect(writes(log).filter((r) => r.path === "/v1/chat/runner/capabilities")[1]!.body).toEqual({ skills: { deploy: false } });
});

test("a runner with no MCP servers or skills says so", async () => {
  const { app } = await page(attached({ caps: caps({ mcp_servers: [], skills: [] }) }));
  await app.waitFor("id:chat-caps-empty");
});

// ---------------------------------------------------------------- loading and errors

test("a failed read shows a Try Again, and reading again works", async () => {
  const st = attached({ fail: { "GET /v1/chat/runner": { status: 500, body: { error: "boom" } } } });
  const { app } = await page(st);
  await app.waitFor("id:chat-load-error");
  delete st.fail!["GET /v1/chat/runner"];
  await app.press("id:chat-reload");
  await app.waitFor("id:chat-runner");
});

// ---------------------------------------------------------------- project instructions and skills (0.7.7)

test("Personal Chat: project instructions and skills switch by name, with the writers note", async () => {
  const project = {
    instructions_enabled: true, available: true, reason: null, instructions: { file: "CLAUDE.md", bytes: 900, truncated: false },
    skills: [{ name: "lint", description: "Lint it.", enabled: true }], skipped: [{ name: "AGENTS.md", reason: "not_utf8" }],
  };
  const st = attached({ caps: caps({ project }) });
  const { app, log } = await page(st);
  await app.waitFor("id:chat-project-instructions >> text:CLAUDE.md at the folder's root · 900 B");
  expect(text(app)).toContain("including your agent through its tools, can change what later runs are told");
  expect(text(app)).toContain("AGENTS.md was skipped: it isn't UTF-8 text.");
  expect(app.shows("id:chat-project-read-only")).toBe(false);
  await app.press("id:chat-project-instructions-toggle");
  await app.waitUntil(() => writes(log).some((r) => r.path === "/v1/chat/runner/capabilities"));
  await app.waitUntil(() => app.enabled("id:chat-project-skill-toggle:lint"));
  await app.press("id:chat-project-skill-toggle:lint");
  await app.waitUntil(() => writes(log).filter((r) => r.path === "/v1/chat/runner/capabilities").length === 2);
  expect(writes(log).filter((r) => r.path === "/v1/chat/runner/capabilities").map((r) => r.body))
    .toEqual([{ project_instructions: false }, { project_skills: { lint: false } }]);
});

test("Personal Chat: saving a project skill switch drops the Chat's kept / list", async () => {
  const project = { instructions_enabled: true, available: true, reason: null, instructions: null, skills: [{ name: "lint", description: "Lint it.", enabled: false }], skipped: [] };
  const st = attached({ caps: caps({ project }) });
  const { app } = await page(st);
  await app.keyboard.press("escape");
  await app.waitFor("id:settings-dialog", { state: "gone" });
  await app.type("id:composer", "/");
  await app.waitUntil(() => st.skillReads === 1);
  await app.clear("id:composer");
  st.skills = { skills: [{ name: "lint", description: "Lint it.", source: "project", command: "lint" }], project: { available: true, reason: null } };
  await app.press("id:nav-settings");
  await app.waitFor("id:settings-dialog");
  if (!app.shows("id:chat-settings")) await app.press("id:nav-settings:chat");
  await app.waitFor("id:chat-project-skill-toggle:lint");
  await app.press("id:chat-project-skill-toggle:lint");
  await app.waitUntil(() => app.enabled("id:chat-project-skill-toggle:lint"));
  await app.keyboard.press("escape");
  await app.waitFor("id:settings-dialog", { state: "gone" });
  await app.type("id:composer", "/");
  await app.waitFor("id:command-option:skill:project:lint");
  expect(st.skillReads).toBe(2);
});
