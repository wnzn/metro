import { expect, open, test } from "nsh/test";
import { BASE, TOKENS, world } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";
import { decodeEvent } from "../../api/client";
import { readPostedNotes } from "../senderNotices/response";

const parent = "/v1/spaces/acme/rooms/lobby";
const thread = "/v1/spaces/acme/rooms/reply-room";
const date = "2026-11-26T12:00:00.000Z";
const agent = { id: "coder", handle: "coder", name: "Coder", color: "#4f46e5" };

async function fixture(width = 1300, user: "alice" | "bob" = "alice") {
  const f = world();
  f.addRoom("acme", { id: "delegated", name: "Delegated", parent_room_id: "lobby" });
  const anchor = f.post("acme/lobby", {
    kind: "agent", actor: "agent", text: "The anchor response",
    activity: { id: "run-coder", name: "Coder", source: "agent", agent } as any,
  });
  const replyRoom = { id: "reply-room", name: `reply-${anchor.id}`, parent_room_id: "lobby", anchor_event_id: anchor.id };
  const sends: Record<string, unknown>[] = [];
  let opens = 0, denied = false;
  const members = () => f.state.spaces.get("acme")!.members.has("alice");
  const network = { ...f.network };
  network[`POST ${BASE}/v1/*`] = req => {
    const path = new URL(req.url).pathname;
    if (path === `${parent}/events/${anchor.id}/thread`) {
      if (!members() || denied) return { status: 404, body: { error: "no such room" } };
      const exists = f.state.events.has("acme/reply-room");
      if (!exists) f.addRoom("acme", replyRoom);
      opens++;
      return { status: exists ? 200 : 201, body: replyRoom };
    }
    if (path === `${thread}/messages`) {
      if (!members() || denied) return { status: 404, body: { error: "no such room" } };
      const body = JSON.parse(req.body ?? "{}");
      sends.push(body);
      const ev = f.post("acme/reply-room", {
        kind: "message", actor: "alice", actor_id: "alice", text: body.text, reply_to: body.reply_to, created_at: date,
      } as any);
      if (body.reply_to_agent !== false && body.reply_to === anchor.id) {
        f.post("acme/reply-room", {
          kind: "agent", actor: "agent", text: "New agent reply",
          activity: { id: "run-reply", name: "Coder", source: "agent", agent },
        } as any);
      }
      return { status: 200, body: ev };
    }
    return f.network[`POST ${BASE}/v1/*`]!(req);
  };
  network[`GET ${BASE}/v1/*`] = req => {
    const path = new URL(req.url).pathname;
    if (path === `${thread}/events` && denied) return { status: 404, body: { error: "no such room" } };
    const result = f.network[`GET ${BASE}/v1/*`]!(req) as { status: number; body: { events: any[] } };
    if (path !== `${parent}/events` || result.status !== 200 || !f.state.events.has("acme/reply-room")) return result;
    const messages = f.state.events.get("acme/reply-room")!.filter(e => e.kind === "message" || e.kind === "agent");
    const last = messages.at(-1);
    return { status: 200, body: { events: result.body.events.map(e => e.id !== anchor.id ? e : {
      ...e, replies: { room_id: replyRoom.id, count: messages.length, last_at: last ? date : null, participant_ids: last ? ["alice"] : [] },
    }) } };
  };
  const app = await open("../../../App.tsx", { modules: launched(), network: network as any, platform: "linux", width, height: 840, clock: {},
    localeSettings: { timeZone: "UTC", hourCycle: "h23" },
  });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS[user]!);
  await app.press("id:connect");
  await app.waitFor("id:space:acme");
  await app.press("id:space:acme");
  await app.waitFor(`id:reply:${anchor.id}`);
  return { app, f, anchor, sends, opens: () => opens, deny: () => { denied = true; } };
}

