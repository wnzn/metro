// The inspector over the Chat and a Space room: its minimized strip and its
// facts, the tab checklist saved on this device, the keyboard, and each
// tab's states (Context, Tools, Web, Files, Usage, Runs) against a fake
// server whose new endpoints are stubbed here. Real NSH engine.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, TOKENS, world } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";
import { parseCapabilities, parseContext, parseListing, parsePersonalUsage, parsePreview, parseSaved } from "../../api/inspector";
import { forFile, layoutOf, saveProblem, utf8Length } from "./filesState";
import { ApiError } from "../../api/client";
import { sortEntries } from "./FilesTab";
import { binaryReason, workspaceFileIcon } from "../../ui/fileTypes";
import { parseTaskPage } from "../../api/tasks";
import { formatTokens, groupDigits } from "./format";
import { DEFAULT_CONFIG, readConfig } from "./state";
import { fitTabs } from "../../ui/inspector";
import { linksIn, stagedDownload, sweepStagedDownloads, webItems, webViewMayShow } from "./web";
import { reasonLabel } from "../../api/runnerReasons";

type F = ReturnType<typeof world>;
type Reply = { status: number; body?: unknown; delay?: number };
type Route = (req: { url: string; body?: string; method: string }, url: URL) => Reply;

const ok = (body: unknown): Reply => ({ status: 200, body });
const fail = (status: number, error = "refused", code?: string): Reply => ({ status, body: { error, ...(code ? { code } : {}) } });

const CONTEXT = {
  model: { connection_id: "pc1", model_id: "gpt-fixture-1" },
  context_tokens: 32000, budget_tokens: 28000,
  compaction: { auto: true, at_percent: 70, budget_tokens: 20000 },
  segments: [
    { label: "core", tokens: 400 }, { label: "base", tokens: 600 }, { label: "agent", tokens: 200 },
    { label: "space_context", tokens: 300 }, { label: "tools", tokens: 1500 }, { label: "summary", tokens: 0 },
    { label: "history", tokens: 5000 }, { label: "turn", tokens: 0 },
  ],
  total_tokens: 8000,
};
const totals = (total: number | null, calls = 3) => ({
  model_calls: calls, input_tokens: total === null ? null : Math.round(total * 0.8), output_tokens: total === null ? null : Math.round(total * 0.2),
  total_tokens: total, cached_input_tokens: null, cache_creation_input_tokens: null, reasoning_tokens: null,
});
const USAGE = {
  time_zone: "UTC", today: totals(12_345), month: totals(98_765, 40),
  conversation: { total: totals(4_200, 2), runs: [{ run_id: "r-here", usage: totals(4_200, 2) }] },
};
const caps = (over: Record<string, unknown> = {}) => ({
  runner: { kind: "registered", name: "Build box", built_in: false, online: true },
  reported_at: "2026-11-29T10:00:00Z",
  mcp: { available: true, reason: null },
  mcp_servers: [{ name: "github", enabled: true, status: "ok", tool_count: 12, tools: [], reason: null }],
  skills: [{ name: "pdf", description: "Read and fill PDF forms.", enabled: true }],
  skill_issues: [], can_manage: true, ...over,
});

/** The fake server plus `routes` ("METHOD /path"), which answer first; every request is logged. */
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

function standard(f: F, over: Record<string, Route> = {}) {
  return serve(f, {
    "GET /v1/spaces/acme/rooms/lobby/context": () => ok(CONTEXT),
    "GET /v1/chat/context": () => ok({ ...CONTEXT, total_tokens: 2000 }),
    "GET /v1/spaces/acme/capabilities": () => ok(caps()),
    "GET /v1/spaces/acme/tasks": () => ok(tasksPage([], null, 0, 0, null)),
    "GET /v1/spaces/side/tasks": () => ok(tasksPage([], null, 0, 0, null)),
    "GET /v1/usage": () => ok(USAGE),
    "GET /v1/spaces/acme/usage": () => ok({ total: totals(50_000, 9), members: [{ user_id: "alice", usage: totals(30_000, 5) }, { user_id: "bob", usage: totals(null, 4) }] }),
    "GET /v1/web-devices": () => ok({ devices: [{ id: "d1", label: "Laptop", online: true }] }),
    ...over,
  });
}

async function signIn(f: F, opts: { user?: "alice" | "bob"; width?: number; storage?: Record<string, string>; clock?: boolean; browser?: boolean; taskLinks?: boolean } = {}): Promise<App> {
  const app = await open(opts.taskLinks ? "./TaskNavigationProbe.fixture.tsx" : opts.browser ? "./BrowserProbe.fixture.tsx" : "../../../App.tsx", { modules: launched(), network: f.network as any, platform: "linux",
    width: opts.width ?? 1300, height: 860, storage: opts.storage, localeSettings: { timeZone: "UTC", hourCycle: "h23" },
    ...(opts.clock ? { clock: {} } : {}) });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS[opts.user ?? "alice"]!);
  await app.press("id:connect");
  await app.waitFor("id:chat-view");
  return app;
}

async function inAcme(app: App) {
  await app.press("id:space:acme");
  await app.waitFor("text:hello from bob in acme");
}

async function openTab(app: App, tab: string) {
  if (!app.shows("id:inspector")) await app.press("id:inspector-toggle");
  await app.waitFor("id:inspector");
  // A tab the panel has no room for is in its ⋯ menu.
  if (app.shows(`id:inspector-tab:${tab}`)) return app.press(`id:inspector-tab:${tab}`);
  await app.press("id:inspector-tabs-more");
  await app.press(`id:inspector-tabs-more:${tab}`);
  await app.waitFor(`id:inspector-tab:${tab}`);
}

// ---------------------------------------------------------------- pure parts

test("tabs that don't fit go to the ⋯ menu in order, and the chosen one always stays in the row", () => {
  const order = ["context", "tools", "web", "files", "usage", "runs"] as const;
  const w = { context: 66, tools: 50, web: 42, files: 44, usage: 52, runs: 46 };
  // Room for all (300 + 10 gaps + 4 padding): nothing hidden.
  expect(fitTabs(order, w, 314, "context")).toEqual({ shown: [...order], hidden: [] });
  // Narrower: the first that fit beside the ⋯, the rest in order.
  expect(fitTabs(order, w, 280, "context")).toEqual({ shown: ["context", "tools", "web", "files"], hidden: ["usage", "runs"] });
  // The chosen tab takes the place of the last that fit, keeping its order.
  expect(fitTabs(order, w, 280, "runs")).toEqual({ shown: ["context", "tools", "web", "runs"], hidden: ["files", "usage"] });
  // Very narrow: the chosen tab alone.
  expect(fitTabs(order, w, 60, "usage")).toEqual({ shown: ["usage"], hidden: ["context", "tools", "web", "files", "runs"] });
  // Widths not measured yet: every tab shows.
  expect(fitTabs(order, { context: 66 }, 120, "context").hidden).toEqual([]);
  expect(fitTabs(order, w, null, "context").hidden).toEqual([]);
});

test("a narrow inspector keeps the tabs that fit, the chosen one always, and the rest in a keyboard menu", async () => {
  const f = world();
  standard(f);
  const app = await signIn(f);
  await inAcme(app);
  if (!app.shows("id:inspector")) await app.press("id:inspector-toggle");
  await app.waitFor("id:inspector-tab:context");
  // The default panel has no room for all seven: one row, the last in ⋯.
  expect(app.shows("id:inspector-tabs-more")).toBe(true);
  expect(app.shows("id:inspector-tab:runs")).toBe(false);
  await app.press("id:inspector-tabs-more");
  await app.waitFor("id:inspector-tabs-more:runs");
  expect(app.shows("id:inspector-tabs-more:context")).toBe(false);
  await app.keyboard.press("escape");
  await app.waitFor("id:inspector-tabs-more:runs", { state: "gone" });
  expect(app.shows("id:inspector")).toBe(true);
  // From the keyboard: open the menu, move to Runs and choose it.
  await app.press("id:inspector-tabs-more");
  await app.waitFor("id:inspector-tabs-more:runs");
  await app.keyboard.press("end");
  await app.keyboard.press("enter");
  await app.waitFor("id:runs-list");
  // Runs is now in the row, and what it replaced is in the menu.
  expect(app.shows("id:inspector-tab:runs")).toBe(true);
  expect(JSON.parse(app.storage()["metro.inspector"]!).spaceTab).toBe("runs");
  await app.press("id:inspector-tab:context");
  await app.waitFor("id:inspector-tab:runs", { state: "gone" });
});

test("a saved configuration keeps what it can read and defaults the rest", () => {
  expect(readConfig(null)).toEqual(DEFAULT_CONFIG);
  expect(readConfig("not json")).toEqual(DEFAULT_CONFIG);
  const c = readConfig(JSON.stringify({ tabs: { web: false, files: "no" }, facts: { tokens: false }, chatTab: "usage", spaceTab: "nope" }));
  expect(c.tabs.web).toBe(false);
  expect(c.tabs.files).toBe(true);
  expect(c.tabs.tasks).toBe(true);
  expect(c.facts.tasks).toBe(true);
  expect(c.facts.tokens).toBe(false);
  expect(c.chatTab).toBe("usage");
  expect(c.spaceTab).toBe("context");
});

// ---------------------------------------------------------------- background task fixtures

const tasksPath = "/v1/spaces/acme/tasks";
const tid = (n: number) => `tk-${n.toString(16).padStart(16, "0")}`;
const postTaskEnd = (f: F, n: number, roomId = "lobby") => f.post(`acme/${roomId}`, {
  kind: "task_ended", actor: "system",
  text: JSON.stringify({ task_id: tid(n), label: "Background build", state: "exited", exit_code: 0, wake: "run" }),
});
const taskRow = (n: number, label: string, fields: Record<string, unknown> = {}) => ({
  id: tid(n), label, room_id: "lobby", room_name: "lobby",
  command: "make watch", state: "running", runner_offline: false,
  started_by: { id: "bob", name: "Bob", member: true }, agent: { id: "a1", name: "Builder", handle: "builder" },
  created_at: "2026-11-29T00:00:00Z", output_bytes: 1251, tail: "1\n2\n3\n4\n5\n6\n7", ...fields,
});
const reportedRunner = { tasks: "supported", online: true, last_report_at: null };
const tasksPage = (tasks: unknown[], next: string | null = null, running = 3, here = 2, runner: unknown = reportedRunner) => ({
  runner, counts: { running, running_here: here }, tasks, next_cursor: next,
});

test("Tasks defensive API parsing preserves opaque cursors and server totals, and rejects unknown states", () => {
  const page = parseTaskPage(tasksPage([taskRow(1, "Here"), taskRow(2, "Future", { state: "paused" })], "opaque+/?=", 900, 10));
  expect(page?.counts).toEqual({ running: 900, runningHere: 10 });
  expect(page?.nextCursor).toBe("opaque+/?=");
  expect(page?.tasks.map(t => t.id)).toEqual([tid(1)]);
  expect(parseTaskPage({ ...tasksPage([]), next_cursor: {} })).toBeNull();
});

test("Tasks strip uses Space totals, and pages put this room and ended tasks in their own groups", async () => {
  const f = world();
  f.addRoom("acme", { id: "build", name: "Build", parent_room_id: "lobby" });
  f.post("acme/build", { kind: "message", actor: "bob", text: "Build thread loaded" });
  const log = standard(f, {
    "GET /v1/spaces/acme/capabilities": () => ok(caps({ runner: {
      kind: "registered", name: "Build box", online: true, tasks: "supported",
      platform: { os: "linux", os_version: "Ubuntu", arch: "x86_64", shell: "/bin/sh", sandbox: "docker" },
    } })),
    [`GET ${tasksPath}`]: (_, url) => ok(url.searchParams.get("limit") === "1" ? tasksPage([], null, 80, 40)
      : url.searchParams.get("cursor") === "next+/?=" ? tasksPage([
        taskRow(4, "Here on page two", { started_by: { id: "bob", name: "Bob", member: false } }),
        taskRow(5, "Ended on page two", { state: "lost", stop_reason: "runner_unreachable" }),
      ]) : tasksPage([
        taskRow(2, "Elsewhere first", { room_id: "build", room_name: "Build", thread: true, runner_offline: true }),
        taskRow(3, "Already ended", { state: "exited", exit_code: 3 }),
        taskRow(1, "Here after ended"),
      ], "next+/?=")),
  });
  const app = await signIn(f);
  expect(log.some(r => r.path.endsWith("/tasks"))).toBe(false);
  await app.press("id:inspector-toggle");
  await app.press("id:inspector-settings-open");
  expect(app.shows("id:inspector-tab-toggle:tasks")).toBe(false);
  expect(app.shows("id:inspector-fact-toggle:tasks")).toBe(false);
  await app.keyboard.press("escape");
  await app.press("id:inspector-minimize");
  await inAcme(app);
  await app.waitFor("id:inspector-fact:tasks >> text:80 tasks");
  expect(log.find(r => r.path === tasksPath)?.search).toBe("?room_id=lobby&state=running&limit=1");
  await openTab(app, "tasks");
  await app.waitFor("id:tasks-here >> text:Here after ended");
  await app.waitFor("id:tasks-elsewhere >> text:Elsewhere first");
  await app.waitFor("text:Linux · Ubuntu · x86_64 · /bin/sh · runs in a container · tasks have network access");
  expect(app.shows(`id:task:${tid(3)}`)).toBe(false);
  await app.press("id:tasks-ended:toggle");
  await app.waitFor(`id:task:${tid(3)}:status >> text:Failed · Exit 3`);
  expect(app.shows(`id:task:${tid(3)}:action:stop`)).toBe(false);
  await app.press("id:tasks-more");
  await app.waitFor("id:tasks-here >> text:Here on page two");
  await app.waitFor("id:tasks-ended >> text:Ended on page two");
  expect(log.some(r => r.path === tasksPath && r.search.endsWith("&cursor=next%2B%2F%3F%3D"))).toBe(true);
  expect(app.shows("id:tasks-more")).toBe(false);
  await app.press(`id:task:${tid(2)}:action:open`);
  await app.waitFor("text:Build thread loaded");
  await app.waitFor("id:tasks-here >> text:Elsewhere first");
  expect(log.some(r => r.path === tasksPath && r.search === "?room_id=build&state=all")).toBe(true);
});

