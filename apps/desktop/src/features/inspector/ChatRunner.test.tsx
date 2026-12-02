// The personal Chat's runner in the inspector (Metro 0.7.5): the Tasks tab,
// the Files tab and the command approval card, over the `/v1/chat/*`
// routes against the fake server. Real NSH engine.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, TOKENS, world } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";
import { parseChatRunnerView } from "../../api/chatRunner";
import { chatWorkspaceNote, setChatRunnerView } from "../chatRunner/state";

type F = ReturnType<typeof world>;
type Reply = { status: number; body?: unknown; delay?: number };
type Route = (req: { url: string; body?: string; method: string }, url: URL) => Reply;

const ok = (body: unknown): Reply => ({ status: 200, body });
const fail = (status: number, error = "refused", code?: string): Reply => ({ status, body: { error, ...(code ? { code } : {}) } });

function serve(f: F, routes: Record<string, Route>) {
  const log: { method: string; path: string; search: string; body: any }[] = [];
  for (const method of ["GET", "POST", "PUT", "PATCH"]) {
    const key = `${method} ${BASE}/v1/*`;
    const base = f.network[key]!;
    f.network[key] = (req: any) => {
      const url = new URL(req.url);
      log.push({ method, path: url.pathname, search: url.search, body: req.body ? JSON.parse(req.body) : undefined });
      const route = routes[`${method} ${url.pathname}`];
      return route ? route({ ...req, method }, url) : base(req);
    };
  }
  return log;
}

// ---------------------------------------------------------------- fixtures

const tool = (id: string, label: string, over: Record<string, unknown> = {}) => ({ id, label, enabled: true, available: true, reason: null, ...over });
const TOOLS = [
  tool("workspace.list", "List Files"), tool("workspace.read", "Read Files"), tool("workspace.write", "Write Files"),
  tool("workspace.shell", "Run Commands"), tool("workspace.mcp", "MCP"), tool("skill.read", "Skills"), tool("workspace.tasks", "Background Tasks"),
];
const workspace = (state = "ready", over: Record<string, unknown> = {}) => ({
  state, reason: state === "ready" ? null : "no runner is attached to your Chat", tools: TOOLS,
  shell: state === "ready" ? { mode: "approve", runner_name: "Build box", approver: "you" } : null,
  sandbox: null, withheld: null, ...over,
});
const runnerView = (over: Record<string, unknown> = {}) => ({
  runner: {
    id: "r1", name: "Build box", visibility: "personal", built_in: false, can_manage: true,
    platform: { os: "linux", os_version: "Ubuntu", arch: "x86_64", shell: "/bin/sh", sandbox: "none" },
    presence: { online: true, seen_at: 1, version: "0.7.5" }, update: null,
  },
  folder: { custom: true, path: "/home/alice/work" }, folder_support: "supported", assignment_revision: "4",
  workspace: workspace(), ...over,
});
const tid = (n: number) => `tk-${n.toString(16).padStart(16, "0")}`;
const taskRow = (n: number, label: string, fields: Record<string, unknown> = {}) => ({
  id: tid(n), label, room_id: "main", room_name: "Chat", command: "make watch", state: "running", runner_offline: false,
  started_by: { id: "alice", name: "Alice", member: true }, agent: { id: "chat", handle: null, name: "Metro" },
  created_at: "2026-11-29T00:00:00Z", output_bytes: 1251, tail: "1\n2\n3", ...fields,
});
const reportedRunner = { tasks: "supported", online: true, last_report_at: null };
const tasksPage = (tasks: unknown[], running = 1, here = 1, runner: unknown = reportedRunner) => ({
  runner, counts: { running, running_here: here }, tasks, next_cursor: null,
});

function standard(f: F, over: Record<string, Route> = {}) {
  return serve(f, {
    "GET /v1/chat/runner": () => ok(runnerView()),
    "GET /v1/chat/tasks": () => ok(tasksPage([], 0, 0)),
    "GET /v1/chat/shell-approvals": () => ok({ approvals: [] }),
    "GET /v1/chat/context": () => ok({ model: null, context_tokens: null, budget_tokens: null, compaction: { auto: true, at_percent: 70, budget_tokens: 1 }, segments: [], total_tokens: 0 }),
    "GET /v1/usage": () => ok({ time_zone: "UTC", today: null, month: null, conversation: null }),
    "GET /v1/web-devices": () => ok({ devices: [] }),
    ...over,
  });
}

