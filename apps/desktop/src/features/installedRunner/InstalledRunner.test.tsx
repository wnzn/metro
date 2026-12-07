// Settings › Runners › This computer's runner, against the fake server
// (test/fakeServer.ts) and the fake desktop bridge extended with the
// `/v1/local-tools/runner…` routes the launcher forwards to desktop_tools.
// Fake tokens only.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, header, TOKENS, world } from "../../../test/fakeServer";
import { BRIDGE, BRIDGE_TOKEN, bridgeEnv, fakeBridge } from "../../device/test/fakeBridge";
import { installedRunnerBadge } from "./InstalledRunnerSection";
import { bridgeWithRunner, ROOT } from "./test/runnerBridge";
import type { Opts } from "./test/runnerBridge";
import { parseInstalledRunner } from "./installedRunner";
import { runnerOfferStorageKey } from "../../runnersState";
import { launched } from "../../../test/launched";
import { folderFake } from "../space/test/folderFake";

type F = ReturnType<typeof world>;

async function openWith(f: F, t: ReturnType<typeof bridgeWithRunner> | null, manualClock = false) {
  const network = { ...(f.network as any), ...(t ? t.network : {}) };
  return open("../../../App.tsx", { network, platform: "linux", width: 1280, height: 900, modules: (t ? bridgeEnv() : launched()) as any, ...(manualClock ? { clock: {} } : {}) });
}

async function signIn(app: App, user: string) {
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS[user]!);
  await app.press("id:connect");
  await app.waitFor("id:nav-chat");
}

async function openRunners(app: App) {
  if (!app.shows("id:nav-settings:runners")) await app.press("id:nav-settings");
  await app.press("id:nav-settings:runners");
  await app.waitFor("id:runners-settings");
}

async function signInToRunners(app: App, user: string) {
  await signIn(app, user);
  await openRunners(app);
}

const text = (app: App) => app.texts().join(" | ");
const posts = (t: ReturnType<typeof bridgeWithRunner>) => t.log.filter((l) => l.method === "POST");
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

test("configures a local MCP server with argv, keeps write-only environment on edit, and manages skills", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  const t = bridgeWithRunner(f, mine.id, mine.name);
  const app = await openWith(f, t);
  await signInToRunners(app, "alice");
  const root = "/v1/local-tools/runner/config";
  const server = `${root}/mcp/notes`;
  const payloads = () => t.log.filter(r => r.path === server && r.method === "PUT").map(r => JSON.parse(r.body!));
  await app.waitFor("id:runner-config-toggle:toggle");
  expect(t.log.some(r => r.path === root)).toBe(false);
  await app.press("id:runner-config-toggle:toggle");
  await app.waitFor("text:MCP works only while this runner serves exactly one Space.");
  await app.press("id:runner-mcp-add");
  await app.type("id:runner-mcp-name", "notes");
  await app.type("id:runner-mcp-argv:0", "/tools with spaces/notes");
  await app.press("id:runner-mcp-arg-add");
  await app.type("id:runner-mcp-argv:1", "one two");
  await app.type("id:runner-mcp-timeout", "91");
  expect(app.enabled("id:runner-mcp-save")).toBe(false);
  await app.clear("id:runner-mcp-timeout");
  await app.type("id:runner-mcp-timeout", "30");
  await app.press("id:runner-mcp-env-add");
  await app.type("id:runner-mcp-env-key:0", "MCP_LEVEL");
  await app.type("id:runner-mcp-env-value:0", "local-fixture");
  await app.press("id:runner-mcp-save");
  await app.waitFor("text:Ready · 2 tools");
  expect(payloads()).toEqual([{ argv: ["/tools with spaces/notes", "one two"], timeout_secs: 30, env: { MCP_LEVEL: "local-fixture" } }]);
  await app.waitFor("text:Environment keys: MCP_LEVEL");
  expect(text(app)).not.toContain("local-fixture");

  await app.press("id:runner-mcp-edit:notes");
  expect(app.shows("id:runner-mcp-env-value:0")).toBe(false);
  await app.press("id:runner-mcp-env-replace");
  expect(app.value("id:runner-mcp-env-value:0")).toBe("");
  expect(app.enabled("id:runner-mcp-save")).toBe(false);
  await app.press("id:runner-mcp-env-replace");
  await app.press("id:runner-mcp-save");
  await app.waitFor("id:runner-mcp-editor", { state: "gone" });
  expect(payloads()[1]).toEqual({ argv: ["/tools with spaces/notes", "one two"], timeout_secs: 30 });
  t.configLive.reason = "list_failed";
  await app.press("id:runner-config-refresh");
  await app.waitFor("text:Error · 2 tools");
  await app.waitFor("text:Listing its tools failed.");
  // Text from an older runner keeps only the method and code.
  t.configLive.reason = "MCP tools/list failed: [-1] local-fixture";
  await app.press("id:runner-config-refresh");
  await app.waitFor("text:MCP tools/list failed: [-1]");
  expect(text(app)).not.toContain("local-fixture");
  await app.press("id:runner-mcp-remove:notes");
  expect(t.log.some(r => r.path === server && r.method === "DELETE")).toBe(false);
  await app.press("id:runner-mcp-remove:notes:confirm");
  await app.waitFor("text:No MCP servers configured.");
  expect(t.log.find(r => r.path === server && r.method === "DELETE")?.body ?? null).toBe(null);

  await app.press("id:runner-skills-choose");
  await app.type("id:runner-skills-input", "/library/agent skills");
  await app.press("id:runner-skills-save");
  await app.waitFor("text:pdf · Read PDFs.");
  await app.waitFor("text:broken: No SKILL.md.");
  await app.press("id:runner-skills-clear");
  await app.press("id:runner-skills-clear:confirm");
  await app.waitFor("text:No folder selected.");
  expect(t.log.find(r => r.path === `${root}/skills` && r.method === "PUT")?.body).toBe('{"path":"/library/agent skills"}');
});

test("an attached Space's folder can be changed and reset, with validation errors inline", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  f.addSpace("target", "Target", "alice");
  f.state.attached.set("target", mine.id);
  const t = bridgeWithRunner(f, mine.id, mine.name);
  const app = await openWith(f, t);
  await signInToRunners(app, "alice");
  const change = "id:installed-runner-folder-change:target";
  const input = "id:installed-runner-folder-input:target";
  const save = "id:installed-runner-folder-save:target";
  await app.waitFor("id:installed-runner-folder:target");
  await app.press("id:installed-runner-folder:target");
  await app.waitUntil(() => app.texts().includes(`${ROOT}/target`));
  await app.press(change);
  await app.clear(input);
  await app.type(input, "/home/me/overlap");
  await app.press(save);
  await app.waitFor("text:That folder overlaps another Space’s folder.");
  expect(app.value(input)).toBe("/home/me/overlap");
  await app.clear(input);
  await app.type(input, "/home/me/work");
  await app.press(save);
  await app.waitUntil(() => app.texts().includes("/home/me/work"));
  await app.press("id:installed-runner-folder-default:target");
  await app.waitUntil(() => app.texts().includes(`${ROOT}/target`));
  const path = "/v1/local-tools/runner/spaces/target/folder";
  expect(t.log.filter(entry => entry.path === path && entry.method === "PUT").map(entry => JSON.parse(entry.body ?? "{}")))
    .toEqual([{ path: "/home/me/overlap" }, { path: "/home/me/work" }]);
  expect(t.log.filter(entry => entry.path === path && entry.method === "DELETE").length).toBe(1);
});

test("a chosen folder isn't offered as detached while its assignment check is pending", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  f.addSpace("target", "Target", "alice");
  f.state.attached.set("target", mine.id);
  const scan = f.answerLate("/v1/spaces/target/runner", TOKENS.alice!, 3_000);
  const t = bridgeWithRunner(f, mine.id, mine.name);
  t.folders.set("target", "/home/me/work");
  const app = await openWith(f, t, true);
  await signInToRunners(app, "alice");
  await app.waitUntil(() => scan.arrived() > 0);
  await app.clock!.runFor(100);
  expect(app.shows("id:installed-runner-stale-default:target")).toBe(false);
  await app.clock!.runFor(3_100);
  await app.waitFor("id:installed-runner-space:target");
  expect(app.shows("id:installed-runner-folder-default:target")).toBe(true);
  expect(app.shows("id:installed-runner-stale-default:target")).toBe(false);
});

test("a chosen folder that can't be used shows its problem without a press", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  f.addSpace("target", "Target", "alice");
  f.state.attached.set("target", mine.id);
  const t = bridgeWithRunner(f, mine.id, mine.name);
  t.folders.set("target", "/home/me/gone");
  t.problems.set("target", "The chosen folder doesn't exist.");
  const app = await openWith(f, t);
  await signInToRunners(app, "alice");
  await app.waitFor("id:installed-runner-folder-problem:target");
  expect(app.texts()).toContain("Jobs fail until this is fixed: The chosen folder doesn't exist.");
  const reads = t.log.filter(entry => entry.path === "/v1/local-tools/runner/spaces/target/folder");
  expect(reads.map(entry => entry.method)).toEqual(["POST"]);
});

test("a chosen folder on a verified detached Space can be cleared", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  f.addSpace("target", "Target", "alice", [], true); // Now uses a dedicated runner.
  const t = bridgeWithRunner(f, mine.id, mine.name);
  t.folders.set("target", "/home/me/work");
  const app = await openWith(f, t);
  await signInToRunners(app, "alice");
  await app.waitFor("id:installed-runner-stale-default:target");
  await app.press("id:installed-runner-stale-default:target");
  await app.waitFor("id:installed-runner-stale-folder:target", { state: "gone" });
  expect(t.log.filter(entry => entry.path === "/v1/local-tools/runner/spaces/target/folder" && entry.method === "DELETE").length).toBe(1);
});

for (const variant of ["member", "unversioned"] as const) {
  test(`a fresh ${variant} assignment cannot certify an installed folder`, async () => {
    const f = world();
    const mine = f.addRunner("This PC", "personal", "alice");
    f.addSpace("target", "Target", "alice");
    f.addSpace("valid", "Valid sibling", "alice");
    f.addSpace("partial", "Unreadable sibling", "alice");
    f.state.attached.set("target", mine.id);
    const target = f.state.spaces.get("target")!;
    const original = f.network[`GET ${BASE}/v1/*`]!;
    let unproven = false;
    let partial = false;
    f.network[`GET ${BASE}/v1/*`] = (req) => {
      const path = new URL(req.url).pathname;
      const reply = original(req) as { status: number; body: Record<string, unknown> };
      if (partial && path === "/v1/spaces/partial/runner") return { status: 503, body: {} };
      if (unproven && path === "/v1/spaces/target/runner") {
        if (variant === "member") return reply; // Generated while the caller is actually a member.
        const { assignment_revision: _revision, ...body } = reply.body;
        return { ...reply, body };
      }
      return reply;
    };
    const t = bridgeWithRunner(f, mine.id, "This PC");
    const app = await openWith(f, t, true);
    await signInToRunners(app, "alice");
    await app.waitFor("id:installed-runner-space:target");
    await app.press("id:settings-close");
    if (variant === "member") target.owner = "bob"; // The local Space list still says owner.
    unproven = true;
    partial = true;
    f.state.attached.set("valid", mine.id);
    await openRunners(app);
    await app.waitFor("id:installed-runner-space:valid");
    expect(app.shows("id:installed-runner-space:target")).toBe(false);
    expect(app.shows("id:installed-runner-folder:target")).toBe(false);
    expect(app.shows("id:installed-runner-space:partial")).toBe(false);

    // When owner proof returns the target is admitted, even though another
    // row of that same folder snapshot still fails.
    await app.press("id:settings-close");
    unproven = false;
    target.owner = "alice";
    await openRunners(app);
    await app.waitFor("id:installed-runner-space:target");
    expect(app.shows("id:installed-runner-space:valid")).toBe(true);
  });
}

