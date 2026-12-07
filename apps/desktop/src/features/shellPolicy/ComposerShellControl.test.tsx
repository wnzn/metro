import { expect, open, test } from "nsh/test";
import { BASE, header, TOKENS, world } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";
import type { ShellMode, ShellModeChoice } from "../../api/shell";
import { pagesFixture, TEAM } from "../pages/test/fixtureServer";

const CHIP = "id:composer-command-policy";
const modeLabel = (label: string) => `label:/^Agent commands: ${label}/`;
const runnerPath = "/v1/spaces/acme/runner";
const modePath = "/v1/spaces/acme/shell-mode";
const wildcard = (method: string) => `${method} ${BASE}/v1/*`;

function fixture(kind: "dedicated" | "personal" | "organization" = "dedicated", f = world()) {
  f.addRoom("acme", { id: "delegated", name: "Delegated", parent_room_id: "lobby" });
  f.addRoom("side", { id: "work", name: "Workshop" });
  const anchor = f.post("acme/lobby", { kind: "message", actor: "bob", text: "Parent message" });
  let oldServer = false, detached = false, canChange = true, heldWrite = false, heldRoom = false;
  let delayNextRead = 0;
  let revision = 1;
  let override: ShellMode | null = kind === "personal" ? "allow" : null;
  let defaultMode: ShellMode = "approve";
  let fail: number | null = null;
  const writes: { mode: ShellModeChoice; room_id: string; policy_revision: string }[] = [];
  let reads = 0;
  const isAlice = (req: Parameters<typeof header>[0]) => header(req, "authorization") === `Bearer ${TOKENS.alice}`;
  if (kind !== "dedicated") {
    f.state.spaces.get("acme")!.runnerToken = null;
    f.state.attached.set("acme", f.addRunner("Build box", kind, "alice").id);
  }
  function shell(manager: boolean) {
    const mode = override ?? defaultMode;
    const downgraded = kind === "personal" && mode === "allow";
    return {
      shell_mode: mode, effective_mode: downgraded ? "approve" : mode, approver: "members",
      source: kind === "dedicated" ? "dedicated" : override ? "space_override" : "runner_default",
      runner_name: kind === "dedicated" ? "Dedicated Space runner" : "Build box",
      downgraded_reason: downgraded ? "built_in_multiple_spaces" : null,
      ...(oldServer ? {} : {
        policy_revision: `fence/${revision}`, can_change: manager && canChange, has_override: kind !== "dedicated" && !!override,
        runner_default_mode: kind === "dedicated" ? null : defaultMode,
        changer: { kind: kind === "organization" ? "org_admins" : kind === "dedicated" ? "space_owner" : "runner_owner",
          name: kind === "organization" ? null : "Alice" },
      }),
    };
  }
  const registeredPolicy = () => ({
    runner_id: f.state.attached.get("acme"), runner_name: "Build box", visibility: kind, built_in: kind === "personal",
    default: { shell_mode: defaultMode, approver: "owner" },
    spaces: [{ space_id: "acme", space_name: "Acme", shell_mode: override, approver: "members",
      effective_mode: shell(true).effective_mode, effective_approver: "members", downgraded_reason: shell(true).downgraded_reason }],
  });
  const settingRunnerPath = () => `/v1/runners/${f.state.attached.get("acme")}`;
  const get = f.network[wildcard("GET")]!, put = f.network[wildcard("PUT")]!, post = f.network[wildcard("POST")]!;
  f.network[wildcard("GET")] = req => {
    const path = new URL(req.url).pathname;
    if (path === "/v1/dms") return { status: 200, body: { dms: [
      { id: "dm-one", unread: 0, peer: { id: "bob", display_name: "Bob", avatar_version: null } },
    ] } };
    if (path === "/v1/dms/dm-one/events") return { status: 200, body: { events: [], reactions: [] } };
    if (path === "/v1/runners" && kind === "organization") {
      const answer = get(req) as { status: number; body: { runners: Record<string, unknown>[] } };
      return { ...answer, body: { runners: answer.body.runners.map(r => ({ ...r, can_manage: isAlice(req) })) } };
    }
    if (path === `${settingRunnerPath()}/shell-policy`) return { status: 200, body: registeredPolicy() };
    const answer = get(req) as { status: number; body: Record<string, unknown> };
    if (heldRoom && path === "/v1/spaces/acme/rooms/lobby/events") return { ...answer, delay: 2000 };
    if (path !== runnerPath || answer.status !== 200) return answer;
    reads++;
    const delay = delayNextRead;
    delayNextRead = 0;
    return { ...answer, body: { ...answer.body,
      runner: detached ? null : answer.body.runner,
      shell: detached ? null : shell(isAlice(req)),
    }, ...(delay ? { delay } : {}) };
  };
  f.network[wildcard("PUT")] = req => {
    const path = new URL(req.url).pathname;
    if (path === "/v1/spaces/acme/shell-policy") {
      if (fail) return { status: fail, body: { error: "Policy change refused" } };
      const body = JSON.parse(req.body ?? "{}");
      override = body.shell_mode;
      revision++;
      return { status: 200, body: { shell: { ...shell(true), policy_revision: undefined } }, ...(heldWrite ? { delay: 2000 } : {}) };
    }
    if (path === `${settingRunnerPath()}/shell-policy` || path === `${settingRunnerPath()}/spaces/acme/shell-policy`) {
      const body = JSON.parse(req.body ?? "{}");
      if (path.endsWith("/spaces/acme/shell-policy")) override = body.shell_mode;
      else defaultMode = body.shell_mode;
      revision++;
      return { status: 200, body: registeredPolicy(), ...(heldWrite ? { delay: 2000 } : {}) };
    }
    if (path !== modePath) return put(req);
    const body = JSON.parse(req.body ?? "{}") as (typeof writes)[number];
    writes.push(body);
    if (detached) return { status: 409, body: { shell: null } };
    if (!canChange || !isAlice(req)) return { status: 403, body: { error: "Only the manager can change this." } };
    if (fail) return { status: fail, body: { error: "Policy change refused" } };
    if (body.policy_revision !== `fence/${revision}`) return {
      status: 409, body: { code: "stale_shell_policy", shell: shell(true) },
    };
    override = body.mode === "inherit" ? null : body.mode;
    revision++;
    return { status: 200, body: { shell: shell(true) }, ...(heldWrite ? { delay: 2000 } : {}) };
  };
  f.network[wildcard("POST")] = req => {
    if (new URL(req.url).pathname !== `/v1/spaces/acme/rooms/lobby/events/${anchor.id}/thread`) return post(req);
    const room = { id: "reply-room", name: "Reply thread", parent_room_id: "lobby", anchor_event_id: anchor.id };
    f.addRoom("acme", room);
    return { status: 201, body: room };
  };
  return {
    f, anchor, writes, reads: () => reads,
    legacy: () => { oldServer = true; }, detach: () => { detached = true; },
    unassign: () => {
      f.state.spaces.get("acme")!.runnerToken = null;
      f.state.attached.delete("acme");
      detached = true;
    },
    restrict: () => { canChange = false; },
    fail: (status: number) => { fail = status; }, holdWrite: () => { heldWrite = true; },
    holdRoom: () => { heldRoom = true; },
    holdNextRead: (ms: number) => { delayNextRead = ms; },
    outsideChange: (mode: ShellMode, room?: string) => {
      override = mode;
      revision++;
      if (room) f.post(`acme/${room}`, { kind: "shell_mode_changed", actor: "system", text: JSON.stringify({ to: mode }) });
    },
  };
}