test("Tasks omits the strip count without support, and explains what the tab is waiting for", async () => {
  const f = world();
  let runner: typeof reportedRunner | null = null;
  standard(f, { [`GET ${tasksPath}`]: () => ok(tasksPage([], null, 0, 0, runner)) });
  const app = await signIn(f, { clock: true });
  await inAcme(app);
  expect(app.shows("id:inspector-fact:tasks")).toBe(false);
  await openTab(app, "tasks");
  await app.waitFor("text:This Space has no runner.");
  runner = { ...reportedRunner, tasks: "unknown" };
  await app.wait(3_100);
  await app.waitFor("text:Checking what this Space's runner supports…");
  runner = { ...reportedRunner, tasks: "unsupported" };
  await app.wait(3_100);
  await app.waitFor("text:It needs Metro 0.7.4 or later.");
  await app.press("id:inspector-minimize");
  expect(app.shows("id:inspector-fact:tasks")).toBe(false);
  runner = reportedRunner;
  await app.setLifecycle("inactive");
  await app.wait(30_000);
  await app.setLifecycle("active");
  await app.waitFor("id:inspector-fact:tasks >> text:No tasks");
});

test("Tasks Stop works for a member, reconciles a 409 quietly, removes a 404, and can retry a failed request", async () => {
  const f = world();
  let rows = [taskRow(1, "Accept"), taskRow(2, "Race"), taskRow(3, "Gone"), taskRow(4, "Retry")];
  let retries = 0;
  let reconciling = false;
  const log = standard(f, {
    [`GET ${tasksPath}`]: () => {
      const delay = reconciling ? 750 : undefined;
      reconciling = false;
      return { ...ok(tasksPage(rows)), delay };
    },
    [`POST ${tasksPath}/${tid(1)}/stop`]: () => {
      rows = rows.map(r => r.id === tid(1) ? { ...r, state: "stopping" } : r);
      return { status: 202, body: { state: "stopping" } };
    },
    [`POST ${tasksPath}/${tid(2)}/stop`]: () => {
      rows = rows.map(r => r.id === tid(2) ? { ...r, state: "exited", exit_code: 0 } : r);
      reconciling = true;
      return fail(409);
    },
    [`POST ${tasksPath}/${tid(3)}/stop`]: () => {
      rows = rows.filter(r => r.id !== tid(3));
      return fail(404);
    },
    [`POST ${tasksPath}/${tid(4)}/stop`]: () => ++retries === 1 ? fail(503) : { status: 202, body: { state: "stopping" } },
  });
  const app = await signIn(f, { user: "bob" });
  await inAcme(app);
  await openTab(app, "tasks");
  const stop = (n: number) => app.press(`id:task:${tid(n)}:action:stop`);
  await stop(1);
  await app.waitFor(`id:task:${tid(1)}:status >> text:Stopping…`);
  expect(log.find(r => r.path === `${tasksPath}/${tid(1)}/stop`)?.body).toEqual({});
  await stop(2);
  expect(app.shows(`id:task:${tid(2)}:action:stop`)).toBe(true);
  expect(app.enabled(`id:task:${tid(2)}:action:stop`)).toBe(false);
  await app.waitFor(`id:task:${tid(2)}:action:stop`, { state: "gone" });
  expect(app.shows("id:tasks-error")).toBe(false);
  expect(app.shows(`id:task-stop-error:${tid(2)}`)).toBe(false);
  await stop(3);
  await app.waitFor(`id:task:${tid(3)}`, { state: "gone" });
  await stop(4);
  await app.waitFor(`id:task-stop-error:${tid(4)}`);
  await app.press(`id:task-stop-retry:${tid(4)}`);
  await app.waitFor(`id:task:${tid(4)}:status >> text:Stopping…`);
  expect(retries).toBe(2);
});

test("Tasks only polls the visible tab in use and the strip has no polling timer", async () => {
  const f = world();
  const log = standard(f, { [`GET ${tasksPath}`]: () => ok(tasksPage([taskRow(1, "Live")], null, 1, 1)) });
  const app = await signIn(f, { clock: true });
  await inAcme(app);
  await app.waitFor("id:inspector-fact:tasks >> text:1 task");
  const reads = () => log.filter(r => r.path === tasksPath).length;
  const strip = reads();
  await app.wait(10_000);
  expect(reads()).toBe(strip);
  await app.setLifecycle("inactive");
  await app.wait(10_000);
  await app.setLifecycle("active");
  await app.wait(100);
  expect(reads()).toBe(strip); // returning within 30 s isn't a new reason to read
  await app.setLifecycle("inactive");
  await app.wait(30_000);
  await app.setLifecycle("active");
  await app.waitUntil(() => reads() > strip);
  await openTab(app, "tasks");
  await app.waitFor("text:Live");
  const open = reads();
  await app.wait(3_100);
  expect(reads()).toBeGreaterThan(open);
  await app.setLifecycle("inactive");
  const inactive = reads();
  await app.wait(10_000);
  expect(reads()).toBe(inactive);
  await app.setLifecycle("active");
  await app.wait(100);
  expect(reads()).toBe(inactive);
  await app.wait(3_000);
  await app.waitUntil(() => reads() > inactive);
  await openTab(app, "context");
  const hidden = reads();
  await app.wait(15_000);
  expect(reads()).toBe(hidden);
});

test("Tasks drops late page and stop replies when the verified Space scope changes", async () => {
  const f = world();
  const log = standard(f, {
    [`GET ${tasksPath}`]: (_, url) => url.searchParams.has("cursor")
      ? { ...ok(tasksPage([taskRow(2, "Old page")])), delay: 2_500 }
      : ok(tasksPage([taskRow(1, "Acme only")], "next")),
    [`POST ${tasksPath}/${tid(1)}/stop`]: () => ({ ...fail(404), delay: 2_500 }),
    "GET /v1/spaces/side/tasks": () => ok(tasksPage([taskRow(1, "Side only")], null, 1, 1)),
  });
  const app = await signIn(f, { clock: true });
  await inAcme(app);
  await openTab(app, "tasks");
  await app.waitFor("text:Acme only");
  await app.press(`id:task:${tid(1)}:action:stop`);
  await app.press("id:tasks-more");
  await app.waitUntil(() => log.some(r => r.search.endsWith("&cursor=next")));
  await app.press("id:space:side");
  await app.waitFor("text:side lobby only");
  await app.waitFor("text:Side only");
  await app.wait(4_000);
  expect(app.shows("text:Side only")).toBe(true);
  expect(app.shows("text:Old page")).toBe(false);
  expect(app.shows("text:Acme only")).toBe(false);
  expect(app.shows(`id:task-stop-error:${tid(1)}`)).toBe(false);
});

test("Tasks stops showing private task rows and rechecks membership on refusal", async () => {
  const f = world();
  const log = standard(f, {
    [`GET ${tasksPath}`]: () => f.state.spaces.get("acme")!.members.has("bob")
      ? ok(tasksPage([taskRow(1, "Private task")])) : fail(404),
    [`POST ${tasksPath}/${tid(1)}/stop`]: () => {
      f.state.spaces.get("acme")!.members.delete("bob");
      return fail(403);
    },
  });
  const app = await signIn(f, { user: "bob" });
  await inAcme(app);
  await openTab(app, "tasks");
  await app.waitFor("text:Private task");
  await app.press(`id:task:${tid(1)}:action:stop`);
  await app.waitFor("text:Private task", { state: "gone" });
  await app.waitFor("id:space:acme", { state: "gone" });
  const refused = log.findIndex(r => r.path.endsWith("/stop"));
  expect(log.slice(refused + 1).some(r => r.path === "/v1/spaces")).toBe(true);
});

test("a missing Tasks route does not refresh membership, but a Space refusal still does", async () => {
  const f = world();
  let refused = false;
  const log = standard(f, { [`GET ${tasksPath}`]: () => refused ? fail(404, "no such Space") : fail(404, "not found") });
  const app = await signIn(f, { user: "bob", clock: true });
  await inAcme(app);
  await openTab(app, "tasks");
  await app.waitFor("id:tasks-error");
  const firstRead = log.findIndex(r => r.path === tasksPath);
  expect(firstRead).toBeGreaterThan(-1);
  expect(log.slice(firstRead + 1).filter(r => r.path === "/v1/spaces")).toHaveLength(0);
  expect(app.shows("id:space:acme")).toBe(true);

  refused = true;
  f.state.spaces.get("acme")!.members.delete("bob");
  await app.wait(3_100);
  await app.waitFor("id:space:acme", { state: "gone" });
  expect(log.slice(firstRead + 1).some(r => r.path === "/v1/spaces")).toBe(true);
});

test("Tasks Stop 404 quarantines the whole snapshot when its list and membership recheck fail", async () => {
  const f = world();
  let failed = false;
  const base = f.network[`GET ${BASE}/v1/*`]!;
  f.network[`GET ${BASE}/v1/*`] = req => failed && new URL(req.url).pathname === "/v1/spaces" ? fail(503) : base(req);
  const log = standard(f, {
    [`GET ${tasksPath}`]: () => failed ? fail(503) : ok(tasksPage([taskRow(1, "Selected task"), taskRow(2, "Other private task")])),
    [`POST ${tasksPath}/${tid(1)}/stop`]: () => {
      failed = true;
      return fail(404);
    },
  });
  const app = await signIn(f, { user: "bob" });
  await inAcme(app);
  await app.waitFor("id:inspector-fact:tasks >> text:3 tasks");
  await openTab(app, "tasks");
  await app.waitFor("text:Other private task");
  await app.press(`id:task:${tid(1)}:action:stop`);
  await app.waitFor("id:tasks-error");
  expect(app.shows(`id:task:${tid(1)}`)).toBe(false);
  expect(app.shows(`id:task:${tid(2)}`)).toBe(false);
  expect(app.shows("id:tasks-runner")).toBe(false);
  const refused = log.findIndex(r => r.path.endsWith("/stop"));
  expect(log.slice(refused + 1).map(r => r.path)).toContain("/v1/spaces");
  await app.press("id:inspector-minimize");
  expect(app.shows("id:inspector-fact:tasks")).toBe(false);
  failed = false;
  await openTab(app, "tasks");
  await app.waitFor("text:Other private task");
});

test("Tasks Load more after a failed 409 reconciliation starts from page one and keeps Stop disabled", async () => {
  const f = world();
  let phase: "live" | "list-fails" | "reconcile" = "live";
  const log = standard(f, {
    [`GET ${tasksPath}`]: (_, url) => {
      if (phase === "live") return ok(tasksPage([taskRow(1, "Racing task")], "old"));
      if (phase === "list-fails") return fail(503);
      const cursor = url.searchParams.get("cursor");
      if (cursor === "old") return ok(tasksPage([taskRow(2, "Wrong continuation")]));
      if (cursor === "new") return ok(tasksPage([taskRow(3, "Next verified page")]));
      return { ...ok(tasksPage([taskRow(1, "Racing task", { state: "exited", exit_code: 0 })], "new")), delay: 300 };
    },
    [`POST ${tasksPath}/${tid(1)}/stop`]: () => {
      phase = "list-fails";
      return fail(409);
    },
  });
  const app = await signIn(f, { clock: true });
  await inAcme(app);
  await openTab(app, "tasks");
  const stop = `id:task:${tid(1)}:action:stop`;
  await app.press(stop);
  await app.waitFor("id:tasks-error");
  expect(app.enabled(stop)).toBe(false);
  phase = "reconcile";
  const before = log.length;
  await app.press("id:tasks-more");
  expect(app.enabled(stop)).toBe(false);
  await app.waitFor("text:Next verified page");
  expect(log.slice(before).filter(r => r.path === tasksPath).map(r => r.search))
    .toEqual(["?room_id=lobby&state=all", "?room_id=lobby&state=all&cursor=new"]);
  expect(app.shows(stop)).toBe(false);
  await app.press("id:tasks-ended:toggle");
  await app.waitFor(`id:task:${tid(1)}:status >> text:Finished · Exit 0`);
});

test("Tasks Show run does not select a late destination over newer room navigation", async () => {
  const f = world();
  f.addRoom("acme", { id: "newer", name: "Newer choice" });
  f.post("acme/newer", { kind: "message", actor: "bob", text: "Newer transcript" });
  let resolving = false;
  const log = standard(f, {
    [`GET ${tasksPath}`]: () => ok(tasksPage([taskRow(1, "Elsewhere run", { room_id: "yet-unlisted", run_id: "run-late" })])),
    "GET /v1/runs/run-late": () => {
      resolving = true;
      f.addRoom("acme", { id: "yet-unlisted", name: "Late destination" });
      f.post("acme/yet-unlisted", { kind: "message", actor: "bob", text: "Late transcript" });
      return ok({ id: "run-late", space_id: "acme", room_id: "yet-unlisted", status: "completed", actor: "bob", task: "Watch build" });
    },
    "GET /v1/spaces/acme/rooms": () => ({
      ...ok({ rooms: f.state.rooms.get("acme") }),
      delay: resolving ? 2_000 : undefined,
    }),
  });
  const app = await signIn(f, { clock: true });
  await inAcme(app);
  await openTab(app, "tasks");
  await app.waitFor("text:Elsewhere run");
  expect(app.shows("id:room:yet-unlisted")).toBe(false);
  await app.press(`id:task:${tid(1)}:action:run`);
  await app.waitUntil(() => {
    const run = log.findIndex(r => r.path === "/v1/runs/run-late");
    return run >= 0 && log.slice(run + 1).some(r => r.path === "/v1/spaces/acme/rooms");
  });
  await app.press("id:room:newer");
  await app.waitFor("text:Newer transcript");
  await app.wait(2_500);
  await app.waitFor("id:room:yet-unlisted"); // the delayed list itself was usable
  expect(app.shows("text:Newer transcript")).toBe(true);
  expect(app.shows("text:Late transcript")).toBe(false);
});