for (const denial of [403, 404]) {
  test(`fresh ${denial} clears only the denied Space’s cached folder evidence`, async () => {
    const f = world();
    const mine = f.addRunner("This PC", "personal", "alice");
    f.addSpace("target", "Target", "alice");
    f.addSpace("sibling", "Sibling", "alice");
    f.state.attached.set("target", mine.id);
    const original = f.network[`GET ${BASE}/v1/*`]!;
    let targetStatus = 200;
    let targetCalls = 0;
    f.network[`GET ${BASE}/v1/*`] = (req) => {
      if (new URL(req.url).pathname === "/v1/spaces/target/runner") {
        targetCalls++;
        if (targetStatus !== 200) return { status: targetStatus, body: {} };
      }
      return original(req);
    };
    const t = bridgeWithRunner(f, mine.id, "This PC");
    const app = await openWith(f, t, true);
    await signIn(app, "alice");
    await app.press("id:space:target");
    await openRunners(app);
    await app.waitFor("id:installed-runner-folder:target");
    await app.press("id:installed-runner-folder:target");
    await app.waitFor("id:installed-runner-path:target");
    await app.press("id:settings-close");

    targetStatus = 503;
    f.state.attached.set("sibling", mine.id);
    await openRunners(app);
    await app.waitFor("id:installed-runner-folder:sibling");
    expect(app.shows("id:installed-runner-path:target")).toBe(true);
    await app.press("id:installed-runner-folder:sibling");
    await app.waitFor("id:installed-runner-path:sibling");
    await app.press("id:settings-close");

    targetStatus = denial;
    const before = targetCalls;
    await openRunners(app);
    await app.waitUntil(() => targetCalls > before);
    await app.waitFor("id:installed-runner-space:target", { state: "gone" });
    expect(app.shows("id:installed-runner-path:target")).toBe(false);
    expect(app.shows("id:installed-runner-path:sibling")).toBe(true);
    expect(app.shows("id:runner-attach-pick:target")).toBe(false);
    await app.waitFor("id:runner-state >> text:Runner not confirmed");
  });
}

for (const status of [403, 404, 401] as const) {
  test(`a local Show folder ${status} does not contradict newer hosted assignment proof`, async () => {
    const f = world();
    const mine = f.addRunner("This PC", "personal", "alice");
    f.addSpace("target", "Target", "alice");
    f.addSpace("sibling", "Sibling", "alice");
    f.state.attached.set("target", mine.id);
    f.state.attached.set("sibling", mine.id);
    const route = `GET ${BASE}/v1/*`;
    const respond = f.network[route]!;
    let armed = false;
    let omitted = false;
    f.network[route] = (req) => {
      const reply = respond(req);
      if (!armed || omitted || new URL(req.url).pathname !== "/v1/spaces") return reply;
      omitted = true;
      const list = reply as { status: number; body: { spaces: { id: string }[] } };
      return { ...list, body: { spaces: list.body.spaces.filter(s => s.id !== "target") }, delay: 5_000 };
    };
    const t = bridgeWithRunner(f, mine.id, mine.name);
    const post = `POST ${BRIDGE}/v1/*`;
    const bridge = t.network[post]!;
    t.network[post] = req => new URL(req.url).pathname === "/v1/local-tools/runner/spaces/target/folder"
      ? { status, body: { error: { code: status === 403 ? "not_owner" : status === 404 ? "not_found" : "unauthorized", message: "Local folder refused." } } }
      : bridge(req);
    const app = await openWith(f, t, true);
    await signIn(app, "alice");
    await app.waitFor("id:space:target");
    armed = true;
    await app.clock!.runFor(11_000);
    await app.waitUntil(() => omitted);

    // Don't enter Target: the fresh folder scan, not a room read, proves its
    // hosted access after the omitted list's dispatch.
    await openRunners(app);
    await app.waitFor("id:installed-runner-folder:target");
    await app.press("id:installed-runner-folder:sibling");
    await app.waitFor("id:installed-runner-path:sibling");
    await app.press("id:installed-runner-folder:target");
    await app.waitFor("id:installed-runner-error");
    expect(app.shows("id:installed-runner-space:target")).toBe(status === 401);
    expect(app.shows("id:installed-runner-path:target")).toBe(false);
    expect(app.shows("id:installed-runner-path:sibling")).toBe(true);
    expect(app.shows("id:connect")).toBe(false);

    await app.clock!.runFor(5_000);
    expect(app.shows("id:space:target")).toBe(true);
    await app.press("id:settings-close");
    await app.press("id:space:target");
    await app.waitFor("id:runner-state >> text:Runner attached");
  });
}

for (const status of [403, 404] as const) {
  test(`a positive hosted Space list does not mask a held local folder ${status} for the same row`, async () => {
    const f = world();
    const mine = f.addRunner("This PC", "personal", "alice");
    f.addSpace("target", "Target", "alice");
    f.addSpace("sibling", "Sibling", "alice");
    f.state.attached.set("target", mine.id);
    f.state.attached.set("sibling", mine.id);
    const t = bridgeWithRunner(f, mine.id, mine.name);
    const post = `POST ${BRIDGE}/v1/*`;
    const bridge = t.network[post]!;
    let parked = false;
    t.network[post] = req => {
      if (new URL(req.url).pathname !== "/v1/local-tools/runner/spaces/target/folder") return bridge(req);
      parked = true;
      // Held far past the list refresh, so how fast the machine settles that
      // refresh cannot race the refusal: it comes only when the test moves the clock.
      return { status, delay: 25_000, body: { error: {
        code: status === 403 ? "not_owner" : "not_found", message: "Local folder refused.",
      } } };
    };
    const app = await openWith(f, t, true);
    await signInToRunners(app, "alice");
    await app.waitFor("id:installed-runner-folder:target");
    await app.press("id:installed-runner-folder:sibling");
    await app.waitFor("id:installed-runner-path:sibling");
    await app.clock!.runFor(8_000); // The complete Space list refresh is due at 10s.
    await app.press("id:installed-runner-folder:target");
    await app.waitUntil(() => parked);
    f.state.spaces.get("target")!.name = "Target from the newer list";
    await app.clock!.runFor(3_500);
    await app.waitFor("id:space:target >> text:Target from the newer list"); // the refresh's answer settles in real time
    expect(app.shows("id:installed-runner-space:target")).toBe(true);
    expect(app.shows("id:installed-runner-error")).toBe(false);

    await app.clock!.runFor(25_000);
    await app.waitFor("id:installed-runner-error");
    expect(app.shows("id:installed-runner-space:target")).toBe(false);
    expect(app.shows("id:installed-runner-path:target")).toBe(false);
    expect(app.shows("id:installed-runner-path:sibling")).toBe(true);
    expect(app.shows("id:space:target")).toBe(true);
    await app.press("id:settings-close");
    await app.press("id:space:target");
    await app.waitFor("id:runner-state >> text:Runner attached");
  });
}

test("a held local folder refusal cannot remove the row from a confirmed detach and reattach", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  f.addSpace("target", "Target", "alice");
  f.state.attached.set("target", mine.id);
  const t = bridgeWithRunner(f, mine.id, mine.name);
  const post = `POST ${BRIDGE}/v1/*`;
  const bridge = t.network[post]!;
  let parked = false;
  t.network[post] = req => {
    if (parked || new URL(req.url).pathname !== "/v1/local-tools/runner/spaces/target/folder") return bridge(req);
    parked = true;
    return { status: 404, delay: 6_000, body: { error: { code: "not_found", message: "Old folder refused." } } };
  };
  const app = await openWith(f, t, true);
  await signInToRunners(app, "alice");
  await app.waitFor("id:installed-runner-folder:target");
  await app.press("id:installed-runner-folder:target");
  await app.waitUntil(() => parked);
  await app.press("id:settings-close");
  await app.press("id:space:target");
  await app.press("id:manage-space");
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:attached-runner");
  await app.press("id:space-runner-detach");
  await app.press("id:space-runner-detach:confirm");
  await app.waitFor(`id:space-runner-attach:${mine.id}`);
  expect(f.state.attached.has("target")).toBe(false);
  await app.press(`id:space-runner-attach:${mine.id}`);
  await app.waitFor("text:/Attached .+\\. This Space now sends its runner jobs there/");
  await app.press("id:space-settings-close");
  await openRunners(app);
  await app.waitFor("id:installed-runner-folder:target");
  expect(app.enabled("id:installed-runner-folder:target")).toBe(false); // Old Show folder is still pending.

  await app.clock!.runFor(6_100);
  expect(app.shows("id:installed-runner-error")).toBe(false);
  expect(app.enabled("id:installed-runner-folder:target")).toBe(true);
  await app.press("id:installed-runner-folder:target");
  await app.waitFor("id:installed-runner-path:target");
});

for (const mode of ["current", "replacement", "bridge"] as const) {
  test(`a held ${mode === "bridge" ? "local bridge status" : "hosted installed-runner inventory"} 401 after Settings close: ${mode}`, async () => {
    const f = world();
    const mine = f.addRunner("This PC", "personal", "alice");
    f.addSpace("bob-only", "Bob only", "bob");
    const route = `GET ${BASE}/v1/*`;
    const respond = f.network[route]!;
    let armed = false;
    let parked = false;
    f.network[route] = req => {
      if (armed && !parked && new URL(req.url).pathname === "/v1/runners" &&
          header(req, "authorization") === `Bearer ${TOKENS.alice}`) {
        parked = true;
        return { status: 401, delay: 3_000, body: {} };
      }
      return respond(req);
    };
    const t = bridgeWithRunner(f, mine.id, mine.name, { unavailableFor: "bob" });
    const app = await openWith(f, t, true);
    await signIn(app, "alice");
    await app.press("id:new-space-toggle");
    await app.waitFor("id:new-space-use-runner"); // Initial Sidebar scope check succeeded.
    await app.press("id:new-space-toggle");
    const bridgeReads = () => t.log.filter(r => r.method === "GET" && r.path === "/v1/local-tools/runner").length;
    const before = bridgeReads();
    t.st.delay = 1_000;
    if (mode === "bridge") t.st.status = 401;
    await openRunners(app);
    await app.waitUntil(() => bridgeReads() > before);
    // Let the general Runners roster load while bridge status is still held;
    // only its subsequent installed-runner scope check should receive 401.
    await app.waitFor(`id:runner-menu:${mine.id}`);
    if (mode !== "bridge") {
      armed = true;
      await app.clock!.runFor(1_100);
      await app.waitUntil(() => parked);
    }
    await app.press("id:settings-close");
    if (mode === "replacement") {
      await app.press("id:account-menu");
      await app.press("id:disconnect");
      await app.waitFor("id:connect");
      await signIn(app, "bob");
      await app.waitFor("id:space:bob-only");
    }
    await app.clock!.runFor(3_100);
    expect(app.shows("id:connect")).toBe(mode === "current");
    if (mode === "replacement") expect(app.shows("id:space:bob-only")).toBe(true);
    if (mode === "bridge") expect(app.shows("id:nav-chat")).toBe(true);
  });
}

for (const replaced of [false, true]) {
  test(`a hosted folder scan 401 settles before its held sibling${replaced ? " without signing out a replacement" : " after close"}`, async () => {
    const f = world();
    const mine = f.addRunner("This PC", "personal", "alice");
    f.addSpace("target", "Target", "alice");
    f.addSpace("sibling", "Sibling", "alice");
    f.addSpace("bob-only", "Bob only", "bob");
    const route = `GET ${BASE}/v1/*`;
    const respond = f.network[route]!;
    let denied = false;
    let sibling = false;
    f.network[route] = req => {
      const path = new URL(req.url).pathname;
      if (path === "/v1/spaces/target/runner") {
        denied = true;
        return { status: 401, body: {}, delay: 3_000 };
      }
      const reply = respond(req);
      if (path !== "/v1/spaces/sibling/runner") return reply;
      sibling = true;
      return { ...(reply as object), delay: 9_000 };
    };
    const t = bridgeWithRunner(f, mine.id, mine.name);
    const app = await openWith(f, t, true);
    await signInToRunners(app, "alice");
    await app.waitUntil(() => denied && sibling);
    await app.press("id:settings-close");
    if (replaced) {
      await app.press("id:account-menu");
      await app.press("id:disconnect");
      await app.waitFor("id:connect");
      await signIn(app, "bob");
      await app.waitFor("id:space:bob-only");
    }
    await app.clock!.runFor(3_100);
    if (replaced) {
      expect(app.shows("id:space:bob-only")).toBe(true);
      expect(app.shows("id:connect")).toBe(false);
    } else {
      expect(app.shows("id:connect")).toBe(true);
      expect(app.shows("id:space:sibling")).toBe(false);
    }
  });
}

