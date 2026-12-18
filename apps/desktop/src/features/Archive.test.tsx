import { expect, open, test } from "nsh/test";
import { BASE, TOKENS } from "../../test/fakeServer";
import { launched } from "../../test/launched";
import { pagesFixture, PERSONAL } from "./pages/test/fixtureServer";

type Fixture = ReturnType<typeof pagesFixture>;
type Request = Parameters<Fixture["network"][string]>[0];
type Entry = { kind: string; id: string; name: string; space_id?: string; space_name?: string; parent_room_name?: string };

function fixture() {
  const f = pagesFixture();
  f.f.state.chatThreads.set("alice", [{ id: "ct-trip", title: "Trip plans" }]);
  f.f.state.events.set("chat:alice:ct-trip", []);
  f.f.addRoom("acme", { id: "work", name: "Work notes", parent_room_id: "lobby" });
  f.f.addRoom("acme", { id: "design", name: "Design" });
  const candidates = new Map<string, Entry>([
    ["chat_thread/ct-trip", { kind: "chat_thread", id: "ct-trip", name: "Trip plans" }],
    ["space/acme", { kind: "space", id: "acme", name: "Acme", space_id: "acme" }],
    ["thread/work", { kind: "thread", id: "work", name: "Work notes", space_id: "acme", space_name: "Acme", parent_room_name: "lobby" }],
    ["room/design", { kind: "room", id: "design", name: "Design", space_id: "acme", space_name: "Acme" }],
    [`page/${PERSONAL}`, { kind: "page", id: PERSONAL, name: "Alice’s dashboard" }],
  ]);
  const archived = new Map<string, Entry>();
  const calls: [string, string][] = [];
  let reads = 0;
  const stampList = (entries: { id: string }[], kind: string) => entries.map(entry => ({
    ...entry, archived: archived.has(`${kind}/${entry.id}`),
  }));
  const network = Object.fromEntries(Object.keys(f.network).map(route => [route, (req: Request) => {
    const url = new URL(req.url);
    if (url.pathname === "/v1/archive") {
      reads++;
      return { status: 200, body: { items: [...archived.values()] } };
    }
    if (url.pathname.startsWith("/v1/archive/")) {
      const key = url.pathname.slice("/v1/archive/".length);
      calls.push([req.method, `${key}${url.search}`]);
      const item = candidates.get(key);
      if (!item || (["thread", "room"].includes(item.kind) && url.searchParams.get("space_id") !== item.space_id)) return { status: 404 };
      if (req.method === "PUT") archived.set(key, item);
      else archived.delete(key);
      return { status: 204 };
    }
    const response = f.network[route]!(req) as { status: number; body?: any };
    if (response.status === 200 && req.method === "GET") {
      const body = response.body;
      if (url.pathname === "/v1/chat/threads") response.body = { threads: stampList(body.threads, "chat_thread") };
      else if (url.pathname === "/v1/spaces") response.body = { spaces: stampList(body.spaces, "space") };
      else if (url.pathname === "/v1/spaces/acme/rooms") response.body = { rooms: body.rooms.map((room: { id: string; parent_room_id?: string }) =>
        ({ ...room, archived: archived.has(`${room.parent_room_id ? "thread" : "room"}/${room.id}`) })) };
      else if (url.pathname === "/v1/pages") response.body = { pages: stampList(body.pages, "page") };
    }
    if (req.method === "POST" && url.pathname === "/v1/chat/messages" && response.status < 300) {
      archived.delete(`chat_thread/${url.searchParams.get("thread")}`);
    }
    return response;
  }]));
  return { network, calls, reads: () => reads };
}

test("a room can be archived from its menu and opened and unarchived from Archive", async () => {
  const f = fixture(), app = await start(f);
  await app.press("id:space:acme");
  await app.press("id:room-menu:design");
  await app.press("id:room-archive:design");
  await app.waitFor("id:room:design", { state: "gone" });
  await app.press("id:nav-archive");
  await app.press("id:archive-open:room:acme:design");
  await app.waitFor("text:# Design");
  expect(app.shows("id:room:design")).toBe(false);
  await app.press("id:nav-archive");
  await app.press("id:archive-restore:room:acme:design");
  await app.waitFor("id:archive-empty");
  expect(f.calls).toEqual([["PUT", "room/design?space_id=acme"], ["DELETE", "room/design?space_id=acme"]]);
});

async function start(f: ReturnType<typeof fixture>, platform: "linux" | "ios" | "web" = "linux", manualClock = false) {
  const modules = platform === "web" ? { process: { "default.env": { METRO_TEST_WEB_ORIGIN: BASE } } } as any : launched();
  const app = await open("../../App.tsx", {
    modules, network: f.network as any, platform, width: 1200, height: 800, ...(manualClock ? { clock: {} } : {}),
  });
  if (platform !== "web") {
    await app.clear("id:server-url");
    await app.type("id:server-url", BASE);
  }
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:nav-archive");
  return app;
}