async function signIn({ f }: ReturnType<typeof fixture>, user = "alice", width = 1280) {
  const app = await open("../../../App.tsx", { modules: launched(), network: f.network as any,
    platform: "linux", width, height: 840, clock: {} });
  await connect(app, user);
  return app;
}

async function connect(app: Awaited<ReturnType<typeof open>>, user: string) {
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS[user]!);
  await app.press("id:connect");
  await app.waitFor("id:nav-chat");
}

test("a verified Space room saves only the mode and reviewed revision, preserving the draft and approver", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(modeLabel("Ask Every Time"));
  await app.type("id:composer", "Don't send this");
  await app.press(CHIP);
  await app.waitFor("text:Waiting approvals stay until someone decides them.");
  await app.waitFor("text:/Approver: Any Space member/");
  await app.press(`${CHIP}:off`);
  await app.waitFor(modeLabel("Deny All"));
  expect(f.writes).toEqual([{ mode: "off", room_id: "lobby", policy_revision: "fence/1" }]);
  expect(app.value("id:composer")).toBe("Don't send this");
  await app.press(CHIP);
  await app.waitFor("text:/Approver: Any Space member/");
  await app.press(`${CHIP}:footer`);
  await app.waitFor("id:space-settings-tab:runner");
  await app.waitFor("id:space-shell-effective");
});