test("creates and reopens the same thread, showing the anchor, count and participant without adding a sidebar room", async () => {
  const { app, anchor, opens, sends } = await fixture();
  await app.type("id:composer", "main room draft");
  await app.press(`id:react:${anchor.id}`);
  await app.keyboard.press("escape");
  await app.keyboard.press("right"); // React → Reply in the message toolbar
  await app.keyboard.press("enter");
  await app.waitFor(`id:thread-aside >> id:anchor:${anchor.id}`);
  expect(app.shows("id:resize-thread")).toBe(true);
  await app.waitFor("id:reply-agent-chip");
  expect(app.shows("label:Don't ask Coder to reply")).toBe(true);
  // An open thread with no reply adds no "0 replies" under the message.
  await app.wait(50);
  expect(app.shows(`id:replies:${anchor.id}`)).toBe(false);
  await app.type("id:thread-aside >> id:composer", "Tell me more");
  await app.press("id:thread-aside >> id:send");
  await app.waitFor("text:New agent reply");
  await app.waitFor(`label:/^Open thread, 2 replies/`);
  expect(sends[0]).toMatchObject({ reply_to: anchor.id, text: "Tell me more" });
  expect(sends[0]!.reply_to_agent).toBe(undefined);
  expect(app.shows("text:Coder · New agent reply")).toBe(true);
  await app.waitFor(`id:reply-participant:${anchor.id}:alice`);
  expect(app.shows("id:room:reply-room")).toBe(false);
  expect(app.shows("id:room:delegated")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitFor("id:thread-aside", { state: "gone" });
  expect(app.value("id:composer")).toBe("main room draft");
  await app.keyboard.press("enter"); // focus returned to the Reply button
  await app.waitFor("id:thread-aside");
  await app.press("id:close-thread");
  await app.press(`id:replies:${anchor.id}`);
  await app.waitFor("text:New agent reply");
  expect(opens()).toBe(3);
});

test("the anchor isn't quoted again, while replying to another thread message still quotes it", async () => {
  const { app, anchor, sends, f } = await fixture();
  await app.press(`id:reply:${anchor.id}`);
  await app.waitFor("id:reply-agent-chip");
  await app.type("id:thread-aside >> id:composer", "People only please");
  await app.press("id:reply-agent-chip");
  expect(app.shows("id:reply-agent-chip")).toBe(false);
  expect(app.shows("id:composer-reply-quote")).toBe(false);
  expect(app.value("id:thread-aside >> id:composer")).toBe("People only please");
  await app.press("id:close-thread");
  await app.press(`id:reply:${anchor.id}`);
  await app.waitFor(`id:anchor:${anchor.id}`);
  expect(app.shows("id:composer-reply-quote")).toBe(false);
  expect(app.shows("id:reply-agent-chip")).toBe(false);
  await app.press("id:thread-aside >> id:send");
  await app.waitFor("text:People only please");
  expect(sends[0]).toMatchObject({ reply_to: anchor.id, reply_to_agent: false });
  const reply = f.state.events.get("acme/reply-room")![0]!;
  expect(app.shows(`id:reply-quote:${reply.id}`)).toBe(false);
  await app.press(`id:reply:${reply.id}`);
  await app.waitFor("id:composer-reply-quote");
  expect(app.texts()).toContain("alice · People only please");
  expect(app.shows("id:reply-agent-chip")).toBe(false);
  await app.type("id:thread-aside >> id:composer", "A follow-up to the reply");
  await app.press("id:thread-aside >> id:send");
  await app.waitFor("text:Reply to alice · People only please");
});

test("the thread model picker fits like the room picker at default and narrow widths", async () => {
  const { app, anchor } = await fixture();
  const pickerFits = async (scope?: string) => {
    // The chevron is after both labels, where the trigger used to clip.
    await app.press(scope ? `${scope} >> id:composer-model-chevron` : "id:composer-model-chevron");
    await app.waitFor("text:Model for Agent Turns");
    await app.keyboard.press("escape");
    await app.waitFor("text:Model for Agent Turns", { state: "gone" });
  };
  await pickerFits();
  await app.press(`id:reply:${anchor.id}`);
  await app.waitFor("id:thread-aside");
  await pickerFits("id:thread-aside");
  await app.drag("id:resize-thread", { x: 120, y: 0 });
  await pickerFits("id:thread-aside");
  await app.setViewport(440, 840);
  await app.waitFor("id:thread-dialog");
  await pickerFits("id:thread-dialog");
});

test("an access denial closes the narrow thread immediately; resizing chooses the aside without losing the draft", async () => {
  const { app, anchor, deny, sends } = await fixture(850);
  await app.press(`id:reply:${anchor.id}`);
  await app.waitFor("id:thread-dialog");
  expect(app.shows("label:Close thread")).toBe(true);
  expect(app.shows("id:thread-aside")).toBe(false);
  await app.type("id:thread-dialog >> id:composer", "Unsaved thread draft");
  await app.setViewport(1300, 840);
  await app.waitFor("id:thread-aside");
  expect(app.value("id:thread-aside >> id:composer")).toBe("Unsaved thread draft");
  await app.setViewport(850, 840);
  await app.waitFor("id:thread-dialog");
  deny();
  await app.waitFor("id:thread-dialog", { state: "gone" });
  expect(app.shows(`id:anchor:${anchor.id}`)).toBe(false);
  expect(app.value("id:composer")).not.toBe("Unsaved thread draft");
  expect(sends.length).toBe(0);
});

// 440 wide the navigation is hidden too: the confirmation is mounted with it all the same.
for (const width of [1300, 850, 440]) {
  const pane = width < 1000 ? "id:thread-dialog" : "id:thread-aside";
  test(`the owner deletes a reply thread from Thread options (${width} wide): the pane closes, its anchor stays`, async () => {
    const { app, anchor, f } = await fixture(width);
    await app.press(`id:reply:${anchor.id}`);
    await app.waitFor(pane);
    await app.type(`${pane} >> id:composer`, "Tell me more");
    await app.press(`${pane} >> id:send`);
    await app.waitFor("text:New agent reply");
    await app.waitFor(`id:replies:${anchor.id}`);
    await app.press("id:reply-thread-actions");
    await app.press("id:reply-thread-delete:reply-room");
    // The confirmation mounts over the thread, in either layout.
    await app.waitFor("id:delete-space-thread-confirm");
    expect(app.shows("id:delete-space-thread >> text:Delete This Thread?")).toBe(true);
    expect(app.shows("id:delete-space-thread >> text:/The message it replies to stays/")).toBe(true);
    await app.press("id:delete-space-thread-confirm");
    await app.waitFor(pane, { state: "gone" });
    await app.waitFor("id:delete-space-thread", { state: "gone" });
    expect(f.state.events.has("acme/reply-room")).toBe(false);
    expect(f.state.log.filter(r => r.method === "DELETE").map(r => r.path)).toEqual(["/v1/spaces/acme/rooms/reply-room"]);
    // The live anchor stays in the room, without its reply summary; deleting here explains nothing.
    expect(app.shows("text:The anchor response")).toBe(true);
    expect(app.shows(`id:replies:${anchor.id}`)).toBe(false);
    expect(app.shows("id:notice")).toBe(false);
    expect(app.shows("text:New agent reply")).toBe(false);
  });
}

test("a member's thread and room header menus keep Mute and Archive without owner actions", async () => {
  const { app, anchor } = await fixture(1300, "bob");
  await app.press(`id:reply:${anchor.id}`);
  await app.waitFor("id:reply-thread-actions");
  expect(app.shows("id:thread-icon-menu")).toBe(false);
  expect(app.shows("id:room-icon-menu")).toBe(false);
  await app.press("id:reply-thread-actions");
  await app.waitFor("id:reply-thread-archive:reply-room");
  expect(app.shows("id:reply-thread-mute:reply-room")).toBe(true);
  expect(app.shows("id:reply-thread-icon:reply-room")).toBe(false);
  expect(app.shows("id:reply-thread-delete:reply-room")).toBe(false);
  await app.keyboard.press("escape");
  await app.press("id:room-header-actions");
  await app.waitFor("id:room-header-archive:lobby");
  expect(app.shows("id:room-header-mute:lobby")).toBe(true);
  expect(app.shows("id:room-header-rename:lobby")).toBe(false);
  expect(app.shows("id:room-header-icon:lobby")).toBe(false);
  expect(app.shows("id:room-header-delete:lobby")).toBe(false);
});

test("opening a reply thread keeps the room composer usable side-by-side and shows a close-to-post affordance when narrow", async () => {
  const { app, anchor, f, sends } = await fixture(1300);
  await app.type("id:composer", "Room draft before thread");
  await app.press(`id:reply:${anchor.id}`);
  await app.waitFor("id:thread-aside");
  // Both composers are visible side-by-side with their own drafts.
  expect(app.shows("id:room-composer >> id:composer")).toBe(true);
  expect(app.value("id:room-composer >> id:composer")).toBe("Room draft before thread");
  expect(app.value("id:thread-aside >> id:composer")).toBe("");

  // Type in the thread, then post from the room composer without closing the thread or losing the thread draft.
  await app.type("id:thread-aside >> id:composer", "Thread draft kept");
  await app.press("id:room-composer >> id:send");
  await app.waitFor("text:Room draft before thread");
  expect(app.shows("id:thread-aside")).toBe(true);
  expect(app.value("id:thread-aside >> id:composer")).toBe("Thread draft kept");
  expect(f.state.events.get("acme/lobby")!.some(e => e.text === "Room draft before thread")).toBe(true);
  expect(sends.length).toBe(0);

  // Sending from the thread composer posts to the thread, not the room.
  await app.press("id:thread-aside >> id:send");
  await app.waitFor("id:thread-transcript >> text:Thread draft kept");
  expect(sends[0]).toMatchObject({ reply_to: anchor.id, text: "Thread draft kept" });

  // Owner thread header has one merged menu (Change icon, Mute, Archive, Delete) and no separate icon menu.
  expect(app.shows("id:thread-icon-menu")).toBe(false);
  await app.press("id:reply-thread-actions");
  await app.waitFor("id:reply-thread-icon:reply-room");
  expect(app.shows("id:reply-thread-mute:reply-room")).toBe(true);
  expect(app.shows("id:reply-thread-archive:reply-room")).toBe(true);
  expect(app.shows("id:reply-thread-delete:reply-room")).toBe(true);
  await app.keyboard.press("escape");

  // Narrow width: the thread modal covers the room and offers "Close thread to post in #lobby".
  await app.setViewport(760, 840);
  await app.waitFor("id:thread-dialog");
  await app.waitFor("id:close-thread-to-post");
  expect(app.shows("text:Close thread to post in #lobby")).toBe(true);
  await app.press("id:close-thread-to-post");
  await app.waitFor("id:thread-dialog", { state: "gone" });
  expect(app.shows("id:room-composer >> id:composer")).toBe(true);
});

test("legacy messages still render and cancelling Forward sends nothing; modern attribution and no-reply activity are visible", async () => {
  const { app, f } = await fixture();
  const old = f.state.events.get("acme/lobby")![0]!;
  expect(app.shows(`id:via-metro:${old.id}`)).toBe(false);
  expect(app.shows(`id:replies:${old.id}`)).toBe(false);
  await app.press(`id:forward:${old.id}`);
  await app.waitFor("id:forward-dialog");
  await app.keyboard.press("escape");
  await app.waitFor("id:forward-dialog", { state: "gone" });
  expect(f.posts().some(p => p.path === "/v1/forward")).toBe(false);
  const modern = f.post("acme/lobby", { kind: "message", actor: "bob", actor_id: "bob", text: "A message from Chat", via: "metro",
    forwarded: { author_name: "Alex", author_kind: "person", sent_at: date, same_space: { room_id: "lobby", event_id: old.id } },
  } as any);
  await app.waitFor(`id:via-metro:${modern.id}`);
  expect(app.shows("label:Forwarded from Alex in #lobby")).toBe(true);
  const time = `id:forwarded-time:${modern.id}`;
  expect(app.shows(time)).toBe(true);
  expect(app.texts()).toContain("· 12:00");
  expect(app.shows("label:/12:00:00 \\(UTC\\)$/")).toBe(true);
  f.post("acme/lobby", { kind: "activity", actor: "agent", text: "",
    activity: { id: "no-reply", name: "Coder", source: "agent", phase: "completed", outcome: "no_reply" },
  } as any);
  await app.waitFor(`id:forwarded-time:${modern.id}`);
  expect(app.shows("text:Coder chose not to reply")).toBe(false);
  expect(app.shows("id:activity:no-reply")).toBe(false);
});

test("focused message rows support R for reply and F for forward", async () => {
  const { app, anchor } = await fixture();
  const focusRow = async () => {
    await app.press(`id:react:${anchor.id}`);
    await app.keyboard.press("escape");
    await app.keyboard.press("shift+tab"); // First toolbar item → its message.
  };
  await focusRow();
  await app.keyboard.press("f");
  await app.waitFor("id:forward-dialog");
  await app.keyboard.press("escape");
  await app.waitFor("id:forward-dialog", { state: "gone" });
  await app.wait(50); // Focus returns after the dialog leaves the host's focus stack.
  await app.keyboard.press("r");
  await app.waitFor(`id:anchor:${anchor.id}`);
});

test("wire fields tolerate legacy and malformed metadata; deleted-agent notice binds to the exact quoted event", () => {
  const base = { id: 42, actor: "Alice", kind: "message", text: "Hello" };
  expect(decodeEvent(base)).toEqual(base);
  expect(decodeEvent({ ...base, reply_to: -1, replies: { count: 2 }, forwarded: { author_kind: "agent" } })).toEqual(base);
  const posted = {
    ...base, actor_id: "alice", created_at: date, audience: "room", mentions: [], reply_to: 7,
    addressing_note: { kind: "reply_agent_unavailable", message: "That agent has left this Space." },
  };
  const sent = { kind: "space", text: "Hello", reply: { eventId: 7, askAgent: true } } as const;
  expect(readPostedNotes(posted, sent)).toMatchObject({ replyTo: 7, addressing: posted.addressing_note });
  expect(readPostedNotes({ ...posted, reply_to: 8 }, sent)).toBe(null);
  expect(readPostedNotes(posted, { ...sent, reply: { ...sent.reply, askAgent: false } })).toBe(null);
});

test("Escape closes one thing at a time: the inspector's checklist, then the thread pane, then the inspector", async () => {
  const { app, anchor } = await fixture();
  await app.press(`id:react:${anchor.id}`);
  await app.keyboard.press("escape");
  await app.keyboard.press("right");
  await app.keyboard.press("enter");
  await app.waitFor(`id:thread-aside >> id:anchor:${anchor.id}`);
  await app.press("id:inspector-toggle");
  await app.waitFor("id:inspector");
  await app.press("id:inspector-settings-open");
  await app.waitFor("id:inspector-settings");
  await app.keyboard.press("escape");
  await app.waitFor("id:inspector-settings", { state: "gone" });
  expect(app.shows("id:thread-aside")).toBe(true);
  expect(app.shows("id:inspector")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitFor("id:thread-aside", { state: "gone" });
  expect(app.shows("id:inspector")).toBe(true);
  await app.press("id:inspector-tab:tools"); // out of the message box; Usage may be in More tabs
  await app.keyboard.press("escape");
  await app.waitFor("id:inspector", { state: "gone" });
  expect(app.shows("id:inspector-strip")).toBe(true);
});

test("with a thread pane open, the keyboard reaches the inspector's strip after the thread's composer", async () => {
  const { app, anchor } = await fixture();
  await app.press(`id:reply:${anchor.id}`);
  await app.waitFor(`id:thread-aside >> id:anchor:${anchor.id}`);
  await app.waitFor("id:inspector-fact:runs >> text:No active runs");
  // Views come in focus order: the thread's composer (its Ask Agent) before the strip.
  const texts = app.texts();
  const ask = texts.lastIndexOf("Ask Agent");
  const strip = texts.indexOf("No active runs");
  expect(ask).toBeGreaterThan(-1);
  expect(strip).toBeGreaterThan(ask);
  expect(app.shows("id:thread-aside >> id:inspector-strip")).toBe(false);
});
