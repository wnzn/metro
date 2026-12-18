// Space settings against the shared fake server plus this lane's Space
// routes (./test/fixtures.ts). Real NSH engine, real store and views, no
// network; fake tokens only.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, TOKENS } from "../../../test/fakeServer";
import { spaceWorld } from "./test/fixtures";
import { launched } from "../../../test/launched";

type W = ReturnType<typeof spaceWorld>;

async function signIn(w: W, user: "alice" | "bob" | "carol" = "alice", manual = false): Promise<App> {
  const app = await open("./test/Harness.tsx", { modules: launched(), network: w.network as any, platform: "linux", width: 1280, height: 900, ...(manual ? { clock: {} } : {}) });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS[user]!);
  await app.press("id:connect");
  await app.waitFor("id:h-space-settings");
  return app;
}

async function openSettingsFor(app: App, space = "acme") {
  await app.waitFor(`id:space:${space}`);
  await app.press(`id:space:${space}`);
  await app.waitFor("id:room-title");
  await app.press("id:h-space-settings");
  await app.waitFor("id:space-settings");
}

const calls = (w: W, method: string, path: string) => w.s.log.filter((r) => r.method === method && r.path === path);

test("Space runner status displays the assigned legacy or reported host", async () => {
  for (const platform of [null, { os: "linux", os_version: "Ubuntu 24.04.1 LTS", arch: "x86_64", shell: "/bin/sh", sandbox: "docker" }]) {
    const w = spaceWorld();
    const runner = { kind: "dedicated", visibility: "dedicated", name: "Laptop", platform };
    w.network = {
      [`GET ${BASE}/v1/spaces/acme/runner`]: () => ({ status: 200, body: { runner } }),
      ...w.network,
    };
    const app = await signIn(w);
    await openSettingsFor(app);
    await app.press("id:space-settings-tab:runner");
    await app.waitFor(platform
      ? "text:Laptop · Linux · Ubuntu 24.04.1 LTS · x86_64 · /bin/sh · runs in a container"
      : "text:Laptop · OS not reported (the runner is older than Metro 0.7.4).");
  }
});

for (const defaults of ["legacy", "empty", "current"] as const) {
  test(`new agents use the server's tool defaults (${defaults})`, async () => {
    const w = spaceWorld();
    w.s.toolCatalog = ["workspace.list", "workspace.read", "workspace.write", "workspace.shell", "workspace.tasks", "threads", "pages_list", "page_read", "page_propose", "web_search", "web_fetch", "skill.read", "space_search"];
    const current = ["workspace.list", "workspace.read", "workspace.write", "workspace.shell", "threads", "web_search", "web_fetch", "skill.read", "space_search"];
    w.s.defaultTools = defaults === "legacy" ? undefined : defaults === "empty" ? [] : current;
    const app = await signIn(w);
    await openSettingsFor(app);
    await app.press("id:space-settings-tab:agents");
    await app.waitFor("id:agent:ag-1");
    await app.press("id:add-agent");
    await app.type("id:agent-name", "Fixture assistant");
    await app.type("id:agent-description", "Checks tool defaults.");
    expect(app.shows("id:agent-tools:workspace >> text:Write Files")).toBe(true);
    expect(app.shows("id:agent-tools:workspace >> text:Run Shell Commands")).toBe(true);
    expect(app.shows("id:agent-tools:workspace >> text:Background Tasks")).toBe(true);
    expect(app.shows("id:agent-tools:workspace >> text:Read Skills")).toBe(true);
    expect(app.shows("id:agent-tools:search >> text:Search This Space")).toBe(true);
    if (defaults === "empty") {
      await app.press("id:agent-tool:page_read");
      await app.press("id:agent-tool:web_search");
      await app.press("id:agent-tool:workspace.write");
      await app.press("id:agent-tool:workspace.shell");
    }
    await app.press("id:agent-save");
    await app.waitUntil(() => !app.shows("id:agent-editor"));
    expect(calls(w, "POST", "/v1/spaces/acme/agents")[0]!.body.tools).toEqual(
      defaults === "legacy" ? ["workspace.list", "workspace.read", "threads", "web_search", "web_fetch", "skill.read", "space_search"] :
        defaults === "empty" ? ["page_read", "web_search", "workspace.write", "workspace.shell"] : current,
    );
    if (defaults === "current") {
      await app.press("id:edit-agent:ag-1");
      await app.clear("id:agent-description");
      await app.type("id:agent-description", "Existing agent keeps its tools.");
      await app.press("id:agent-save");
      await app.waitFor("id:agent-editor", { state: "gone" });
      expect(calls(w, "PATCH", "/v1/spaces/acme/agents/ag-1")[0]!.body).toEqual({ description: "Existing agent keeps its tools." });
    }
  });
}

test("Tools uses server-supported groups and saves explicit Web and Pages permission changes only", async () => {
  const w = spaceWorld();
  w.s.toolCatalog = ["workspace.list", "threads", "web_fetch", "pages_list", "page_propose"];
  const a = w.agent("acme", { name: "Reader", handle: "reader", tools: ["threads", "page_propose"] });
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:agents");
  await app.waitFor(`id:agent:${a.id}`);
  await app.press(`id:agent-tools-toggle:${a.id}:toggle`);
  await app.waitFor(`id:agent:${a.id} >> text:Propose Page Changes`);
  await app.press(`id:edit-agent:${a.id}`);
  await app.waitFor("id:agent-tool:web_fetch");
  expect(app.shows("id:agent-tools:web >> text:Read Web Pages")).toBe(true);
  expect(app.shows("id:agent-tools:workspace >> text:List Files")).toBe(true);
  expect(app.shows("id:agent-tool:web_search")).toBe(false);
  expect(app.shows("id:agent-tool:page_read")).toBe(false);
  expect(app.texts().join(" ")).toContain("Members can see exact queries in run activity");
  expect(app.texts().join(" ")).toContain("nothing changes until the starter applies it with edit rights");
  await app.press("id:agent-tool:web_fetch");
  await app.press("id:agent-tool:page_propose");
  await app.press("id:agent-tool:pages_list");
  await app.press("id:agent-save");
  await app.waitFor("id:agent-editor", { state: "gone" });
  const route = `/v1/spaces/acme/agents/${a.id}`;
  expect(calls(w, "PATCH", route).map((p) => p.body)).toEqual([{ tools: ["threads", "web_fetch", "pages_list"] }]);
  await app.waitFor(`id:agent:${a.id}`);
  await app.press(`id:agent-tools-toggle:${a.id}:toggle`);
  await app.waitFor(`id:agent:${a.id} >> text:List Pages`);
  await app.press(`id:edit-agent:${a.id}`);
  await app.press("id:agent-tool:web_fetch");
  await app.press("id:agent-tool:pages_list");
  await app.press("id:agent-save");
  await app.waitFor("id:agent-editor", { state: "gone" });
  expect(calls(w, "PATCH", route).at(-1)?.body).toEqual({ tools: ["threads"] });
});