test("no control in Chat or DMs, without a runner, or before room verification", async () => {
  const f = fixture();
  f.holdRoom();
  const app = await signIn(f);
  await app.waitFor("id:composer");
  expect(app.shows(CHIP)).toBe(false);
  await app.waitFor("id:dm:dm-one");
  await app.press("id:dm:dm-one");
  await app.waitFor("id:dm-composer");
  expect(app.shows(CHIP)).toBe(false);
  await app.press("id:space:side");
  await app.waitFor("id:composer");
  expect(app.shows(CHIP)).toBe(false);
  expect(app.requests().filter(r => r.url === `${BASE}/v1/spaces/side/runner`)).toHaveLength(0);
  await app.press("id:space:acme");
  await app.waitFor("id:composer");
  expect(app.shows(CHIP)).toBe(false);
  await app.waitFor("text:Parent message");
  await app.waitFor(CHIP);
});

test("on an old server the Space runner is visible but the policy chip is not", async () => {
  const f = fixture();
  f.legacy();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor("text:Parent message");
  await app.waitUntil(() => f.reads() > 0);
  await app.wait(100);
  expect(app.shows(CHIP)).toBe(false);
});

test("leaving a verified Space for Pages or a personal Chat thread hides the control", async () => {
  const pages = pagesFixture();
  const f = fixture("dedicated", { ...pages.f, network: pages.network });
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(CHIP);
  await app.press("id:nav-pages");
  await app.press(`id:open-page:${TEAM}`);
  await app.waitFor("id:page-renderer");
  expect(app.shows(CHIP)).toBe(false);
  await app.press("id:nav-chat");
  await app.press("id:new-chat-thread");
  await app.type("id:new-chat-thread-title", "Personal conversation");
  await app.press("id:create-chat-thread");
  await app.waitFor("id:chat-thread-actions");
  expect(app.shows(CHIP)).toBe(false);
});

test("a read-only member can see who changes the mode but cannot pick an option", async () => {
  const f = fixture("personal");
  const app = await signIn(f, "bob");
  await app.press("id:space:acme");
  await app.waitFor(CHIP);
  await app.press(CHIP);
  await app.waitFor("text:Only Alice, the runner's owner, can change this.");
  await app.waitFor("text:Approver: Any Space member");
  expect(app.shows(`${CHIP}:footer`)).toBe(false);
  for (const option of ["inherit", "allow", "approve", "classify", "off"]) expect(app.enabled(`${CHIP}:${option}`)).toBe(false);
  expect(f.writes).toEqual([]);
});