async function signIn(f: F, width = 1300): Promise<App> {
  const app = await open("../../../App.tsx", { modules: launched(), network: f.network as any, platform: "linux", width, height: 860,
    localeSettings: { timeZone: "UTC", hourCycle: "h23" } });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:chat-view");
  return app;
}

async function openTab(app: App, tab: string) {
  if (!app.shows("id:inspector") && !app.shows("id:inspector-sheet")) await app.press("id:inspector-toggle");
  await app.waitUntil(() => app.shows("id:inspector") || app.shows("id:inspector-sheet"));
  await app.waitUntil(() => app.shows(`id:inspector-tab:${tab}`) || app.shows("id:inspector-tabs-more"));
  if (app.shows(`id:inspector-tab:${tab}`)) return app.press(`id:inspector-tab:${tab}`);
  await app.press("id:inspector-tabs-more");
  await app.press(`id:inspector-tabs-more:${tab}`);
  await app.waitFor(`id:inspector-tab:${tab}`);
}

const approval = (n: number, over: Record<string, unknown> = {}) => ({
  approval_id: `sa-${n}`, run_id: `run_${n}`, command: "npm test", background: false, reason: "Commands in Chat need your approval.",
  reason_code: "policy", requested_by: { id: "alice", name: "Alice" }, runner_name: "Build box", approver: "owner",
  expires_at: new Date(Date.now() + 9 * 60_000).toISOString(), conversation: "main", ...over,
});
const postApproval = (f: F, a: Record<string, unknown>, key = "chat:alice") => (f.state.events.has(key) || f.state.events.set(key, []), f).post(key, { kind: "shell_approval", actor: "system", text: JSON.stringify(a) });
const eventText = (a: Record<string, unknown>) => { const { conversation: _x, can_decide: _y, ...rest } = a; return rest; };

// ---------------------------------------------------------------- parsing

test("the Chat's runner view is read strictly: a folder, a revision and the tools", () => {
  const v = parseChatRunnerView(runnerView());
  expect(v?.runner?.name).toBe("Build box");
  expect(v?.runner?.online).toBe(true);
  expect(v?.folder).toEqual({ kind: "chosen", path: "/home/alice/work" });
  expect(v?.assignmentRevision).toBe("4");
  expect(v?.workspace.tools.find(t => t.id === "workspace.tasks")?.available).toBe(true);
  expect(parseChatRunnerView(runnerView({ runner: null, folder: { custom: false }, folder_support: "none", workspace: workspace("no_runner") }))?.runner).toBeNull();
  expect(parseChatRunnerView(runnerView({ folder: { custom: true, stale: true, problem: "It moved." } }))?.folder).toEqual({ kind: "stale", problem: "It moved." });
  expect(parseChatRunnerView(runnerView({ assignment_revision: "four" }))).toBeNull();
  expect(parseChatRunnerView(runnerView({ workspace: { ...workspace(), state: "other" } }))).toBeNull();
  expect(parseChatRunnerView(null)).toBeNull();
});

// ---------------------------------------------------------------- the tabs follow the runner

test("a Chat with no runner has no Files or Tasks tab, and no task fact in the strip", async () => {
  const f = world();
  const log = standard(f, { "GET /v1/chat/runner": () => ok(runnerView({ runner: null, folder: { custom: false }, folder_support: "none", workspace: workspace("no_runner") })) });
  const app = await signIn(f);
  await app.press("id:inspector-toggle");
  await app.waitFor("id:inspector");
  await app.waitUntil(() => log.some(r => r.path === "/v1/chat/runner"));
  expect(app.shows("id:inspector-tab:files")).toBe(false);
  expect(app.shows("id:inspector-tab:tasks")).toBe(false);
  await app.press("id:inspector-settings-open");
  expect(app.shows("id:inspector-tab-toggle:files")).toBe(false);
  expect(app.shows("id:inspector-tab-toggle:tasks")).toBe(false);
  expect(app.shows("id:inspector-fact-toggle:tasks")).toBe(false);
  expect(log.some(r => r.path === "/v1/chat/tasks" || r.path === "/v1/chat/files")).toBe(false);
});