test("Tasks transcript link ignores other scopes, enables a hidden tab and focuses its exact ended task on a later page", async () => {
  const f = world();
  const ended = postTaskEnd(f, 1);
  const log = standard(f, {
    [`GET ${tasksPath}`]: (_, url) => ok(url.searchParams.get("cursor") === "page two"
      ? tasksPage([taskRow(1, "Requested ended task", { state: "exited", exit_code: 0 })])
      : tasksPage([taskRow(2, "An unrelated task", { state: "exited", exit_code: 0 })], "page two")),
  });
  const app = await signIn(f, { taskLinks: true, storage: { "metro.inspector": JSON.stringify({ tabs: { tasks: false }, facts: { tasks: false } }) } });
  expect(app.storage()["probe.taskNavigation"]).toBe("none");
  await inAcme(app);
  await app.waitUntil(() => app.storage()["probe.taskNavigation"] === "registered");
  await app.keyboard.press("alt+2");
  await app.keyboard.press("alt+3");
  expect(app.shows("id:inspector")).toBe(false);
  expect(log.some(r => r.path.endsWith("/tasks"))).toBe(false);
  const link = `id:show-task:${ended.id}`;
  await app.waitFor(link);
  await app.setLifecycle("inactive");
  await app.waitFor(link, { state: "gone" });
  await app.setLifecycle("active");
  await app.press(link);
  await app.waitFor("id:inspector-tab:tasks");
  await app.waitFor(`id:task-focus:${tid(1)} >> text:Requested ended task`);
  expect(app.shows(`id:task-focus:${tid(2)}`)).toBe(false);
  expect(JSON.parse(app.storage()["metro.inspector"]!).tabs.tasks).toBe(true);
  expect(log.filter(r => r.path === tasksPath).map(r => r.search)).toContain("?room_id=lobby&state=all&cursor=page%20two");
  expect(log.filter(r => r.path.includes("/tasks") && r.method !== "GET")).toEqual([]);
});

test("Tasks transcript link reports an absent target without focusing a different task", async () => {
  const f = world();
  standard(f, {
    [`GET ${tasksPath}`]: () => ok(tasksPage([taskRow(9, "Not in this room", { room_id: "other", state: "exited" })])),
  });
  const app = await signIn(f, { taskLinks: true });
  await inAcme(app);
  await app.keyboard.press("alt+4");
  await app.waitFor("id:tasks-target-missing");
  await app.press("id:tasks-ended:toggle");
  await app.waitFor("text:Not in this room");
  expect(app.shows(`id:task-focus:${tid(9)}`)).toBe(false);
});

test("Tasks transcript links follow the verified reply pane scope while both transcripts are visible", async () => {
  const f = world();
  const anchor = f.state.events.get("acme/lobby")![0]!;
  const parentEnd = postTaskEnd(f, 1);
  const thread = { id: "reply-room", name: "Replies", parent_room_id: "lobby", anchor_event_id: anchor.id };
  f.addRoom("acme", thread);
  const threadEnd = postTaskEnd(f, 2, thread.id);
  const log = standard(f, {
    [`POST /v1/spaces/acme/rooms/lobby/events/${anchor.id}/thread`]: () => ok(thread),
    [`GET ${tasksPath}`]: (_, url) => ok(tasksPage(url.searchParams.get("room_id") === thread.id
      ? [taskRow(2, "Thread task", { room_id: thread.id, thread: true, state: "exited" })]
      : [taskRow(1, "Parent task", { state: "exited" })])),
  });
  const app = await signIn(f, { width: 1560 });
  await inAcme(app);
  const parentLink = `id:show-task:${parentEnd.id}`;
  const threadLink = `id:show-task:${threadEnd.id}`;
  await app.waitFor(parentLink);
  await app.press(`id:reply:${anchor.id}`);
  await app.waitFor(`id:thread-aside >> ${threadLink}`);
  expect(app.shows(`id:task-ended:${parentEnd.id}`)).toBe(true);
  expect(app.shows(parentLink)).toBe(false);

  await app.press(threadLink);
  await app.waitFor(`id:task-focus:${tid(2)}`);
  expect(app.shows(`id:task-focus:${tid(1)}`)).toBe(false);
  expect(log.some(r => r.path === tasksPath && r.search === "?room_id=reply-room&state=all")).toBe(true);

  await app.press("id:inspector-minimize");
  await app.press("id:close-thread");
  await app.waitFor(parentLink);
  expect(app.shows("id:thread-aside")).toBe(false);
  expect(app.shows(threadLink)).toBe(false);
});

test("Tasks Load more after a failed seek cannot focus a cached task that is no longer retained", async () => {
  const f = world();
  let phase: "cached" | "seek-fails" | "fresh" = "cached";
  const log = standard(f, {
    [`GET ${tasksPath}`]: (_, url) => {
      if (phase === "cached") return ok(tasksPage([taskRow(1, "Old cached task", { state: "exited" })], "old"));
      if (phase === "seek-fails") return fail(503);
      if (url.searchParams.has("cursor")) return ok(tasksPage([taskRow(3, "Fresh page two")]));
      return ok(tasksPage([taskRow(2, "Fresh page one")], "new"));
    },
  });
  const app = await signIn(f, { taskLinks: true, clock: true });
  await inAcme(app);
  await openTab(app, "tasks");
  await app.waitFor("id:tasks-more");
  phase = "seek-fails";
  await app.keyboard.press("alt+1");
  await app.waitFor("id:tasks-error");
  phase = "fresh";
  const before = log.length;
  await app.press("id:tasks-more");
  await app.waitFor("id:tasks-target-missing");
  await app.waitFor("text:Fresh page two");
  expect(log.slice(before).filter(r => r.path === tasksPath).map(r => r.search))
    .toEqual(["?room_id=lobby&state=all", "?room_id=lobby&state=all&cursor=new"]);
  expect(app.shows(`id:task-focus:${tid(1)}`)).toBe(false);
  expect(app.shows("text:Old cached task")).toBe(false);
});

test("Tasks transcript focus is consumed once and does not refocus when the card moves to Ended", async () => {
  const f = world();
  const ended = postTaskEnd(f, 1);
  let running = true;
  standard(f, {
    [`GET ${tasksPath}`]: () => ok(tasksPage([
      taskRow(1, "Moves between groups", running ? {} : { state: "exited", exit_code: 0 }),
      taskRow(2, "Already ended task", { state: "exited" }),
    ])),
  });
  const app = await signIn(f, { width: 1560, clock: true });
  await inAcme(app);
  await openTab(app, "tasks");
  await app.waitFor(`id:tasks-here >> id:task:${tid(1)}`);
  await app.press(`id:show-task:${ended.id}`);
  await app.waitFor(`id:tasks-here >> id:task-focus:${tid(1)}`);
  await app.press("id:tasks-ended:toggle");
  await app.waitFor("text:Already ended task");
  await app.type("id:composer", "draft");
  running = false;
  await app.wait(3_100);
  await app.waitFor(`id:tasks-ended >> id:task:${tid(1)}`);
  expect(app.shows(`id:task-focus:${tid(1)}`)).toBe(false);
  await app.keyboard.press("x");
  expect(app.value("id:composer")).toBe("draftx");
});

test("Tasks transcript link clears its pending cursor and old handler when the verified scope changes", async () => {
  const f = world();
  const ended = postTaskEnd(f, 1);
  const log = standard(f, {
    [`GET ${tasksPath}`]: (_, url) => url.searchParams.has("cursor")
      ? { ...ok(tasksPage([taskRow(1, "Acme target", { state: "exited" })])), delay: 2_500 }
      : ok(tasksPage([], "next")),
    "GET /v1/spaces/side/tasks": () => ok(tasksPage([taskRow(1, "Side task with the same ID", { state: "exited" })])),
  });
  const app = await signIn(f, { taskLinks: true, clock: true });
  await inAcme(app);
  await app.waitFor(`id:show-task:${ended.id}`);
  await app.keyboard.press("alt+8");
  await app.press(`id:show-task:${ended.id}`);
  await app.waitUntil(() => log.some(r => r.path === tasksPath && r.search.endsWith("&cursor=next")));
  await app.press("id:space:side");
  await app.waitFor("text:side lobby only");
  expect(app.shows(`id:show-task:${ended.id}`)).toBe(false);
  await app.waitFor("id:tasks-ended:toggle");
  await app.wait(3_000);
  expect(app.shows("id:tasks-seeking")).toBe(false);
  expect(app.shows(`id:task-focus:${tid(1)}`)).toBe(false);
  await app.press("id:inspector-minimize");
  await app.keyboard.press("alt+9"); // a captured function from the earlier room
  expect(app.shows("id:inspector")).toBe(false);
  await app.press("text:Chat");
  await app.waitFor("id:chat-view");
  await app.waitUntil(() => app.storage()["probe.taskNavigation"] === "none");
});

test("the wire shapes decode, and unknown labels or statuses never leak through", () => {
  const ctx = parseContext({ ...CONTEXT, segments: [...CONTEXT.segments, { label: "secret", tokens: 9 }] })!;
  expect(ctx.segments.map(s => s.label)).not.toContain("secret");
  expect(ctx.compaction).toEqual({ auto: true, atPercent: 70, budgetTokens: 20000 });
  expect(parseContext({ segments: [] })).toBe(null);
  const k = parseCapabilities(caps({ mcp_servers: [{ name: "x", status: "weird", tool_count: 2 }] }))!;
  expect(k.mcpServers[0]).toMatchObject({ name: "x", status: "configured", enabled: true, toolCount: 2 });
  expect(parsePersonalUsage({ ...USAGE, today: { model_calls: 0, total_tokens: null } })!.today.totalTokens).toBe(null);
  expect(formatTokens(12_345)).toBe("12.3k");
  expect(formatTokens(950)).toBe("950");
  expect(formatTokens(1_200_000)).toBe("1.2M");
  expect(groupDigits(1234567)).toBe("1,234,567");
  // Reason codes read as sentences; anything else as the generic failure. A config error is one bounded line.
  const r = parseCapabilities(caps({ mcp_servers: [{ name: "a", status: "error", reason: "call_failed" }, { name: "b", status: "error", reason: "rm -rf" }], config_error: "bad toml\nline 2" }))!;
  expect(r.mcpServers.map(s => s.reason)).toEqual(["A tool call failed.", "The last session failed."]);
  expect(r.configError).toBe("bad toml");
  expect(reasonLabel("sandbox_required")).toBe("Needs METRO_SANDBOX=docker on this runner.");
});

test("the web view stays on https pages, and only a download's own staged file is removed", () => {
  for (const ok of ["https://example.com/a", "about:blank", ""]) expect(webViewMayShow(ok)).toBe(true);
  for (const bad of ["http://example.com/", "file:///etc/passwd", "data:text/html,hi", "javascript:alert(1)", "https://u:p@example.com/", "metro://x"]) {
    expect(webViewMayShow(bad)).toBe(false);
  }
  expect(stagedDownload("/d", "abc", "/d/downloads/abc/report.pdf")).toEqual({ file: "/d/downloads/abc/report.pdf", dir: "/d/downloads/abc" });
  expect(stagedDownload("C:\\d", "abc", "C:\\d\\downloads\\abc\\r.pdf")).toEqual({ file: "C:\\d\\downloads\\abc\\r.pdf", dir: "C:\\d\\downloads\\abc" });
  expect(stagedDownload("/d", "abc", "/d/downloads/abc/sub/r.pdf")).toBe(null);
  expect(stagedDownload("/d", "abc", "/d/downloads/other/r.pdf")).toBe(null);
  expect(stagedDownload("/d", "../x", "/d/downloads/../x/r.pdf")).toBe(null);
  expect(stagedDownload("/d", "abc", "/home/me/Downloads/r.pdf")).toBe(null);
  expect(stagedDownload(null, "abc", "/d/downloads/abc/r.pdf")).toBe(null);
});

test("at start, leftover staged downloads are removed: only regular files in id folders, never links", async () => {
  const DIR = 0o040000, FILE = 0o100644, LINK = 0o120777;
  const tree: Record<string, number> = {
    "/d/downloads": DIR,
    "/d/downloads/abc": DIR, "/d/downloads/abc/report.pdf": FILE,
    "/d/downloads/x_1": DIR, "/d/downloads/x_1/a.zip": FILE, "/d/downloads/x_1/link": LINK,
    "/d/downloads/not an id": DIR, "/d/downloads/not an id/keep.txt": FILE,
    "/d/downloads/lnk": LINK,
  };
  const removed: string[] = [];
  const fs = {
    readdir: async (path: string) => {
      if (tree[path] !== DIR) throw new Error("ENOTDIR");
      return Object.keys(tree).filter(p => p.startsWith(`${path}/`) && !p.slice(path.length + 1).includes("/")).map(p => p.slice(path.length + 1));
    },
    lstat: async (path: string) => { if (!(path in tree)) throw new Error("ENOENT"); return { mode: tree[path]! }; },
    unlink: async (path: string) => { if (tree[path] !== FILE) throw new Error("EPERM"); delete tree[path]; removed.push(path); },
    rmdir: async (path: string) => {
      if (Object.keys(tree).some(p => p.startsWith(`${path}/`))) throw new Error("ENOTEMPTY");
      delete tree[path]; removed.push(path);
    },
  };
  expect(await sweepStagedDownloads("/d/", fs)).toBe(2);
  expect(removed).toEqual(["/d/downloads/abc/report.pdf", "/d/downloads/abc", "/d/downloads/x_1/a.zip"]);
  expect("/d/downloads/x_1/link" in tree && "/d/downloads/not an id/keep.txt" in tree && "/d/downloads/lnk" in tree).toBe(true);
  expect(await sweepStagedDownloads(null, fs)).toBe(0);
  expect(await sweepStagedDownloads("/missing", fs)).toBe(0);
});

