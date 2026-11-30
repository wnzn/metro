import { expect, open, test } from "nsh/test";
import { BASE, TOKENS, world } from "../../test/fakeServer";
import { launched } from "../../test/launched";
import { notificationText } from "../notifications";

type Call = { method: string; path: string; body: any };

async function fixture(options: { web?: boolean } = {}) {
  const f = world();
  const lobby = f.post("acme/lobby", { kind: "message", actor: "bob", text: "@alice can you look?" } as any);
  const calls: Call[] = [];
  let cursor = 1;
  const muted = new Set<string>();
  let prefs = { sound: true, system: true, mode: "all", spaces: true, dms: true, chat: true };
  let items: unknown[] = [];
  const read = new Set<string>();
  const summary = () => ({
    cursor: `${cursor++}.0.0`,
    spaces: [
      {
        id: "acme", unread: read.has("acme/lobby") ? 0 : 2, mentions: read.has("acme/lobby") ? 0 : 1, muted: false,
        rooms: read.has("acme/lobby") ? [] : [{ id: "lobby", unread: 2, mentions: 1, muted: false }],
      },
      { id: "side", unread: muted.has("side") ? 0 : 1, mentions: 0, muted: muted.has("side"), rooms: [{ id: "lobby", unread: 1, mentions: 0, muted: false }] },
    ],
    chat: { unread: 0, muted: false, total: 0, threads: [] },
    dms: [],
    items,
    prefs,
  });
  const network = { ...f.network };
  for (const method of ["GET", "PUT"]) {
    const key = `${method} ${BASE}/v1/*`;
    network[key] = req => {
      const u = new URL(req.url), path = u.pathname, body = req.body ? JSON.parse(req.body) : null;
      if (path.startsWith("/v1/notifications") || path.endsWith("/read")) calls.push({ method, path: path + u.search, body });
      if (path === "/v1/notifications") {
        const answer = summary();
        items = [];
        return { status: 200, body: answer };
      }
      if (path === "/v1/notifications/prefs") {
        prefs = { ...prefs, ...body };
        return { status: 200, body: prefs };
      }
      if (path === "/v1/notifications/mute") {
        if (body.target.kind === "space") body.muted ? muted.add(body.target.space_id) : muted.delete(body.target.space_id);
        return { status: 204 };
      }
      const room = path.match(/^\/v1\/spaces\/([^/]+)\/rooms\/([^/]+)\/read$/);
      if (room) {
        read.add(`${room[1]}/${room[2]}`);
        return { status: 204 };
      }
      return f.network[key]!(req);
    };
  }
  const app = await open("../../App.tsx", {
    modules: launched(options.web ? { METRO_TEST_WEB_ORIGIN: BASE } : {}), network: network as any, platform: options.web ? "web" : "linux",
    width: 1280, height: 840, clock: {},
  });
  if (!options.web) {
    await app.clear("id:server-url");
    await app.type("id:server-url", BASE);
  }
  await app.waitFor("id:access-token");
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:workspace");
  return { app, calls, lobby, queue: (next: unknown[]) => { items = next; } };
}

test("Spaces and rooms show unread counts; what's on screen is marked read; muting hides the count", async () => {
  const { app, calls, lobby } = await fixture();
  await app.waitFor("id:space:side:unread");
  expect(app.shows("label:Side project, 1 unread")).toBe(true);

  await app.press("id:space:acme");
  await app.waitUntil(() => calls.some(c => c.path === "/v1/spaces/acme/rooms/lobby/read"));
  expect(calls.find(c => c.path === "/v1/spaces/acme/rooms/lobby/read")!.body).toEqual({ last_read: lobby.id });
  await app.waitFor("id:space:acme:unread", { state: "gone" });

  await app.press("id:space-menu:side");
  await app.press("id:space-mute:side");
  await app.waitUntil(() => calls.some(c => c.path === "/v1/notifications/mute"));
  expect(calls.find(c => c.path === "/v1/notifications/mute")!.body).toEqual({ target: { kind: "space", space_id: "side" }, muted: true });
  await app.waitFor("id:space:side:muted");
  expect(app.shows("id:space:side:unread")).toBe(false);
  expect(app.shows("label:Side project, muted")).toBe(true);
  await app.press("id:space-menu:side");
  await app.waitFor("text:Unmute Space");
});

test("new messages elsewhere play Metro's sound once; the conversation on screen stays quiet", async () => {
  const { app, calls, queue } = await fixture();
  await app.press("id:space:acme");
  await app.waitUntil(() => calls.filter(c => c.path.startsWith("/v1/notifications?after=")).length > 0, { timeout: 12000 });
  const item = (room: string, id: number) => ({
    event_id: id, place: { kind: "room", space_id: room === "here" ? "acme" : "side", room_id: "lobby" },
    author: "Bob", context: "Side project › lobby", preview: "hello", mention: false,
  });
  queue([item("here", 900)]);
  const plays = () => app.audio().filter(a => a.command === "play").length;
  const before = calls.length;
  await app.waitUntil(() => calls.slice(before).some(c => c.path.startsWith("/v1/notifications?after=")), { timeout: 12000 });
  await app.wait(50);
  expect(plays()).toBe(0);

  queue([item("there", 901), item("there", 902)]);
  await app.waitUntil(() => plays() === 1, { timeout: 12000 });
  expect(app.audio().find(a => a.command === "load")!.src).toContain("notify");
});

test("Settings → Notifications saves to the account; the web app names browser notifications", async () => {
  const { app, calls } = await fixture({ web: true });
  await app.press("id:nav-settings");
  await app.press("id:nav-settings:notifications");
  await app.waitFor("id:notification-settings");
  expect(app.shows("text:Browser notifications")).toBe(true);
  await app.press("id:notify-sound");
  await app.waitUntil(() => calls.some(c => c.path === "/v1/notifications/prefs"));
  expect(calls.find(c => c.path === "/v1/notifications/prefs")!.body).toEqual(
    { sound: false, system: true, mode: "all", spaces: true, dms: true, chat: true });
  await app.press("id:notify-mode:mentions");
  await app.waitUntil(() => calls.filter(c => c.path === "/v1/notifications/prefs").length === 2);
  expect(calls.filter(c => c.path === "/v1/notifications/prefs")[1]!.body.mode).toBe("mentions");
});

test("system notification text is bounded and names who and where", () => {
  const text = notificationText({
    eventId: 1, place: { kind: "dm", dmId: "dm-1" }, author: "Dana", context: "", preview: "x".repeat(400), mention: true,
  });
  expect(text.title).toBe("Dana");
  expect(text.body.length).toBe(140);
  const long = notificationText({
    eventId: 2, place: { kind: "room", spaceId: "s", roomId: "r" }, author: "A".repeat(100), context: "Team › lobby", preview: "hi", mention: false,
  });
  expect(long.title.length).toBe(80);
  expect(long.title.endsWith("…")).toBe(true);
});