test("the owner edits the Space's name and description; the new name shows everywhere", async () => {
  const w = spaceWorld();
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.waitFor("id:space-name");
  expect(app.shows("id:space-settings-tab:members")).toBe(true);
  expect(app.value("id:space-description")).toContain("Where Acme ships.");
  // Nothing changed yet: Save is disabled.
  expect(app.enabled("id:space-general-save")).toBe(false);
  await app.clear("id:space-name");
  await app.type("id:space-name", "Acme HQ");
  await app.clear("id:space-description");
  await app.type("id:space-description", "Ship it.");
  await app.press("id:space-general-save");
  await app.waitFor("id:space-settings-notice");
  const patch = calls(w, "PATCH", "/v1/spaces/acme");
  expect(patch.length).toBe(1);
  expect(patch[0]!.body).toEqual({ name: "Acme HQ", description: "Ship it." });
  expect(w.f.state.spaces.get("acme")!.name).toBe("Acme HQ");
  await app.waitUntil(() => app.texts().some((t) => t === "Acme HQ"));
});

test("the owner chooses a Space icon and sets and clears the room icon from its header", async () => {
  const w = spaceWorld();
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:space-icon");
  await app.type("id:space-icon-search", "star");
  await app.keyboard.press("return");
  await app.press("id:space-general-save");
  await app.waitFor("id:space-settings-notice");
  expect(calls(w, "PATCH", "/v1/spaces/acme").at(-1)?.body).toEqual({ icon: "⭐" });
  await app.press("id:space-settings-close");
  await app.waitFor("id:space:acme >> text:⭐");

  const roomId = w.f.state.rooms.get("acme")![0].id;
  const route = `/v1/spaces/acme/rooms/${roomId}`;
  await app.press("id:room-header-actions");
  await app.press(`id:room-header-icon:${roomId}`);
  await app.press("id:sidebar-icon-picker");
  await app.type("id:sidebar-icon-picker-search", "target");
  await app.keyboard.press("return");
  await app.press("id:sidebar-icon-confirm");
  await app.waitFor("id:room-header >> text:🎯");
  expect(calls(w, "PATCH", route).map(r => r.body)).toEqual([{ icon: "🎯" }]);

  await app.press("id:room-header-actions");
  await app.press(`id:room-header-icon:${roomId}`);
  await app.press("id:sidebar-icon-picker");
  await app.press("id:sidebar-icon-picker-pick:none");
  await app.press("id:sidebar-icon-confirm");
  await app.waitFor("id:room-header >> text:🎯", { state: "gone" });
  expect(calls(w, "PATCH", route).map(r => r.body)).toEqual([{ icon: "🎯" }, { icon: null }]);
});

test("deleting needs the exact name typed, says what goes, and forgets the Space", async () => {
  const w = spaceWorld();
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:delete-space");
  await app.waitFor("id:delete-space-confirm-panel");
  const words = app.texts().join(" ");
  expect(words).toContain("rooms");
  expect(words).toContain("library files");
  expect(words).toContain("scheduled prompts");
  expect(words).toContain("Space Pages, including page history and drafts");
  expect(words).toContain("detaches its runner");
  expect(words).toContain("You can't recover this Space from Trash.");
  expect(app.enabled("id:delete-confirm")).toBe(false);
  await app.type("id:delete-space-name", "acme");
  expect(app.enabled("id:delete-confirm")).toBe(false);
  expect(calls(w, "DELETE", "/v1/spaces/acme")).toEqual([]);
  await app.clear("id:delete-space-name");
  await app.type("id:delete-space-name", "Acme");
  await app.press("id:delete-confirm");
  await app.waitUntil(() => !app.shows("id:space-settings"));
  const del = calls(w, "DELETE", "/v1/spaces/acme");
  expect(del.length).toBe(1);
  expect(del[0]!.body).toEqual({ confirm_name: "Acme" });
  await app.waitUntil(() => !app.shows("id:space:acme"));
});

test("the Space row opens the existing typed-name confirmation directly", async () => {
  const w = spaceWorld();
  const app = await signIn(w);
  await app.press("id:space-menu:acme");
  await app.press("id:space-delete:acme");
  await app.waitFor("id:delete-space-confirm-panel");
  expect(app.enabled("id:delete-confirm")).toBe(false);
  expect(calls(w, "DELETE", "/v1/spaces/acme")).toEqual([]);
});

test("a member reads General and the agents, can't edit them, and can leave", async () => {
  const w = spaceWorld();
  const app = await signIn(w, "bob");
  await openSettingsFor(app);
  await app.waitFor("id:space-name-readonly");
  expect(app.shows("id:space-name")).toBe(false);
  expect(app.shows("id:delete-space")).toBe(false);
  // Members can see the roster and test the runner, without management.
  await app.press("id:space-settings-tab:members");
  await app.waitFor("id:space-members");
  await app.waitFor("id:member:alice >> text:Owner");
  await app.waitFor("id:member:bob >> text:Member");
  expect(app.shows("id:add-member")).toBe(false);
  expect(app.shows("id:member-menu:bob")).toBe(false);
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-runner-status >> text:Dedicated Token");
  expect(app.shows("id:space-runner-advanced:toggle")).toBe(false);
  await app.press("id:test-runner");
  await app.waitFor("text:/^Requested\\. The listing appears in # lobby/");
  expect(w.f.posts().at(-1)).toMatchObject({ path: "/v1/spaces/acme/rooms/lobby/demo" });

  await app.press("id:space-settings-tab:agents");
  await app.waitFor("id:agent-list");
  const def = w.s.agents.get("acme")![0]!;
  await app.waitFor(`id:agent:${def.id}`);
  expect(app.shows(`id:agent-default:${def.id}`)).toBe(true);
  expect(app.shows("id:add-agent")).toBe(false);
  expect(app.shows(`id:edit-agent:${def.id}`)).toBe(false);

  await app.press("id:space-settings-tab:general");
  await app.press("id:leave-space");
  await app.press("id:leave-confirm");
  await app.waitUntil(() => !app.shows("id:space-settings"));
  expect(calls(w, "POST", "/v1/spaces/acme/leave").length).toBe(1);
  await app.waitUntil(() => !app.shows("id:space:acme"));
});

test("legacy room shortcut opens Members and preserves the room draft; owner adds and removes by ID", async () => {
  const w = spaceWorld();
  const app = await signIn(w);
  await app.press("id:space:acme");
  await app.waitFor("id:manage-space");
  await app.type("id:composer", "Unsent room draft");
  await app.press("id:manage-space");
  await app.waitFor("id:space-members");
  await app.waitFor("id:member:alice >> text:Owner");
  expect(app.shows("id:member-menu:alice")).toBe(false);
  await app.type("id:add-member-id", "carol");
  await app.press("id:add-member");
  await app.waitFor("id:member:carol");
  expect(w.f.posts().filter((p) => p.path === "/v1/spaces/acme/members").map((p) => p.body)).toEqual([{ user_id: "carol" }]);
  await app.press("id:member-menu:carol");
  await app.press("id:remove-member:carol");
  await app.waitFor("id:remove-member:carol:confirm");
  await app.press("id:space-settings-close");
  await app.waitFor("id:space-settings-dialog", { state: "gone" });
  await app.press("id:manage-space");
  await app.waitFor("id:member-menu:carol");
  expect(app.shows("id:remove-member:carol:confirm")).toBe(false);
  await app.press("id:member-menu:carol");
  await app.press("id:remove-member:carol");
  await app.press("id:remove-member:carol:cancel");
  expect(w.f.state.spaces.get("acme")!.members.has("carol")).toBe(true);
  await app.press("id:member-menu:carol");
  await app.press("id:remove-member:carol");
  await app.press("id:remove-member:carol:confirm");
  await app.waitFor("id:member:carol", { state: "gone" });
  expect(w.f.state.spaces.get("acme")!.members.has("carol")).toBe(false);
  await app.press("id:space-settings-close");
  await app.waitFor("id:space-settings-dialog", { state: "gone" });
  expect(app.value("id:composer")).toBe("Unsent room draft");
  expect(app.texts()).toContain("# lobby");
});