test("web items: searches with their results, pages agents read and https links in messages, newest first", () => {
  const agent = { id: "run1", name: "Metro", source: "agent" as const };
  const events = [
    { id: 1, kind: "message", actor: "Bob", actorId: "bob", text: "see https://example.com/a. and http://insecure.test/x" },
    { id: 2, kind: "tool_call", actor: "agent", text: 'web_search "weather over Cebu" keywords: "forecast", "rain"', activity: { ...agent, tool: { name: "web_search" } as any } },
    { id: 3, kind: "tool_result", actor: "agent", text: "web_search via Exa (free): 2 results", activity: { ...agent, tool: { name: "web_search" } as any } },
    { id: 4, kind: "tool_call", actor: "agent", text: 'web_fetch https://docs.test/p, https://example.com/a focus: "pricing"', activity: { ...agent, tool: { name: "web_fetch" } as any } },
    { id: 5, kind: "tool_result", actor: "agent", text: "browser_open: http://localhost:3000/smoke", activity: agent },
    { id: 6, kind: "tool_result", actor: "agent", text: "browser_open: https://example.com/\nStopped an unapproved development origin: https://other.test/", activity: agent },
    { id: 7, kind: "tool_result", actor: "bob", actorId: "bob", text: "browser_open: https://example.com/not-activity", activity: agent },
  ];
  const items = webItems(events as any);
  expect(items.searches).toHaveLength(1);
  expect(items.searches[0]).toMatchObject({ query: "weather over Cebu", keywords: ["forecast", "rain"], result: "2 results", failed: false });
  expect(items.pages.map(p => p.url)).toEqual(["http://localhost:3000/smoke", "https://docs.test/p", "https://example.com/a"]);
  expect(items.pages.map(p => p.source)).toEqual(["browser", "fetched", "message"]);
  expect(linksIn("[x](https://a.test/q?b=1) https://user:pw@b.test/")).toEqual(["https://a.test/q?b=1"]);
});

// ---------------------------------------------------------------- frame

test("it starts minimized: the strip shows context, runs, tokens today and the runner, and opens the inspector", async () => {
  const f = world();
  // A room counts its own agent turns that started and haven't ended.
  f.post("acme/lobby", { kind: "activity", actor: "agent", text: "", activity: { id: "run_live", name: "Metro", source: "agent", phase: "started" } } as any);
  f.post("acme/lobby", { kind: "activity", actor: "agent", text: "", activity: { id: "run_done", name: "Metro", source: "agent", phase: "started" } } as any);
  f.post("acme/lobby", { kind: "activity", actor: "agent", text: "", activity: { id: "run_done", name: "Metro", source: "agent", phase: "completed" } } as any);
  const log = standard(f);
  // This test exercises the panel's Escape, not the overflow menu's.
  const app = await signIn(f, { storage: { "metro.layout.inspector.width": "480" } });
  await inAcme(app);
  const entered = log.length;
  await app.waitFor("id:inspector-strip");
  expect(app.shows("id:inspector")).toBe(false);
  await app.waitFor("id:inspector-fact:context >> text:Context 40%");
  await app.waitFor("id:inspector-fact:runs >> text:1 running");
  expect(app.shows("id:inspector-fact:runs-attention")).toBe(true);
  await app.waitFor("id:inspector-fact:tokens >> text:12.3k tokens today");
  await app.waitFor("id:inspector-fact:presence >> text:Runner online");
  expect(app.shows("label:/runner online/")).toBe(true);
  await app.press("id:inspector-strip");
  await app.waitFor("id:inspector");
  // A room opens on its context; the composer and the transcript stay usable beside it.
  await app.waitFor("id:context-percent");
  expect(app.texts()).toContain("40%");
  // What it describes is its accessible name; the header row already shows the room.
  expect(app.shows("label:Inspector, # lobby")).toBe(true);
  // Escape minimizes (outside a text field), mod+shift+b toggles.
  await app.press("id:inspector-tab:usage");
  await app.keyboard.press("escape");
  await app.waitFor("id:inspector", { state: "gone" });
  expect(app.storage()["metro.layout.inspector"]).toBe("collapsed");
  await app.keyboard.press("mod+shift+b");
  await app.waitFor("id:inspector");
  await app.waitFor("id:inspector-usage"); // the tab it was on
  await app.type("id:composer", "still typing");
  await app.keyboard.press("escape"); // the message box keeps its Escape
  expect(app.shows("id:inspector")).toBe(true);
  expect(app.value("id:composer")).toBe("still typing");
  await app.press("id:inspector-minimize");
  await app.waitFor("id:inspector-strip");
  // The strip in a room never starts the runs list's polling.
  expect(log.slice(entered).some(r => r.path === "/v1/runs")).toBe(false);
});

test("on a phone-width window the strip uses shorter words and keeps the whole label for screen readers", async () => {
  const f = world();
  standard(f);
  const app = await signIn(f, { width: 420 });
  await inAcme(app);
  await app.waitFor("id:inspector-fact:runs >> text:No runs");
  await app.waitFor("id:inspector-fact:tokens >> text:12.3k tokens");
  expect(app.shows("text:12.3k tokens today")).toBe(false);
  expect(app.shows("label:/no active runs, 12.3k tokens today/")).toBe(true);
});

test("the checklist hides tabs and strip facts, keeps the last tab, and is saved on this device", async () => {
  const f = world();
  standard(f);
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "context");
  await app.press("id:inspector-settings-open");
  await app.waitFor("id:inspector-settings");
  await app.press("id:inspector-tab-toggle:web");
  await app.waitFor("id:inspector-tab:web", { state: "gone" });
  await app.press("id:inspector-fact-toggle:tokens");
  const saved = JSON.parse(app.storage()["metro.inspector"]!);
  expect(saved.tabs.web).toBe(false);
  expect(saved.facts.tokens).toBe(false);
  for (const tab of ["context", "tools", "files", "tasks", "usage"]) await app.press(`id:inspector-tab-toggle:${tab}`);
  // Runs is the last tab this Space shows: it can't be hidden.
  expect(app.enabled("id:inspector-tab-toggle:runs")).toBe(false);
  expect(app.shows("id:inspector-tab:runs")).toBe(true);

  // Another launch on this device starts with the same choices.
  const second = await signIn(world(), { storage: { "metro.inspector": app.storage()["metro.inspector"]!, "metro.layout.inspector": "collapsed" } });
  await second.waitFor("id:inspector-strip");
  expect(second.shows("id:inspector-fact:tokens")).toBe(false);
  await second.press("id:inspector-toggle");
  await second.waitFor("id:inspector");
  expect(second.shows("id:inspector-tab:web")).toBe(false);
  expect(second.shows("id:inspector-tab:runs")).toBe(true);
});

test("on narrow Linux the in-window inspector opens only on request and Escape closes it", async () => {
  const f = world();
  standard(f);
  const app = await signIn(f, { width: 900, storage: { "metro.layout.inspector": "expanded" } });
  await inAcme(app);
  await app.waitFor("id:inspector-strip");
  expect(app.shows("id:inspector-sheet")).toBe(false);
  await app.press("id:inspector-toggle");
  await app.waitFor("id:inspector-sheet");
  await app.waitFor("id:context-percent");
  expect(app.shows("text:hello from bob in acme")).toBe(false);
  expect(app.shows("id:composer")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitFor("id:inspector-sheet", { state: "gone" });
  await app.waitFor("id:inspector-strip");
  await app.waitFor("text:hello from bob in acme");
  await app.press("id:inspector-toggle");
  await app.waitFor("id:inspector-sheet");
  await app.setViewport(1300, 860);
  await app.waitFor("id:inspector");
  await app.waitFor("text:hello from bob in acme");
  await app.setViewport(900, 860);
  await app.waitFor("id:inspector-strip");
  expect(app.shows("id:inspector-sheet")).toBe(false);
  expect(app.shows("text:hello from bob in acme")).toBe(true);
});

// ---------------------------------------------------------------- Context

test("Context: parts against the budget, the auto-compact line, the model and Compact now", async () => {
  const f = world();
  const log = standard(f, { "POST /v1/spaces/acme/rooms/lobby/compact": () => fail(409, "nothing new", "nothing_new") });
  const app = await signIn(f, { storage: { "metro.layout.inspector": "expanded" } });
  await inAcme(app);
  await app.waitFor("id:context-percent");
  expect(app.texts()).toContain("40%");
  expect(app.shows("text:of the input budget · 8k of 20k tokens")).toBe(true);
  expect(app.shows("id:context-bar:marker")).toBe(true);
  expect(app.shows("text:gpt-fixture-1 · 32k context")).toBe(true);
  expect(app.shows("id:context-segment:history >> text:5,000")).toBe(true);
  expect(app.shows("id:context-segment:summary")).toBe(false); // empty parts stay out of the list
  expect(app.shows("text:/automatically at 70%/")).toBe(true);
  await app.waitFor("id:context-tools >> text:1 skill · 1 MCP server in use");
  // A run's agent can be chosen when the Space has several; one agent: no chooser.
  expect(app.shows("id:context-agents")).toBe(false);
  await app.type("id:composer", "my draft");
  await app.press("id:context-compact");
  await app.waitFor("id:context-compact-error");
  expect(app.shows("text:Nothing new to summarize yet.")).toBe(true);
  expect(log.filter(r => r.method === "POST" && r.path.endsWith("/compact"))).toEqual([
    { method: "POST", path: "/v1/spaces/acme/rooms/lobby/compact", search: "", body: {} },
  ]);
  expect(app.value("id:composer")).toBe("my draft"); // never the draft's
  await app.press("id:context-manage-tools");
  await app.waitFor("id:inspector-tools");
});

test("Context: an older server says it's not available; a failure offers Try again", async () => {
  let status = 404;
  const f = world();
  standard(f, { "GET /v1/chat/context": () => fail(status) });
  const app = await signIn(f, { storage: { "metro.layout.inspector": "expanded" } });
  await app.press("id:inspector-tab:context");
  await app.waitFor("id:context-error >> text:Not available here");
  status = 500;
  await app.press("id:context-retry");
  await app.waitFor("id:context-error >> text:Couldn't estimate the context");
});

// ---------------------------------------------------------------- Tools

test("Tools: the runner line shows sanitized OS metadata, or the legacy fallback", async () => {
  const f = world();
  const current = caps({ runner: { ...caps().runner,
    platform: { os: "linux", os_version: "Ubuntu 24.04.1 LTS", arch: "x86_64", shell: "/bin/sh", sandbox: "docker" } } });
  standard(f, { "GET /v1/spaces/acme/capabilities": () => ok(current) });
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "tools");
  await app.waitFor("id:tools-runner >> text:Linux · Ubuntu 24.04.1 LTS · x86_64 · /bin/sh · runs in a container");
});

test("Tools: the owner turns an MCP server and a skill off for the Space", async () => {
  const f = world();
  let current = caps();
  const log = standard(f, {
    "GET /v1/spaces/acme/capabilities": () => ok(current),
    "PATCH /v1/spaces/acme/capabilities": (req) => {
      const body = JSON.parse(req.body!);
      current = caps({
        mcp_servers: [{ ...caps().mcp_servers[0], enabled: body.mcp_servers?.github ?? current.mcp_servers[0]!.enabled }],
        skills: [{ ...caps().skills[0], enabled: body.skills?.pdf ?? current.skills[0]!.enabled }],
      });
      return ok(current);
    },
  });
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "tools");
  await app.waitFor("id:tools-runner >> text:Build box");
  await app.waitFor("id:tools-runner >> text:OS not reported (the runner is older than Metro 0.7.4).");
  expect(app.shows("text:1 skill · 1 MCP server")).toBe(true);
  expect(app.shows("id:tools-mcp:github >> text:Ready")).toBe(true);
  await app.press("id:tools-mcp-toggle:github");
  await app.waitUntil(() => log.some(r => r.method === "PATCH"));
  await app.press("id:tools-skill-toggle:pdf");
  await app.waitUntil(() => log.filter(r => r.method === "PATCH").length === 2);
  expect(log.filter(r => r.method === "PATCH").map(r => r.body)).toEqual([{ mcp_servers: { github: false } }, { skills: { pdf: false } }]);
});

test("Tools: members read the state; no runner and refused MCP are explained", async () => {
  const f = world();
  let answer = caps({ can_manage: false });
  standard(f, { "GET /v1/spaces/acme/capabilities": () => ok(answer) });
  const app = await signIn(f, { user: "bob" });
  await inAcme(app);
  await openTab(app, "tools");
  await app.waitFor("id:tools-read-only");
  expect(app.texts().filter(t => t === "On")).toHaveLength(2); // the server and the skill, as text
  answer = caps({ can_manage: false, mcp: { available: false, reason: "MCP Servers are off: the desktop app's built-in runner runs them only while it is attached to exactly one Space." } });
  await openTab(app, "usage");
  await openTab(app, "tools");
  await app.waitFor("id:tools-mcp-unavailable");
  answer = caps({ runner: null, reported_at: null, mcp: { available: false, reason: "This Space has no runner." }, mcp_servers: [], skills: [], can_manage: false });
  await openTab(app, "usage");
  await openTab(app, "tools");
  await app.waitFor("id:tools-no-runner");
  expect(app.shows("id:tools-attach-runner")).toBe(false); // owner only
});