test("shows this computer's runner, read-only tools and how to attach; opening only reads", async () => {
  const f = world();
  f.addSpace("solo", "Solo", "alice");
  f.addSpace("other", "Other", "alice");
  const mine = f.addRunner("This PC", "personal", "alice");
  // A different runner with the same name: never mistaken for this one.
  const twin = f.addRunner("This PC", "personal", "alice");
  f.state.attached.set("solo", mine.id);
  f.state.attached.set("other", twin.id);
  const t = bridgeWithRunner(f, mine.id, "This PC");
  const app = await openWith(f, t);
  await signInToRunners(app, "alice");
  await app.waitFor("id:installed-runner");
  await app.waitFor("id:installed-runner-space:solo");
  expect(app.shows("id:installed-runner-space:other")).toBe(false);
  expect(app.shows("id:installed-runner-space:side")).toBe(false); // Bob's Space
  expect(text(app)).toContain("workspace.list, workspace.read");
  expect(text(app)).toContain("Connected");
  expect(text(app)).toContain("Every Space you own has a runner.");
  expect(app.shows("id:installed-runner-reconnect")).toBe(false);
  await sleep(300);
  expect(posts(t)).toEqual([]);
  expect(f.posts().filter((p) => p.path.includes("/runner"))).toEqual([]);

  // The folder only on a press.
  await app.press("id:installed-runner-folder:solo");
  await app.waitFor("id:installed-runner-path:solo");
  expect(text(app)).toContain(`${ROOT}/solo`);
  expect(posts(t).map((l) => [l.path, l.body])).toEqual([["/v1/local-tools/runner/spaces/solo/folder", "{}"]]);
  await app.press("id:installed-runner-copy:solo");
  expect(app.clipboard()).toBe(`${ROOT}/solo`);

  // Nothing local-tools ever goes to the Metro server, and the bridge bearer stays on the bridge.
  for (const r of app.requests()) {
    if (!r.url.startsWith(BRIDGE)) {
      expect(r.url).not.toContain("/v1/local-tools");
      expect(JSON.stringify(r)).not.toContain(BRIDGE_TOKEN);
    }
  }
});

test("an accepted membership omission purges only the lost Space's cached folder", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  f.addSpace("target", "Target", "alice");
  f.addSpace("sibling", "Sibling", "alice");
  f.state.attached.set("target", mine.id);
  f.state.attached.set("sibling", mine.id);
  const t = bridgeWithRunner(f, mine.id, "This PC");
  const app = await openWith(f, t, true);
  await signInToRunners(app, "alice");
  for (const sid of ["target", "sibling"]) {
    await app.waitFor(`id:installed-runner-folder:${sid}`);
    await app.press(`id:installed-runner-folder:${sid}`);
    await app.waitFor(`id:installed-runner-path:${sid}`);
  }

  // The folder scan already completed; there is no new runner read to
  // clear this row. Its membership removal must purge the cached path.
  f.state.spaces.get("target")!.members.delete("alice");
  await app.clock!.runFor(12_000);
  await app.waitFor("id:space:target", { state: "gone" });
  expect(app.shows("id:installed-runner-space:target")).toBe(false);
  expect(app.shows("id:installed-runner-path:target")).toBe(false);
  expect(app.shows("id:installed-runner-path:sibling")).toBe(true);
});

test("reconnect is offered only when allowed, explains itself, and posts only after confirming", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  const t = bridgeWithRunner(f, mine.id, "This PC", { state: "revoked", canReconnect: true });
  const app = await openWith(f, t);
  await signInToRunners(app, "alice");
  await app.waitFor("id:installed-runner-reconnect");
  await app.press(`id:runner-menu:${mine.id}`);
  await app.waitFor(`id:delete-runner:${mine.id}`);
  expect(app.shows(`id:rotate-runner:${mine.id}`)).toBe(false); // Reconnect already rotates the token.
  await app.keyboard.press("Escape");
  expect(text(app)).toContain("Token No Longer Accepted");
  await app.press("id:installed-runner-reconnect");
  await app.waitFor("id:installed-runner-reconnect:warning");
  expect(text(app)).toContain("its old token stops working at once");
  expect(text(app)).toContain("If it no longer exists, Metro creates a new personal runner instead");
  expect(posts(t)).toEqual([]);
  await app.press("id:installed-runner-reconnect:cancel");
  expect(posts(t)).toEqual([]);

  await app.press("id:installed-runner-reconnect");
  await app.press("id:installed-runner-reconnect:confirm");
  await app.waitFor("id:installed-runner-notice");
  // Plain `{}`: never a chosen runner id.
  expect(posts(t).map((l) => [l.path, l.body])).toEqual([["/v1/local-tools/runner/reconnect", "{}"]]);
  expect(text(app)).toContain("Connected");
  expect(app.shows("id:installed-runner-reconnect")).toBe(false);
});

test("the healthy installed runner has exactly one scoped Rotate and Delete path", async () => {
  const f = world();
  f.addSpace("solo", "Solo", "alice");
  const mine = f.addRunner("This PC", "personal", "alice");
  f.state.attached.set("solo", mine.id);
  const t = bridgeWithRunner(f, mine.id, mine.name);
  const app = await openWith(f, t);
  await signInToRunners(app, "alice");
  await app.waitFor("id:installed-runner-folder:solo");
  const rotate = `id:rotate-runner:${mine.id}`;
  const remove = `id:delete-runner:${mine.id}`;
  const menu = `id:runner-menu:${mine.id}`;
  expect(app.shows("id:installed-runner-reconnect")).toBe(false);
  expect(app.shows(`id:installed-runner >> ${menu}`)).toBe(true);
  expect(app.shows(`id:runner-list >> ${menu}`)).toBe(false);
  await app.press(menu);
  expect(app.shows(rotate)).toBe(true);
  expect(app.shows(remove)).toBe(true);
  await app.press(rotate);
  await app.waitFor(`text:/This computer's runner will disconnect/`);
  await app.waitFor("text:/Spaces you belong to that use it: Solo/");
  expect(f.posts().filter((p) => p.path.startsWith("/v1/runners/"))).toEqual([]);
  await app.press(`${rotate}:confirm`);
  await app.waitFor("id:token-reveal");
  await app.press("id:hide-runner-token");
  await app.press("id:token-discard-confirm:confirm");
  await app.waitFor("id:installed-runner-folder:solo");
  await app.press(menu);
  await app.press(remove);
  await app.waitFor(`${remove}:warning`);
  await app.press(`${remove}:confirm`);
  await app.waitFor("id:runners-notice");
  expect(app.shows("id:installed-runner-folder:solo")).toBe(false);
  expect(f.state.attached.has("solo")).toBe(false);
  expect(f.posts().filter((p) => p.path.startsWith("/v1/runners/")).map((p) => [p.method, p.path])).toEqual([
    ["POST", `/v1/runners/${mine.id}/token`], ["DELETE", `/v1/runners/${mine.id}`],
  ]);
  // Deleted here: turned off on this computer too, ready to set up again.
  await app.waitFor("id:installed-runner-setup");
  expect(posts(t).map((l) => [l.path, l.body])).toEqual([["/v1/local-tools/runner/forget", JSON.stringify({ runner_id: mine.id })]]);
  expect(app.shows("id:runners-error")).toBe(false);
});

test("Set Up on a signed-in server posts only on the press, then offers Spaces to attach", async () => {
  const f = world();
  f.addSpace("solo", "Solo", "alice");
  const t = bridgeWithRunner(f, null, "Metro desktop on this computer (abc123)", { state: "not_set_up", requested: false });
  const app = await openWith(f, t);
  await signInToRunners(app, "alice");
  await app.waitFor("id:installed-runner-setup");
  expect(text(app)).toContain("Built into Metro");
  expect(app.shows("id:runner-attach-list")).toBe(false);
  expect(app.shows("id:installed-runner-reconnect")).toBe(false);
  await sleep(200);
  expect(posts(t)).toEqual([]);
  expect(f.state.runners.size).toBe(0);
  await app.press("id:installed-runner-setup");
  await app.waitFor("id:installed-runner-notice");
  expect(posts(t).map((l) => [l.path, l.body])).toEqual([["/v1/local-tools/runner/setup", "{}"]]);
  expect(text(app)).toContain("Connected");
  await app.waitFor("id:runner-attach-pick:solo");
  // Metro attaches nothing on its own.
  expect(f.state.attached.has("solo")).toBe(false);
  expect(f.posts().filter((p) => p.path.includes("/runner"))).toEqual([]);
});

test("an interrupted setup with no known id: reconnect creates a new runner and warns of an unused one", async () => {
  const f = world();
  const t = bridgeWithRunner(f, null, "This PC", { state: "interrupted", canReconnect: true, unconfirmedName: "Metro desktop abc" });
  const app = await openWith(f, t);
  await signInToRunners(app, "alice");
  await app.waitFor("id:installed-runner");
  expect(text(app)).toContain("Not Confirmed");
  expect(text(app)).toContain("Asked for “Metro desktop abc”.");
  expect(app.shows("id:installed-runner-spaces")).toBe(false);
  await app.press("id:installed-runner-reconnect");
  await app.waitFor("id:installed-runner-reconnect:warning");
  expect(text(app)).toContain("Reconnecting creates a new personal runner");
  expect(text(app)).toContain("may have left an unused runner");
  expect(text(app)).toContain("You can choose where to attach it afterward.");
  expect(posts(t)).toEqual([]);
});

test("hidden without a bound session, with an older launcher, and without the launcher", async () => {
  for (const opts of [{ available: false }, { requested: false, available: false }, { legacy: true }] as Opts[]) {
    const f = world();
    const t = bridgeWithRunner(f, "rn1", "This PC", opts);
    const app = await openWith(f, t);
    await signInToRunners(app, "alice");
    await app.waitUntil(() => t.log.some((l) => l.path === "/v1/local-tools/runner"));
    await sleep(200);
    expect(app.shows("id:installed-runner")).toBe(false);
    expect(posts(t)).toEqual([]);
  }
  const plain = await openWith(world(), null);
  await signInToRunners(plain, "alice");
  expect(plain.shows("id:installed-runner")).toBe(false);
  expect(plain.requests().some((r) => r.url.includes("/v1/local-tools"))).toBe(false);
});

test("each account binds one Sidebar read; Settings refreshes without carrying the previous runner over", async () => {
  const f = world();
  f.addSpace("solo", "Solo", "alice", ["bob"]);
  const mine = f.addRunner("This PC", "personal", "alice");
  f.state.attached.set("solo", mine.id);
  // Alice's session is this computer's own server; Bob's answer says "not here".
  const t = bridgeWithRunner(f, mine.id, "This PC", { unavailableFor: "bob" });
  const reads = () => t.log.filter((l) => l.path === "/v1/local-tools/runner").length;
  const app = await openWith(f, t, true);
  await signIn(app, "alice");
  await app.press("id:new-space-toggle");
  await app.waitFor("id:new-space-use-runner");
  expect(reads()).toBe(1);
  await openRunners(app);
  await app.waitFor("id:installed-runner-space:solo");
  expect(reads()).toBe(2);
  await app.press("id:settings-close");
  await app.press("id:account-menu");
  await app.press("id:disconnect");
  await app.waitFor("id:connect");
  await signIn(app, "bob");
  await app.waitUntil(() => reads() === 3);
  await app.clock!.runFor(5000);
  expect(reads()).toBe(3);
  await openRunners(app);
  await app.waitUntil(() => reads() === 4);
  await app.clock!.runFor(1);
  expect(app.shows("id:new-space-use-runner")).toBe(false);
  expect(app.shows("id:installed-runner")).toBe(false);
  expect(app.shows("id:installed-runner-space:solo")).toBe(false);
  expect(posts(t)).toEqual([]);
});