test("built-in runner shows its effective mode and why; clearing the override keeps the approver", async () => {
  const f = fixture("personal");
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(`${CHIP}:downgraded`);
  await app.waitFor(modeLabel("Ask Every Time"));
  await app.press(CHIP);
  await app.waitFor("text:/A built-in runner allows commands only/");
  await app.waitFor("text:Use Runner Default (Ask Every Time)");
  await app.press(`${CHIP}:inherit`);
  await app.waitFor(`${CHIP}:downgraded`, { state: "gone" });
  await app.press(CHIP);
  expect(app.shows(`${CHIP}:inherit`)).toBe(false);
  await app.waitFor("text:/Approver: Any Space member/");
  await app.press(`${CHIP}:allow`);
  await app.waitFor(`${CHIP}:downgraded`);
  await app.waitFor(modeLabel("Ask Every Time"));
  expect(f.writes).toEqual([
    { mode: "inherit", room_id: "lobby", policy_revision: "fence/1" },
    { mode: "allow", room_id: "lobby", policy_revision: "fence/2" },
  ]);
});

test("organization runner managers cannot choose Decisions checks", async () => {
  const f = fixture("organization");
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(CHIP);
  await app.press(CHIP);
  await app.waitFor("text:Organization runners can't use Decisions checks.");
  expect(app.enabled(`${CHIP}:classify`)).toBe(false);
  expect(app.enabled(`${CHIP}:off`)).toBe(true);
  expect(f.writes).toEqual([]);
});

test("an agent-created thread and a narrow reply pane each send their own room id", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.press("id:room:delegated");
  await app.waitFor(CHIP);
  await app.press(CHIP);
  await app.press(`${CHIP}:off`);
  await app.waitFor(modeLabel("Deny All"));
  await app.press("id:room:lobby");
  await app.press(`id:reply:${f.anchor.id}`);
  await app.waitFor(`id:thread-aside >> ${CHIP}`);
  await app.setViewport(440, 840);
  await app.waitFor(`id:thread-dialog >> ${CHIP}`);
  await app.press(CHIP);
  await app.waitFor(`${CHIP}:allow`);
  await app.keyboard.press("escape");
  await app.waitFor(`${CHIP}:allow`, { state: "gone" });
  expect(app.shows("id:thread-dialog")).toBe(true);
  await app.press(CHIP);
  await app.waitFor(`${CHIP}:allow`);
  await app.keyboard.press("down");
  await app.keyboard.press("down");
  await app.keyboard.press("return");
  await app.waitUntil(() => f.writes.length === 2);
  expect(f.writes[0]).toEqual({ mode: "off", room_id: "delegated", policy_revision: "fence/1" });
  expect(f.writes[1]).toEqual({ mode: "approve", room_id: "reply-room", policy_revision: "fence/2" });
  await app.waitFor(modeLabel("Ask Every Time"));
});

test("a previously marked option still uses the reviewed revision, and a 409 never retries it", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(CHIP);
  await app.press(CHIP);
  await app.waitUntil(() => app.enabled(`${CHIP}:approve`));
  const reads = f.reads();
  f.outsideChange("classify");
  await app.press(`${CHIP}:approve`);
  await app.waitFor("text:The runner or its policy changed. Here's the current setting.");
  await app.waitFor(modeLabel("Decisions Checks"));
  expect(f.reads()).toBeGreaterThan(reads);
  expect(f.writes).toEqual([{ mode: "approve", room_id: "lobby", policy_revision: "fence/1" }]);
  await app.press(`${CHIP}:off`);
  await app.waitFor(modeLabel("Deny All"));
  expect(f.writes[1]).toEqual({ mode: "off", room_id: "lobby", policy_revision: "fence/2" });
});

for (const failure of [403, 404, 409, 500]) {
  test(`a refused save (${failure}) does not retry or show the unconfirmed choice`, async () => {
    const f = fixture();
    const app = await signIn(f);
    await app.press("id:space:acme");
    await app.waitFor(CHIP);
    await app.press(CHIP);
    if (failure === 403) f.restrict();
    else if (failure === 409) f.detach();
    else f.fail(failure);
    await app.press(`${CHIP}:off`);
    if (failure === 409 || failure === 404) {
      await app.waitFor("id:composer-command-policy-unavailable");
      expect(app.shows(CHIP)).toBe(false);
    } else {
      await app.waitFor(`${CHIP}:error`);
      await app.waitFor(modeLabel("Ask Every Time"));
      expect(app.enabled(`${CHIP}:off`)).toBe(failure !== 403);
    }
    expect(f.writes).toEqual([{ mode: "off", room_id: "lobby", policy_revision: "fence/1" }]);
  });
}