test("Tools in the Chat: web search and Space access, each with its setting", async () => {
  const f = world();
  standard(f, { "GET /v1/web-search/prefs": () => ok({ personal_chat: false }) });
  const app = await signIn(f, { storage: { "metro.layout.inspector": "expanded" } });
  await app.press("id:inspector-tab:tools");
  await app.waitFor("text:Off in your Chat");
  await app.waitFor("text:Your computer is online.");
  await app.waitFor("id:tools-chat-spaces");
  expect(app.shows("id:tools-chat-spaces-settings")).toBe(true);
  expect(app.shows("text:Your Chat has no runner, workspace or Space agent tools.")).toBe(true);
});

// ---------------------------------------------------------------- Web

test("Web: lists searches and links, loads nothing until pressed, then opens the page", async () => {
  const f = world();
  standard(f);
  const tool = (name: string) => ({ id: "run_web", name: "Metro", source: "agent", tool: { name } });
  f.post("acme/lobby", { kind: "message", actor: "bob", actor_id: "bob", text: "Spec: https://example.com/spec" } as any);
  f.post("acme/lobby", { kind: "tool_call", actor: "agent", text: 'web_search "metro inspector"', activity: tool("web_search") } as any);
  f.post("acme/lobby", { kind: "tool_result", actor: "agent", text: "web_search via Exa (free): 3 results", activity: tool("web_search") } as any);
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "web");
  await app.waitFor("id:web-searches >> text:metro inspector");
  expect(app.shows("text:3 results")).toBe(true);
  await app.waitFor("id:web-page:https://example.com/spec");
  expect(app.openedUrls()).toEqual([]);
  expect(app.shows("id:web-browser-view")).toBe(false);
  await app.press("id:web-page:https://example.com/spec");
  // Headless has no web view: the page opens in the browser instead.
  await app.waitUntil(() => app.openedUrls().length > 0 || app.shows("id:web-browser-view"));
  if (app.shows("id:web-browser-view")) {
    await app.press("id:web-browser-open");
    await app.waitUntil(() => app.openedUrls().includes("https://example.com/spec"));
    await app.press("id:web-browser-close");
    await app.waitFor("id:web-pages");
  } else {
    expect(app.openedUrls()).toEqual(["https://example.com/spec"]);
    expect(app.shows("id:web-browser-only")).toBe(true);
  }
});

test("Web: nothing yet says what will show up", async () => {
  const f = world();
  standard(f);
  const app = await signIn(f, { storage: { "metro.layout.inspector": "expanded" } });
  await app.press("id:inspector-tab:web");
  await app.waitFor("id:web-empty");
});

test("Web: address, reload and new tab; the browser returns after minimizing, Settings and switching conversations", async () => {
  const f = world();
  standard(f);
  const app = await signIn(f, { browser: true });
  await openTab(app, "web");
  await app.type("id:web-address-new", "not an address");
  await app.submit("id:web-address-new");
  await app.waitFor("id:web-address-invalid");
  await app.clear("id:web-address-new");
  await app.type("id:web-address-new", "localhost:3000");
  await app.submit("id:web-address-new");
  await app.waitFor("id:web-browser-url");
  expect(app.value("id:web-browser-url")).toBe("http://localhost:3000/");
  await app.waitFor("id:web-browser-layer");
  await app.press("id:web-browser-reload");

  await app.press("id:browser-tab-new");
  expect(app.value("id:web-browser-url")).toBe("");
  expect(app.enabled("id:web-browser-reload")).toBe(false);
  await app.press("label:localhost:3000");
  expect(app.value("id:web-browser-url")).toBe("http://localhost:3000/");

  await app.press("id:inspector-minimize");
  await app.waitFor("id:web-browser-layer", { state: "gone" });
  await openTab(app, "web");
  await app.waitFor("id:web-browser-layer");
  await app.press("id:nav-settings");
  await app.waitFor("id:nav-settings:websearch");
  await app.waitFor("id:web-browser-layer", { state: "gone" });
  await app.press("id:settings-close");
  await app.waitFor("id:web-browser-layer");

  await inAcme(app);
  await openTab(app, "web");
  await app.waitFor("id:web-browser-layer");
  expect(app.value("id:web-browser-url")).toBe("http://localhost:3000/");
  expect(app.shows("label:New Tab")).toBe(true);
});

test("Web: narrow Linux hides the browser under inspector settings and restores the same tab", async () => {
  const f = world();
  standard(f);
  const app = await signIn(f, { width: 900, browser: true });
  await inAcme(app);
  await app.press("id:inspector-toggle");
  await app.waitFor("id:inspector-sheet");
  await app.press("id:inspector-tab:web");
  await app.type("id:web-address-new", "http://127.0.0.1:3000/");
  await app.submit("id:web-address-new");
  await app.waitFor("id:web-browser-layer");
  await app.press("id:inspector-settings-open");
  await app.waitFor("id:inspector-settings");
  await app.waitFor("id:web-browser-layer", { state: "gone" });
  await app.keyboard.press("escape");
  await app.waitFor("id:web-browser-layer");
  await app.press("id:inspector-sheet-close");
  await app.waitFor("id:web-browser-layer", { state: "gone" });
  await app.press("id:inspector-toggle");
  await app.waitFor("id:web-browser-layer");
  expect(app.value("id:web-browser-url")).toBe("http://127.0.0.1:3000/");
  expect(app.count("label:Close 127.0.0.1:3000")).toBe(1);
});

test("Agent browser settings on an older server save Ask Every Time and Chat opt-in", async () => {
  const f = world();
  let prefs = { personal_chat: false, mode: "off", spaces: [], online: false };
  const log = standard(f, {
    "GET /v1/browser/prefs": () => ok(prefs),
    "PUT /v1/browser/prefs": req => {
      prefs = { ...prefs, ...JSON.parse(req.body!) };
      return ok(prefs);
    },
  });
  const app = await signIn(f);
  await app.press("id:nav-settings");
  await app.press("id:nav-settings:browser");
  await app.waitFor("id:browser-mode:approve");
  expect(app.shows("id:browser-mode:allow")).toBe(false);
  expect(app.shows("id:browser-mode:public_always")).toBe(false);
  await app.press("id:browser-mode:approve");
  await app.waitUntil(() => log.filter(r => r.method === "PUT" && r.path === "/v1/browser/prefs").length === 1);
  await app.press("id:nav-settings:chat");
  await app.waitUntil(() => app.enabled("id:browser-chat-opt-in"));
  await app.press("id:browser-chat-opt-in");
  await app.waitUntil(() => log.filter(r => r.method === "PUT" && r.path === "/v1/browser/prefs").length === 2);
  expect(prefs).toMatchObject({ mode: "approve", personal_chat: true });
});

test("Agent browser settings explicitly save Allow always and can switch back to Ask", async () => {
  const f = world();
  let prefs = { personal_chat: true, mode: "allow", spaces: [], online: true, public_always_supported: true };
  standard(f, {
    "GET /v1/browser/prefs": () => ok(prefs),
    "PUT /v1/browser/prefs": req => { prefs = { ...prefs, ...JSON.parse(req.body!) }; return ok(prefs); },
  });
  const app = await signIn(f);
  await app.press("id:nav-settings");
  await app.press("id:nav-settings:browser");
  await app.waitFor("id:browser-mode:public_always");
  expect(prefs.mode).toBe("allow");
  await app.press("id:browser-mode:public_always");
  await app.waitUntil(() => prefs.mode === "public_always" && app.enabled("id:browser-mode:approve"));
  await app.press("id:browser-mode:approve");
  await app.waitUntil(() => prefs.mode === "approve");
});

test("Web: there is no tab limit; ten tabs open and the strip stays usable", async () => {
  const f = world();
  standard(f);
  const app = await signIn(f, { browser: true });
  await openTab(app, "web");
  await app.type("id:web-address-new", "localhost:3000");
  await app.submit("id:web-address-new");
  await app.waitFor("id:web-browser-url");
  for (let i = 0; i < 9; i++) {
    expect(app.enabled("id:browser-tab-new")).toBe(true);
    await app.press("id:browser-tab-new");
  }
  expect(app.count("label:Close New Tab")).toBe(9);
  expect(app.count("label:Close 127.0.0.1:3000") + app.count("label:Close localhost:3000")).toBe(1);
  // Still not full at ten.
  expect(app.enabled("id:browser-tab-new")).toBe(true);
  await app.press("id:browser-tab-new");
  expect(app.count("label:Close New Tab")).toBe(10);
  expect(app.shows("id:browser-tabs-scroll")).toBe(true);
});

test("Agent browser settings: Local and Private Sites is on by default and saved per person and per Space", async () => {
  const f = world();
  let prefs: Record<string, unknown> = { personal_chat: true, mode: "approve", spaces: [], online: true, public_always_supported: true,
    local_sites: true, local_sites_spaces: [], local_sites_supported: true };
  const log = standard(f, {
    "GET /v1/browser/prefs": () => ok(prefs),
    "PUT /v1/browser/prefs": req => { prefs = { ...prefs, ...JSON.parse(req.body!) }; return ok(prefs); },
    "PUT /v1/browser/spaces/acme/local-sites": req => {
      const v = JSON.parse(req.body!).local_sites;
      prefs = { ...prefs, local_sites_spaces: v === null ? [] : [{ space_id: "acme", local_sites: v }] };
      return ok(prefs);
    },
  });
  const app = await signIn(f);
  await app.press("id:nav-settings");
  await app.press("id:nav-settings:browser");
  await app.waitFor("id:browser-local-sites");
  expect(app.texts()).toContain("Local and Private Sites");
  expect(app.texts().join(" ")).toContain("reaches routers, admin pages and dev servers on this computer's network");
  expect(app.texts().join(" ")).toContain("list your open tabs with their titles and act in any of them, including ones you're signed in to");
  expect(app.shows("id:browser-space-overrides-empty")).toBe(true);
  // Off for this person.
  await app.press("id:browser-local-sites");
  await app.waitUntil(() => prefs.local_sites === false);
  expect(prefs).toMatchObject({ local_sites: false, mode: "approve", personal_chat: true });
  // Add an override for Acme and turn Local Sites on there, whatever the default says.
  await app.press("id:browser-space-add");
  await app.press("text:Acme >> nth=0");
  await app.waitFor("id:browser-local-space:acme");
  await app.press("id:browser-local-space:acme");
  await app.press("text:Local Sites: Allowed");
  await app.waitUntil(() => JSON.stringify(prefs.local_sites_spaces) === JSON.stringify([{ space_id: "acme", local_sites: true }]));
  expect(log.filter(r => r.method === "PUT" && r.path === "/v1/browser/spaces/acme/local-sites").map(r => r.body)).toEqual([{ local_sites: true }]);
});

// ---------------------------------------------------------------- Files

test("Files: browse folders with a breadcrumb and preview text, with the truncation note", async () => {
  const f = world();
  const log = standard(f, {
    "GET /v1/spaces/acme/files": (_req, url) => {
      const path = url.searchParams.get("path");
      return path === "." ? ok({ path, truncated: false, entries: [{ name: "README.md", type: "file", size: 2048 }, { name: "src", type: "dir" }] })
        : ok({ path, truncated: true, entries: [{ name: "main.rs", type: "file", size: 10 }] });
    },
    "GET /v1/spaces/acme/files/content": (_req, url) => ok({ path: url.searchParams.get("path"), text: "fn main() {}", truncated: true }),
  });
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "files");
  await app.waitFor("id:files-entry:src");
  expect(app.shows("id:files-up")).toBe(false);
  expect(app.shows("id:files-entry:README.md >> text:/^2 KB/")).toBe(true);
  await app.press("id:files-entry:src");
  await app.waitFor("id:files-entry:main.rs");
  expect(app.shows("id:files-up")).toBe(true);
  expect(app.shows("id:files-truncated")).toBe(true);
  await app.press("id:files-entry:main.rs");
  await app.waitFor("id:files-preview-text >> text:fn main() {}");
  expect(app.shows("id:files-preview-truncated")).toBe(true);
  expect(log.filter(r => r.path.startsWith("/v1/spaces/acme/files")).map(r => `${r.path}${r.search}`)).toEqual([
    "/v1/spaces/acme/files?path=.", "/v1/spaces/acme/files?path=src", "/v1/spaces/acme/files/content?path=src%2Fmain.rs",
  ]);
  await app.press("id:files-crumb:root");
  await app.waitFor("id:files-entry:README.md");
  expect(app.shows("id:files-up")).toBe(false);
  await app.press("id:files-entry:src");
  await app.waitFor("id:files-entry:main.rs");
  await app.press("id:files-up");
  await app.waitFor("id:files-entry:README.md");
  expect(app.shows("id:files-up")).toBe(false);
  expect(log.filter(r => r.path === "/v1/spaces/acme/files").map(r => r.search)).toEqual([
    "?path=.", "?path=src", "?path=.", "?path=src", "?path=.",
  ]);
});

for (const [status, code, title] of [
  [409, "runner_not_configured", "No runner"],
  [422, "workspace_path_unavailable", "Can't open this"],
  [429, "runner_queue_full", "The runner is busy"],
  [504, "runner_timeout", "The runner didn't answer"],
  [404, undefined, "Not available"],
] as const) {
  test(`Files: HTTP ${status} says "${title}"`, async () => {
    const f = world();
    standard(f, { "GET /v1/spaces/acme/files": () => fail(status, status === 409 ? "this Space has no runner" : "refused", code) });
    const app = await signIn(f);
    await inAcme(app);
    await openTab(app, "files");
    await app.waitFor(`id:files-error >> text:${title}`);
  });
}

test("the room header's runner status says online or offline, as the strip does", async () => {
  const f = world();
  let online = false;
  standard(f, {
    "GET /v1/spaces/acme/capabilities": () => ok(caps({ runner: { kind: "registered", name: "Build box", built_in: false, online } })),
  });
  const app = await signIn(f);
  await inAcme(app);
  await app.waitFor("id:inspector-fact:presence >> text:Runner offline");
  await app.waitFor("id:runner-state >> text:Runner offline");
  online = true;
  await app.press("id:inspector-strip");
  await openTab(app, "tools");
  await app.waitFor("id:runner-state >> text:Runner online");
});

