import { expect, open, test } from "nsh/test";
import { BASE, TOKENS, world } from "../../test/fakeServer";
import { launched } from "../../test/launched";
import { notificationText } from "../notifications";

type Call = { method: string; path: string; body: any };

async function fixture(options: { web?: boolean; capped?: boolean; delayFirstSave?: boolean; width?: number; storage?: Record<string, string> } = {}) {
  const f = world();
  const lobby = f.post("acme/lobby", { kind: "message", actor: "bob", text: "@alice can you look?" } as any);
  const calls: Call[] = [];
  let cursor = 1;
  const muted = new Set<string>();
  let prefs = { sound: true, system: true, mode: "all", spaces: true, dms: true, chat: true };
  let items: unknown[] = [];
  const read = new Map<string, number>();
  let latestLobby = lobby.id;
  const summary = () => {
    const lobbyRead = (read.get("acme/lobby") ?? 0) >= latestLobby;
    // The summary knows about a newer event not yet in the transcript.
    const acme = options.capped ? {
      id: "acme", unread: lobbyRead ? 13 : 99, mentions: lobbyRead ? 2 : 99, muted: false,
      rooms: [
        { id: "lobby", unread: lobbyRead ? 1 : 99, mentions: lobbyRead ? 1 : 99, muted: false },
        { id: "sibling", unread: 12, mentions: 1, muted: false },
      ],
    } : {
      id: "acme", unread: lobbyRead ? 0 : 2, mentions: lobbyRead ? 0 : 1, muted: false,
      rooms: lobbyRead ? [] : [{ id: "lobby", unread: 2, mentions: 1, muted: false }],
    };
    return {
      cursor: `${cursor++}.0.0`,
      spaces: [
        acme,
        { id: "side", unread: muted.has("side") ? 0 : 1, mentions: 0, muted: muted.has("side"), rooms: [{ id: "lobby", unread: 1, mentions: 0, muted: false }] },
      ],
      chat: { unread: 0, muted: false, total: 0, threads: [] },
      dms: [],
      items,
      prefs,
    };
  };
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
        if (options.delayFirstSave && calls.filter(c => c.path === path).length === 1) {
          return { status: 500, delay: 30_000 };
        }
        prefs = { ...prefs, ...body };
        return { status: 200, body: prefs };
      }
      if (path === "/v1/notifications/mute") {
        if (body.target.kind === "space") body.muted ? muted.add(body.target.space_id) : muted.delete(body.target.space_id);
        return { status: 204 };
      }
      const room = path.match(/^\/v1\/spaces\/([^/]+)\/rooms\/([^/]+)\/read$/);
      if (room) {
        read.set(`${room[1]}/${room[2]}`, body.last_read);
        return { status: 204 };
      }
      return f.network[key]!(req);
    };
  }
  const app = await open("../../App.tsx", {
    modules: launched(options.web ? { METRO_TEST_WEB_ORIGIN: BASE } : {}), network: network as any, platform: options.web ? "web" : "linux",
    width: options.width ?? 1280, height: 840, clock: {}, storage: options.storage,
  });
  if (!options.web) {
    await app.clear("id:server-url");
    await app.type("id:server-url", BASE);
  }
  await app.waitFor("id:access-token");
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:workspace");
  const postLobby = (text: string) => {
    const event = f.post("acme/lobby", { kind: "message", actor: "bob", text });
    latestLobby = event.id;
    items = [{ event_id: event.id, place: { kind: "room", space_id: "acme", room_id: "lobby" },
      author: "Bob", context: "Acme › lobby", preview: text, mention: false }];
    return event;
  };
  return { app, calls, lobby, postLobby, queue: (next: unknown[]) => { items = next; } };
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

test("reading the visible watermark leaves unread events beyond it and preserves sibling counts", async () => {
  const { app, calls, lobby } = await fixture({ capped: true });
  await app.waitFor("label:Acme, 99 or more unread, mentions you");
  await app.press("id:space:acme");
  await app.waitUntil(() => calls.some(c => c.path === "/v1/spaces/acme/rooms/lobby/read"));
  const reads = calls.filter(c => c.path === "/v1/spaces/acme/rooms/lobby/read");
  expect(reads.map(c => c.body)).toEqual([{ last_read: lobby.id }]);
  await app.waitFor("label:Acme, 13 unread, mentions you");
  await app.waitFor("label:lobby, 1 unread, mentions you");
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

for (const [width, expanded] of [[900, false], [1280, false], [1280, true]] as const) {
  test(`Linux inspector at ${width}${expanded ? ", expanded" : ""}: only the visible transcript is acknowledged and quiet`, async () => {
    // Expanded (the Web tab's Expand, saved on this device) covers the transcript as the narrow sheet does.
    const { app, calls, lobby, postLobby } = await fixture({ width, storage: expanded ? { "metro.layout.inspector.expanded": "on" } : undefined });
    const covered = width === 900 || expanded;
    const reads = () => calls.filter(c => c.path === "/v1/spaces/acme/rooms/lobby/read").map(c => c.body.last_read);
    const plays = () => app.audio().filter(a => a.command === "play").length;
    await app.press("id:space:acme");
    await app.waitFor("id:space:acme:unread", { state: "gone" });
    expect(reads()).toEqual([lobby.id]);
    await app.press("id:inspector-toggle");
    await app.waitFor(width === 900 ? "id:inspector-sheet" : "id:inspector");
    if (expanded) {
      await app.press("id:inspector-tab:web");
      await app.waitFor("id:inspector-web");
      expect(app.shows("id:composer")).toBe(true);
    }
    const text = "New message with the inspector open";
    const event = postLobby(text);
    if (covered) {
      await app.waitFor("id:space:acme:unread", { timeout: 12_000 });
      await app.waitUntil(() => plays() === 1);
      expect(reads()).toEqual([lobby.id]);
      expect(app.shows(`text:${text}`)).toBe(false);
      await app.press(expanded ? "id:inspector-minimize" : "id:inspector-sheet-close");
      await app.waitFor(`text:${text}`);
      await app.waitUntil(() => reads().at(-1) === event.id);
      await app.waitFor("id:space:acme:unread", { state: "gone" });
      expect(plays()).toBe(1);
    } else {
      await app.waitFor(`text:${text}`);
      await app.waitUntil(() => reads().at(-1) === event.id);
      await app.wait(5100);
      expect(plays()).toBe(0);
      expect(app.shows("id:space:acme:unread")).toBe(false);
    }
    expect(reads()).toEqual([lobby.id, event.id]);
  });
}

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

test("signing out during a notification preference save does not block the next account", async () => {
  const { app, calls } = await fixture({ web: true, delayFirstSave: true });
  const settings = async () => {
    await app.press("id:nav-settings");
    await app.press("id:nav-settings:notifications");
    await app.waitFor("id:notification-settings");
  };
  const saves = () => calls.filter(c => c.path === "/v1/notifications/prefs");
  await settings();
  await app.press("id:notify-sound");
  await app.waitUntil(() => saves().length === 1);
  await app.press("id:account-menu");
  await app.press("id:disconnect");
  await app.waitFor("id:access-token");
  await app.type("id:access-token", TOKENS.bob!);
  await app.press("id:connect");
  await app.waitFor("id:workspace");
  await settings();
  await app.press("id:notify-mode:mentions");
  await app.waitUntil(() => saves().length === 2);
  expect(saves()[1]!.body.mode).toBe("mentions");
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