test("a Chat runner shows Files; Tasks only while the tasks tool is available or tasks are listed", async () => {
  const f = world();
  const off = workspace("ready", { tools: TOOLS.map(t => t.id === "workspace.tasks" ? { ...t, enabled: false, available: false, reason: "switched off" } : t) });
  standard(f, { "GET /v1/chat/runner": () => ok(runnerView({ workspace: off })) });
  const app = await signIn(f);
  await app.press("id:inspector-toggle");
  await app.waitFor("id:inspector-tab:files");
  expect(app.shows("id:inspector-tab:tasks")).toBe(false);
});

// ---------------------------------------------------------------- tasks

test("Chat Tasks: running and ended tasks show Metro and Chat, Stop is the owner's, and the strip counts", async () => {
  const f = world();
  let rows = [
    taskRow(1, "Dev server"),
    taskRow(2, "Old build", { state: "exited", exit_code: 0, ended_at: "2026-11-29T01:00:00Z" }),
  ];
  const log = standard(f, {
    "GET /v1/chat/tasks": (_, url) => ok(url.searchParams.get("limit") === "1" ? tasksPage([], 1, 1) : tasksPage(rows, 1, 1)),
    [`POST /v1/chat/tasks/${tid(1)}/stop`]: () => {
      rows = rows.map(r => r.id === tid(1) ? { ...r, state: "stopping" } : r);
      return { status: 202, body: { state: "stopping" } };
    },
  });
  const app = await signIn(f);
  await app.waitFor("id:inspector-fact:tasks >> text:1 task");
  expect(log.find(r => r.path === "/v1/chat/tasks")?.search).toBe("?conversation=main&state=running&limit=1");
  await openTab(app, "tasks");
  await app.waitFor("id:tasks-here >> text:Dev server");
  expect(app.shows(`id:task:${tid(1)} >> text:/^Metro/`)).toBe(true);
  expect(app.shows("text:started by Alice")).toBe(false);
  expect(app.shows("text:Running elsewhere in this Space")).toBe(false);
  await app.press("id:tasks-ended:toggle");
  await app.waitFor(`id:task:${tid(2)}:status >> text:Finished · exit 0`);
  expect(app.shows(`id:task:${tid(2)}:action:stop`)).toBe(false);
  await app.press(`id:task:${tid(1)}:action:stop`);
  await app.waitFor(`id:task:${tid(1)}:status >> text:Stopping…`);
  expect(log.some(r => r.method === "POST" && r.path === `/v1/chat/tasks/${tid(1)}/stop`)).toBe(true);
  expect(log.some(r => r.path.startsWith("/v1/spaces/"))).toBe(false);
});

test("Chat Tasks: an empty Chat says there are no background tasks", async () => {
  const f = world();
  standard(f, { "GET /v1/chat/tasks": () => ok(tasksPage([], 0, 0)) });
  const app = await signIn(f);
  await openTab(app, "tasks");
  await app.waitFor("text:No background tasks.");
});

test("Chat Tasks: a Chat thread lists its own conversation, with the thread's title as the room", async () => {
  const f = world();
  f.state.chatThreads.set("alice", [{ id: "ct-1", title: "Side" }]);
  f.state.events.set("chat:alice:ct-1", []);
  const log = standard(f, {
    "GET /v1/chat/tasks": (_, url) => {
      const c = url.searchParams.get("conversation");
      return ok(c === "ct-1" ? tasksPage([
        taskRow(3, "Thread job", { room_id: "ct-1", room_name: "Side" }),
        taskRow(4, "Main job", { room_id: "main", room_name: "Chat" }),
      ], 2, 1) : tasksPage([taskRow(4, "Main job")], 2, 1));
    },
  });
  const app = await signIn(f);
  await app.press("id:nav-chat");
  await app.waitFor("id:chat-thread:ct-1");
  await app.press("id:chat-thread:ct-1");
  await app.waitFor("id:chat-view");
  await openTab(app, "tasks");
  await app.waitFor("id:tasks-here >> text:Thread job");
  await app.waitFor("id:tasks-elsewhere >> text:Main job");
  await app.waitFor("text:Running elsewhere in your Chat");
  expect(log.some(r => r.path === "/v1/chat/tasks" && r.search.startsWith("?conversation=ct-1"))).toBe(true);
});