test("Archive loads on entry in a visible inactive window but only polls in the foreground", async () => {
  const f = fixture(), app = await start(f, "linux", true);
  await app.setLifecycle("inactive");
  await app.press("id:nav-archive");
  await app.waitFor("id:archive-empty");
  expect(f.reads()).toBe(1);
  await app.clock!.fastForward(11_000);
  expect(f.reads()).toBe(1);
  await app.setLifecycle("active");
  await app.waitUntil(() => f.reads() === 2);
  await app.clock!.fastForward(11_000);
  await app.waitUntil(() => f.reads() === 3);
  await app.setLifecycle("background");
  await app.clock!.fastForward(11_000);
  expect(f.reads()).toBe(3);
});

test("Chat thread quick actions preserve delete confirmation; opening from Archive keeps it archived until a message", async () => {
  const f = fixture(), app = await start(f);
  await app.waitFor("id:chat-thread:ct-trip");
  expect(app.viewStyle("id:chat-thread-archive:ct-trip:quick")?.opacity).toBe(0);
  await app.hover("id:chat-thread:ct-trip");
  expect(app.viewStyle("id:chat-thread-archive:ct-trip:quick")?.opacity).toBe(1);
  await app.press("id:chat-thread-delete:ct-trip:quick");
  await app.waitFor("id:delete-chat-thread-confirm");
  await app.press("id:delete-chat-thread-cancel");
  await app.hover("id:chat-thread:ct-trip");
  await app.press("id:chat-thread-archive:ct-trip:quick");
  await app.waitFor("id:chat-thread:ct-trip", { state: "gone" });
  expect(f.calls).toEqual([["PUT", "chat_thread/ct-trip"]]);
  await app.press("id:nav-archive");
  await app.waitFor("id:archive-page >> text:Threads");
  await app.press("id:archive-open:chat_thread:ct-trip");
  await app.waitFor("id:top-bar >> text:Trip plans");
  expect(app.shows("id:chat-thread:ct-trip")).toBe(false);
  await app.type("id:composer", "A new message");
  await app.press("id:send");
  await app.waitFor("id:chat-thread:ct-trip");
  await app.press("id:nav-archive");
  await app.waitFor("id:archive-empty");
});

test("Chat thread archive and delete are keyboard reachable from the row", async () => {
  const f = fixture(), app = await start(f);
  await app.waitFor("id:chat-thread:ct-trip");
  const archive = "id:chat-thread-archive:ct-trip:quick";
  // Tab into the thread's row from outside its focus group, without a pointer.
  for (let i = 0; i < 35 && app.viewStyle(archive)?.opacity !== 1; i++) await app.keyboard.press("tab");
  expect(app.viewStyle(archive)?.opacity).toBe(1);
  await app.keyboard.press("tab");
  await app.keyboard.press("tab");
  await app.keyboard.press("enter");
  await app.waitFor("id:delete-chat-thread-confirm");
});

test("touch puts Chat thread archive and delete in the row menu", async () => {
  const f = fixture(), app = await start(f, "ios");
  await app.waitFor("id:chat-thread:ct-trip");
  expect(app.shows("id:chat-thread-archive:ct-trip:quick")).toBe(false);
  await app.press("id:chat-thread-menu:ct-trip");
  await app.waitFor("id:chat-thread-delete:ct-trip");
  await app.press("id:chat-thread-archive:ct-trip");
  await app.waitFor("id:chat-thread:ct-trip", { state: "gone" });
});

test("an archived Space can be opened without restoring it; its threads can be restored independently", async () => {
  const f = fixture(), app = await start(f);
  await app.press("id:space:acme");
  await app.waitFor("id:room:work");
  await app.hover("id:room:work");
  await app.press("id:space-thread-menu:work");
  await app.press("id:space-thread-archive:work");
  await app.waitFor("id:room:work", { state: "gone" });
  await app.hover("id:space:acme");
  await app.press("id:space-menu:acme");
  await app.press("id:space-archive:acme");
  await app.waitFor("id:space:acme", { state: "gone" });
  await app.press("id:nav-archive");
  await app.waitFor("id:archive-page >> text:Spaces");
  await app.waitFor("id:archive-page >> text:Threads");
  await app.press("id:archive-open:space:acme");
  await app.waitFor("id:room-title");
  expect(app.shows("id:space:acme")).toBe(false);
  await app.press("id:nav-archive");
  await app.press("id:archive-open:thread:acme:work");
  await app.waitFor("id:room-header >> text:Work notes");
  await app.press("id:nav-archive");
  await app.press("id:archive-restore:thread:acme:work");
  await app.waitFor("id:archive-restore:thread:acme:work", { state: "gone" });
  await app.press("id:archive-restore:space:acme");
  await app.waitFor("id:archive-empty");
  await app.press("id:space:acme");
  await app.waitFor("id:room:work");
  expect(f.calls).toEqual([
    ["PUT", "thread/work?space_id=acme"], ["PUT", "space/acme"],
    ["DELETE", "thread/work?space_id=acme"], ["DELETE", "space/acme"],
  ]);
});