test("parse and badge are strict and honest", () => {
  expect(parseInstalledRunner(null)).toBe(null);
  expect(parseInstalledRunner({ available: false, state: "unavailable" })).toBe(null);
  expect(parseInstalledRunner({ available: true, state: "weird" })).toBe(null);
  const fresh = parseInstalledRunner({ available: true, state: "not_set_up", can_set_up: true })!;
  expect([fresh.canSetUp, fresh.canReconnect, fresh.runner]).toEqual([true, false, null]);
  expect(installedRunnerBadge(fresh).label).toBe("Not Set Up");
  const r = parseInstalledRunner({ requested: true, available: true, state: "offline", runner: { id: "rn1", name: "PC" }, tools: ["workspace.list"], can_reconnect: false })!;
  expect(r.runner).toEqual({ id: "rn1", name: "PC" });
  expect(installedRunnerBadge(r).tone).toBe("warning");
  expect(installedRunnerBadge({ ...r, state: "revoked" }).tone).toBe("danger");
});

test("bulk attach starts checked, respects picks, and loses safely to both kinds of concurrent pairing", async () => {
  const f = world();
  for (const [id, name] of [["a", "First"], ["b", "Second"], ["c", "Third"], ["d", "Unchecked"]]) f.addSpace(id!, name!, "alice");
  const mine = f.addRunner("This PC", "personal", "alice");
  const other = f.addRunner("Shared", "organization", "alice");
  f.state.beforeEmptyAttach = (sid) => {
    if (sid === "b") f.state.attached.set(sid, other.id);
    if (sid === "c") f.state.spaces.get(sid)!.runnerToken = "local-fixture";
  };
  const app = await openWith(f, bridgeWithRunner(f, mine.id, mine.name));
  await signInToRunners(app, "alice");
  await app.waitFor("id:runner-attach-pick:d");
  expect(app.shows("id:runner-attach-pick:acme")).toBe(false);
  expect(app.shows("id:runner-attach-pick:side")).toBe(false);
  expect(text(app)).toContain("Attach to 4 Spaces");
  for (const id of ["a", "b", "c", "d"]) await app.press(`id:runner-attach-pick:${id}`);
  expect(app.enabled("id:runner-attach-many")).toBe(false);
  for (const id of ["a", "b", "c"]) await app.press(`id:runner-attach-pick:${id}`);
  expect(f.posts().filter((p) => p.path.includes("/runner"))).toEqual([]);
  await app.press("id:runner-attach-many");
  await app.waitFor("id:runner-attach-result");
  expect(text(app)).toContain("Attached to 1 of 3 Spaces.");
  expect(text(app)).toContain("Second: Already has a runner.");
  expect(text(app)).toContain("Third: Already has a runner.");
  expect(f.state.attached.get("a")).toBe(mine.id);
  expect(f.state.attached.get("b")).toBe(other.id);
  expect(f.state.spaces.get("c")!.runnerToken).toBe("local-fixture");
  expect(f.state.attached.has("d")).toBe(false);
  expect(app.shows("id:installed-runner-folder:a")).toBe(true);
  expect(f.posts().filter((p) => p.path.includes("/runner")).map((p) => [p.method, p.path, p.body])).toEqual(
    ["a", "b", "c"].map((id) => ["POST", `/v1/spaces/${id}/runner/attach-if-empty`, { runner_id: mine.id }]),
  );
  await app.waitUntil(() => app.storage()[runnerOfferStorageKey(BASE, "alice")] === "dismissed");
  expect(app.storage()[runnerOfferStorageKey(BASE, "bob")]).toBe(undefined);
  expect(app.storage()[runnerOfferStorageKey("https://other.example", "alice")]).toBe(undefined);
  expect(app.shows("id:runner-attach-pick:d")).toBe(true); // dismissal does not remove the permanent action
});

test("the offer reviews its first bulk list; late, detached and returning Spaces need a fresh pick", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  const other = f.addRunner("Other PC", "personal", "alice");
  for (const id of ["reviewed", "returning", "detached"]) f.addSpace(id, id, "alice");
  f.state.attached.set("detached", other.id);
  const returning = f.state.spaces.get("returning")!;
  const app = await openWith(f, bridgeWithRunner(f, mine.id, mine.name), true);
  await signIn(app, "alice");
  await app.waitFor("id:runner-offer");
  await app.press("id:runner-offer-choose");
  await app.waitFor("id:runner-attach-many >> text:Attach to 2 Spaces");
  const writes = () => f.posts().filter((p) => p.path.includes("/runner"));
  const dismissal = runnerOfferStorageKey(BASE, "alice");
  expect(writes()).toEqual([]);
  expect(app.storage()[dismissal]).toBe(undefined);

  // Changes from another client while Settings remains open.
  returning.members.delete("alice");
  f.state.attached.delete("detached");
  f.addSpace("late", "Late", "alice");
  await app.clock!.runFor(11_000);
  await app.waitFor("id:runner-attach-pick:detached");
  await app.waitFor("id:runner-attach-pick:late");
  await app.waitFor("id:runner-attach-pick:returning", { state: "gone" });
  returning.members.add("alice");
  await app.clock!.runFor(11_000);
  await app.waitFor("id:runner-attach-pick:returning");
  await app.waitFor("id:runner-attach-many >> text:Attach to 1 Space");
  await app.press("id:runner-attach-many");
  await app.waitFor("id:runner-attach-result >> text:Attached to 1 Space.");
  expect(writes().map((p) => p.path)).toEqual(["/v1/spaces/reviewed/runner/attach-if-empty"]);
  for (const id of ["returning", "detached", "late"]) expect(f.state.attached.has(id)).toBe(false);
  expect(app.enabled("id:runner-attach-many")).toBe(false);
  await app.waitUntil(() => app.storage()[dismissal] === "dismissed");

  await app.press("id:runner-attach-pick:detached");
  expect(writes()).toHaveLength(1); // Changing the selection isn't an attach.
  await app.press("id:runner-attach-many");
  await app.waitUntil(() => f.state.attached.get("detached") === mine.id);
  await app.waitFor("id:runner-attach-result >> text:Attached to 1 Space.");
  expect(writes().map((p) => p.path)).toEqual([
    "/v1/spaces/reviewed/runner/attach-if-empty", "/v1/spaces/detached/runner/attach-if-empty",
  ]);
  await app.press("id:settings-close");
  expect(app.shows("id:runner-offer")).toBe(false); // Eligible rows remain, but the offer was dismissed.
});

test("an empty first verified bulk list does not preselect the first later arrival", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  const app = await openWith(f, bridgeWithRunner(f, mine.id, mine.name), true);
  await signInToRunners(app, "alice");
  await app.waitFor("text:Every Space you own has a runner.");
  f.addSpace("late", "Late", "alice");
  await app.clock!.runFor(11_000);
  await app.waitFor("id:runner-attach-pick:late");
  expect(app.enabled("id:runner-attach-many")).toBe(false);
  expect(f.posts().filter((p) => p.path.includes("/runner"))).toEqual([]);
});

async function revealUnrelatedRunner(app: App) {
  await app.press("id:runner-add-toggle");
  await app.type("id:runner-name", "Unrelated runner");
  await app.press("id:add-runner");
  await app.waitFor("id:token-reveal");
}

test("adding an unrelated runner keeps Reviewed and Late unchecked through the token receipt", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  f.addSpace("reviewed", "Reviewed", "alice");
  const app = await openWith(f, bridgeWithRunner(f, mine.id, mine.name), true);
  await signInToRunners(app, "alice");
  await app.waitFor("id:runner-attach-many >> text:Attach to 1 Space");
  await app.press("id:runner-attach-pick:reviewed");
  f.addSpace("late", "Late", "alice");
  await app.clock!.runFor(11_000);
  await app.waitFor("id:runner-attach-pick:late");
  expect(app.enabled("id:runner-attach-many")).toBe(false);

  await revealUnrelatedRunner(app);
  expect(app.shows("id:runner-attach-pick:reviewed")).toBe(false);
  await app.press("id:hide-runner-token");
  await app.press("id:token-discard-confirm:confirm");
  await app.waitFor("id:runner-attach-pick:reviewed");
  await app.waitFor("id:runner-attach-pick:late");
  expect(app.enabled("id:runner-attach-many")).toBe(false);
  const writes = () => f.posts().filter((p) => p.path.endsWith("/runner/attach-if-empty"));
  await app.press("id:runner-attach-many").catch(() => {});
  expect(writes()).toEqual([]);

  await app.press("id:runner-attach-pick:reviewed");
  expect(writes()).toEqual([]);
  await app.press("id:runner-attach-many");
  await app.waitFor("id:runner-attach-result >> text:Attached to 1 Space.");
  expect(writes()).toEqual([{
    user: "alice", method: "POST", path: "/v1/spaces/reviewed/runner/attach-if-empty", body: { runner_id: mine.id },
  }]);
  expect(f.state.attached.has("late")).toBe(false);

  await app.press("id:settings-close");
  await openRunners(app);
  await app.waitFor("id:runner-attach-pick:late");
  await app.waitFor("id:runner-attach-many >> text:Attach to 1 Space"); // A new visit reviews a new list.
  expect(writes()).toHaveLength(1);
});

test("the first verified bulk snapshot waits until the list is visible after the receipt", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  f.addSpace("early", "Early", "alice");
  const t = bridgeWithRunner(f, mine.id, mine.name);
  t.st.delay = 1_000;
  const app = await openWith(f, t, true);
  await signInToRunners(app, "alice");
  await revealUnrelatedRunner(app);
  expect(app.shows("id:runner-attach-list")).toBe(false);

  t.st.delay = 0;
  await app.clock!.runFor(1_000);
  await app.waitFor("id:runner-offer"); // The runner is now verified, but the receipt is still open.
  f.addSpace("late", "Late", "alice");
  await app.clock!.runFor(11_000);
  await app.waitFor("id:space:late");
  await app.press("id:hide-runner-token");
  await app.press("id:token-discard-confirm:confirm");
  await app.waitFor("id:runner-attach-many >> text:Attach to 2 Spaces");
  expect(f.posts().filter((p) => p.path.endsWith("/runner/attach-if-empty"))).toEqual([]);
});

test("the receipt preserves continuous picks but drops Spaces that lose eligibility while hidden", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  f.addSpace("kept", "Kept", "alice");
  f.addSpace("returning", "Returning", "alice");
  const app = await openWith(f, bridgeWithRunner(f, mine.id, mine.name), true);
  await signInToRunners(app, "alice");
  await app.waitFor("id:runner-attach-many >> text:Attach to 2 Spaces");
  await revealUnrelatedRunner(app);
  const returning = f.state.spaces.get("returning")!;
  returning.members.delete("alice");
  await app.clock!.runFor(11_000);
  await app.waitFor("id:space:returning", { state: "gone" });
  returning.members.add("alice");
  await app.clock!.runFor(11_000);
  await app.waitFor("id:space:returning");
  await app.press("id:hide-runner-token");
  await app.press("id:token-discard-confirm:confirm");
  await app.waitFor("id:runner-attach-pick:returning");
  await app.waitFor("id:runner-attach-many >> text:Attach to 1 Space");
  await app.press("id:runner-attach-many");
  await app.waitFor("id:runner-attach-result >> text:Attached to 1 Space.");
  expect(f.posts().filter((p) => p.path.endsWith("/runner/attach-if-empty")).map((p) => p.path)).toEqual([
    "/v1/spaces/kept/runner/attach-if-empty",
  ]);
});

test("an installed runner change during the receipt clears picks even if the original returns", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  const other = f.addRunner("Other PC", "personal", "alice");
  f.addSpace("reviewed", "Reviewed", "alice");
  const t = bridgeWithRunner(f, mine.id, mine.name);
  const app = await openWith(f, t, true);
  await signInToRunners(app, "alice");
  await app.waitFor("id:runner-attach-many >> text:Attach to 1 Space");
  await app.waitFor("id:runner-offer");
  await revealUnrelatedRunner(app);

  t.st.runnerId = other.id;
  t.st.state = "offline";
  await app.clock!.runFor(5100);
  await app.waitFor("id:runner-offer", { state: "gone" });
  t.st.runnerId = mine.id;
  t.st.state = "online";
  await app.clock!.runFor(5100);
  await app.waitFor("id:runner-offer");
  await app.press("id:hide-runner-token");
  await app.press("id:token-discard-confirm:confirm");
  await app.waitFor("id:runner-attach-pick:reviewed");
  expect(app.enabled("id:runner-attach-many")).toBe(false);
  expect(f.posts().filter((p) => p.path.endsWith("/runner/attach-if-empty"))).toEqual([]);
});