test("Chat Tasks: a task that ended shows in the transcript like a room's, with no 'told while it was working'", async () => {
  const f = world();
  standard(f, { "GET /v1/chat/tasks": () => ok(tasksPage([taskRow(7, "Background build", { state: "exited", exit_code: 0 })], 0, 0)) });
  f.state.events.set("chat:alice", []);
  const end = f.post("chat:alice", {
    kind: "task_ended", actor: "system",
    text: JSON.stringify({ task_id: tid(7), label: "Background build", state: "exited", exit_code: 0, wake: "run", tail: "done" }),
  });
  // A marker like a room's would claim a live delivery; a Chat never delivers an end into a running turn.
  f.post("chat:alice", { kind: "steered", actor: "agent", text: "", activity: { steered: end.id, source: "agent", agent: { handle: "builder" } } } as any);
  const app = await signIn(f);
  await app.waitFor(`id:task-ended:${end.id}`);
  await app.waitFor(`id:task-ended:${end.id} >> text:Background build`);
  await app.waitFor(`id:task-ended:${end.id} >> text:finished · exit 0`);
  expect(app.shows("text:Told")).toBe(false);
  expect(app.shows("text:while it was working")).toBe(false);
  expect(app.shows("text:delivered")).toBe(false);
  // The link opens the Chat's own Tasks tab on that task.
  await app.press(`id:show-task:${end.id}`);
  await app.waitFor("id:inspector-tasks");
  await app.waitFor(`id:task:${tid(7)}`);
});

// ---------------------------------------------------------------- files

const listing = (path: string) => ({ path, truncated: false, entries: path === "." ? [{ name: "README.md", type: "file", size: 20 }, { name: "src", type: "dir" }] : [{ name: "main.rs", type: "file", size: 10 }] });
const SHA_A = "a".repeat(64), SHA_B = "b".repeat(64);

test("Chat Files: list, open and read a file through the Chat's routes, owner only, with a Chat's own wording", async () => {
  const f = world();
  const log = standard(f, {
    "GET /v1/chat/files": (_, url) => ok(listing(url.searchParams.get("path")!)),
    "GET /v1/chat/files/content": (_, url) => ok({ path: url.searchParams.get("path"), text: "hello\n", truncated: false, size: 6, sha256: SHA_A, editable: true }),
  });
  const app = await signIn(f);
  await openTab(app, "files");
  await app.waitFor("id:files-entry:README.md");
  expect(app.shows("text:Chat folder")).toBe(true);
  expect(app.shows("text:/Only you can save files here/")).toBe(true);
  expect(app.shows("text:Anyone in this Space")).toBe(false);
  await app.press("id:files-entry:README.md");
  await app.waitFor("id:files-preview-text >> text:hello");
  expect(log.filter(r => r.path.startsWith("/v1/chat/files")).map(r => `${r.path}${r.search}`)).toEqual([
    "/v1/chat/files?path=.", "/v1/chat/files/content?path=README.md",
  ]);
  expect(log.some(r => r.path.startsWith("/v1/spaces/"))).toBe(false);
});

test("Chat Files: a runner with no chosen folder lists the Chat's default folder, with no 'needs a folder' note", async () => {
  const f = world();
  const log = standard(f, {
    "GET /v1/chat/runner": () => ok(runnerView({ folder: { custom: false } })),
    "GET /v1/chat/files": (_, url) => ok(listing(url.searchParams.get("path")!)),
  });
  const app = await signIn(f);
  await openTab(app, "files");
  await app.waitFor("id:files-entry:README.md");
  expect(app.shows("id:files-chat-reason")).toBe(false);
  expect(app.shows("text:/needs a folder|Choose a folder/")).toBe(false);
  expect(log.some(r => r.path === "/v1/chat/files")).toBe(true);
});