async function openMembers(app: App) {
  await app.press("id:space:acme");
  await app.waitFor("id:manage-space");
  await app.press("id:manage-space");
  await app.waitFor("id:space-members");
  await app.waitFor("id:member:alice");
}
const added = (w: W) => w.f.posts().filter((p) => p.path === "/v1/spaces/acme/members").map((p) => p.body);

test("owner adds a person found by name; the notice shows the display name, not the ID", async () => {
  const w = spaceWorld();
  const app = await signIn(w);
  await openMembers(app);
  await app.type("id:directory-search", "car");
  await app.waitFor("id:directory-person:carol");
  await app.press("id:directory-person:carol");
  await app.waitFor("id:member:carol");
  expect(added(w)).toEqual([{ user_id: "carol" }]);
  expect(app.texts()).toContain("Added Carol.");
  expect(app.shows("id:add-member-unsigned")).toBe(false);
});

test("a typed ID the directory knows is added without confirmation, with its name", async () => {
  const w = spaceWorld();
  const app = await signIn(w);
  await openMembers(app);
  await app.type("id:add-member-id", "carol");
  await app.press("id:add-member");
  await app.waitFor("id:member:carol");
  expect(app.shows("id:add-member-unsigned")).toBe(false);
  expect(app.texts()).toContain("Added Carol.");
});

test("an ID that has never signed in is marked and added only after confirmation", async () => {
  const w = spaceWorld();
  const app = await signIn(w);
  await openMembers(app);
  await app.type("id:add-member-id", "zed");
  await app.press("id:add-member");
  await app.waitFor("id:add-member-unsigned");
  expect(app.texts()).toContain("Not Signed in Yet");
  expect(added(w)).toEqual([]);
  // Editing the ID discards the pending confirmation.
  await app.type("id:add-member-id", "x");
  await app.waitFor("id:add-member-unsigned", { state: "gone" });
  expect(added(w)).toEqual([]);
  await app.clear("id:add-member-id");
  await app.type("id:add-member-id", "zed");
  await app.press("id:add-member");
  await app.waitFor("id:add-member-unsigned");
  await app.press("id:add-member-cancel");
  await app.waitFor("id:add-member-unsigned", { state: "gone" });
  expect(added(w)).toEqual([]);
  await app.press("id:add-member");
  await app.waitFor("id:add-member-confirm");
  await app.press("id:add-member-confirm");
  await app.waitFor("id:member:zed");
  expect(added(w)).toEqual([{ user_id: "zed" }]);
  expect(app.texts()).toContain("Added zed.");
});

function pagedDirectory(w: W, pages: number, hit: boolean) {
  const respond = w.network[`GET ${BASE}/v1/*`]!;
  w.network[`GET ${BASE}/v1/*`] = (req) => {
    const u = new URL(req.url);
    if (u.pathname !== "/v1/directory" || u.searchParams.get("q") !== "al") return respond(req);
    const page = Number(u.searchParams.get("cursor") ?? 0);
    const users = [{ id: `al-${page}`, display_name: `Al ${page}`, avatar_version: null }];
    if (hit && page === 1) users.push({ id: "al", display_name: "Alma", avatar_version: null });
    return { status: 200, body: { users, ...(page + 1 < pages ? { next_cursor: String(page + 1) } : {}) } };
  };
}

test("an exact ID on the directory's second page is found and added without confirmation", async () => {
  const w = spaceWorld();
  pagedDirectory(w, 3, true);
  const app = await signIn(w);
  await openMembers(app);
  await app.type("id:add-member-id", "al");
  await app.press("id:add-member");
  await app.waitFor("id:member:al");
  expect(app.shows("id:add-member-unsigned")).toBe(false);
  expect(app.texts()).toContain("Added Alma.");
  expect(added(w)).toEqual([{ user_id: "al" }]);
});

test("an ID not found within the page bound asks, saying it couldn't confirm", async () => {
  const w = spaceWorld();
  pagedDirectory(w, 50, false);
  const app = await signIn(w);
  await openMembers(app);
  await app.type("id:add-member-id", "al");
  await app.press("id:add-member");
  await app.waitFor("id:add-member-unsigned");
  expect(app.texts()).toContain("Couldn't Confirm");
  expect(added(w)).toEqual([]);
});

test("when the directory can't be read nothing is added", async () => {
  const w = spaceWorld();
  const respond = w.network[`GET ${BASE}/v1/*`]!;
  w.network[`GET ${BASE}/v1/*`] = (req) => new URL(req.url).pathname === "/v1/directory" ? { status: 500, body: { error: "boom" } } : respond(req);
  const app = await signIn(w);
  await openMembers(app);
  await app.type("id:add-member-id", "zed");
  await app.press("id:add-member");
  await app.waitFor("id:manage-error");
  expect(app.shows("id:add-member-unsigned")).toBe(false);
  expect(added(w)).toEqual([]);
});

test("a Members page refreshes live and closes when the viewer loses access", async () => {
  const w = spaceWorld();
  const rosterPath = "/v1/spaces/acme/members";
  const get = `GET ${BASE}/v1/*`;
  const respond = w.network[get]!;
  let slow = false;
  w.network[get] = (req) => {
    const reply = respond(req);
    return slow && new URL(req.url).pathname === rosterPath ? { ...(reply as object), delay: 6_000 } : reply;
  };
  const rosterReads = () => w.f.state.log.filter((p) => p.method === "GET" && p.path === rosterPath).length;
  const app = await signIn(w, "bob", true);
  // Open Acme settings over the other Space, without changing rooms.
  await app.press("id:space:side");
  await app.waitFor("text:side lobby only");
  await app.press("id:space-menu:acme");
  await app.press("id:space-settings:acme");
  await app.waitFor("id:space-name-readonly");
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:test-runner");
  expect(app.enabled("id:test-runner")).toBe(false);
  expect(app.texts().join(" ")).toContain("Open a room of this Space first");
  await app.press("id:space-settings-tab:members");
  await app.waitFor("id:member:alice");
  const before = rosterReads();
  w.f.state.spaces.get("acme")!.members.add("carol");
  slow = true;
  await app.clock!.runFor(10_000);
  expect(rosterReads()).toBe(before + 1); // A slow read is not starved by the next tick.
  await app.clock!.runFor(1_000);
  await app.waitFor("id:member:carol");
  slow = false;
  w.f.state.spaces.get("acme")!.members.delete("bob");
  await app.clock!.runFor(5_000);
  await app.waitFor("id:space-settings-dialog", { state: "gone" });
  await app.waitFor("id:space:acme", { state: "gone" });
  expect(app.shows("text:side lobby only")).toBe(true);
});