for (const change of ["new", "moved", "replaced"] as const) {
  test(`a ${change} installed runner starts unchecked in open Settings`, async () => {
    const f = world();
    for (const id of ["first", "second"]) f.addSpace(id, id, "alice");
    const original = change === "new" ? null : f.addRunner("This PC", "personal", "alice");
    const reconnect = change !== "moved";
    const t = bridgeWithRunner(f, original?.id ?? null, "This PC", {
      state: change === "new" ? "interrupted" : reconnect ? "revoked" : "online", canReconnect: reconnect,
    });
    const app = await openWith(f, t, true);
    await signInToRunners(app, "alice");
    if (original) {
      await app.waitFor("id:runner-attach-many >> text:Attach to 2 Spaces");
      await app.press("id:runner-attach-pick:second");
      await app.waitFor("id:runner-attach-many >> text:Attach to 1 Space");
    } else {
      await app.waitFor("id:installed-runner-reconnect");
      expect(app.shows("id:runner-attach-pick:first")).toBe(false);
    }
    if (change === "moved") {
      // A live status update for the same id is not a new runner.
      t.st.state = "offline";
      await app.clock!.runFor(5100);
      await app.waitFor("id:installed-runner-state >> text:Disconnected");
      expect(app.shows("id:runner-attach-many >> text:Attach to 1 Space")).toBe(true);
      t.st.state = "online";
    }
    const next = f.addRunner("This PC", "personal", "alice");
    t.st.runnerId = next.id;
    if (reconnect) {
      await app.press("id:installed-runner-reconnect");
      await app.press("id:installed-runner-reconnect:confirm");
    } else {
      await app.clock!.runFor(5100);
    }
    await app.waitFor("id:runner-attach-many >> text:Attach to 0 Spaces");
    expect(app.enabled("id:runner-attach-many")).toBe(false);
    const writes = () => f.posts().filter((p) => p.path.includes("/runner"));
    expect(writes()).toEqual([]);
    await app.press("id:runner-attach-pick:second");
    expect(writes()).toEqual([]);
    await app.press("id:runner-attach-many");
    await app.waitFor("id:runner-attach-result >> text:Attached to 1 Space.");
    expect(writes()).toEqual([{
      user: "alice", method: "POST", path: "/v1/spaces/second/runner/attach-if-empty", body: { runner_id: next.id },
    }]);
  });
}

test("legacy server or a launcher runner from another scope can't use bulk attach", async () => {
  for (const mode of ["legacy", "organization", "other account"]) {
    const f = world();
    f.addSpace("solo", "Solo", "alice");
    f.state.attachIfEmpty = mode !== "legacy";
    const mine = f.addRunner("This PC", mode === "organization" ? "organization" : "personal", mode === "other account" ? "bob" : "alice");
    const app = await openWith(f, bridgeWithRunner(f, mine.id, mine.name));
    await signInToRunners(app, "alice");
    await app.waitFor(mode === "legacy" ? "text:/This server doesn't support attaching only/" : "text:/runner isn't available to attach for this account/");
    expect(app.shows("id:runner-attach-many")).toBe(false);
    expect(f.posts().filter((p) => p.path.includes("/runner"))).toEqual([]);
  }
});

test("a missing safe attach route never falls back to replacement", async () => {
  const f = world();
  f.addSpace("solo", "Solo", "alice");
  const mine = f.addRunner("This PC", "personal", "alice");
  f.state.missingEmptyAttachRoute = true;
  const app = await openWith(f, bridgeWithRunner(f, mine.id, mine.name));
  await signInToRunners(app, "alice");
  await app.waitFor("id:runner-attach-pick:solo");
  await app.press("id:runner-attach-many");
  await app.waitFor("id:runner-attach-result");
  expect(text(app)).toContain("Attached to 0 of 1 Space.");
  expect(f.state.attached.has("solo")).toBe(false);
  expect(f.posts().filter((p) => p.path.includes("/runner")).map((p) => [p.method, p.path])).toEqual([
    ["POST", "/v1/spaces/solo/runner/attach-if-empty"],
  ]);
  expect(app.storage()[runnerOfferStorageKey(BASE, "alice")]).toBe(undefined);
});

test("an account change during the live check cannot run the old batch or set its dismissal", async () => {
  const f = world();
  f.addSpace("solo", "Solo", "alice");
  const mine = f.addRunner("This PC", "personal", "alice");
  const app = await openWith(f, bridgeWithRunner(f, mine.id, mine.name));
  await signInToRunners(app, "alice");
  await app.waitFor("id:runner-attach-pick:solo");
  const path = "/v1/spaces/solo/runner";
  const late = f.answerLate(path, TOKENS.alice!, 1600);
  await app.press("id:runner-attach-many");
  await app.waitUntil(() => late.arrived() > 0);
  await app.press("id:settings-close");
  await app.press("id:account-menu");
  await app.press("id:disconnect");
  await app.waitFor("id:connect");
  await signInToRunners(app, "bob");
  await app.waitFor("text:/runner isn't available to attach for this account/");
  expect(f.state.attached.has("solo")).toBe(false);
  expect(f.posts().filter((p) => p.path.includes("/runner/attach-if-empty"))).toEqual([]);
  expect(app.shows("id:runner-attach-result")).toBe(false);
  expect(app.storage()[runnerOfferStorageKey(BASE, "alice")]).toBe(undefined);
});

test("persistent concurrent consumers see late online and subsequent offline; dismissal stops refresh without clearing Create", async () => {
  const f = world();
  f.addSpace("solo", "Solo", "alice");
  const mine = f.addRunner("This PC", "personal", "alice");
  const t = bridgeWithRunner(f, mine.id, mine.name, { state: "offline" });
  const reads = () => t.log.filter((l) => l.method === "GET" && l.path === "/v1/local-tools/runner").length;
  const launch = (storage?: Record<string, string>) => open("./runnerWatch.fixture.tsx", {
    network: { ...f.network, ...t.network } as any, modules: bridgeEnv() as any, platform: "linux", clock: {}, storage,
  });
  const app = await launch();
  await app.press("id:fixture-connect");
  await app.waitFor(`text:Create choice: ${mine.id}`);
  expect(reads()).toBe(1); // Both watchers use the initial read.
  expect(app.shows("id:dismiss-fixture-offer")).toBe(false);
  // Longer than the old six-try window: seven polls, one per five seconds.
  // Each step waits for its read to be answered before the clock moves on:
  // the answers settle in real time, and under load a single long runFor
  // finished with some of them still unread.
  for (let i = 1; i <= 7; i++) {
    await app.clock!.runFor(5_100);
    await app.waitUntil(() => reads() >= 1 + i);
  }
  expect(reads()).toBeGreaterThanOrEqual(7);
  expect(reads()).toBeLessThanOrEqual(8); // At most one poll per five seconds.
  expect(app.shows("id:dismiss-fixture-offer")).toBe(false);

  t.st.state = "online";
  await app.clock!.runFor(5100);
  await app.waitFor("text:Offer appearances: 1");
  expect(app.shows("id:dismiss-fixture-offer")).toBe(true);
  t.st.state = "offline";
  await app.clock!.runFor(5100);
  await app.waitFor("id:dismiss-fixture-offer", { state: "gone" });
  expect(app.shows(`text:Create choice: ${mine.id}`)).toBe(true);
  t.st.state = "online";
  await app.clock!.runFor(5100);
  await app.waitFor("text:Offer appearances: 2");

  t.st.delay = 1500;
  const before = reads();
  await app.clock!.runFor(5000);
  expect(reads()).toBe(before + 1); // A read is now held in flight.
  await app.press("id:dismiss-fixture-offer");
  await app.clock!.runFor(20_000);
  expect(app.shows("text:Offer appearances: 2")).toBe(true);
  expect(app.shows("id:dismiss-fixture-offer")).toBe(false);
  expect(app.shows(`text:Create choice: ${mine.id}`)).toBe(true);
  expect(reads()).toBe(before + 1);
  const storage = app.storage();
  expect(storage[runnerOfferStorageKey(BASE, "alice")]).toBe("dismissed");

  t.st.delay = 0;
  const reopened = await launch(storage);
  await reopened.press("id:fixture-connect");
  await reopened.waitFor(`text:Create choice: ${mine.id}`);
  await reopened.clock!.runFor(15_000);
  expect(reopened.shows("text:Offer appearances: 0")).toBe(true);
  expect(reads()).toBe(before + 2); // Initialization is allowed; polling isn't.
});

test("a stalled bridge expires the online offer; unmount stops reads and remount validates before showing", async () => {
  const f = world();
  f.addSpace("solo", "Solo", "alice");
  const mine = f.addRunner("This PC", "personal", "alice");
  const t = bridgeWithRunner(f, mine.id, mine.name);
  const app = await open("./runnerWatch.fixture.tsx", {
    network: { ...f.network, ...t.network } as any, modules: bridgeEnv() as any, platform: "linux", clock: {},
  });
  await app.press("id:fixture-connect");
  await app.waitFor("id:dismiss-fixture-offer");
  t.st.delay = 9000;
  t.st.state = "offline";
  await app.clock!.runFor(7200);
  expect(app.shows("id:dismiss-fixture-offer")).toBe(false); // Not waiting out the transport timeout.
  expect(app.shows(`text:Create choice: ${mine.id}`)).toBe(true);
  const before = t.log.length;
  await app.press("id:toggle-watchers");
  await app.clock!.runFor(15_000);
  expect(t.log.length).toBe(before);
  expect(app.shows("id:dismiss-fixture-offer")).toBe(false);
  expect(app.shows(`text:Create choice: ${mine.id}`)).toBe(true);
  t.st.delay = 0;
  await app.press("id:toggle-watchers");
  await app.clock!.runFor(1);
  expect(app.shows("text:Offer appearances: 1")).toBe(true);
  expect(app.shows("id:dismiss-fixture-offer")).toBe(false);
});

test("Settings upgrades a held Sidebar poll to one folder fetch for the still-mounted exact runner only", async () => {
  for (const change of ["same runner", "unmounted", "different runner"]) {
    const f = world();
    f.addSpace("solo", "Solo", "alice");
    f.addSpace("empty", "Empty", "alice");
    const mine = f.addRunner("This PC", "personal", "alice");
    const replacement = f.addRunner("Replacement", "personal", "alice");
    const t = bridgeWithRunner(f, mine.id, mine.name);
    const reads = () => t.log.filter((l) => l.method === "GET" && l.path === "/v1/local-tools/runner").length;
    const folders = () => f.state.log.filter((l) => l.method === "GET" && l.path === "/v1/spaces/solo/runner").length;
    const app = await open("./runnerWatch.fixture.tsx", {
      network: { ...f.network, ...t.network } as any, modules: bridgeEnv() as any, platform: "linux", width: 1280, height: 900, clock: {},
    });
    await app.press("id:fixture-connect");
    await app.waitFor("id:dismiss-fixture-offer");
    expect(reads()).toBe(1);
    expect(folders()).toBe(0); // Sidebar read verified ownership, not the folders.
    const id = change === "different runner" ? replacement.id : mine.id;
    f.state.attached.set("solo", id);
    t.st.runnerId = id;
    t.st.delay = 1800;
    await app.clock!.runFor(5100);
    expect(reads()).toBe(2);
    await app.press("id:toggle-runner-settings");
    await app.waitFor("id:runners-settings");
    expect(app.shows("id:installed-runner-folder:solo")).toBe(false);
    expect(reads()).toBe(2); // Two folder consumers joined the same held read.
    if (change === "unmounted") await app.press("id:toggle-runner-settings");
    await app.clock!.runFor(1800);
    if (change === "same runner") {
      await app.waitFor("id:installed-runner-folder:solo");
      expect(folders()).toBe(2); // The scan, and the row's own read of its folder.
    } else {
      expect(app.shows("id:installed-runner-folder:solo")).toBe(false);
      expect(folders()).toBe(0);
    }
    expect(reads()).toBe(2);
    t.st.delay = 0;
    await app.clock!.runFor(5300);
    if (change === "different runner") {
      await app.waitFor(`text:Create choice: ${replacement.id}`);
      await app.waitFor("id:installed-runner-folder:solo");
    }
    expect(folders()).toBe(change === "unmounted" ? 0 : 2);
    expect(posts(t)).toEqual([]);
  }
});