test("a delayed save reply does not overwrite the policy after navigating to another room and back", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(CHIP);
  await app.press(CHIP);
  f.holdWrite();
  await app.press(`${CHIP}:off`);
  await app.waitFor("label:Saving…");
  expect(app.enabled(`${CHIP}:allow`)).toBe(false);
  await app.press("id:room:delegated");
  f.outsideChange("classify");
  await app.press("id:room:lobby");
  await app.waitFor(modeLabel("Decisions Checks"));
  await app.wait(2100);
  expect(app.shows(modeLabel("Decisions Checks"))).toBe(true);
  expect(f.writes).toHaveLength(1);
});

test("a manager's late reply cannot replace the next account's read-only policy", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(CHIP);
  await app.press(CHIP);
  f.holdWrite();
  await app.press(`${CHIP}:off`);
  await app.waitFor("label:Saving…");
  await app.press("id:account-menu");
  await app.press("id:disconnect");
  await app.waitFor("id:connect");
  f.outsideChange("classify");
  await connect(app, "bob");
  await app.press("id:space:acme");
  await app.waitFor(modeLabel("Decisions Checks"));
  await app.wait(2100);
  await app.press(CHIP);
  await app.waitFor("text:Only the Space owner (Alice) can change this.");
  expect(app.shows(modeLabel("Decisions Checks"))).toBe(true);
  expect(app.enabled(`${CHIP}:allow`)).toBe(false);
  expect(f.writes).toHaveLength(1);
});

for (const kind of ["personal", "organization"] as const) {
  test(`the ${kind} runner's approver link goes to its editable policy in Settings → Runners`, async () => {
    const f = fixture(kind);
    const app = await signIn(f);
    await app.press("id:space:acme");
    await app.waitFor(CHIP);
    await app.press(CHIP);
    await app.waitFor("text:Approver: Any Space member · change in Settings → Runners");
    await app.press(`${CHIP}:footer`);
    await app.waitFor("id:runners-settings");
    const runner = f.f.state.attached.get("acme");
    await app.press(`id:runner-shell:${runner}:toggle`);
    await app.waitFor(`id:runner-shell-space-approver:${runner}:acme`);
    expect(app.enabled(`id:runner-shell-space-approver:${runner}:acme`)).toBe(true);
  });
}

test("opening the menu checks changes made elsewhere before accepting a choice", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(modeLabel("Ask Every Time"));
  f.outsideChange("classify");
  await app.press(CHIP);
  await app.waitFor(modeLabel("Decisions Checks"));
  await app.waitUntil(() => app.enabled(`${CHIP}:off`));
  await app.press(`${CHIP}:off`);
  await app.waitFor(modeLabel("Deny All"));
  expect(f.writes).toEqual([{ mode: "off", room_id: "lobby", policy_revision: "fence/2" }]);
});

test("closing Space Settings doesn't re-read the same assignment; opening the policy menu still checks", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(modeLabel("Ask Every Time"));
  await app.press("id:manage-space");
  await app.waitFor("id:space-settings-tab:runner");
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-shell-effective");
  const reads = f.reads();
  f.outsideChange("classify"); // Another client changed the policy without a marker in this room.
  await app.press("id:space-settings-close");
  await app.waitFor(CHIP);
  await app.wait(100);
  expect(f.reads()).toBe(reads);
  await app.press(CHIP);
  await app.waitFor(modeLabel("Decisions Checks"));
  expect(f.reads()).toBe(reads + 1);
});

async function openSpaceRunner(app: Awaited<ReturnType<typeof open>>) {
  await app.press("id:manage-space");
  await app.waitFor("id:space-settings-tab:runner");
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-shell-mode");
}