for (const mode of ["closed", "superseded", "replacement account"] as const) {
  test(`a held hosted Members 401 is handled after ${mode}`, async () => {
    const w = spaceWorld();
    w.f.addSpace("bob-only", "Bob only", "bob");
    const get = `GET ${BASE}/v1/*`;
    const respond = w.network[get]!;
    let armed = false;
    let parked = false;
    w.network[get] = (req) => {
      if (armed && !parked && new URL(req.url).pathname === "/v1/spaces/acme/members") {
        parked = true;
        return { status: 401, body: {}, delay: 3_000 };
      }
      return respond(req);
    };
    const app = await signIn(w, "alice", true);
    await openSettingsFor(app);
    armed = true;
    await app.press("id:space-settings-tab:members");
    await app.waitUntil(() => parked);
    if (mode === "superseded") {
      await app.press("id:space-settings-tab:general");
      await app.press("id:space-settings-tab:members");
      await app.waitFor("id:member:bob");
    } else {
      await app.press("id:space-settings-close");
    }

    if (mode === "replacement account") {
      await app.press("id:account-menu");
      await app.press("id:disconnect");
      await app.waitFor("id:connect");
      await app.type("id:access-token", TOKENS.bob!);
      await app.press("id:connect");
      await app.waitFor("id:space:bob-only");
    }
    await app.clock!.runFor(3_100);
    if (mode === "replacement account") {
      expect(app.shows("id:space:bob-only")).toBe(true);
      expect(app.shows("id:connect")).toBe(false);
    } else {
      await app.waitFor("id:connect");
      expect(app.shows("id:space:acme")).toBe(false);
    }
  });
}

test("attach and confirmed detach affect only the Space being configured", async () => {
  const w = spaceWorld();
  w.f.addSpace("empty", "Empty", "alice");
  w.f.addSpace("other", "Other", "alice");
  const r = w.f.addRunner("Shared", "organization", "bob");
  const foreign = w.f.addRunner("Bob’s private runner", "personal", "bob");
  w.f.state.attached.set("other", r.id);
  const app = await signIn(w);
  await openSettingsFor(app, "empty");
  await app.press("id:space-settings-tab:runner");
  await app.waitFor(`id:space-runner-attach:${r.id}`);
  expect(app.shows(`id:space-runner-attach:${foreign.id}`)).toBe(false);
  expect(w.f.posts()).toEqual([]);
  await app.press(`id:space-runner-attach:${r.id}`);
  await app.waitFor("id:space-runner-status >> text:Attached · Shared");
  expect(w.f.posts().filter((p) => p.path.includes("/runner"))).toEqual([
    { user: "alice", method: "POST", path: "/v1/spaces/empty/runner/attach-if-empty", body: { runner_id: r.id } },
  ]);
  await app.press("id:space-runner-detach");
  await app.press("id:space-runner-detach:cancel");
  expect(w.f.state.attached.get("empty")).toBe(r.id);
  await app.press("id:space-runner-detach");
  await app.press("id:space-runner-detach:confirm");
  await app.waitFor("id:space-runner-status >> text:No Runner");
  expect(w.f.state.attached.has("empty")).toBe(false);
  expect(w.f.state.attached.get("other")).toBe(r.id);
});

test("an old server cannot offer or fall back to a replacing attach", async () => {
  const w = spaceWorld();
  w.f.addSpace("empty", "Empty", "alice");
  const r = w.f.addRunner("Runner", "personal", "alice");
  w.f.state.attachIfEmpty = false;
  const app = await signIn(w);
  await openSettingsFor(app, "empty");
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-runner-attach-unsupported");
  expect(app.shows(`id:space-runner-attach:${r.id}`)).toBe(false);
  await app.press("id:space-runner-advanced:toggle");
  expect(app.shows("id:issue-runner-token")).toBe(true);
  expect(app.shows("id:local-tools-card")).toBe(false);
  expect(w.f.posts()).toEqual([]);
});

test("a concurrent dedicated pairing is never replaced, and detach confirms the same runner", async () => {
  const w = spaceWorld();
  w.f.addSpace("empty", "Empty", "alice");
  const r = w.f.addRunner("First runner", "personal", "alice");
  const other = w.f.addRunner("Different runner", "organization", "alice");
  const app = await signIn(w);
  await openSettingsFor(app, "empty");
  await app.press("id:space-settings-tab:runner");
  await app.waitFor(`id:space-runner-attach:${r.id}`);
  w.f.state.beforeEmptyAttach = (sid) => { w.f.state.spaces.get(sid)!.runnerToken = "fixture-dedicated"; };
  await app.press(`id:space-runner-attach:${r.id}`);
  await app.waitFor("id:space-runner-status >> text:Dedicated Token");
  expect(app.shows("id:manage-error")).toBe(true);
  expect(w.f.state.attached.has("empty")).toBe(false);
  expect(w.f.state.spaces.get("empty")!.runnerToken).toBe("fixture-dedicated");
  expect(app.texts().join(" ")).not.toContain("fixture-dedicated");
  expect(app.shows(`id:space-runner-attach:${r.id}`)).toBe(false);
  w.f.state.beforeEmptyAttach = null;
  w.f.state.spaces.get("empty")!.runnerToken = null;
  w.f.state.attached.set("empty", r.id);
  await app.press("id:space-settings-tab:members");
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-runner-detach");
  await app.press("id:space-runner-detach");
  // This lands inside the fixture handling the destructive request, after
  // any reads the desktop could have made for its old confirmation.
  w.f.state.beforeGuardedDetach = (sid) => { w.f.state.attached.set(sid, other.id); };
  await app.press("id:space-runner-detach:confirm");
  await app.waitFor("id:space-runner-status >> text:Attached · Different runner");
  expect(app.shows("id:manage-error")).toBe(true);
  expect(app.texts().join(" ")).toContain("Nothing was removed. Review the current runner before confirming again.");
  expect(app.shows("id:space-runner-detach:confirm")).toBe(false);
  expect(w.f.state.attached.get("empty")).toBe(other.id);
  const attempts = () => w.f.posts().filter((p) => p.path.includes("/runner"));
  expect(attempts().map((p) => [p.method, p.path])).toEqual([
    ["POST", "/v1/spaces/empty/runner/attach-if-empty"],
    ["POST", "/v1/spaces/empty/runner/detach-if-current"],
  ]);
  const oldRevision = attempts().at(-1)!.body.assignment_revision;
  w.f.state.beforeGuardedDetach = null;
  await app.press("id:space-runner-detach");
  expect(app.texts().join(" ")).toContain("This Space stops sending jobs to Different runner.");
  await app.press("id:space-runner-detach:confirm");
  await app.waitFor("id:space-runner-status >> text:No Runner");
  expect(attempts()).toHaveLength(3);
  expect(attempts().at(-1)!.body.assignment_revision).not.toBe(oldRevision);
});

test("delayed attach and detach responses cannot overwrite newer actual assignments", async () => {
  const w = spaceWorld();
  w.f.addSpace("empty", "Empty", "alice");
  const first = w.f.addRunner("First runner", "personal", "alice");
  const second = w.f.addRunner("Second runner", "personal", "alice");
  const gate = (method: string, path: string) => {
    const key = `${method} ${BASE}/v1/*`;
    const respond = w.network[key]!;
    w.network[key] = (req) => {
      const reply = respond(req);
      return new URL(req.url).pathname === path ? { ...(reply as object), delay: 800 } : reply;
    };
  };
  gate("POST", "/v1/spaces/empty/runner/attach-if-empty");
  gate("POST", "/v1/spaces/empty/runner/detach-if-current");
  const app = await signIn(w, "alice", true);
  await openSettingsFor(app, "empty");
  await app.press("id:space-settings-tab:runner");
  await app.press(`id:space-runner-attach:${first.id}`);
  await app.waitUntil(() => w.f.state.attached.get("empty") === first.id);
  w.f.state.attached.set("empty", second.id);
  await app.clock!.runFor(800);
  await app.waitFor("id:space-runner-status >> text:Attached · Second runner");
  await app.waitFor("id:manage-error");
  expect(app.shows("id:manage-notice")).toBe(false);

  await app.press("id:space-runner-detach");
  await app.press("id:space-runner-detach:confirm");
  await app.waitUntil(() => !w.f.state.attached.has("empty"));
  w.f.state.attached.set("empty", first.id);
  await app.clock!.runFor(800);
  await app.waitFor("id:space-runner-status >> text:Attached · First runner");
  await app.waitFor("id:manage-error");
  expect(app.shows("id:manage-notice")).toBe(false);
  expect(app.shows("id:test-runner")).toBe(true);
});