test("Chat Files: edit and save sends the opened version; a file changed meanwhile is a conflict to settle", async () => {
  const f = world();
  let saves = 0;
  const log = standard(f, {
    "GET /v1/chat/files": () => ok(listing(".")),
    "GET /v1/chat/files/content": () => ok({ path: "README.md", text: "hello\n", truncated: false, size: 6, sha256: SHA_A, editable: true }),
    "PUT /v1/chat/files/content": req => {
      saves++;
      const body = JSON.parse(req.body!);
      if (body.expected_sha256) return fail(409, "the file changed", "file_changed");
      return ok({ path: "README.md", bytes: body.content.length, sha256: SHA_B });
    },
  });
  const app = await signIn(f);
  await openTab(app, "files");
  await app.press("id:files-entry:README.md");
  await app.waitFor("id:files-preview-text >> text:hello");
  await app.press("id:files-edit");
  await app.type("id:files-preview-text", "more ");
  await app.press("id:files-save");
  await app.waitFor("id:files-conflict");
  const first = log.find(r => r.method === "PUT")!;
  expect(first.path).toBe("/v1/chat/files/content");
  expect(first.body.expected_sha256).toBe(SHA_A);
  await app.press("id:files-conflict-overwrite");
  await app.waitFor("id:files-saved");
  expect(saves).toBe(2);
  expect(log.filter(r => r.method === "PUT")[1]!.body.expected_sha256).toBeUndefined();
});

test("Chat Files: an older runner that can't check says so and asks before overwriting", async () => {
  const f = world();
  standard(f, {
    "GET /v1/chat/files": () => ok(listing(".")),
    "GET /v1/chat/files/content": () => ok({ path: "README.md", text: "hello\n", truncated: false, size: 6, sha256: SHA_A, editable: true }),
    "PUT /v1/chat/files/content": req => JSON.parse(req.body!).expected_sha256
      ? fail(409, "this runner can't check", "conflict_check_unsupported")
      : ok({ path: "README.md", bytes: 3, sha256: SHA_B }),
  });
  const app = await signIn(f);
  await openTab(app, "files");
  await app.press("id:files-entry:README.md");
  await app.waitFor("id:files-preview-text >> text:hello");
  await app.press("id:files-edit");
  await app.type("id:files-preview-text", "x");
  await app.press("id:files-save");
  await app.waitFor("id:files-unchecked");
  await app.press("id:files-unchecked-overwrite");
  await app.waitFor("id:files-saved");
});

test("Chat Files: files_check false asks before overwriting without sending a checked save first", async () => {
  const f = world();
  const log = standard(f, {
    "GET /v1/chat/runner": () => ok(runnerView({ files_check: false })),
    "GET /v1/chat/files": () => ok(listing(".")),
    "GET /v1/chat/files/content": () => ok({ path: "README.md", text: "hello\n", truncated: false, size: 6, sha256: SHA_A, editable: true }),
    "PUT /v1/chat/files/content": () => ok({ path: "README.md", bytes: 3, sha256: SHA_B }),
  });
  const app = await signIn(f);
  await openTab(app, "files");
  await app.press("id:files-entry:README.md");
  await app.waitFor("id:files-preview-text >> text:hello");
  await app.press("id:files-edit");
  await app.type("id:files-preview-text", "x");
  await app.press("id:files-save");
  await app.waitFor("id:files-unchecked");
  expect(log.filter(r => r.method === "PUT").length).toBe(0);
  await app.press("id:files-unchecked-overwrite");
  await app.waitFor("id:files-saved");
  const puts = log.filter(r => r.method === "PUT");
  expect(puts.length).toBe(1);
  expect(puts[0]!.body.expected_sha256).toBeUndefined();
});