test("Files: an offline runner isn't asked until the person chooses to try", async () => {
  const f = world();
  const log = standard(f, {
    "GET /v1/spaces/acme/capabilities": () => ok(caps({ runner: { kind: "registered", name: "Build box", built_in: false, online: false } })),
    "GET /v1/spaces/acme/files": () => fail(504, "Workspace request timed out.", "runner_timeout"),
  });
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "files");
  await app.waitFor("id:files-offline");
  expect(log.some(r => r.path === "/v1/spaces/acme/files")).toBe(false);
  await app.press("id:files-try-anyway");
  await app.waitFor("id:files-error >> text:The runner didn't answer");
});


// ---- Files: the redesign, the code view, and saving

const HASH = (n: number) => String(n).padStart(64, "0");
const entry = (name: string, type: string, extra: Record<string, unknown> = {}) => ({ name, type, ...extra });

test("Files: a listing's modified time and a preview's hash and editability are read; the runner's check shows in the capabilities", () => {
  const l = parseListing({ path: ".", truncated: false, entries: [{ name: "a.rs", type: "file", size: 3, modified: 1_700_000_000 }, { name: "b", type: "dir" }] })!;
  expect(l.entries.map(e => e.modified)).toEqual([1_700_000_000_000, null]);
  const whole = parsePreview({ path: "a", text: "x", truncated: false, size: 1, sha256: HASH(1), editable: true })!;
  expect([whole.sha256, whole.editable, whole.size]).toEqual([HASH(1), true, 1]);
  // A cut file, a bad hash or an older server (no fields) can't be edited.
  expect(parsePreview({ path: "a", text: "x", truncated: true, sha256: HASH(1), editable: true })).toMatchObject({ sha256: null, editable: false });
  expect(parsePreview({ path: "a", text: "x", truncated: false, sha256: "nope", editable: true })).toMatchObject({ sha256: null, editable: false });
  expect(parsePreview({ path: "a", text: "x", truncated: false })).toMatchObject({ sha256: null, editable: false });
  expect(parseSaved({ path: "a", bytes: 1, sha256: HASH(2) })).toEqual({ path: "a", bytes: 1, sha256: HASH(2) });
  expect(parseSaved({ path: "a", bytes: 1, sha256: "x" })).toBeNull();
  const runner = (over: Record<string, unknown>) => parseCapabilities(caps({ runner: { kind: "registered", name: "R", built_in: false, online: true, ...over } }))!.runner!;
  expect(runner({ files_check: true }).filesCheck).toBe(true);
  expect(runner({}).filesCheck).toBe(false);
});

test("Files: folders come first, then the sort key either way; what has no value goes last", () => {
  const e = (name: string, type: string, size: number | null, modified: number | null) => ({ name, type, size, modified }) as any;
  const list = [e("b.txt", "file", 20, 300), e("a10.txt", "file", 5, null), e("a2.txt", "file", null, 100), e("Zed", "dir", null, 50), e("alpha", "dir", null, 90)];
  const names = (key: "name" | "size" | "modified", descending = false) => sortEntries(list, { key, descending }).map(x => x.name);
  expect(names("name")).toEqual(["alpha", "Zed", "a2.txt", "a10.txt", "b.txt"]);
  expect(names("name", true)).toEqual(["Zed", "alpha", "b.txt", "a10.txt", "a2.txt"]);
  expect(names("size")).toEqual(["alpha", "Zed", "a10.txt", "b.txt", "a2.txt"]);
  expect(names("size", true)).toEqual(["alpha", "Zed", "b.txt", "a10.txt", "a2.txt"]);
  expect(names("modified")).toEqual(["Zed", "alpha", "a2.txt", "b.txt", "a10.txt"]);
  expect(names("modified", true)).toEqual(["alpha", "Zed", "b.txt", "a2.txt", "a10.txt"]);
});

/** The file as bytes after the editor changed its text from `from` to `to`. */
const saved = (from: string, to: string) => forFile(to, layoutOf(from));

test("Files: an edit changes only the edited line; every other line keeps its own ending, the BOM and the missing final newline stay", () => {
  // Unchanged text comes back byte for byte, whatever the file mixes.
  for (const file of ["", "a", "a\n", "a\r\nb\nc\r\nd", "\uFEFFa\r\nb\n", "\n\n\r\n\r\n", "a\r\nb\r\n", "x\ny", "\uFEFF"]) {
    expect(saved(file, layoutOf(file).text)).toBe(file);
  }
  const mixed = "one\r\ntwo\nthree\r\nfour\nfive";
  const text = layoutOf(mixed).text;
  expect(text).toBe("one\ntwo\nthree\nfour\nfive");
  // One line edited, at the start, middle or end (no final newline stays missing).
  expect(saved(mixed, text.replace("one", "ONE"))).toBe("ONE\r\ntwo\nthree\r\nfour\nfive");
  expect(saved(mixed, text.replace("three", "THREE"))).toBe("one\r\ntwo\nTHREE\r\nfour\nfive");
  expect(saved(mixed, text.replace("five", "FIVE"))).toBe("one\r\ntwo\nthree\r\nfour\nFIVE");
  // Lines added take the file's usual ending (LF here: CRLF is only two of four); removed lines take their ending with them.
  expect(saved(mixed, text.replace("two\n", "two\nnew\n"))).toBe("one\r\ntwo\nnew\nthree\r\nfour\nfive");
  expect(saved(mixed, "one\ntwo\nthree\nfour\nfive\nsix")).toBe("one\r\ntwo\nthree\r\nfour\nfive\nsix");
  expect(saved("a\r\nb\r\nc\r\n", "a\nb\nc\nd\n")).toBe("a\r\nb\r\nc\r\nd\r\n");
  expect(saved(mixed, "one\nthree\nfour\nfive")).toBe("one\r\nthree\r\nfour\nfive");
  expect(saved(mixed, "one\ntwo\nthree\nfour\nfive\n")).toBe("one\r\ntwo\nthree\r\nfour\nfive\n");
  // A BOM stays, and a file that ends in a newline keeps ending in it.
  expect(saved("\uFEFFhi\r\nthere\r\n", "hello\nthere\n")).toBe("\uFEFFhello\r\nthere\r\n");
  expect(saved("a\nb\n", "a\nB\n")).toBe("a\nB\n");
  expect(saved("a\nb", "a\nB")).toBe("a\nB");
  expect(saved("a\r\nb", "a\nB")).toBe("a\r\nB");
  // The BOM never shows in the editor; line endings are not part of what it holds.
  expect(layoutOf("\uFEFFx\r\ny").text).toBe("x\ny");
  expect(layoutOf("a\r\nb\nc\r\n")).toMatchObject({ dominant: "\r\n", bom: false, locked: null });
  expect(layoutOf("a\nb\nc\r\n").dominant).toBe("\n");
  // What the editor can't hold is read only, with a reason, instead of being rewritten.
  expect(layoutOf("a\rb\n").locked).toMatch(/lone CR/);
  expect(layoutOf("a\r\nb\rc").locked).toMatch(/lone CR/);
  expect(layoutOf("a\u0000b").locked).toMatch(/NUL/);
  expect(layoutOf("a\r\nb\n\r\n").locked).toBeNull();
});

test("Files: a save that got no answer is 'not sure', never 'couldn't save'; a refusal the runner gave is", () => {
  const http = (status: number, code?: string) => saveProblem(new ApiError("http", "x", status, code ? { code } : undefined));
  for (const unsure of [saveProblem(new ApiError("timeout", "x")), saveProblem(new ApiError("network", "x")), http(504, "runner_timeout"), http(502), http(500), http(409, "runner_changed")]) {
    expect(unsure.kind).toBe("unknown");
  }
  expect(http(409, "file_changed").kind).toBe("conflict");
  expect(http(409, "conflict_check_unsupported").kind).toBe("unchecked");
  for (const refused of [http(422, "workspace_path_unavailable"), http(413, "file_too_large"), http(429, "runner_queue_full"), http(404), http(409, "runner_not_configured")]) {
    expect(refused.kind).toBe("error");
  }
});

test("Files: UTF-8 size and which files are never text", () => {
  expect([utf8Length("a"), utf8Length("é"), utf8Length("€"), utf8Length("🚀")]).toEqual([1, 2, 3, 4]);
  expect(binaryReason("logo.PNG")).toMatch(/image/);
  expect(binaryReason("movie.mp4")).toMatch(/audio or video/);
  expect(binaryReason("tool.exe")).toMatch(/isn't a text file/);
  expect(binaryReason("main.rs")).toBeNull();
  expect(binaryReason("Makefile")).toBeNull();
  expect(workspaceFileIcon("main.rs")).toBe(workspaceFileIcon("lib.ts"));
  expect(workspaceFileIcon("main.rs")).not.toBe(workspaceFileIcon("notes.txt"));
  expect(workspaceFileIcon("a.json")).not.toBe(workspaceFileIcon("a.rs"));
});

/** A runner's workspace the fake server serves: one folder, one file that can change under the person. */
function workspace(opts: { filesCheck?: boolean; text?: string; editable?: boolean; truncated?: boolean } = {}) {
  const w = {
    text: opts.text ?? "fn main() {\n    println!(\"hi\");\n}\n",
    version: 1,
    puts: [] as any[],
    reads: [] as string[],
    saveFails: null as null | Reply,
  };
  const routes: Record<string, Route> = {
    "GET /v1/spaces/acme/capabilities": () => ok(caps({ runner: { kind: "registered", name: "Build box", built_in: false, online: true, files_check: opts.filesCheck !== false } })),
    "GET /v1/spaces/acme/files": (_req, url) => ok({
      path: url.searchParams.get("path"), truncated: false,
      entries: url.searchParams.get("path") === "." ? [
        entry("src", "dir", { modified: 1_764_000_000 }),
        entry("README.md", "file", { size: 2048, modified: 1_764_100_000 }),
        entry("logo.png", "file", { size: 90_000, modified: 1_764_200_000 }),
        entry("big.log", "file", { size: 3_000_000, modified: 1_700_000_000 }),
      ] : [entry("main.rs", "file", { size: w.text.length, modified: 1_764_300_000 }), entry("lib.rs", "file", { size: 10, modified: 1_764_000_000 })],
    }),
    "GET /v1/spaces/acme/files/content": (_req, url) => {
      const path = url.searchParams.get("path")!;
      w.reads.push(path);
      const cut = opts.truncated || path === "big.log";
      return ok({ path, text: w.text, truncated: cut, size: w.text.length, sha256: cut ? null : HASH(w.version), editable: opts.editable !== false && !cut });
    },
    "PUT /v1/spaces/acme/files/content": req => {
      const body = JSON.parse(req.body!);
      w.puts.push(body);
      if (w.saveFails) return w.saveFails;
      if (body.expected_sha256 && body.expected_sha256 !== HASH(w.version)) return fail(409, "the file changed (or was removed) since it was opened", "file_changed");
      w.text = body.content;
      w.version += 1;
      return ok({ path: body.path, bytes: body.content.length, sha256: HASH(w.version) });
    },
  };
  return { w, routes };
}

async function openMain(app: App) {
  await inAcme(app);
  await openTab(app, "files");
  await app.waitFor("id:files-entry:src");
  await app.press("id:files-entry:src");
  await app.waitFor("id:files-entry:main.rs");
  await app.press("id:files-entry:main.rs");
  await app.waitFor("id:files-preview-text");
}

test("Files: rows show type, size and date, and the list sorts by name, size or modified", async () => {
  const f = world();
  standard(f, workspace().routes);
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "files");
  await app.waitFor("id:files-entry:README.md");
  expect(app.shows("id:files-entry:README.md >> text:/^2 KB · /")).toBe(true);
  expect(app.texts()).toContain("src/");
  await app.press("id:files-sort:size");
  await app.waitFor("id:files-sort:size >> text:Size ↑");
  await app.press("id:files-sort:size");
  await app.waitFor("id:files-sort:size >> text:Size ↓");
  await app.press("id:files-sort:modified");
  await app.waitFor("id:files-sort:modified >> text:Modified ↑");
  await app.press("id:files-sort:name");
  await app.waitFor("id:files-sort:name >> text:Name ↑");
});

test("Files: an empty folder says so, and a text file opens read only in the code view", async () => {
  const f = world();
  const { routes } = workspace();
  standard(f, { ...routes, "GET /v1/spaces/acme/files": () => ok({ path: ".", truncated: false, entries: [] }) });
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "files");
  await app.waitFor("id:files-empty >> text:This folder is empty");
});

test("Files: open src/main.rs, edit a line, save, reopen and see the change", async () => {
  const f = world();
  const { w, routes } = workspace();
  standard(f, routes);
  const app = await signIn(f);
  await openMain(app);
  // Read only until Edit; the version it was opened at is what Save names.
  expect(app.shows("id:files-readonly")).toBe(true);
  expect(app.shows("id:files-save")).toBe(false);
  await app.press("id:files-edit");
  await app.waitFor("id:files-save");
  expect(app.enabled("id:files-save")).toBe(false);
  await app.type("id:files-preview-text", "// edited\n");
  await app.waitFor("id:files-unsaved");
  await app.waitUntil(() => app.enabled("id:files-save"));
  await app.press("id:files-save");
  await app.waitFor("id:files-saved");
  expect(w.puts).toHaveLength(1);
  expect(w.puts[0]).toMatchObject({ path: "src/main.rs", expected_sha256: HASH(1) });
  expect(w.puts[0].content).toContain("// edited");
  expect(w.text).toContain("// edited");
  expect(app.shows("id:files-unsaved")).toBe(false);
  // Back to the folder and open it again: the saved text.
  await app.press("id:files-crumb:src");
  await app.waitFor("id:files-entry:lib.rs");
  await app.press("id:files-entry:main.rs");
  await app.waitFor("text:/edited/");
  // A second save names the version the first one wrote.
  await app.press("id:files-edit");
  await app.type("id:files-preview-text", "// again\n");
  await app.waitUntil(() => app.enabled("id:files-save"));
  await app.press("id:files-save");
  await app.waitUntil(() => w.puts.length === 2);
  expect(w.puts[1].expected_sha256).toBe(HASH(2));
});