test("revoke requires a fresh confirmation after a dedicated token rotates", async () => {
  const w = spaceWorld();
  const rotated = "fixture-rotated-dedicated";
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:runner");
  await app.press("id:space-runner-advanced:toggle");
  await app.press("id:revoke-runner-token");
  w.f.state.beforeGuardedDetach = (sid) => { w.f.state.spaces.get(sid)!.runnerToken = rotated; };
  await app.press("id:revoke-runner-token:confirm");
  await app.waitFor("id:manage-error");
  await app.waitFor("id:revoke-runner-token");
  expect(app.shows("id:revoke-runner-token:confirm")).toBe(false);
  expect(w.f.state.spaces.get("acme")!.runnerToken).toBe(rotated);
  expect(app.texts().some((t) => t.includes(rotated))).toBe(false);
  w.f.state.beforeGuardedDetach = null;
  await app.press("id:revoke-runner-token");
  await app.press("id:revoke-runner-token:confirm");
  await app.waitFor("id:space-runner-status >> text:No Runner");
  const writes = w.f.posts().filter((p) => p.path.includes("/runner"));
  expect(writes.map((p) => [p.method, p.path])).toEqual([
    ["POST", "/v1/spaces/acme/runner/detach-if-current"],
    ["POST", "/v1/spaces/acme/runner/detach-if-current"],
  ]);
  expect(writes[0]!.body.assignment_revision).not.toBe(writes[1]!.body.assignment_revision);
});

test("an old or inconsistent server never gets an unguarded detach", async () => {
  for (const legacy of [true, false]) {
    const w = spaceWorld();
    w.f.addSpace("paired", "Paired", "alice");
    const r = w.f.addRunner("Existing runner", "personal", "alice");
    w.f.state.attached.set("paired", r.id);
    w.f.state.guardedDetachSupported = !legacy;
    w.f.state.missingGuardedDetachRoute = !legacy;
    const app = await signIn(w);
    await openSettingsFor(app, "paired");
    await app.press("id:space-settings-tab:runner");
    await app.waitFor("id:space-runner-status >> text:Attached · Existing runner");
    if (legacy) {
      await app.waitFor("id:space-runner-removal-unavailable");
      expect(app.shows("id:space-runner-detach")).toBe(false);
      expect(w.f.posts()).toEqual([]);
    } else {
      await app.press("id:space-runner-detach");
      await app.press("id:space-runner-detach:confirm");
      await app.waitFor("id:manage-error");
      expect(app.texts().join(" ")).toContain("No unguarded removal was attempted.");
      expect(w.f.posts().map((p) => [p.method, p.path])).toEqual([["POST", "/v1/spaces/paired/runner/detach-if-current"]]);
    }
    expect(w.f.state.attached.get("paired")).toBe(r.id);
  }
});

test("a dedicated token starts masked and cannot be recovered by reopening Runner", async () => {
  const w = spaceWorld();
  w.f.addSpace("empty", "Empty", "alice");
  const app = await signIn(w);
  await openSettingsFor(app, "empty");
  await app.press("id:space-settings-tab:runner");
  expect(app.shows("id:issue-runner-token")).toBe(false);
  await app.press("id:space-runner-advanced:toggle");
  await app.press("id:issue-runner-token");
  await app.waitFor("id:token-reveal");
  const issued = w.f.state.spaces.get("empty")!.runnerToken!;
  expect(!!issued).toBe(true);
  await app.waitFor("id:setup-standalone-run");
  await app.press("id:runner-install-method:docker-compose");
  await app.waitFor("id:setup-compose");
  expect(app.shows("text:/The workspace is this Space's folder/")).toBe(true);
  expect(app.shows("text:/Space owners can attach it/")).toBe(false);
  expect(app.texts().some((t) => t.includes(issued))).toBe(false);
  await app.press("id:space-settings-tab:members");
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-runner-status >> text:Dedicated Token");
  expect(app.shows("id:token-reveal")).toBe(false);
  await app.press("id:space-runner-advanced:toggle");
  await app.waitFor("id:issue-runner-token");
  expect(app.shows("id:copy-runner-token")).toBe(false);
});

test("issue refuses both kinds of runner paired before the guarded request commits", async () => {
  for (const kind of ["registered", "dedicated"]) {
    const w = spaceWorld();
    w.f.addSpace("empty", "Empty", "alice");
    const r = w.f.addRunner("Racing runner", "personal", "alice");
    const dedicated = "fixture-concurrent-pair";
    const app = await signIn(w);
    await openSettingsFor(app, "empty");
    await app.press("id:space-settings-tab:runner");
    await app.press("id:space-runner-advanced:toggle");
    w.f.state.beforeGuardedTokenChange = (sid) => {
      if (kind === "registered") w.f.state.attached.set(sid, r.id);
      else w.f.state.spaces.get(sid)!.runnerToken = dedicated;
    };
    await app.press("id:issue-runner-token");
    await app.waitFor("id:manage-error");
    const status = kind === "registered" ? "Attached · Racing runner" : "Dedicated Token";
    await app.waitFor(`id:space-runner-status >> text:${status}`);
    expect(app.shows("id:token-reveal")).toBe(false);
    expect(w.f.state.attached.get("empty")).toBe(kind === "registered" ? r.id : undefined);
    expect(w.f.state.spaces.get("empty")!.runnerToken === (kind === "dedicated" ? dedicated : null)).toBe(true);
    expect(w.f.posts().map((p) => p.path)).toEqual(["/v1/spaces/empty/runner-token/issue-if-empty"]);
  }
});

test("a server without guarded token changes receives no dedicated token write", async () => {
  const w = spaceWorld();
  w.f.addSpace("empty", "Empty", "alice");
  w.f.state.guardedTokenChanges = false;
  const app = await signIn(w);
  for (const sid of ["empty", "acme"]) {
    await openSettingsFor(app, sid);
    await app.press("id:space-settings-tab:runner");
    await app.press("id:space-runner-advanced:toggle");
    await app.waitFor("id:space-runner-token-change-unavailable");
    expect(app.shows("id:issue-runner-token")).toBe(false);
    await app.press("id:space-settings-close");
  }
  expect(w.f.posts()).toEqual([]);
});