for (const [state, title] of [
  ["stale_folder", "/folder can.t be used now/"],
  ["update_required", "Update the runner"],
  ["waiting_for_runner", "Waiting for the runner"],
] as const) {
  test(`Chat Files: ${state} says why, and no files request is made`, async () => {
    const f = world();
    const folder = state === "stale_folder" ? { custom: true, stale: true, problem: "The folder was moved." } : { custom: false };
    const log = standard(f, { "GET /v1/chat/runner": () => ok(runnerView({ folder, workspace: workspace(state, { reason: `reason for ${state}` }) })) });
    const app = await signIn(f);
    await openTab(app, "files");
    await app.waitFor("id:files-chat-reason");
    expect(app.shows(`text:${title}`)).toBe(true);
    if (state === "stale_folder") expect(app.shows("text:/The folder was moved./")).toBe(true);
    expect(app.shows("id:files-layout")).toBe(false);
    expect(log.some(r => r.path.startsWith("/v1/chat/files"))).toBe(false);
  });
}

test("Chat Files: a 409 code from the server is explained in words, not as a failure", async () => {
  const f = world();
  standard(f, { "GET /v1/chat/files": () => fail(409, "stale", "stale_folder") });
  const app = await signIn(f);
  await openTab(app, "files");
  await app.waitFor("id:files-error");
  expect(app.shows("id:files-error >> text:/folder can.t be used now/")).toBe(true);
  expect(app.shows("id:files-error-runner")).toBe(false);
});

test("Chat Files: changing the Chat's folder closes open files, with their edits", async () => {
  const f = world();
  let view = runnerView();
  standard(f, {
    "GET /v1/chat/runner": () => ok(view),
    "GET /v1/chat/files": () => ok(listing(".")),
    "GET /v1/chat/files/content": () => ok({ path: "README.md", text: "hello\n", truncated: false, size: 6, sha256: SHA_A, editable: true }),
  });
  const app = await signIn(f);
  await openTab(app, "files");
  await app.press("id:files-entry:README.md");
  await app.waitFor("id:files-preview-text >> text:hello");
  await app.press("id:files-edit");
  await app.type("id:files-preview-text", "x");
  view = runnerView({ folder: { custom: true, path: "/home/alice/other" }, assignment_revision: "5" });
  await app.press("id:files-refresh");
  await app.waitFor("id:files-folder-changed");
  expect(app.shows("id:files-preview")).toBe(false);
});

test("the Chat's workspace notes name each reason, and say nothing when ready", () => {
  const note = (over: Record<string, unknown>) => { setChatRunnerView(parseChatRunnerView(runnerView(over))!); return chatWorkspaceNote(); };
  expect(note({})).toBeNull();
  const stale = note({ folder: { custom: true, stale: true, problem: "Moved." }, workspace: workspace("stale_folder") });
  expect(stale?.text).toContain("Moved.");
  expect(stale?.text).toContain("won't switch on its own");
  expect(note({ workspace: workspace("update_required") })?.settings).toBe(false);
  expect(note({ runner: null, workspace: workspace("no_runner") })?.title).toBe("Your Chat has no runner");
});

// ---------------------------------------------------------------- approvals

test("a Chat command waits for you: Approve sends your decision to the Chat's route, and the card shows who", async () => {
  const f = world();
  const a = approval(1);
  postApproval(f, eventText(a));
  const decided: unknown[] = [];
  const log = standard(f, {
    "GET /v1/chat/shell-approvals": () => ok({ approvals: decided.length ? [] : [{ ...a, can_decide: true }] }),
    "POST /v1/chat/shell-approvals/sa-1": req => { decided.push(JSON.parse(req.body!)); return ok({ approval_id: "sa-1", decision: "approve", by: { id: "alice", name: "Alice" } }); },
  });
  const app = await signIn(f);
  await app.waitFor("id:shell-approval:sa-1");
  expect(app.shows("id:shell-approval-command:sa-1 >> text:npm test")).toBe(true);
  await app.waitFor("id:shell-approval-approver:sa-1");
  expect(app.shows("text:You approve commands in Chat.")).toBe(true);
  expect(app.shows("text:/Waiting for the runner/")).toBe(false);
  expect(app.shows("text:Any member")).toBe(false);
  expect(app.shows("text:Requested by you · Runner: Build box")).toBe(true);
  await app.waitUntil(() => app.enabled("id:shell-approve:sa-1"));
  await app.press("id:shell-approve:sa-1");
  await app.waitFor("text:Approved by you.");
  expect(decided).toEqual([{ decision: "approve" }]);
  expect(log.some(r => r.path.startsWith("/v1/spaces/"))).toBe(false);
  expect(app.shows("id:shell-approve:sa-1")).toBe(false);
});