test("a confirmed dedicated policy save refreshes the chip when Space Settings closes", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(modeLabel("Ask Every Time"));
  await openSpaceRunner(app);
  const reads = f.reads();
  await app.press("id:space-shell-mode");
  await app.press("id:space-shell-mode:allow");
  await app.press("id:space-shell-save");
  await app.waitFor("id:space-shell-notice");
  expect(f.reads()).toBe(reads);
  await app.press("id:space-settings-close");
  await app.waitFor(modeLabel("Allow All"), { timeout: 1000 });
  expect(f.reads()).toBe(reads + 1);
});

test("a failed dedicated policy save doesn't invalidate the composer on close", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(modeLabel("Ask Every Time"));
  await openSpaceRunner(app);
  const first = f.reads();
  f.fail(500);
  await app.press("id:space-shell-mode");
  await app.press("id:space-shell-mode:allow");
  await app.press("id:space-shell-save");
  await app.waitFor("id:space-shell-error");
  await app.waitUntil(() => f.reads() > first); // Settings' own recovery read.
  const reads = f.reads();
  await app.press("id:space-settings-close");
  await app.waitFor(modeLabel("Ask Every Time"));
  await app.wait(100);
  expect(f.reads()).toBe(reads);
});

test("a dedicated save reply that outlives its Settings visit doesn't invalidate the composer", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(modeLabel("Ask Every Time"));
  await openSpaceRunner(app);
  const reads = f.reads();
  f.holdWrite();
  await app.press("id:space-shell-mode");
  await app.press("id:space-shell-mode:allow");
  await app.press("id:space-shell-save");
  await app.waitUntil(() => !app.enabled("id:space-shell-save"));
  await app.press("id:space-settings-close");
  await app.waitFor(modeLabel("Ask Every Time"));
  await app.wait(2100);
  expect(f.reads()).toBe(reads);
  await app.press(CHIP);
  await app.waitFor(modeLabel("Allow All"));
});

test("confirmed registered default and per-Space policy saves refresh the attached room", async () => {
  const f = fixture("organization");
  const app = await signIn(f);
  const runner = f.f.state.attached.get("acme");
  await app.press("id:space:acme");
  await app.waitFor(modeLabel("Ask Every Time"));
  async function save(modeId: string, saveId: string, option: ShellMode, label: string) {
    await app.press(CHIP);
    await app.waitFor(`${CHIP}:footer`);
    await app.press(`${CHIP}:footer`);
    await app.waitFor("id:runners-settings");
    await app.press(`id:runner-shell:${runner}:toggle`);
    await app.waitFor(modeId);
    const reads = f.reads();
    await app.press(modeId);
    await app.press(`${modeId}:${option}`);
    await app.press(saveId);
    await app.waitFor(`id:runner-shell-notice:${runner}`);
    expect(f.reads()).toBe(reads);
    await app.press("id:settings-close");
    await app.waitFor(modeLabel(label), { timeout: 1000 });
    expect(f.reads()).toBe(reads + 1);
  }
  await save(`id:runner-shell-mode:${runner}`, `id:runner-shell-save:${runner}`, "allow", "Allow All");
  await save(`id:runner-shell-space-mode:${runner}:acme`, `id:runner-shell-space-save:${runner}:acme`, "off", "Deny All");
});