test("rotate refuses a dedicated revision revoked or rotated after the confirmation opened", async () => {
  for (const revoked of [true, false]) {
    const w = spaceWorld();
    const changed = revoked ? null : "fixture-concurrent-rotation";
    const app = await signIn(w);
    await openSettingsFor(app);
    await app.press("id:space-settings-tab:runner");
    await app.press("id:space-runner-advanced:toggle");
    await app.press("id:issue-runner-token");
    expect(w.f.posts()).toEqual([]); // The prompt itself is only a review.
    w.f.state.beforeGuardedTokenChange = (sid) => { w.f.state.spaces.get(sid)!.runnerToken = changed; };
    await app.press("id:issue-runner-token:confirm");
    await app.waitFor("id:manage-error");
    await app.waitFor(`id:space-runner-status >> text:${revoked ? "No Runner" : "Dedicated Token"}`);
    expect(app.shows("id:token-reveal")).toBe(false);
    expect(app.shows("id:issue-runner-token:confirm")).toBe(false);
    expect(w.f.state.spaces.get("acme")!.runnerToken === changed).toBe(true);
    expect(w.f.posts().map((p) => p.path)).toEqual(["/v1/spaces/acme/runner-token/rotate-if-current"]);
  }
});

test("a delayed or missing token receipt never reveals a superseded token or retries the write", async () => {
  for (const mode of ["changed", "lost", "scope left"]) {
    const w = spaceWorld();
    const key = `POST ${BASE}/v1/*`;
    const respond = w.network[key]!;
    const route = "/v1/spaces/acme/runner-token/rotate-if-current";
    w.network[key] = (req) => {
      const reply = respond(req);
      if (new URL(req.url).pathname !== route) return reply;
      return mode === "lost" ? { status: 200, body: {}, delay: 800 } : { ...(reply as object), delay: 800 };
    };
    const app = await signIn(w, "alice", true);
    await openSettingsFor(app);
    await app.press("id:space-settings-tab:runner");
    await app.press("id:space-runner-advanced:toggle");
    await app.press("id:issue-runner-token");
    await app.press("id:issue-runner-token:confirm");
    await app.waitUntil(() => w.f.posts().some((p) => p.path === route));
    const candidate = w.f.state.spaces.get("acme")!.runnerToken!;
    if (mode === "changed") w.f.state.spaces.get("acme")!.runnerToken = "fixture-newer-dedicated";
    if (mode === "scope left") await app.press("id:space-settings-tab:members");
    await app.clock!.runFor(800);
    if (mode === "scope left") {
      await app.press("id:space-settings-tab:runner");
      await app.waitFor("id:space-runner-status >> text:Dedicated Token");
    } else {
      await app.waitFor("id:manage-error");
      expect(app.texts().join(" ")).toContain(mode === "lost" ? "Check the current runner before deciding" : "No token was shown");
    }
    expect(app.shows("id:token-reveal")).toBe(false);
    expect(app.texts().some((t) => t.includes(candidate))).toBe(false);
    expect(JSON.stringify(app.storage()).includes(candidate)).toBe(false);
    expect(w.f.posts().map((p) => p.path)).toEqual([route]);
  }
});

test("the owner adds an agent with live handle checks, makes it the default and deletes the other", async () => {
  const w = spaceWorld();
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:agents");
  const def = w.s.agents.get("acme")![0]!;
  await app.waitFor(`id:agent:${def.id}`);
  await app.press("id:add-agent");
  await app.waitFor("id:agent-editor");

  // The handle follows the name until typed; reserved and taken handles are refused at once.
  await app.type("id:agent-name", "Code Reviewer");
  await app.waitUntil(() => app.texts().length > 0);
  await app.clear("id:agent-handle");
  await app.type("id:agent-handle", "agent");
  await app.waitFor("id:agent-handle-problem");
  expect(app.texts().join(" ")).toContain("reserved");
  await app.clear("id:agent-handle");
  await app.type("id:agent-handle", "Bad Handle");
  await app.waitFor("id:agent-handle-problem");
  await app.clear("id:agent-handle");
  await app.type("id:agent-handle", "reviewer");
  await app.waitUntil(() => !app.shows("id:agent-handle-problem"));

  // The description is required; the hint says the classifier uses it.
  expect(app.texts().join(" ")).toContain("The classifier uses this to choose the agent");
  expect(app.texts().join(" ")).toContain("Every member of this Space can read them");
  expect(app.enabled("id:agent-save")).toBe(false);
  await app.type("id:agent-description", "Reviews pull requests");
  await app.type("id:agent-instructions", "Be brief.");
  await app.press("id:agent-tool:check.run");
  await app.press("id:agent-color:#059669");
  await app.press("id:agent-save");
  await app.waitUntil(() => !app.shows("id:agent-editor"));
  const post = calls(w, "POST", "/v1/spaces/acme/agents");
  expect(post.length).toBe(1);
  expect(post[0]!.body).toEqual({
    name: "Code Reviewer",
    handle: "reviewer",
    description: "Reviews pull requests",
    instructions: "Be brief.",
    tools: ["workspace.list", "workspace.read", "threads"],
    color: "#059669",
  });
  const added = w.s.agents.get("acme")![1]!;
  await app.waitFor(`id:agent:${added.id}`);

  await app.press(`id:default-agent:${added.id}`);
  await app.waitFor(`id:agent-default:${added.id}`);
  expect(calls(w, "PATCH", `/v1/spaces/acme/agents/${added.id}`)[0]!.body).toEqual({ is_default: true });
  expect(app.shows(`id:agent-default:${def.id}`)).toBe(false);

  await app.press(`id:agent-menu:${def.id}`);
  await app.press(`id:delete-agent:${def.id}`);
  await app.press(`id:delete-agent-confirm:${def.id}`);
  await app.waitUntil(() => !app.shows(`id:agent:${def.id}`));
  expect(calls(w, "DELETE", `/v1/spaces/acme/agents/${def.id}`).length).toBe(1);
  // The last agent can't be deleted.
  await app.press(`id:agent-menu:${added.id}`);
  expect(app.enabled(`id:delete-agent:${added.id}`)).toBe(false);
});

test("editing an agent sends only what changed; a taken handle shows the server's reason", async () => {
  const w = spaceWorld();
  const other = w.agent("acme", { name: "Writer", handle: "writer", description: "Writes docs." });
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:agents");
  await app.waitFor(`id:edit-agent:${other.id}`);
  await app.press(`id:edit-agent:${other.id}`);
  await app.waitFor("id:agent-editor");
  // "bob" is a member's id: the server refuses it.
  await app.clear("id:agent-handle");
  await app.type("id:agent-handle", "bob");
  await app.press("id:agent-save");
  await app.waitFor("id:agent-error");
  expect(app.texts().join(" ")).toContain("already used");
  await app.clear("id:agent-handle");
  await app.type("id:agent-handle", "docs");
  await app.press("id:agent-save");
  await app.waitUntil(() => !app.shows("id:agent-editor"));
  const patches = calls(w, "PATCH", `/v1/spaces/acme/agents/${other.id}`);
  expect(patches[patches.length - 1]!.body).toEqual({ handle: "docs" });
});

test("your preferences: the classifier switch needs Decisions; routing and models are your own", async () => {
  const w = spaceWorld();
  const chat = w.f.addConnection("alice", "openai", "My OpenAI", "gpt-test");
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:preferences");
  await app.waitFor("id:classify-unaddressed");
  // No System One connection: off, disabled, with the way to add one.
  expect(app.enabled("id:classify-unaddressed")).toBe(false);
  expect(app.shows("id:classifier-missing")).toBe(true);
  expect(app.texts().join(" ")).toContain("Never other people's messages");

  await app.press("id:space-routing");
  await app.waitUntil(() => calls(w, "PUT", "/v1/spaces/acme/prefs").length === 1);
  expect(calls(w, "PUT", "/v1/spaces/acme/prefs")[0]!.body).toEqual({ classify_unaddressed: false, default_model: null, agent_models: {}, routing: false });
  expect(chat.id).toBeTruthy();
  await app.press("id:space-settings-close");
  await app.waitUntil(() => !app.shows("id:space-settings"));

  // With a usable classifier, turning it on is saved.
  w.s.classifier.add("alice");
  await app.press("id:h-space-settings");
  await app.waitFor("id:space-settings");
  await app.press("id:space-settings-tab:preferences");
  await app.waitFor("id:classify-unaddressed");
  await app.waitUntil(() => !app.shows("id:classifier-missing"));
  await app.press("id:classify-unaddressed");
  await app.waitUntil(() => calls(w, "PUT", "/v1/spaces/acme/prefs").length === 2);
  expect(calls(w, "PUT", "/v1/spaces/acme/prefs")[1]!.body.classify_unaddressed).toBe(true);
});