test("mounted Settings retries a failed or empty joined read after offer dismissal, then stops after one folder refresh", async () => {
  for (const failure of ["error", "no runner", "temporarily unavailable", "unmounted"]) {
    const f = world();
    f.addSpace("solo", "Solo", "alice");
    const mine = f.addRunner("This PC", "personal", "alice");
    const t = bridgeWithRunner(f, mine.id, mine.name);
    const reads = () => t.log.filter((l) => l.method === "GET" && l.path === "/v1/local-tools/runner").length;
    const folderReads = () => f.state.log.filter((l) => l.method === "GET" && l.path === "/v1/spaces/solo/runner").length;
    const app = await open("./runnerWatch.fixture.tsx", {
      network: { ...f.network, ...t.network } as any, modules: bridgeEnv() as any, platform: "linux", width: 1280, height: 900, clock: {},
    });
    await app.press("id:fixture-connect");
    await app.waitFor("id:dismiss-fixture-offer");
    expect(reads()).toBe(1);
    f.state.attached.set("solo", mine.id);
    t.st.delay = 1800;
    if (failure === "temporarily unavailable") t.st.available = false;
    else if (failure === "error" || failure === "unmounted") t.st.status = 503;
    else {
      t.st.runnerId = null;
      t.st.state = "starting";
    }
    await app.clock!.runFor(5100);
    await app.press("id:toggle-runner-settings");
    await app.waitFor("id:runners-settings");
    await app.press("id:dismiss-fixture-offer");
    await app.clock!.runFor(6400);
    expect(reads()).toBe(2); // The failed read didn't trigger an eager retry.
    expect(folderReads()).toBe(0);
    expect(app.shows("id:installed-runner-folder:solo")).toBe(false);

    t.st.delay = 0;
    if (failure === "unmounted") {
      await app.press("id:toggle-runner-settings");
      t.st.status = 200;
      await app.clock!.runFor(15_000);
      expect(reads()).toBe(2);
      expect(folderReads()).toBe(0);
      continue;
    }
    await app.clock!.runFor(600);
    expect(reads()).toBe(3); // One shared retry, despite two mounted folder consumers.
    expect(folderReads()).toBe(0);

    t.st.status = 200;
    t.st.available = true;
    t.st.runnerId = mine.id;
    t.st.state = "online";
    await app.clock!.runFor(5000);
    await app.waitFor("id:installed-runner-folder:solo");
    expect(reads()).toBe(4);
    expect(folderReads()).toBe(2); // The scan, and the row's own read of its folder.
    await app.clock!.runFor(15_000);
    expect(reads()).toBe(4);
    expect(folderReads()).toBe(2);
    expect(app.shows("id:dismiss-fixture-offer")).toBe(false);
    expect(posts(t)).toEqual([]);
  }
});

test("persistent folder failures exhaust the mounted Settings budget without stopping Sidebar liveness", async () => {
  for (const mode of ["bridge failure", "unregistered", "offer still active"]) {
    const f = world();
    f.addSpace("solo", "Solo", "alice");
    f.addSpace("empty", "Empty", "alice");
    const mine = f.addRunner("This PC", "personal", "alice");
    const t = bridgeWithRunner(f, mine.id, mine.name);
    const reads = () => t.log.filter((l) => l.method === "GET" && l.path === "/v1/local-tools/runner").length;
    const folderReads = () => f.state.log.filter((l) => l.method === "GET" && l.path === "/v1/spaces/solo/runner").length;
    const app = await open("./runnerWatch.fixture.tsx", {
      network: { ...f.network, ...t.network } as any, modules: bridgeEnv() as any, platform: "linux", width: 1280, height: 900, clock: {},
    });
    await app.press("id:fixture-connect");
    await app.waitFor("id:dismiss-fixture-offer");
    if (mode !== "offer still active") await app.press("id:dismiss-fixture-offer");
    if (mode === "unregistered") {
      t.st.runnerId = "no-longer-registered";
      t.st.state = "revoked";
      t.st.canReconnect = true;
    } else t.st.status = 503;
    f.state.attached.set("solo", mine.id);

    await app.press("id:toggle-runner-settings");
    await app.waitFor("id:runners-settings");
    await app.clock!.runFor(24_000);
    expect(app.shows("id:installed-runner-folders-retry")).toBe(false);
    // A duplicate consumer mounting mid-budget doesn't restart the clock.
    const beforeDuplicate = reads();
    await app.press("id:toggle-folder-watch");
    await app.press("id:toggle-folder-watch");
    expect(reads()).toBe(beforeDuplicate);
    await app.clock!.runFor(7000);
    await app.waitFor("id:installed-runner-folders-retry");
    expect(text(app)).toContain("Automatic checks stopped.");
    expect(folderReads()).toBe(0);
    const atExpiry = reads();
    expect(atExpiry).toBeGreaterThan(2);
    expect(atExpiry).toBeLessThanOrEqual(8); // Initial read plus bounded retries.

    t.st.status = 200;
    t.st.runnerId = mine.id;
    t.st.state = "online";
    t.st.canReconnect = false;
    await app.clock!.runFor(45_000);
    if (mode === "offer still active") {
      expect(reads()).toBeGreaterThan(atExpiry);
      expect(app.shows(`text:Create choice: ${mine.id}`)).toBe(true);
      expect(app.shows("id:dismiss-fixture-offer")).toBe(true);
    } else {
      expect(reads()).toBe(atExpiry); // Settings stayed mounted, but stopped polling.
    }
    expect(folderReads()).toBe(0); // Liveness doesn't reset the folder budget.
    expect(app.shows("id:installed-runner-folders-retry")).toBe(true);

    await app.press("id:installed-runner-folders-retry");
    await app.waitFor("id:installed-runner-folder:solo");
    expect(app.shows("id:installed-runner-folders-retry")).toBe(false);
    expect(folderReads()).toBe(2); // The scan, and the row's own read of its folder.
    await app.clock!.runFor(35_000);
    expect(folderReads()).toBe(2);
    // A stale registration ID needs one guarded follow-up for the new ID.
    if (mode !== "offer still active") expect(reads()).toBe(atExpiry + (mode === "unregistered" ? 2 : 1));
    expect(posts(t)).toEqual([]);
  }
});

for (const afterBudget of [false, true]) {
  test(`a folder denial settled ${afterBudget ? "after" : "before"} the budget withdraws the row while its sibling is held`, async () => {
    const f = world();
    const mine = f.addRunner("This PC", "personal", "alice");
    f.addSpace("target", "Denied target", "alice");
    f.addSpace("sibling", "Held sibling", "alice");
    f.addSpace("empty", "Empty", "alice");
    f.state.attached.set("target", mine.id);
    f.state.attached.set("sibling", mine.id);
    const original = f.network[`GET ${BASE}/v1/*`]!;
    let phase = "initial";
    let siblingHeld = 0;
    f.network[`GET ${BASE}/v1/*`] = (req) => {
      const path = new URL(req.url).pathname;
      const reply = original(req);
      if (phase === "transient" && path.endsWith("/runner")) return { status: 503, body: {} };
      // Leave the held exact denial current; the membership poll is not
      // part of this scan or its budget.
      if (phase === "held" && path === "/v1/spaces") return { ...(reply as object), delay: 7000 };
      if (phase === "held" && path === "/v1/spaces/target/runner") {
        return { status: afterBudget ? 403 : 404, body: {}, delay: afterBudget ? 6500 : 300 };
      }
      if (phase === "held" && path === "/v1/spaces/sibling/runner") {
        siblingHeld++;
        return { ...(reply as object), delay: 9000 };
      }
      return reply;
    };
    const t = bridgeWithRunner(f, mine.id, mine.name);
    const app = await open("./runnerWatch.fixture.tsx", {
      network: { ...f.network, ...t.network } as any, modules: bridgeEnv() as any, platform: "linux", width: 1280, height: 900, clock: {},
    });
    await app.press("id:fixture-connect");
    await app.waitFor("id:dismiss-fixture-offer");
    await app.press("id:dismiss-fixture-offer");
    await app.press("id:toggle-runner-settings");
    await app.waitFor("id:installed-runner-folder:target");
    await app.press("id:installed-runner-folder:target");
    await app.waitFor("id:installed-runner-path:target");
    await app.press("id:installed-runner-folder:sibling");
    await app.waitFor("id:installed-runner-path:sibling");
    await app.press("id:toggle-runner-settings");

    phase = "transient";
    await app.press("id:toggle-runner-settings");
    await app.clock!.runFor(24_000);
    expect(app.shows("id:installed-runner-path:target")).toBe(true);
    phase = "held";
    await app.clock!.runFor(2000);
    await app.waitUntil(() => siblingHeld === 1);
    expect(app.shows("id:installed-runner-folders-retry")).toBe(false);
    if (!afterBudget) await app.waitFor("id:installed-runner-space:target", { state: "gone" });
    else expect(app.shows("id:installed-runner-path:target")).toBe(true);
    expect(app.shows("id:installed-runner-path:sibling")).toBe(true);

    await app.clock!.runFor(5000);
    await app.waitFor("id:installed-runner-folders-retry");
    if (afterBudget) expect(app.shows("id:installed-runner-path:target")).toBe(true);
    await app.clock!.runFor(1000);
    await app.waitFor("id:installed-runner-space:target", { state: "gone" });
    expect(app.shows("id:installed-runner-path:target")).toBe(false);
    expect(app.shows("id:installed-runner-path:sibling")).toBe(true);
    await app.clock!.runFor(2500);
    expect(siblingHeld).toBe(1);
    expect(app.shows("id:installed-runner-folders-retry")).toBe(true);
  });
}

const fixtureRelease = (install: string, action: string, extra = {}) => ({
  presence: { version: "0.4.0", online: true, seen_at: Date.now(), install, self_update: install === "managed" },
  update: { latest: "0.5.0", available: true, action, pending: null, last_result: null, ...extra },
});

test("runner update warns from the selected runner's own inventory count", async () => {
  const f = world();
  const three = f.addRunner("Build box", "personal", "alice");
  const zero = f.addRunner("Idle box", "personal", "alice");
  const old = f.addRunner("Old box", "personal", "alice");
  const broken = f.addRunner("Unknown count", "personal", "alice");
  for (const [runner, count] of [[three, 3], [zero, 0], [old, undefined], [broken, 1.5]] as const) {
    const release = { ...fixtureRelease("managed", "self_update"), ...(count === undefined ? {} : { running_tasks: count }) };
    f.state.runnerRelease.set(runner.id, release);
  }
  const app = await openWith(f, null);
  await signInToRunners(app, "alice");
  for (const [runner, expected] of [
    [three, "At the last check, this runner reported 3 background tasks that an update would stop."],
    [zero, "No background tasks were reported at the last check."],
    [old, "Any background tasks on this runner will stop."], [broken, "Any background tasks on this runner will stop."],
  ] as const) {
    const button = `id:runner-update:${runner.id}`;
    await app.press(button);
    await app.waitUntil(() => app.enabled(`${button}:confirm`));
    expect(text(app)).toContain(expected);
    if (runner !== three) expect(text(app)).not.toContain("reported 3 background tasks");
    await app.press(`${button}:cancel`);
  }
  expect(f.posts().filter(p => p.path.endsWith("/update"))).toEqual([]);
});

