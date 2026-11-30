// Deleting a Space thread from its navigation row: only the Space owner gets
// Delete (on hover or focus, after the Archive), it asks first, and the open
// thread leaves for its parent room, here and on a member's app when the
// owner deleted it elsewhere. Real NSH engine, fake server, fake tokens only.

import { expect, open, test } from "nsh/test";
import { BASE, TOKENS, world } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";

type F = ReturnType<typeof world>;

function withThread() {
  const f = world();
  f.addRoom("acme", { id: "work", name: "Work notes", parent_room_id: "lobby" });
  f.post("acme/work", { kind: "message", actor: "bob", text: "notes in the thread" });
  return f;
}

async function inAcme(f: F, user: "alice" | "bob", platform: "linux" | "ios" = "linux") {
  const app = await open("../../../App.tsx", { modules: launched(), network: f.network as any, platform, width: 1200, height: 800 });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS[user]!);
  await app.press("id:connect");
  await app.waitFor("id:space:acme");
  await app.press("id:space:acme");
  await app.waitFor("id:room:work");
  return app;
}

const deletes = (f: F) => f.state.log.filter(r => r.method === "DELETE" && r.path.startsWith("/v1/spaces/"));

test("owner can rename production and delete its room and threads from the same menu", async () => {
  const f = withThread();
  f.addRoom("acme", { id: "production", name: "Production" });
  f.addRoom("acme", { id: "release", name: "Release", parent_room_id: "production" });
  const app = await inAcme(f, "alice");
  await app.press("id:room-menu:production");
  await app.press("id:room-rename:production");
  await app.clear("id:sidebar-rename-name");
  await app.type("id:sidebar-rename-name", "Production notes");
  await app.press("id:sidebar-rename-confirm");
  await app.waitFor("id:room:production >> text:Production notes");
  await app.press("id:room-menu:production");
  await app.press("id:room-delete:production");
  await app.waitFor("id:delete-space-room-confirm");
  expect(app.shows('id:delete-space-room >> text:Delete "Production notes"?')).toBe(true);
  expect(app.texts().some(text => text.includes("This room and all its threads"))).toBe(true);
  expect(deletes(f)).toEqual([]);
  await app.press("id:delete-space-room-confirm");
  await app.waitFor("id:room:production", { state: "gone" });
  await app.waitFor("id:room:release", { state: "gone" });
  expect(app.shows("id:room:lobby")).toBe(true);
  expect(deletes(f).map(r => r.path)).toEqual(["/v1/spaces/acme/rooms/production"]);
});

test("the owner deletes a thread from its row after confirming, and leaves it for its parent room", async () => {
  const f = withThread();
  const app = await inAcme(f, "alice");
  await app.press("id:room:work");
  await app.waitFor("text:notes in the thread");

  const quick = "id:space-thread-delete:work:quick";
  expect(app.viewStyle(quick)?.opacity).toBe(0);
  await app.hover("id:room:work");
  expect(app.viewStyle(quick)?.opacity).toBe(1);
  expect(app.viewStyle("id:space-thread-archive:work:quick")?.opacity).toBe(1);

  // Cancel changes nothing.
  await app.press(quick);
  await app.waitFor("id:delete-space-thread-confirm");
  expect(app.shows("id:delete-space-thread >> text:Delete \"Work notes\"?")).toBe(true);
  await app.press("id:delete-space-thread-cancel");
  await app.waitFor("id:delete-space-thread", { state: "gone" });
  expect(deletes(f)).toEqual([]);
  expect(app.shows("id:room:work")).toBe(true);

  await app.hover("id:room:work");
  await app.press(quick);
  await app.press("id:delete-space-thread-confirm");
  await app.waitFor("id:room:work", { state: "gone" });
  await app.waitFor("id:delete-space-thread", { state: "gone" });
  expect(deletes(f).map(r => r.path)).toEqual(["/v1/spaces/acme/rooms/work"]);
  // Back in the room it came from; the parent's `room_deleted` is never a line.
  await app.waitFor("text:hello from bob in acme");
  expect(app.shows("text:notes in the thread")).toBe(false);
  expect(app.shows("text:room deleted")).toBe(false);
  expect(app.shows("id:notice")).toBe(false);
});

test("a member gets no Delete on thread rows, and leaves a thread the owner deleted elsewhere", async () => {
  const f = withThread();
  const app = await inAcme(f, "bob");
  await app.press("id:room:work");
  await app.waitFor("text:notes in the thread");
  await app.hover("id:room:work");
  expect(app.viewStyle("id:space-thread-archive:work:quick")?.opacity).toBe(1);
  expect(app.shows("id:space-thread-delete:work:quick")).toBe(false);
  await app.press("id:space-thread-menu:work");
  expect(app.shows("id:space-thread-delete:work")).toBe(false);
  await app.keyboard.press("escape");

  // Alice deletes it from her app.
  f.state.rooms.set("acme", f.state.rooms.get("acme")!.filter(r => r.id !== "work"));
  f.state.events.delete("acme/work");
  f.post("acme/lobby", { kind: "room_deleted", actor: "alice", actor_id: "alice", text: JSON.stringify({ room_id: "work" }) });

  await app.waitFor("id:room:work", { state: "gone" });
  await app.waitFor("text:hello from bob in acme");
  await app.waitFor("id:notice >> text:That thread is no longer available.");
  expect(app.shows("text:room deleted")).toBe(false);
});

test("the parent room's room_deleted drops the thread from a member's list without waiting for the next list scan", async () => {
  const f = withThread();
  const app = await inAcme(f, "bob");
  await app.waitFor("text:hello from bob in acme");
  const reads = () => f.state.log.filter(r => r.user === "bob" && r.method === "GET" && r.path === "/v1/spaces/acme/rooms").length;
  const before = reads();
  f.state.rooms.set("acme", f.state.rooms.get("acme")!.filter(r => r.id !== "work"));
  f.state.events.delete("acme/work");
  f.post("acme/lobby", { kind: "room_deleted", actor: "alice", actor_id: "alice", text: JSON.stringify({ room_id: "work" }) });
  await app.waitFor("id:room:work", { state: "gone", timeout: 5000 });
  expect(reads()).toBeGreaterThan(before);
  expect(app.shows("text:room deleted")).toBe(false);
  expect(app.shows("id:notice")).toBe(false);
});

test("touch puts the owner's thread Delete in the row menu, with the same confirmation", async () => {
  const f = withThread();
  const app = await inAcme(f, "alice", "ios");
  expect(app.shows("id:space-thread-delete:work:quick")).toBe(false);
  await app.press("id:space-thread-menu:work");
  await app.press("id:space-thread-delete:work");
  await app.waitFor("id:delete-space-thread-confirm");
  await app.press("id:delete-space-thread-cancel");
  expect(deletes(f)).toEqual([]);
});