for (const reopen of [false, true]) {
  test(`a registered save reply after ${reopen ? "reopening" : "closing"} Settings doesn't re-read the Space runner`, async () => {
    const f = fixture("organization");
    const app = await signIn(f);
    const runner = f.f.state.attached.get("acme");
    const mode = `id:runner-shell-mode:${runner}`;
    const save = `id:runner-shell-save:${runner}`;
    await app.press("id:space:acme");
    await app.waitFor(modeLabel("Ask Every Time"));
    // Count the composer read and a separate Space Settings assignment read.
    await app.press("id:manage-space");
    await app.waitFor("id:space-settings-tab:runner");
    await app.press("id:space-settings-tab:runner");
    await app.waitFor("id:space-shell-effective");
    await app.press("id:space-settings-close");
    const openRunners = async () => {
      await app.press("id:nav-settings");
      await app.press("id:nav-settings:runners");
      await app.waitFor("id:runners-settings");
    };
    await openRunners();
    await app.press(`id:runner-shell:${runner}:toggle`);
    await app.waitFor(mode);
    f.holdWrite();
    await app.press(mode);
    await app.press(`${mode}:allow`);
    await app.press(save);
    await app.waitUntil(() => !app.enabled(save));
    await app.press("id:settings-close");
    await app.waitFor(modeLabel("Ask Every Time"));
    expect(f.reads()).toBe(2);
    if (reopen) await openRunners(); // Don't open the shell disclosure; that would supersede the held request.
    await app.clock!.runFor(2100);
    if (reopen) await app.press("id:settings-close");
    await app.waitFor(CHIP);
    expect(f.reads()).toBe(2);
    expect(app.shows(modeLabel("Ask Every Time"))).toBe(true);
  });
}

test("a write interrupted by Space Settings cannot overwrite policy read after closing it", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(CHIP);
  await app.press(CHIP);
  f.holdWrite();
  await app.press(`${CHIP}:off`);
  await app.waitFor("label:Saving…");
  await app.press("id:manage-space");
  await app.waitFor("id:space-settings-close");
  f.outsideChange("classify");
  await app.press("id:space-settings-close");
  await app.waitFor(modeLabel("Decisions Checks"));
  await app.wait(2100);
  expect(app.shows(modeLabel("Decisions Checks"))).toBe(true);
  expect(f.writes).toHaveLength(1);
});

test("room activity replaces an older menu read and a delayed write acknowledgement", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(modeLabel("Ask Every Time"));
  const reads = f.reads();
  f.f.post("acme/lobby", { kind: "message", actor: "bob", text: "Ordinary room message" });
  await app.waitFor("text:Ordinary room message");
  expect(f.reads()).toBe(reads);
  f.holdNextRead(4500);
  await app.press(CHIP);
  await app.waitUntil(() => f.reads() > reads);
  expect(app.enabled(`${CHIP}:off`)).toBe(false);
  f.outsideChange("classify", "lobby");
  await app.waitFor(modeLabel("Decisions Checks"), { timeout: 3500 });
  await app.wait(4500);
  expect(app.shows(modeLabel("Decisions Checks"))).toBe(true);

  f.holdWrite(); // Ack reports Deny all, but an external write supersedes it.
  await app.press(`${CHIP}:off`);
  await app.waitFor("label:Saving…");
  const savingReads = f.reads();
  f.outsideChange("approve", "lobby");
  await app.waitUntil(() => f.reads() > savingReads, { timeout: 1900 });
  await app.waitFor(modeLabel("Ask Every Time"));
  expect(app.shows(modeLabel("Deny All"))).toBe(false);
  expect(f.writes).toEqual([{ mode: "off", room_id: "lobby", policy_revision: "fence/2" }]);
});

test("foreground polls see cross-room changes and attachment loss; no policy reads in the background", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(modeLabel("Ask Every Time"));
  f.outsideChange("classify", "delegated");
  await app.clock!.runFor(30_000);
  await app.waitFor(modeLabel("Decisions Checks"));
  await app.setLifecycle("background");
  const reads = f.reads();
  f.unassign();
  await app.clock!.runFor(35_000);
  expect(f.reads()).toBe(reads);
  await app.setLifecycle("active");
  await app.waitFor(CHIP, { state: "gone" });
  expect(f.reads()).toBeGreaterThan(reads);
});

test("an attachment change in the Space list refreshes the chip before its periodic read", async () => {
  const f = fixture();
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor(modeLabel("Ask Every Time"));
  f.unassign();
  await app.clock!.runFor(12_000);
  await app.waitFor(CHIP, { state: "gone", timeout: 1000 });
});