test("on web an archived Page is hidden from pinned navigation and the Pages list; restore does not unpin it", async () => {
  const f = fixture(), app = await start(f, "web");
  await app.press(`id:pinned-page:${PERSONAL}`);
  await app.waitFor("id:page-renderer");
  await app.press("id:page-menu");
  await app.press("id:page-archive");
  await app.waitFor(`id:pinned-page:${PERSONAL}`, { state: "gone" });
  expect(app.shows("id:page-renderer")).toBe(true);
  await app.press("id:nav-pages");
  await app.waitFor("id:pages-home");
  expect(app.shows(`id:open-page:${PERSONAL}`)).toBe(false);
  await app.press("id:nav-archive");
  await app.waitFor("id:archive-page >> text:Pages");
  await app.press(`id:archive-open:page:${PERSONAL}`);
  await app.waitFor("id:page-renderer");
  await app.press("id:nav-archive");
  await app.press(`id:archive-restore:page:${PERSONAL}`);
  await app.waitFor(`id:pinned-page:${PERSONAL}`);
  await app.waitFor("id:archive-empty");
  expect(f.calls).toEqual([["PUT", `page/${PERSONAL}`], ["DELETE", `page/${PERSONAL}`]]);
});

test("Mute failures show next to the sidebar control and remain visible when collapsed to rail; Chat header Archive errors show under the top bar", async () => {
  const f = fixture();
  const putKey = `PUT ${BASE}/v1/*`;
  const origPut = f.network[putKey]!;
  let failMute = true;
  let failArchive = true;
  f.network[putKey] = (req) => {
    const p = new URL(req.url).pathname;
    if (p === "/v1/notifications/mute" && failMute) return { status: 500, body: { error: "mute failed" } };
    if (p.startsWith("/v1/archive/") && failArchive) return { status: 500, body: { error: "archive failed" } };
    return origPut(req);
  };
  const app = await start(f);
  // Trigger Mute failure from full sidebar -> shown inline in sidebar.
  await app.press("id:space-menu:acme");
  await app.press("id:space-mute:acme");
  await app.waitFor("id:sidebar-mute-error");
  expect(app.shows("text:Couldn't mute. Try again.")).toBe(true);
  // Collapse sidebar to rail -> error stays visible under the top bar.
  await app.press("id:toggle-navigation");
  await app.waitFor("id:app-mute-error");
  await app.press("id:app-mute-error >> text:Dismiss");
  await app.waitFor("id:app-mute-error", { state: "gone" });
  // Expand, open a Chat thread, collapse to rail, then fail Archive from its header menu -> shown under the top bar.
  await app.press("id:toggle-navigation");
  await app.press("id:chat-thread:ct-trip");
  await app.waitFor("id:chat-thread-actions");
  await app.press("id:toggle-navigation");
  await app.press("id:chat-thread-actions");
  await app.press("id:chat-header-archive:ct-trip");
  await app.waitFor("id:app-archive-error");
  expect(app.shows("text:/archive failed/")).toBe(true);
  await app.press("id:app-archive-error >> text:Dismiss");
  await app.waitFor("id:app-archive-error", { state: "gone" });
});

test("Archive's own load error and a gone item read plainly, never as an HTTP line", async () => {
  const f = fixture();
  let listMissing = true, itemGone = false;
  for (const [route, handler] of Object.entries(f.network)) {
    f.network[route] = (req: Request) => {
      const url = new URL(req.url);
      if (url.pathname === "/v1/archive" && listMissing) return { status: 404, body: "not found" };
      if (url.pathname.startsWith("/v1/archive/") && req.method === "DELETE" && itemGone) return { status: 404 };
      return handler(req);
    };
  }
  const app = await start(f);
  await app.press("id:nav-archive");
  await app.waitFor("id:archive-load-error");
  expect(app.shows("text:Couldn't load Archive")).toBe(true);
  expect(app.shows("text:This server doesn't support Archive yet.")).toBe(true);
  expect(app.shows("text:/failed with HTTP/")).toBe(false);
  listMissing = false;
  await app.press("id:archive-load-error >> text:Try Again");
  await app.waitFor("id:archive-empty");
  expect(app.shows("id:archive-load-error")).toBe(false);

  await app.press("id:space:acme");
  await app.press("id:room-menu:design");
  await app.press("id:room-archive:design");
  await app.waitFor("id:room:design", { state: "gone" });
  await app.press("id:nav-archive");
  itemGone = true;
  await app.press("id:archive-restore:room:acme:design");
  await app.waitFor("text:This item isn't available anymore.");
  expect(app.shows("text:/failed with HTTP/")).toBe(false);
});