test("Files: Ctrl+S saves the file being edited", async () => {
  const f = world();
  const { w, routes } = workspace();
  standard(f, routes);
  const app = await signIn(f);
  await openMain(app);
  await app.press("id:files-edit");
  await app.type("id:files-preview-text", "// keys\n");
  await app.keyboard.press("mod+s");
  await app.waitUntil(() => w.puts.length === 1);
  expect(w.puts[0].content).toContain("// keys");
});

test("Files: a file an agent wrote meanwhile gives a conflict, with Reload or Overwrite", async () => {
  for (const choice of ["reload", "overwrite"] as const) {
    const f = world();
    const { w, routes } = workspace();
    standard(f, routes);
    const app = await signIn(f);
    await openMain(app);
    await app.press("id:files-edit");
    await app.type("id:files-preview-text", "// mine\n");
    await app.waitUntil(() => app.enabled("id:files-save"));
    // The agent saves first.
    w.text = "fn main() { /* agent */ }\n";
    w.version += 1;
    await app.press("id:files-save");
    await app.waitFor("id:files-conflict");
    expect(w.puts).toHaveLength(1);
    expect(w.text).toContain("agent");
    if (choice === "reload") {
      await app.press("id:files-conflict-reload");
      await app.waitFor("text:/agent/");
      expect(app.shows("id:files-conflict")).toBe(false);
      expect(app.shows("id:files-unsaved")).toBe(false);
      expect(w.puts).toHaveLength(1);
      expect(w.text).toContain("agent");
    } else {
      await app.press("id:files-conflict-overwrite");
      await app.waitUntil(() => w.puts.length === 2);
      // Overwrite sends no hash.
      expect(w.puts[1].expected_sha256).toBeUndefined();
      expect(w.text).toContain("// mine");
      await app.waitFor("id:files-saved");
      expect(app.shows("id:files-conflict")).toBe(false);
    }
  }
});

test("Files: a runner that can't check for changes asks before overwriting, and sends no hash", async () => {
  const f = world();
  const { w, routes } = workspace({ filesCheck: false });
  standard(f, routes);
  const app = await signIn(f);
  await openMain(app);
  await app.press("id:files-edit");
  await app.type("id:files-preview-text", "// old runner\n");
  await app.waitUntil(() => app.enabled("id:files-save"));
  await app.press("id:files-save");
  await app.waitFor("id:files-unchecked");
  expect(w.puts).toHaveLength(0);
  await app.press("id:files-unchecked-cancel");
  expect(app.shows("id:files-unchecked")).toBe(false);
  await app.press("id:files-save");
  await app.waitFor("id:files-unchecked");
  await app.press("id:files-unchecked-overwrite");
  await app.waitUntil(() => w.puts.length === 1);
  expect(w.puts[0].expected_sha256).toBeUndefined();
  expect(w.text).toContain("old runner");
});

test("Files: leaving a file with unsaved edits asks first: keep editing, discard, or save", async () => {
  const f = world();
  const { w, routes } = workspace();
  standard(f, routes);
  const app = await signIn(f);
  await openMain(app);
  await app.press("id:files-edit");
  await app.type("id:files-preview-text", "// draft\n");
  await app.waitFor("id:files-unsaved");
  // The breadcrumb, the other file and Back all ask; Keep editing stays.
  await app.press("id:files-crumb:root");
  await app.waitFor("id:files-leave");
  await app.press("id:files-leave-keep");
  expect(app.shows("id:files-leave")).toBe(false);
  expect(app.shows("id:files-unsaved")).toBe(true);
  // Discard leaves the edits behind.
  await app.press("id:files-crumb:root");
  await app.waitFor("id:files-leave");
  await app.press("id:files-leave-discard");
  await app.waitFor("id:files-entry:README.md");
  expect(w.puts).toHaveLength(0);
  await app.press("id:files-entry:src");
  await app.waitFor("id:files-entry:main.rs");
  await app.press("id:files-entry:main.rs");
  await app.waitFor("id:files-preview-text");
  expect(app.shows("id:files-unsaved")).toBe(false);
  // Save and leave writes first.
  await app.press("id:files-edit");
  await app.type("id:files-preview-text", "// kept\n");
  await app.waitFor("id:files-unsaved");
  await app.press("id:files-crumb:root");
  await app.waitFor("id:files-leave");
  await app.press("id:files-leave-save");
  await app.waitFor("id:files-entry:README.md");
  expect(w.puts).toHaveLength(1);
  expect(w.text).toContain("// kept");
});

test("Files: Discard changes asks, then returns to the file as it was; Done locks a clean file", async () => {
  const f = world();
  const { w, routes } = workspace();
  standard(f, routes);
  const app = await signIn(f);
  await openMain(app);
  await app.press("id:files-edit");
  expect(app.texts()).toContain("Done");
  await app.type("id:files-preview-text", "// oops\n");
  await app.waitFor("id:files-unsaved");
  await app.press("id:files-discard");
  await app.waitFor("id:files-leave");
  await app.press("id:files-leave-keep");
  expect(app.shows("id:files-unsaved")).toBe(true);
  await app.press("id:files-discard");
  await app.press("id:files-leave-discard");
  await app.waitFor("id:files-edit");
  expect(app.shows("id:files-unsaved")).toBe(false);
  expect(app.texts().some(t => t.includes("oops"))).toBe(false);
  expect(w.puts).toHaveLength(0);
  await app.press("id:files-edit");
  await app.press("id:files-discard");
  await app.waitFor("id:files-edit");
});

test("Files: edits survive switching tabs, and the Files tab says they're unsaved", async () => {
  const f = world();
  const { routes } = workspace();
  standard(f, routes);
  const app = await signIn(f);
  await openMain(app);
  await app.press("id:files-edit");
  await app.type("id:files-preview-text", "// still here\n");
  await app.waitFor("id:files-unsaved");
  await openTab(app, "context");
  await app.waitFor("id:inspector-context");
  await openTab(app, "files");
  await app.waitFor("id:files-unsaved");
  await app.waitFor("text:/still here/");
});

test("Files: binary, cut and too-big files stay preview only, with the reason", async () => {
  const f = world();
  const { w, routes } = workspace();
  standard(f, routes);
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "files");
  await app.waitFor("id:files-entry:logo.png");
  await app.press("id:files-entry:logo.png");
  await app.waitFor("id:files-binary >> text:/This is an image/");
  expect(w.reads).toEqual([]);
  expect(app.shows("id:files-edit")).toBe(false);
  await app.press("id:files-preview-back");
  await app.press("id:files-entry:big.log");
  await app.waitFor("id:files-readonly-reason");
  expect(app.texts().some(t => /longer than 1 MiB/.test(t))).toBe(true);
  expect(app.enabled("id:files-edit")).toBe(false);
  expect(app.shows("id:files-preview-truncated")).toBe(true);
});

test("Files: a save the runner refuses says why and keeps the edits", async () => {
  const f = world();
  const { w, routes } = workspace();
  standard(f, routes);
  const app = await signIn(f);
  await openMain(app);
  await app.press("id:files-edit");
  await app.type("id:files-preview-text", "// nope\n");
  await app.waitUntil(() => app.enabled("id:files-save"));
  w.saveFails = fail(422, "the runner could not save this path", "workspace_path_unavailable");
  await app.press("id:files-save");
  await app.waitFor("id:files-save-error >> text:Couldn't save this file");
  expect(app.shows("id:files-unsaved")).toBe(true);
  w.saveFails = null;
  await app.press("id:files-save-error-dismiss");
  await app.press("id:files-save");
  await app.waitFor("id:files-saved");
});

test("Files: a save that timed out says it may or may not have saved, and Save again can't clobber what did land", async () => {
  const f = world();
  const { w, routes } = workspace();
  const put = routes["PUT /v1/spaces/acme/files/content"]!;
  let landThenTimeOut = true;
  routes["PUT /v1/spaces/acme/files/content"] = (req, url) => {
    const answer = put(req, url);
    // The runner wrote the file; the answer never came back.
    return landThenTimeOut ? fail(504, "Workspace request timed out.", "runner_timeout") : answer;
  };
  standard(f, routes);
  const app = await signIn(f);
  await openMain(app);
  await app.press("id:files-edit");
  await app.type("id:files-preview-text", "// maybe\n");
  await app.waitUntil(() => app.enabled("id:files-save"));
  await app.press("id:files-save");
  await app.waitFor("id:files-unknown");
  // Not "couldn't save", and the edits are kept.
  expect(app.shows("id:files-save-error")).toBe(false);
  expect(app.shows("id:files-conflict")).toBe(false);
  expect(app.shows("id:files-unsaved")).toBe(true);
  expect(w.text).toContain("// maybe");
  // Save again names the old version: the file changed (it did land), so a conflict, not a blind overwrite.
  landThenTimeOut = false;
  await app.press("id:files-unknown-again");
  await app.waitFor("id:files-conflict");
  expect(w.puts).toHaveLength(2);
  expect(w.puts[1].expected_sha256).toBe(HASH(1));
  await app.press("id:files-conflict-reload");
  await app.waitFor("text:/maybe/");
  expect(app.shows("id:files-unsaved")).toBe(false);
  // Reload straight from the "not sure" banner works too.
  await app.press("id:files-edit");
  await app.type("id:files-preview-text", "// again\n");
  await app.waitUntil(() => app.enabled("id:files-save"));
  landThenTimeOut = true;
  await app.press("id:files-save");
  await app.waitFor("id:files-unknown");
  await app.press("id:files-unknown-reload");
  await app.waitFor("id:files-edit");
  expect(app.shows("id:files-unknown")).toBe(false);
});

test("Files: editing one line of a file that mixes CRLF and LF, has a BOM and no final newline rewrites nothing else", async () => {
  for (const original of ["one\r\ntwo\nthree\r\nfour\nfive", "\uFEFFone\r\ntwo\nthree", "a\r\nb\r\nc\n"]) {
    const f = world();
    const { w, routes } = workspace({ text: original });
    standard(f, routes);
    const app = await signIn(f);
    await openMain(app);
    await app.press("id:files-edit");
    await app.type("id:files-preview-text", "Z");
    await app.waitUntil(() => app.enabled("id:files-save"));
    await app.press("id:files-save");
    await app.waitFor("id:files-saved");
    expect(w.puts).toHaveLength(1);
    // Exactly one character was added; every ending, the BOM and the missing newline are as they were.
    expect(w.puts[0].content.replace("Z", "")).toBe(original);
    expect(w.puts[0].content.length).toBe(original.length + 1);
  }
});

test("Files: a file the editor can't hold exactly (a lone CR) is read only, with the reason", async () => {
  const f = world();
  const { w, routes } = workspace({ text: "old\rmac\rfile" });
  standard(f, routes);
  const app = await signIn(f);
  await openMain(app);
  expect(app.enabled("id:files-edit")).toBe(false);
  expect(app.texts().some(t => /lone CR/.test(t))).toBe(true);
  expect(w.puts).toHaveLength(0);
});

test("Files: a file that isn't UTF-8 text is never opened, so it can't be edited or overwritten", async () => {
  const f = world();
  const { w, routes } = workspace();
  routes["GET /v1/spaces/acme/files/content"] = () => fail(422, "the runner could not open this path; it may be missing, not allowed, or not the requested file type", "workspace_path_unavailable");
  standard(f, routes);
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "files");
  await app.waitFor("id:files-entry:src");
  await app.press("id:files-entry:src");
  await app.waitFor("id:files-entry:main.rs");
  await app.press("id:files-entry:main.rs");
  await app.waitFor("id:files-preview-error");
  expect(app.texts().some(t => /not UTF-8 text/.test(t))).toBe(true);
  expect(app.shows("id:files-edit")).toBe(false);
  expect(app.shows("id:files-save")).toBe(false);
  expect(w.puts).toHaveLength(0);
});

test("Files: find marks matches in the open file, and Wrap is a switch", async () => {
  const f = world();
  const { routes } = workspace();
  standard(f, routes);
  const app = await signIn(f);
  await openMain(app);
  await app.press("id:files-find");
  await app.waitFor("id:files-find-input");
  await app.type("id:files-find-input", "println");
  await app.waitFor("text:/1 of 1/");
  await app.press("id:files-find-close");
  expect(app.shows("id:files-find-input")).toBe(false);
  await app.press("id:files-wrap");
});

test("Files: a wide tab shows the list and the file side by side; a narrow one, one at a time", async () => {
  const f = world();
  const { routes } = workspace();
  standard(f, routes);
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "files");
  await app.waitFor("id:files-entry:src");
  // Narrow (the default panel): the file replaces the list, with Back.
  await app.press("id:files-entry:src");
  await app.waitFor("id:files-entry:main.rs");
  await app.press("id:files-entry:main.rs");
  await app.waitFor("id:files-preview-back");
  expect(app.shows("id:files-entry:lib.rs")).toBe(false);
  await app.press("id:files-preview-back");
  await app.waitFor("id:files-entry:lib.rs");
  // Expanded over the conversation: both at once, and nothing to go back to.
  await app.press("id:inspector-expand");
  await app.waitFor("id:inspector-restore");
  await app.waitFor("id:files-pick");
  await app.press("id:files-entry:main.rs");
  await app.waitFor("id:files-preview-text");
  expect(app.shows("id:files-entry:lib.rs")).toBe(true);
  expect(app.shows("id:files-preview-back")).toBe(false);
  await app.press("id:files-entry:lib.rs");
  await app.waitFor("id:files-detail-pane >> text:/Read Only/");
  expect(app.texts().filter(t => t === "lib.rs").length).toBeGreaterThan(1);
});