test("your default model in this Space is one of your own chat connections; No preference clears it", async () => {
  const w = spaceWorld();
  const chat = w.f.addConnection("alice", "openai", "My OpenAI", "gpt-test");
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:preferences");
  await app.waitFor("id:space-default-model");
  await app.press("id:space-default-model");
  await app.press(`id:space-default-model:${chat.id}\u0001gpt-test`);
  await app.waitUntil(() => calls(w, "PUT", "/v1/spaces/acme/prefs").length === 1);
  expect(calls(w, "PUT", "/v1/spaces/acme/prefs")[0]!.body.default_model).toEqual({ provider_connection_id: chat.id, model_id: "gpt-test" });
  // Per agent: the default agent gets its own choice.
  const def = w.s.agents.get("acme")![0]!;
  await app.waitFor(`id:agent-model:${def.id}`);
  await app.press(`id:agent-model:${def.id}`);
  await app.press(`id:agent-model:${def.id}:${chat.id}\u0001gpt-test`);
  await app.waitUntil(() => calls(w, "PUT", "/v1/spaces/acme/prefs").length === 2);
  expect(calls(w, "PUT", "/v1/spaces/acme/prefs")[1]!.body.agent_models).toEqual({ [def.id]: { provider_connection_id: chat.id, model_id: "gpt-test" } });
  await app.press("id:space-default-model");
  await app.press("id:space-default-model:none");
  await app.waitUntil(() => calls(w, "PUT", "/v1/spaces/acme/prefs").length === 3);
  expect(calls(w, "PUT", "/v1/spaces/acme/prefs")[2]!.body.default_model).toBe(null);
});

test("a model with thinking levels offers them under your Space and per-agent choices; Provider default drops the level", async () => {
  const w = spaceWorld();
  const chat = w.f.addConnection("alice", "openai", "My OpenAI", "gpt-test");
  chat.models.find((m) => m.model_id === "gpt-test")!.thinking = { efforts: ["low", "high"], wire: "reasoning_effort" };
  // The grouped list the server sends (`chat_providers`), with the levels each model offers.
  const base = w.network[`GET ${BASE}/v1/*`]!;
  w.network[`GET ${BASE}/v1/*`] = (req: any) => {
    const res = base(req) as any;
    if (!new URL(req.url).pathname.endsWith("/models/available") || res?.status !== 200) return res;
    const chat_providers = [
      {
        provider_id: "openai",
        provider_name: "OpenAI",
        connections: [
          { connection_id: chat.id, name: chat.name, owned: true, owner_id: "alice", models: [{ id: "gpt-test", display_name: "gpt-test", reasoning_efforts: ["low", "high"], available: true }] },
        ],
      },
    ];
    return { ...res, body: { ...res.body, chat_providers } };
  };
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:preferences");
  await app.waitFor("id:space-default-model");
  expect(app.shows("id:space-default-thinking")).toBe(false); // nothing chosen yet
  await app.press("id:space-default-model");
  await app.press(`id:space-default-model:${chat.id}\u0001gpt-test`);
  await app.waitFor("id:space-default-thinking");
  await app.press("id:space-default-thinking:high");
  await app.waitUntil(() => calls(w, "PUT", "/v1/spaces/acme/prefs").length === 2);
  expect(calls(w, "PUT", "/v1/spaces/acme/prefs")[1]!.body.default_model).toEqual({ provider_connection_id: chat.id, model_id: "gpt-test", reasoning_effort: "high" });
  await app.press("id:space-default-thinking:");
  await app.waitUntil(() => calls(w, "PUT", "/v1/spaces/acme/prefs").length === 3);
  expect(calls(w, "PUT", "/v1/spaces/acme/prefs")[2]!.body.default_model).toEqual({ provider_connection_id: chat.id, model_id: "gpt-test" });
  // Per agent, the same row.
  const def = w.s.agents.get("acme")![0]!;
  await app.press(`id:agent-model:${def.id}`);
  await app.press(`id:agent-model:${def.id}:${chat.id}\u0001gpt-test`);
  await app.waitFor(`id:agent-thinking:${def.id}`);
  await app.press(`id:agent-thinking:${def.id}:low`);
  await app.waitUntil(() => calls(w, "PUT", "/v1/spaces/acme/prefs").length === 5);
  expect(calls(w, "PUT", "/v1/spaces/acme/prefs")[4]!.body.agent_models).toEqual({ [def.id]: { provider_connection_id: chat.id, model_id: "gpt-test", reasoning_effort: "low" } });
});

test("an agent's picture comes from the file picker, checked by its bytes, and follows Save for both existing and new agents", async () => {
  const w = spaceWorld();
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:agents");
  const def = w.s.agents.get("acme")![0]!;
  await app.waitFor(`id:edit-agent:${def.id}`);
  await app.press(`id:edit-agent:${def.id}`);
  app.onPick(() => [{ name: "fake.png", type: "image/png", data: new TextEncoder().encode("<svg/>") }]);
  await app.press("id:agent-picture-choose");
  await app.waitFor("text:/isn't a PNG or JPEG/");
  expect(calls(w, "PUT", `/v1/spaces/acme/agents/${def.id}/avatar`).length).toBe(0);
  const PNG = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0]);
  app.onPick(() => [{ name: "bot.png", type: "image/png", data: PNG }]);
  await app.press("id:agent-picture-choose");
  await app.waitFor("id:agent-picture-pending");
  // Staged only: nothing uploaded until Save.
  expect(calls(w, "PUT", `/v1/spaces/acme/agents/${def.id}/avatar`).length).toBe(0);
  expect(app.enabled("id:agent-save")).toBe(true);
  await app.press("id:agent-save");
  await app.waitUntil(() => !app.shows("id:agent-editor"));
  expect(calls(w, "PUT", `/v1/spaces/acme/agents/${def.id}/avatar`).length).toBe(1);

  // Removing an existing picture also waits for Save.
  await app.press(`id:edit-agent:${def.id}`);
  await app.waitFor("id:agent-picture-remove");
  await app.press("id:agent-picture-remove");
  await app.waitFor("id:agent-picture-pending");
  expect(calls(w, "DELETE", `/v1/spaces/acme/agents/${def.id}/avatar`).length).toBe(0);
  await app.press("id:agent-save");
  await app.waitUntil(() => !app.shows("id:agent-editor"));
  expect(calls(w, "DELETE", `/v1/spaces/acme/agents/${def.id}/avatar`).length).toBe(1);

  // A new agent: the picture waits for the agent to exist.
  await app.press("id:add-agent");
  await app.type("id:agent-name", "Bot");
  await app.type("id:agent-description", "Does chores");
  app.onPick(() => [{ name: "bot.png", type: "image/png", data: PNG }]);
  await app.press("id:agent-picture-choose");
  await app.waitFor("id:agent-picture-pending");
  expect(w.s.log.filter((r) => r.method === "PUT" && r.path.endsWith("/avatar")).length).toBe(1);
  await app.press("id:agent-save");
  await app.waitUntil(() => !app.shows("id:agent-editor"));
  const bot = w.s.agents.get("acme")!.find((a) => a.handle === "bot")!;
  expect(calls(w, "PUT", `/v1/spaces/acme/agents/${bot.id}/avatar`).length).toBe(1);
});