test("a Chat approval can be denied, and a background task says it keeps running", async () => {
  const f = world();
  const a = approval(2, { background: true, command: "npm run dev" });
  postApproval(f, eventText(a));
  const log = standard(f, {
    "GET /v1/chat/shell-approvals": () => ok({ approvals: [{ ...a, can_decide: true }] }),
    "POST /v1/chat/shell-approvals/sa-2": () => ok({ approval_id: "sa-2", decision: "deny", by: { id: "alice", name: "Alice" } }),
  });
  const app = await signIn(f);
  await app.waitFor("id:shell-approval-background:sa-2");
  await app.waitFor("text:Keeps running after this run until it exits or someone stops it.");
  await app.waitUntil(() => app.enabled("id:shell-deny:sa-2"));
  await app.press("id:shell-deny:sa-2");
  await app.waitFor("text:Denied by you.");
  expect(log.find(r => r.method === "POST")?.body).toEqual({ decision: "deny" });
});

test("a Chat approval whose runner changed can't be approved or denied, and says why", async () => {
  const f = world();
  const a = approval(3);
  postApproval(f, eventText(a));
  const log = standard(f, { "GET /v1/chat/shell-approvals": () => ok({ approvals: [{ ...a, can_decide: false }] }) });
  const app = await signIn(f);
  await app.waitFor("id:shell-approval-undecidable:sa-3");
  expect(app.enabled("id:shell-approve:sa-3")).toBe(false);
  expect(app.enabled("id:shell-deny:sa-3")).toBe(false);
  expect(app.shows("text:/runner changed/")).toBe(true);
  expect(log.some(r => r.method === "POST")).toBe(false);
});

test("a pending Chat approval survives a reload: the list is read when the Chat opens", async () => {
  const f = world();
  const a = approval(4);
  postApproval(f, eventText(a));
  const log = standard(f, { "GET /v1/chat/shell-approvals": () => ok({ approvals: [{ ...a, can_decide: true }] }) });
  const app = await signIn(f);
  await app.waitFor("id:shell-approval:sa-4");
  await app.waitUntil(() => app.enabled("id:shell-approve:sa-4"));
  expect(log.some(r => r.method === "GET" && r.path === "/v1/chat/shell-approvals")).toBe(true);
});

test("a Chat approval nobody decided in 10 minutes shows Expired, and a resolved one shows who decided", async () => {
  const f = world();
  postApproval(f, eventText(approval(5, { expires_at: new Date(Date.now() - 1000).toISOString() })));
  const resolved = approval(6);
  postApproval(f, eventText(resolved));
  f.post("chat:alice", { kind: "shell_approval_resolved", actor: "system", text: JSON.stringify({ approval_id: "sa-6", decision: "approve", by: { id: "alice", name: "Alice" } }) });
  standard(f, {});
  const app = await signIn(f);
  await app.waitFor("id:shell-approval-status:sa-5");
  await app.waitFor("text:Expired. Nobody decided within 10 minutes.");
  expect(app.shows("id:shell-approve:sa-5")).toBe(false);
  await app.waitFor("id:shell-approval-status:sa-6");
  await app.waitFor("text:Approved by you.");
  expect(app.shows("id:shell-approve:sa-6")).toBe(false);
});

test("a cancelled Chat approval says the Chat's runner changed, not the Space's", async () => {
  const f = world();
  postApproval(f, eventText(approval(8)));
  f.post("chat:alice", { kind: "shell_approval_resolved", actor: "system", text: JSON.stringify({ approval_id: "sa-8", decision: "cancelled" }) });
  standard(f, {});
  const app = await signIn(f);
  await app.waitFor("text:/Cancelled. The run stopped or the Chat.s runner changed./");
});