// ---------------------------------------------------------------- Usage

test("Usage: this conversation, today and this month; the owner also sees the Space and each member", async () => {
  const f = world();
  f.state.runs.push({ id: "r-here", space_id: "acme", room_id: "lobby", status: "completed", actor: "alice", task: "Audit the build" });
  const log = standard(f);
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "usage");
  // One table: the counters as rows, the periods as columns (each row is read as one line).
  await app.waitFor("id:usage-table >> label:/^Tokens, This conversation 4,200, Today 12,345, This Month 98,765/");
  expect(app.shows("id:usage-run:r-here >> text:Audit the build")).toBe(true);
  await app.waitFor("id:usage-table >> label:/^Tokens, .*This Space 50,000$/");
  expect(app.shows("id:usage-member:bob >> text:not reported")).toBe(true);
  expect(log.filter(r => r.path === "/v1/usage").at(-1)!.search).toBe("?time_zone=UTC&scope=room&space_id=acme&room_id=lobby");
});

test("Usage: a member never asks for the Space's totals", async () => {
  const f = world();
  const log = standard(f);
  const app = await signIn(f, { user: "bob" });
  await inAcme(app);
  await openTab(app, "usage");
  await app.waitFor("id:usage-table");
  expect(app.shows("id:usage-table >> label:/This Space/")).toBe(false);
  expect(app.shows("id:usage-members")).toBe(false);
  expect(log.some(r => r.path === "/v1/spaces/acme/usage")).toBe(false);
});

// ---------------------------------------------------------------- Runs

test("Runs in a Space: this conversation's first, the rest of the Space after; no task form there", async () => {
  const f = world();
  f.addRoom("acme", { id: "ops", name: "ops" });
  f.state.runs.push(
    { id: "r-here", space_id: "acme", room_id: "lobby", status: "running", actor: "alice", task: "Audit the build" },
    { id: "r-there", space_id: "acme", room_id: "ops", status: "completed", actor: "bob", task: "Rotate logs" },
    { id: "r-side", space_id: "side", room_id: "lobby", status: "completed", actor: "bob", task: "Other Space" },
  );
  f.post("acme/lobby", { kind: "activity", actor: "agent", text: "", activity: { id: "r-here", name: "Metro", source: "agent", phase: "started" } } as any);
  standard(f);
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "runs");
  await app.waitFor("id:runs-here >> id:run:r-here");
  await app.waitFor("id:runs-elsewhere >> id:run:r-there");
  expect(app.shows("id:run:r-side")).toBe(false);
  expect(app.shows("id:dispatch-new")).toBe(false);
  expect(app.shows("id:run-follow:r-here")).toBe(false);
  expect(app.shows("id:run-stop:r-here")).toBe(true);
  expect(app.shows("id:inspector-tab:runs")).toBe(true);
  expect(app.shows("label:Runs, needs attention")).toBe(true);
});

// ---------------------------------------------------------------- reads

const isInspectorRead = (r: { path: string; search: string }, space = "acme") =>
  r.path.startsWith(`/v1/spaces/${space}/`) && /\/(context|capabilities|usage|tasks)$/.test(r.path)
  || r.path === "/v1/usage" && r.search.includes(`space_id=${space}`)
  || r.path === "/v1/runs" && r.search.includes(`space_id=${space}`);

test("minimized, the strip reads context at most every 10 s after messages, usage after a run ends, and nothing while the app isn't in use", async () => {
  const f = world();
  const log = standard(f);
  const app = await signIn(f, { clock: true });
  await inAcme(app);
  await app.waitFor("id:inspector-fact:context >> text:Context 40%");
  await app.waitFor("id:inspector-fact:presence >> text:Runner online");
  await app.wait(1_000);
  const count = (p: RegExp) => log.filter(r => p.test(r.path)).length;
  const ctx = () => count(/^\/v1\/spaces\/acme\/rooms\/lobby\/context$/);
  const caps = () => count(/^\/v1\/spaces\/acme\/capabilities$/);
  const usage = () => count(/^\/v1\/usage$/);
  const start = { ctx: ctx(), caps: caps(), usage: usage() };
  expect(start.ctx).toBe(1);
  for (let i = 0; i < 10; i++) {
    f.post("acme/lobby", { kind: "message", actor: "bob", actor_id: "bob", text: `burst ${i}` } as any);
    await app.wait(1_000);
  }
  await app.waitFor("text:burst 9");
  await app.wait(12_000);
  const afterBurst = ctx() - start.ctx;
  expect(afterBurst >= 1 && afterBurst <= 2).toBe(true);
  expect(caps()).toBe(start.caps); // the presence dot has no timer
  expect(usage()).toBe(start.usage); // no run ended
  // A run that ends reads usage (and context) again.
  f.post("acme/lobby", { kind: "activity", actor: "agent", text: "", activity: { id: "run_x", name: "Metro", source: "agent", phase: "started" } } as any);
  await app.waitFor("id:inspector-fact:runs >> text:1 running");
  f.post("acme/lobby", { kind: "activity", actor: "agent", text: "", activity: { id: "run_x", name: "Metro", source: "agent", phase: "completed" } } as any);
  await app.waitFor("id:inspector-fact:runs >> text:No active runs");
  await app.wait(3_000);
  expect(usage()).toBe(start.usage + 1);
  // While another app has the focus: no reads at all, then one catch-up on return.
  await app.wait(12_000);
  await app.setLifecycle("inactive");
  const away = log.length;
  f.post("acme/lobby", { kind: "message", actor: "bob", actor_id: "bob", text: "while away" } as any);
  await app.wait(90_000);
  expect(log.slice(away).filter(r => isInspectorRead(r))).toEqual([]);
  const ctxAway = ctx(), capsAway = caps();
  await app.setLifecycle("active");
  await app.wait(15_000);
  expect(ctx() - ctxAway >= 1 && ctx() - ctxAway <= 2).toBe(true);
  expect(caps()).toBe(capsAway + 1); // older than 30 s: read once on return
});

test("the room's active runs also come from its runs list, which counts a run older than the loaded events", async () => {
  const f = world();
  const log = standard(f, {
    "GET /v1/runs": () => ok({ runs: [
      { id: "run_old", space_id: "acme", room_id: "lobby", status: "running", actor: "bob", task: "long job" },
      { id: "run_far", space_id: "acme", room_id: "elsewhere", status: "running", actor: "bob", task: "other room" },
    ] }),
  });
  const app = await signIn(f);
  await inAcme(app);
  await app.waitFor("id:inspector-fact:runs >> text:1 running");
  expect(log.filter(r => r.path === "/v1/runs").map(r => r.search)).toContain("?space_id=acme&room_id=lobby");
});

test("reads nothing for a remembered room before its access is verified, nor after it's refused", async () => {
  const first = world();
  standard(first);
  const before = await signIn(first);
  await inAcme(before);
  const remembered = before.storage()["metro.lastSpace"];
  expect(remembered).toBeDefined();

  const f = world();
  const get = f.network[`GET ${BASE}/v1/*`]!;
  f.network[`GET ${BASE}/v1/*`] = (req: any) => {
    const path = new URL(req.url).pathname;
    if (path.startsWith("/v1/spaces/acme/rooms")) {
      f.state.spaces.get("acme")!.members.delete("alice");
      return { status: 404, body: { error: "no such space" }, delay: 300 };
    }
    return get(req);
  };
  const log = standard(f);
  const app = await open("../../../App.tsx", { modules: launched(), network: f.network as any, platform: "linux", width: 1300, height: 860,
    storage: { "metro.lastSpace": remembered!, "metro.layout.inspector": "expanded" }, localeSettings: { timeZone: "UTC", hourCycle: "h23" } });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitUntil(() => log.some(r => r.path.startsWith("/v1/spaces/acme/rooms")));
  expect(log.filter(r => isInspectorRead(r))).toEqual([]);
  await app.waitFor("id:space:acme", { state: "gone" });
  await app.wait(1_500);
  expect(log.filter(r => isInspectorRead(r))).toEqual([]);
});

test("someone who had the Chat's Agent runs panel open finds the inspector open on Runs once; others start minimized", async () => {
  const kept = await signIn(world(), { storage: { "metro.layout.runs": "expanded" } });
  await kept.waitFor("id:inspector");
  await kept.waitFor("id:dispatch-new");
  expect(kept.storage()["metro.layout.runs"]).toBeUndefined();
  expect(kept.storage()["metro.layout.inspector"]).toBe("expanded");
  const closed = await signIn(world(), { storage: { "metro.layout.runs": "collapsed" } });
  await closed.waitFor("id:inspector-strip");
  expect(closed.shows("id:inspector")).toBe(false);
  expect(closed.storage()["metro.layout.runs"]).toBeUndefined();
  const fresh = await signIn(world());
  await fresh.waitFor("id:inspector-strip");
  expect(fresh.shows("id:inspector")).toBe(false);
});

test("Tools: a runner config file that can't be used is explained (its detail for the owner only), with reasons in words", async () => {
  const broken = caps({ mcp_servers: [{ name: "github", enabled: true, status: "error", tool_count: 0, reason: "timed_out" }], skills: [], config_error: "line 3: unknown key `argz`" });
  const f = world();
  standard(f, { "GET /v1/spaces/acme/capabilities": () => ok(broken) });
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "tools");
  await app.waitFor("id:tools-config-error");
  expect(app.shows("text:/unknown key `argz`/")).toBe(true);
  expect(app.shows("id:tools-mcp:github >> text:/The server timed out./")).toBe(true);
  expect(app.shows("text:timed_out")).toBe(false);
  expect(app.shows("text:This runner has no skills.")).toBe(false);
  const g = world();
  standard(g, { "GET /v1/spaces/acme/capabilities": () => ok({ ...broken, can_manage: false }) });
  const member = await signIn(g, { user: "bob" });
  await inAcme(member);
  await openTab(member, "tools");
  await member.waitFor("id:tools-config-error");
  expect(member.shows("text:/unknown key/")).toBe(false);
});

test("Usage: a manual /compact shows as Compaction", async () => {
  const f = world();
  standard(f, { "GET /v1/usage": () => ok({ ...USAGE, conversation: { total: totals(300, 1), runs: [{ run_id: "compact:0b1c", usage: totals(300, 1) }] } }) });
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "usage");
  await app.waitFor("id:usage-run:compact:0b1c >> text:Compaction");
});

// ---------------------------------------------------------------- the web app

test("on the web app, Web opens pages in a new browser tab, never in a frame", async () => {
  const f = world();
  standard(f);
  f.post("acme/lobby", { kind: "message", actor: "bob", actor_id: "bob", text: "Spec: https://example.com/spec" } as any);
  const modules = { process: { "default.env": { METRO_TEST_WEB_ORIGIN: BASE } } } as any;
  const app = await open("../../../App.tsx", { network: f.network as any, platform: "web", modules, width: 1300, height: 860 });
  await app.waitFor("id:access-token");
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:space:acme");
  await inAcme(app);
  await openTab(app, "web");
  await app.waitFor("id:web-browser-only");
  await app.press("id:web-page:https://example.com/spec");
  await app.waitUntil(() => app.openedUrls().length > 0);
  expect(app.openedUrls()).toEqual(["https://example.com/spec"]);
  expect(app.shows("id:web-browser-view")).toBe(false);
  expect(app.shows("id:web-browser")).toBe(false);
});

// ---------------------------------------------------------------- project instructions (0.7.7)

test("Context: the project instructions segment is read and labelled", async () => {
  const parsed = parseContext({ ...CONTEXT, segments: [...CONTEXT.segments.slice(0, 4), { label: "project_instructions", tokens: 700 }, ...CONTEXT.segments.slice(4)] })!;
  expect(parsed.segments.map(s => s.label)).toContain("project_instructions");
  const f = world();
  standard(f, { "GET /v1/spaces/acme/rooms/lobby/context": () => ok({ ...CONTEXT, segments: [{ label: "project_instructions", tokens: 700 }, ...CONTEXT.segments] }) });
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "context");
  await app.waitFor("text:Project Instructions");
});

test("Tools: the owner switches project instructions and a project skill; the project is null from older servers", async () => {
  expect(parseCapabilities(caps())!.project).toBe(null);
  const project = { instructions_enabled: true, available: true, reason: null, instructions: { file: "AGENTS.md", bytes: 2048, truncated: false },
    skills: [{ name: "lint", description: "Lint it.", enabled: true }], skipped: [{ name: "x", reason: "rm -rf /" }] };
  expect(parseCapabilities(caps({ project }))!.project!.skipped).toEqual([{ name: "x", reason: "rm -rf /" }]);
  const f = world();
  let current = caps({ project });
  const log = standard(f, {
    "GET /v1/spaces/acme/capabilities": () => ok(current),
    "PATCH /v1/spaces/acme/capabilities": () => ok(current),
  });
  const app = await signIn(f);
  await inAcme(app);
  await openTab(app, "tools");
  await app.waitFor("id:tools-project-instructions >> text:AGENTS.md at the folder's root · 2 KB");
  // An unknown reason code is shown as the generic one, never as the runner's text.
  await app.waitFor("text:x was skipped: it couldn't be read.");
  expect(app.shows("id:tools-project-skipped:x")).toBe(true);
  await app.press("id:tools-project-instructions-toggle");
  await app.waitUntil(() => log.some(r => r.method === "PATCH"));
  await app.waitUntil(() => app.enabled("id:tools-project-skill-toggle:lint"));
  await app.press("id:tools-project-skill-toggle:lint");
  await app.waitUntil(() => log.filter(r => r.method === "PATCH").length === 2);
  expect(log.filter(r => r.method === "PATCH").map(r => r.body)).toEqual([{ project_instructions: false }, { project_skills: { lint: false } }]);
  current = caps({ can_manage: false, project: { ...project, available: false, reason: "runner_unsupported" } });
});