test("closing or switching tabs in Space settings asks before discarding unsaved agent instructions", async () => {
  const w = spaceWorld();
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:agents");
  const def = w.s.agents.get("acme")![0]!;
  await app.waitFor(`id:edit-agent:${def.id}`);
  await app.press(`id:edit-agent:${def.id}`);
  await app.type("id:agent-instructions", "Always cite exact file paths.");

  // Close button asks before discarding; Keep Editing preserves the draft.
  await app.press("id:space-settings-close");
  await app.waitFor("id:space-unsaved-guard");
  await app.press("id:space-unsaved-keep");
  await app.waitFor("id:space-unsaved-guard", { state: "gone" });
  expect(app.shows("id:space-settings-dialog")).toBe(true);
  expect(app.value("id:agent-instructions")).toContain("Always cite exact file paths.");

  // Switching tabs also asks; Discard Changes leaves and drops the draft.
  await app.press("id:space-settings-tab:general");
  await app.waitFor("id:space-unsaved-guard");
  await app.press("id:space-unsaved-discard");
  await app.waitFor("id:space-unsaved-guard", { state: "gone" });
  await app.waitFor("id:space-general");
});

// ---------------------------------------------------------------- project instructions and skills (0.7.7)

const projectCaps = (canManage: boolean, project: Record<string, unknown>) => ({
  runner: { kind: "dedicated", name: "Laptop", built_in: false, online: true }, reported_at: null,
  mcp: { available: true, reason: null }, mcp_servers: [], skills: [], skill_issues: [], can_manage: canManage,
  project: {
    instructions_enabled: true, available: true, reason: null,
    instructions: { file: "AGENTS.md", bytes: 40 * 1024, truncated: true },
    skills: [{ name: "lint", description: "Lint the project.", enabled: true }],
    skipped: [{ name: "broken", reason: "missing_skill_file" }], ...project,
  },
});

test("Space Settings → Runner: the owner switches project instructions and skills; the copy says who can change them", async () => {
  const w = spaceWorld();
  let current = projectCaps(true, {});
  const patches: unknown[] = [];
  w.network = {
    [`GET ${BASE}/v1/spaces/acme/capabilities`]: () => ({ status: 200, body: current }),
    [`PATCH ${BASE}/v1/spaces/acme/capabilities`]: (req: any) => {
      const body = JSON.parse(req.body);
      patches.push(body);
      const p = current.project;
      current = projectCaps(true, {
        instructions_enabled: body.project_instructions ?? p.instructions_enabled,
        skills: p.skills.map((s) => ({ ...s, enabled: body.project_skills?.[s.name] ?? s.enabled })),
      });
      return { status: 200, body: current };
    },
    ...w.network,
  };
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-project-instructions >> text:AGENTS.md at the folder's root · 40 KB · Truncated: runs get the first 32 KB");
  expect(app.texts().join(" ")).toContain("members through Files, agents through their tools");
  await app.waitFor("id:space-project-skipped:broken >> text:broken was skipped: it has no SKILL.md.");
  expect(app.shows("id:space-project-read-only")).toBe(false);
  await app.press("id:space-project-instructions-toggle");
  await app.waitUntil(() => patches.length === 1);
  await app.waitUntil(() => app.enabled("id:space-project-skill-toggle:lint"));
  await app.press("id:space-project-skill-toggle:lint");
  await app.waitUntil(() => patches.length === 2);
  expect(patches).toEqual([{ project_instructions: false }, { project_skills: { lint: false } }]);
});

test("Space Settings → Runner: members read the project switches; an unavailable folder says why", async () => {
  const w = spaceWorld();
  w.network = {
    [`GET ${BASE}/v1/spaces/acme/capabilities`]: () => ({ status: 200, body: projectCaps(false, {
      available: false, reason: "runner_offline", instructions: null, skills: [{ name: "lint", description: "", enabled: false }], skipped: [],
    }) }),
    ...w.network,
  };
  const app = await signIn(w, "bob");
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-project-unavailable >> text:The runner is offline, so the project folder can't be read right now.");
  await app.waitFor("id:space-project-read-only");
  await app.waitFor("id:space-project-instructions-toggle >> text:On");
  await app.waitFor("id:space-project-skill-toggle:lint >> text:Off");
  expect(app.shows("text:Not read right now.")).toBe(true);
});

test("Space Settings → Runner: a 404 on the capabilities read means the Space is gone, not an older server", async () => {
  const w = spaceWorld();
  w.network = {
    [`GET ${BASE}/v1/spaces/acme/capabilities`]: () => ({ status: 404, body: { error: "no such space" } }),
    ...w.network,
  };
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-project-error");
  expect(app.texts().join(" ")).toContain("This Space isn't available to you anymore.");
  expect(app.texts().join(" ")).not.toContain("doesn't support");
});

test("Space Settings → Runner: a capabilities read the server holds for its 10 s runner wait still lands (15 s deadline)", async () => {
  const w = spaceWorld();
  w.network = {
    [`GET ${BASE}/v1/spaces/acme/capabilities`]: () => ({ status: 200, delay: 11_000, body: projectCaps(true, { available: false, reason: "timeout", instructions: null, skills: [], skipped: [] }) }),
    ...w.network,
  };
  const app = await signIn(w, "alice", true);
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-project-loading");
  await app.clock!.runFor(11_100);
  await app.waitFor("id:space-project-unavailable >> text:The runner didn't answer in time. Try again in a moment.");
  expect(app.shows("id:space-project-error")).toBe(false);
});

test("Space Settings → Runner: a new folder on the same runner reads the project again", async () => {
  const w = spaceWorld();
  let revision = "1";
  let reads = 0;
  const base = w.network[`GET ${BASE}/v1/*`]!;
  w.network = {
    [`GET ${BASE}/v1/spaces/acme/capabilities`]: () => {
      reads++;
      return { status: 200, body: projectCaps(true, { instructions: { file: revision === "1" ? "AGENTS.md" : "CLAUDE.md", bytes: 10, truncated: false } }) };
    },
    ...w.network,
    [`GET ${BASE}/v1/*`]: (req: any) => {
      const answer = base(req) as any;
      if (new URL(req.url).pathname === "/v1/spaces/acme/runner" && answer?.body?.runner) {
        return { ...answer, body: { ...answer.body, runner: { ...answer.body.runner, assignment_revision: revision }, assignment_revision: revision } };
      }
      return answer;
    },
  };
  const app = await signIn(w);
  await openSettingsFor(app);
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-project-instructions >> text:/^AGENTS\\.md/");
  const before = reads;
  // The folder (and so the assignment revision) changes; the Runner page reads its assignment again.
  revision = "2";
  await app.press("id:space-settings-tab:general");
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-project-instructions >> text:/^CLAUDE\\.md/");
  expect(reads).toBeGreaterThan(before);
});