test("runner update refresh discards a cancelled dialog's reply and never falls back to the cached count", async () => {
  const f = world();
  const mine = f.addRunner("Build box", "personal", "alice");
  const release = (running_tasks: number) => ({ ...fixtureRelease("managed", "self_update"), running_tasks });
  f.state.runnerRelease.set(mine.id, release(99)); // cached Settings inventory
  let failRefresh = false;
  const base = f.network[`GET ${BASE}/v1/*`]!;
  f.network = {
    [`GET ${BASE}/v1/runners`]: req => failRefresh ? { status: 503, body: { error: { code: "unavailable" } } } : base(req),
    ...f.network,
  };
  const app = await openWith(f, null, true);
  await signInToRunners(app, "alice");
  const button = `id:runner-update:${mine.id}`;
  await app.waitFor(button);

  f.state.runnerRelease.set(mine.id, release(27));
  const cancelled = f.answerLate("/v1/runners", TOKENS.alice!, 900);
  await app.press(button);
  await app.waitUntil(() => cancelled.arrived() === 1);
  expect(app.enabled(`${button}:confirm`)).toBe(false);
  expect(text(app)).toContain("Checking this runner’s background tasks…");
  expect(text(app)).not.toContain("99 background tasks");
  await app.press(`${button}:cancel`);

  f.state.runnerRelease.set(mine.id, release(1));
  f.answerLate("/v1/runners", TOKENS.alice!, 0);
  await app.press(button);
  await app.waitUntil(() => app.enabled(`${button}:confirm`));
  expect(text(app)).toContain("At the last check, this runner reported 1 background task that an update would stop.");
  await app.clock!.runFor(1000);
  expect(text(app)).toContain("reported 1 background task");
  expect(text(app)).not.toContain("27 background tasks");
  await app.press(`${button}:cancel`);

  failRefresh = true;
  await app.press(button);
  await app.waitUntil(() => app.enabled(`${button}:confirm`));
  expect(text(app)).toContain("Any background tasks on this runner will stop.");
  expect(text(app)).not.toContain("reported 1 background task");
  expect(text(app)).not.toContain("99 background tasks");
  expect(f.posts().filter(p => p.path.endsWith("/update"))).toEqual([]);
});

for (const mode of ["current, open", "current, closed", "replacement"] as const) {
  test(`runner update count refresh applies a held 401 only to its originating session (${mode})`, async () => {
    const f = world();
    const mine = f.addRunner("Build box", "personal", "alice");
    const other = f.addRunner("Bob’s box", "personal", "bob");
    for (const [runner, running_tasks] of [[mine, 19], [other, 2]] as const) {
      const release = { ...fixtureRelease("managed", "self_update"), running_tasks };
      f.state.runnerRelease.set(runner.id, release);
    }
    let armed = false;
    let held = false;
    const route = `GET ${BASE}/v1/*`;
    const base = f.network[route]!;
    f.network[route] = req => {
      if (armed && !held && new URL(req.url).pathname === "/v1/runners" &&
          header(req, "authorization") === `Bearer ${TOKENS.alice}`) {
        held = true;
        return { status: 401, delay: 3_000, body: { error: { code: "unauthorized" } } };
      }
      return base(req);
    };

    const app = await openWith(f, null, true);
    await signInToRunners(app, "alice");
    const button = `id:runner-update:${mine.id}`;
    await app.waitFor(button);
    armed = true;
    await app.press(button);
    await app.waitUntil(() => held);
    expect(app.enabled(`${button}:confirm`)).toBe(false);
    if (mode !== "current, open") await app.press(`${button}:cancel`);

    if (mode === "replacement") {
      await app.press("id:settings-close");
      await app.press("id:account-menu");
      await app.press("id:disconnect");
      await app.waitFor("id:connect");
      await signInToRunners(app, "bob");
      const replacement = `id:runner-update:${other.id}`;
      await app.press(replacement);
      await app.waitUntil(() => app.enabled(`${replacement}:confirm`));
      await app.clock!.runFor(3_100);
      expect(app.shows("id:connect")).toBe(false);
      expect(app.enabled(`${replacement}:confirm`)).toBe(true);
      expect(text(app)).toContain("reported 2 background tasks");
      expect(text(app)).not.toContain("reported 19 background tasks");
    } else {
      await app.clock!.runFor(3_100);
      await app.waitFor("id:connect");
      expect(app.shows(`${button}:confirm`)).toBe(false);
      expect(text(app)).not.toContain("Any background tasks on this runner will stop.");
    }
    expect(f.posts().filter(p => p.path.endsWith("/update"))).toEqual([]);
  });
}

test("managed runner updates require confirmation, report denial and accepted progress, and retry only on another confirmation", async () => {
  const f = world();
  const mine = f.addRunner("Build box", "personal", "alice");
  const release = fixtureRelease("managed", "self_update");
  f.state.runnerRelease.set(mine.id, release);
  const app = await openWith(f, null, true);
  await signInToRunners(app, "alice");
  const id = `id:runner-update:${mine.id}`;
  const posts = () => f.posts().filter((p) => p.path.endsWith("/update"));
  await app.waitFor(id);
  expect(text(app)).toContain("v0.4.0 · Connected");
  expect(posts()).toEqual([]);
  await app.press(id);
  expect(text(app)).toContain("Build box downloads 0.5.0 from GitHub, verifies the signature itself and restarts.");
  await app.press(`${id}:cancel`);
  expect(posts()).toEqual([]);

  f.state.rejectRunnerUpdate.add(mine.id);
  await app.press(id);
  await app.press(`${id}:confirm`);
  await app.waitFor(`id:runner-update-error:${mine.id}`);
  expect(text(app)).toContain("Build box: You no longer have permission");
  expect(text(app)).not.toContain("Update to 0.5.0 requested");
  expect(posts()).toHaveLength(1);

  f.state.rejectRunnerUpdate.delete(mine.id);
  await app.press(id);
  await app.press(`${id}:confirm`);
  await app.waitFor("text:Update to 0.5.0 requested");
  expect(posts()).toHaveLength(2);
  expect(posts().at(-1)).toMatchObject({ user: "alice", path: `/v1/runners/${mine.id}/update`, body: { version: "0.5.0" } });
  f.state.runnerRelease.set(mine.id, fixtureRelease("managed", "self_update", {
    last_result: { target: "0.5.0", state: "failed", code: "verify_failed", at: Date.now() },
  }));
  await app.clock!.runFor(5100);
  await app.waitFor(`id:runner-update-failed:${mine.id}`);
  expect(text(app)).toContain("Build box: The runner could not verify the release. Last reported version: v0.4.0.");
  expect(text(app)).toContain("Try Again…");
  expect(posts()).toHaveLength(2);

  await app.press(id);
  await app.press(`${id}:confirm`);
  await app.waitFor("text:Update to 0.5.0 requested");
  const completed = fixtureRelease("managed", "none", {
    available: false, last_result: { target: "0.5.0", state: "updated", code: null, at: Date.now() },
  });
  completed.presence.version = "0.5.0";
  f.state.runnerRelease.set(mine.id, completed);
  await app.clock!.runFor(5100);
  await app.waitFor("text:v0.5.0 · Connected");
  expect(app.shows(id)).toBe(false);
  expect(posts()).toHaveLength(3);
});

test("an accepted update waits for the held pre-acceptance poll before polling again", async () => {
  const f = world();
  const mine = f.addRunner("Build box", "personal", "alice");
  const other = f.addRunner("Already updating", "personal", "alice");
  f.state.runnerRelease.set(mine.id, fixtureRelease("managed", "self_update"));
  f.state.runnerRelease.set(other.id, fixtureRelease("managed", "self_update", {
    pending: { target: "0.5.0", requested_at: Date.now() },
  }));
  const app = await openWith(f, null, true);
  await signInToRunners(app, "alice");
  const id = `id:runner-update:${mine.id}`;
  const pending = `id:runner-update-result:${mine.id} >> text:Update to 0.5.0 requested`;
  await app.waitFor(`id:runner-update-result:${other.id} >> text:Update to 0.5.0 requested`);

  // The existing pending row causes a production roster poll. Its old answer
  // knows neither row as pending: the unrelated update has already finished.
  f.state.runnerRelease.set(other.id, fixtureRelease("managed", "none", { available: false }));
  const held = f.answerLate("/v1/runners", TOKENS.alice!, 8000);
  await app.clock!.runFor(5100);
  expect(held.arrived()).toBe(1);
  f.answerLate("/v1/runners", TOKENS.alice!, 0);
  // Don't mutate the release object captured by the held reply.
  f.state.runnerRelease.set(mine.id, fixtureRelease("managed", "self_update"));
  await app.press(id);
  await app.press(`${id}:confirm`);
  await app.waitFor(pending);

  const completed = fixtureRelease("managed", "none", { available: false });
  completed.presence.version = "0.5.0";
  f.state.runnerRelease.set(mine.id, completed);
  const authoritative = f.answerLate("/v1/runners", TOKENS.alice!, 6300);

  await app.clock!.runFor(5600); // A tick passes with the old GET still held.
  expect(authoritative.arrived()).toBe(0);
  expect(app.shows(pending)).toBe(true);
  expect(app.shows(id)).toBe(false);

  await app.clock!.runFor(2800); // The old answer is released, but is stale.
  expect(authoritative.arrived()).toBe(0);
  expect(app.shows(pending)).toBe(true);
  expect(app.shows(id)).toBe(false);

  await app.clock!.runFor(6900); // A fresh poll starts; its next tick must not overlap.
  expect(authoritative.arrived()).toBe(1);
  expect(app.shows(pending)).toBe(true);
  await app.clock!.runFor(1700);
  await app.waitFor("text:v0.5.0 · Connected");
  expect(app.shows(pending)).toBe(false);
  expect(app.shows(id)).toBe(false);
  await app.clock!.runFor(6000);
  expect(authoritative.arrived()).toBe(1);
  expect(f.posts().filter((p) => p.path.endsWith("/update"))).toEqual([
    { user: "alice", method: "POST", path: `/v1/runners/${mine.id}/update`, body: { version: "0.5.0" } },
  ]);
});

test("a delayed update acknowledgement cannot stamp the next account's runner roster", async () => {
  const f = world();
  const shared = f.addRunner("Shared build box", "organization", "alice");
  const path = `/v1/runners/${shared.id}/update`;
  f.state.runnerRelease.set(shared.id, fixtureRelease("managed", "self_update"));
  const held = f.answerLate(path, TOKENS.alice!, 3000);
  const app = await openWith(f, null, true);
  await signInToRunners(app, "alice");
  const id = `id:runner-update:${shared.id}`;
  await app.press(id);
  await app.press(`${id}:confirm`);
  await app.waitFor(`${id}:busy`);
  expect(held.arrived()).toBe(1);

  await app.press("id:settings-close");
  await app.press("id:account-menu");
  await app.press("id:disconnect");
  await app.waitFor("id:connect");
  // Bob can still see the same registered ID but the server isn't reporting
  // a pending update anymore.
  f.state.runnerRelease.set(shared.id, fixtureRelease("managed", "self_update"));
  await signInToRunners(app, "bob");
  await app.waitFor("text:Shared build box");
  await app.clock!.runFor(3100);
  expect(app.shows("text:Update to 0.5.0 requested")).toBe(false);
  expect(app.shows(id)).toBe(false);
  expect(f.posts().filter((p) => p.path === path).map((p) => p.user)).toEqual(["alice"]);
});

test("an update offer changed while confirming never requests a different target", async () => {
  const f = world();
  const mine = f.addRunner("Build box", "personal", "alice");
  f.state.runnerRelease.set(mine.id, fixtureRelease("managed", "self_update"));
  const app = await openWith(f, null);
  await signInToRunners(app, "alice");
  const id = `id:runner-update:${mine.id}`;
  await app.press(id);
  await app.waitFor(`${id}:warning`);
  f.state.runnerRelease.set(mine.id, fixtureRelease("managed", "self_update", { latest: "0.6.1" }));
  await app.press(`${id}:confirm`);
  await app.waitFor(`id:runner-update-error:${mine.id}`);
  expect(text(app)).toContain("This runner is no longer eligible for that update. Nothing was requested.");
  expect(f.posts().filter((p) => p.path.endsWith("/update"))).toEqual([]);
  await app.press(id);
  expect(text(app)).toContain("Build box downloads 0.6.1 from GitHub");
});

test("a held keyboard update keeps its scoped busy panel and restores focus to retry or result", async () => {
  const f = world();
  const mine = f.addRunner("Build box", "personal", "alice");
  const path = `/v1/runners/${mine.id}/update`;
  const updates = () => f.posts().filter((p) => p.path === path);
  f.state.runnerRelease.set(mine.id, fixtureRelease("managed", "self_update"));
  f.state.rejectRunnerUpdate.add(mine.id);
  f.answerLate(path, TOKENS.alice!, 1400);
  const app = await openWith(f, null, true);
  await signInToRunners(app, "alice");
  const id = `id:runner-update:${mine.id}`;
  const start = async () => {
    await app.waitFor(`${id}:panel`);
    await app.keyboard.press("tab"); // Cancel → Confirm
    await app.keyboard.press("enter");
    await app.waitFor(`${id}:busy >> text:Requesting…`);
  };
  await app.press(id);
  await start();
  expect(app.shows(`${id}:confirm`)).toBe(false);
  expect(app.enabled(`${id}:cancel`)).toBe(false);
  await app.keyboard.press("escape");
  await app.keyboard.press("enter");
  await app.keyboard.press("space");
  expect(app.shows("id:runners-settings")).toBe(true);
  expect(app.shows(`${id}:busy`)).toBe(true);
  expect(updates()).toHaveLength(1);
  await app.clock!.runFor(1500);
  await app.waitFor(`id:runner-update-error:${mine.id}`);
  expect(app.shows(`${id}:panel`)).toBe(false);
  expect(updates()).toHaveLength(1);

  f.state.rejectRunnerUpdate.delete(mine.id);
  await app.keyboard.press("enter"); // Focus returned to the retry trigger.
  await start();
  expect(updates()).toHaveLength(2);
  await app.clock!.runFor(1500);
  await app.waitFor(`id:runner-update-result:${mine.id} >> text:Update to 0.5.0 requested`);
  expect(app.shows(`${id}:panel`)).toBe(false);
  expect(app.shows(id)).toBe(false);
  await app.keyboard.press("tab"); // Result summary → Shell commands.
  await app.press(`id:runner-menu:${mine.id}`); // Rotate token… lives in the row's menu.
  await app.press(`id:rotate-runner:${mine.id}`);
  await app.waitFor(`id:rotate-runner:${mine.id}:panel`);
  expect(updates()).toHaveLength(2);
});

test("an idle confirmation closes without a POST and hands keyboard focus to status when its runner goes offline", async () => {
  const f = world();
  const mine = f.addRunner("Build box", "personal", "alice");
  const other = f.addRunner("Already updating", "personal", "alice");
  const release = fixtureRelease("managed", "self_update");
  f.state.runnerRelease.set(mine.id, release);
  // An unrelated accepted update drives the page's read-only roster refresh.
  f.state.runnerRelease.set(other.id, fixtureRelease("managed", "self_update", {
    pending: { target: "0.5.0", requested_at: Date.now() },
  }));
  const app = await openWith(f, null, true);
  await signInToRunners(app, "alice");
  const id = `id:runner-update:${mine.id}`;
  await app.press(id);
  await app.waitFor(`${id}:panel`);
  await app.keyboard.press("tab"); // Cancel → Confirm, but don't submit.
  release.presence.online = false;
  await app.clock!.runFor(5100);
  await app.waitFor(`id:runner-update-result:${mine.id} >> text:Connect this runner to request an update.`);
  expect(app.shows(`${id}:panel`)).toBe(false);
  expect(app.shows(id)).toBe(false);
  await app.keyboard.press("enter"); // The focused status cannot submit.
  await app.keyboard.press("tab"); // Status → this runner's Shell commands.
  await app.press(`id:runner-menu:${mine.id}`); // Rotate token… lives in the row's menu.
  await app.press(`id:rotate-runner:${mine.id}`);
  await app.waitFor(`id:rotate-runner:${mine.id}:panel`);
  expect(f.posts().filter((p) => p.path.endsWith("/update"))).toEqual([]);
});

test("Docker guidance only exposes official version-matched pinned images; embedded, unsupported and non-admin rows can't update", async () => {
  const f = world();
  const embedded = f.addRunner("Laptop", "personal", "bob");
  const old = f.addRunner("Old", "personal", "bob");
  const docker = f.addRunner("Container", "personal", "bob");
  const wrong = f.addRunner("Bad image", "personal", "bob");
  const org = f.addRunner("Shared", "organization", "alice");
  const offline = f.addRunner("Offline", "personal", "bob");
  const manual = f.addRunner("Manual binary", "personal", "bob");
  const image = `ghcr.io/wnzn/metro-runner:v0.5.0@sha256:${"a".repeat(64)}`;
  f.state.runnerRelease.set(embedded.id, fixtureRelease("desktop", "with_app"));
  f.state.runnerRelease.set(docker.id, fixtureRelease("container", "container", { container_image: image }));
  f.state.runnerRelease.set(wrong.id, fixtureRelease("container", "container", { container_image: image.replace("v0.5.0", "v0.4.0") }));
  f.state.runnerRelease.set(org.id, fixtureRelease("managed", "self_update"));
  f.state.runnerRelease.set(manual.id, fixtureRelease("unmanaged", "install_script"));
  const disconnected = fixtureRelease("managed", "self_update");
  disconnected.presence.online = false;
  f.state.runnerRelease.set(offline.id, disconnected);
  const app = await openWith(f, null);
  await signInToRunners(app, "bob");
  await app.waitFor(`id:runner-update-docker:${docker.id}:toggle`);
  expect(text(app)).toContain("Version unknown until it connects");
  expect(text(app)).toContain("Updates with Metro.");
  expect(text(app)).toContain("An org admin can update it.");
  expect(text(app)).toContain("Connect this runner to request an update.");
  expect(app.shows(`id:runner-update-release:${manual.id}`)).toBe(true);
  for (const r of [docker, wrong, embedded, old, org, offline, manual]) expect(app.shows(`id:runner-update:${r.id}`)).toBe(false);
  await app.press(`id:runner-update-docker:${docker.id}:toggle`);
  expect(text(app)).toContain("recreate the runner container with that image. Keep its existing configuration and volume mounts.");
  await app.press(`id:runner-copy-image:${docker.id}`);
  expect(app.clipboard()).toBe(image);
  await app.press(`id:runner-update-docker:${wrong.id}:toggle`);
  expect(app.shows(`id:runner-copy-image:${wrong.id}`)).toBe(false);
  expect(text(app)).toContain("The server did not provide a valid pinned Metro runner image.");
  expect(f.posts().filter((p) => p.path.endsWith("/update"))).toEqual([]);
});

test("a runner that didn't start says why under its badge", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  const why = "Metro couldn't open its local tools folder C:\\Users\\me\\AppData\\Local\\Metro\\local-tools: Access is denied.";
  const t = bridgeWithRunner(f, mine.id, "This PC", { state: "failed", detail: why });
  const app = await openWith(f, t);
  await signInToRunners(app, "alice");
  await app.waitFor("id:installed-runner-detail");
  expect(installedRunnerBadge(parseInstalledRunner({ requested: true, available: true, state: "failed", tools: [] })!).label).toBe("Failed");
  expect(text(app)).toContain("Access is denied.");
});

// ---------------------------------------------------------------- folders held by the server

test("with a server that holds folders, Change Folder…, Use Default and the path come from the server; the launcher only shows the default folder", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  f.addSpace("target", "Target", "alice");
  const fake = folderFake(f as any, "target", { runnerId: mine.id, folder: { custom: true, path: "/home/me/work" } });
  f.network = { ...fake.net, ...f.network };
  const t = bridgeWithRunner(f, mine.id, mine.name);
  const app = await openWith(f, t);
  await signInToRunners(app, "alice");
  await app.waitFor("id:installed-runner-path:target");
  expect(app.texts()).toContain("/home/me/work");
  expect(app.texts()).toContain("Copy Path");
  expect(app.texts()).toContain("Chosen folder");
  // The chosen path came from the server: the launcher wasn't asked about this Space.
  expect(t.log.filter((l) => l.path === "/v1/local-tools/runner/spaces/target/folder")).toEqual([]);

  await app.press("id:installed-runner-folder-change:target");
  await app.waitFor("id:installed-runner-folder-dialog:target-entry:projects");
  expect(app.value("id:installed-runner-folder-dialog:target-input")).toBe("/home/me");
  await app.clear("id:installed-runner-folder-dialog:target-input");
  await app.type("id:installed-runner-folder-dialog:target-input", "/home/me/notes");
  await app.press("id:installed-runner-folder-dialog:target-choose");
  await app.waitFor("id:installed-runner-folder-dialog:target", { state: "gone" });
  expect(fake.calls("POST", "/folder").map((l) => l.body)).toEqual([{ folder: "/home/me/notes", assignment_revision: "5" }]);
  await app.waitUntil(() => app.texts().includes("/home/me/notes"));

  await app.press("id:installed-runner-folder-default:target");
  expect(app.texts().join(" ")).toContain("Changing the folder moves no files. Jobs running now fail, and live background tasks end.");
  await app.press("id:installed-runner-folder-default:target:confirm");
  await app.waitUntil(() => !app.texts().includes("/home/me/notes"));
  expect(fake.calls("POST", "/folder/clear").map((l) => l.body)).toEqual([{ assignment_revision: "6" }]);
  expect(app.shows("id:installed-runner-folder-default:target")).toBe(false);

  // Only Show Folder asks the launcher, and only for the default folder.
  await app.press("id:installed-runner-folder:target");
  await app.waitUntil(() => app.texts().includes(`${ROOT}/target`));
  expect(t.log.filter((l) => l.path === "/v1/local-tools/runner/spaces/target/folder").map((l) => l.method)).toEqual(["POST"]);
  expect(t.log.some((l) => ["PUT", "DELETE"].includes(l.method) && l.path.includes("/folder"))).toBe(false);
});

test("the built-in runner's dialog uses the code if folder support changes before Choose", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  f.addSpace("target", "Target", "alice");
  const fake = folderFake(f as any, "target", { runnerId: mine.id });
  f.network = { ...fake.net, ...f.network };
  const t = bridgeWithRunner(f, mine.id, mine.name);
  const app = await openWith(f, t);
  await signInToRunners(app, "alice");
  await app.waitFor("id:installed-runner-folder-change:target");
  await app.press("id:installed-runner-folder-change:target");
  await app.waitFor("id:installed-runner-folder-dialog:target-entry:notes");
  await app.clear("id:installed-runner-folder-dialog:target-input");
  await app.type("id:installed-runner-folder-dialog:target-input", "/home/me/notes");
  fake.st.support = "unsupported";
  await app.press("id:installed-runner-folder-dialog:target-choose");
  await app.waitFor("id:installed-runner-folder-dialog:target-refusal");
  expect(app.texts()).toContain("Update this runner to choose a folder.");
  expect(fake.st.folder).toEqual({ custom: false });
  expect(t.log.some((l) => l.method === "PUT")).toBe(false);
});

test("an update-required runner disables the built-in runner's folder buttons", async () => {
  const f = world();
  const mine = f.addRunner("This PC", "personal", "alice");
  f.addSpace("target", "Target", "alice");
  const fake = folderFake(f as any, "target", { runnerId: mine.id, support: "unsupported", folder: { custom: true, path: "/home/me/work" } });
  f.network = { ...fake.net, ...f.network };
  const t = bridgeWithRunner(f, mine.id, mine.name);
  const app = await openWith(f, t);
  await signInToRunners(app, "alice");
  await app.waitFor("id:installed-runner-folder-problem:target");
  expect(app.texts()).toContain("Update this runner to choose a folder.");
  expect(app.enabled("id:installed-runner-folder-change:target")).toBe(false);
  expect(app.enabled("id:installed-runner-folder-default:target")).toBe(false);
});

test("folders the launcher couldn't hand to the server show once, as a warning; a clean import shows nothing", async () => {
  for (const leftover of [true, false]) {
    const f = world();
    const mine = f.addRunner("This PC", "personal", "alice");
    f.addSpace("target", "Target", "alice");
    f.addSpace("other", "Other Space", "alice");
    const fake = folderFake(f as any, "target", { runnerId: mine.id });
    f.network = { ...fake.net, ...f.network };
    const t = bridgeWithRunner(f, mine.id, mine.name);
    if (leftover) t.folders.set("other", "/home/me/old");
    const app = await openWith(f, t);
    await signInToRunners(app, "alice");
    await app.waitFor("id:installed-runner-folder-change:target");
    if (leftover) {
      await app.waitFor("id:installed-runner-leftover-folders");
      expect(app.texts().join(" ")).toContain("Other Space");
      expect(app.texts().join(" ")).not.toContain("/home/me/old");
      // The launcher refuses to clear it now, so the section offers no Use Default for it.
      expect(app.shows("id:installed-runner-stale-default:other")).toBe(false);
    } else {
      expect(app.shows("id:installed-runner-leftover-folders")).toBe(false);
    }
  }
});
