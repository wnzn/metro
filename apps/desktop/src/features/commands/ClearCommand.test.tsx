// /clear: permanently deletes the history of the Chat conversation it's typed in (the main
// Chat, or one Chat thread), after a confirmation. Chat only: Space rooms and threads and DMs
// never offer or accept it. Real NSH engine, fake server.

import { expect, open, test } from "nsh/test";
import { BASE, TOKENS, world } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";
import { commandSuggestions, parseCommand } from "./registry";

type F = ReturnType<typeof world>;

async function signIn(f: F, width = 1200) {
  const app = await open("../../../App.tsx", { modules: launched(), network: f.network as any, platform: "linux", width, height: 840 });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:chat-view");
  return app;
}

const clears = (f: F) => f.posts().filter(p => p.path.startsWith("/v1/chat/clear"));
const sent = (f: F) => f.posts().filter(p => p.path.startsWith("/v1/chat/messages") || p.path.includes("/rooms/") && p.path.endsWith("/messages"));

function chatWith(...texts: string[]) {
  const f = world();
  f.state.events.set("chat:alice", []);
  for (const text of texts) f.post("chat:alice", { kind: "message", actor: "alice", actor_id: "alice", text });
  return f;
}

test("/clear belongs to Chat only: offered and accepted there, never in rooms, threads or DMs", () => {
  expect(parseCommand("/clear", "chat")?.command?.name).toBe("clear");
  for (const place of ["room", "thread"] as const) {
    expect(parseCommand("/clear", place)?.command).toBeUndefined();
    expect(commandSuggestions("/", place).map(c => c.name)).toEqual(["compact"]);
    expect(commandSuggestions("/cl", place)).toEqual([]);
  }
  expect(commandSuggestions("/", "chat").map(c => c.name)).toEqual(["compact", "clear"]);
  expect(commandSuggestions("/cl", "chat").map(c => c.name)).toEqual(["clear"]);
  expect(commandSuggestions("/clear", "chat")).toEqual([]);
  expect(parseCommand("/clear", "chat")?.command?.validate("")).toBe(null);
  expect(parseCommand("/clear now", "chat")?.command?.validate("now")).toBe("Type /clear on its own.");
});

test("the main Chat: /clear asks first, keeps the draft until confirmed, then empties the transcript", async () => {
  const f = chatWith("remember the bluefin", "and the tuna");
  const app = await signIn(f);
  await app.waitFor("text:and the tuna");
  await app.type("id:composer", "/");
  await app.waitFor("id:command-option:clear");
  await app.type("id:composer", "clear");
  await app.submit("id:composer");
  await app.waitFor("id:confirm-command");
  await app.waitFor("text:Delete All Messages in This Chat?");
  // Nothing is sent, and the transcript and the draft are as they were.
  expect(clears(f)).toHaveLength(0);
  expect(app.value("id:composer")).toBe("/clear");
  expect(app.shows("text:and the tuna")).toBe(true);
  // Cancel leaves everything as it was.
  await app.press("id:confirm-command-cancel");
  await app.waitFor("id:confirm-command", { state: "gone" });
  expect(clears(f)).toHaveLength(0);
  expect(app.value("id:composer")).toBe("/clear");
  expect(app.shows("text:and the tuna")).toBe(true);

  await app.submit("id:composer");
  await app.waitFor("id:confirm-command");
  await app.press("id:confirm-command-confirm");
  await app.waitFor("id:confirm-command", { state: "gone" });
  await app.waitFor("text:Chat cleared");
  expect(clears(f).map(p => [p.path, p.body])).toEqual([["/v1/chat/clear", {}]]);
  expect(app.shows("text:and the tuna")).toBe(false);
  expect(app.shows("text:remember the bluefin")).toBe(false);
  expect(app.value("id:composer")).toBe("");
  // The command was never a message.
  expect(sent(f)).toHaveLength(0);
  // The server says so too: only the marker is left, and it is never a line.
  expect(f.state.events.get("chat:alice")!.map(e => e.kind)).toEqual(["chat_cleared"]);
  expect(app.shows("text:chat_cleared")).toBe(false);
});

test("a Chat thread: /clear names the thread and leaves the main Chat and its messages alone", async () => {
  const f = chatWith("main words stay");
  f.state.chatThreads.set("alice", [{ id: "ct-side", title: "Side" }]);
  f.state.events.set("chat:alice:ct-side", []);
  f.post("chat:alice:ct-side", { kind: "message", actor: "alice", actor_id: "alice", text: "thread words go" });
  const app = await signIn(f);
  await app.waitFor("id:chat-thread:ct-side");
  await app.press("id:chat-thread:ct-side");
  await app.waitFor("text:thread words go");
  await app.type("id:composer", "/clear");
  await app.submit("id:composer");
  await app.waitFor("text:Delete All Messages in This Thread?");
  await app.press("id:confirm-command-confirm");
  await app.waitFor("text:Thread cleared");
  expect(clears(f).map(p => [p.path, p.body])).toEqual([["/v1/chat/clear?thread=ct-side", {}]]);
  expect(app.shows("text:thread words go")).toBe(false);
  expect(f.state.events.get("chat:alice:ct-side")!.map(e => e.kind)).toEqual(["chat_cleared"]);
  expect(f.state.events.get("chat:alice")!.map(e => e.text)).toEqual(["main words stay"]);
  await app.press("id:nav-chat");
  await app.waitFor("text:main words stay");
});

test("clearing the main Chat keeps a reply thread's anchor as a tombstone, and the thread's own words", async () => {
  const f = chatWith("the anchor words", "other words");
  const anchor = f.state.events.get("chat:alice")![0]!;
  f.state.chatThreads.set("alice", [{ id: "ct-reply", title: "Replies", anchor_event_id: anchor.id }]);
  f.state.events.set("chat:alice:ct-reply", []);
  f.post("chat:alice:ct-reply", { kind: "message", actor: "alice", actor_id: "alice", text: "inside the thread" });
  const app = await signIn(f);
  await app.waitFor("text:other words");
  await app.type("id:composer", "/clear");
  await app.submit("id:composer");
  await app.press("id:confirm-command-confirm");
  await app.waitFor("text:Chat cleared");
  expect(app.shows("text:other words")).toBe(false);
  expect(app.shows("text:the anchor words")).toBe(false);
  expect(f.state.events.get("chat:alice")!.map(e => e.kind)).toEqual(["deleted", "chat_cleared"]);
  expect(f.state.events.get("chat:alice:ct-reply")!.map(e => e.text)).toEqual(["inside the thread"]);
});

test("another window's clear empties an open Chat on the next poll", async () => {
  const f = chatWith("a message to lose");
  const app = await signIn(f);
  await app.waitFor("text:a message to lose");
  f.state.events.set("chat:alice", []);
  f.post("chat:alice", { kind: "chat_cleared", actor: "alice", actor_id: "alice", text: JSON.stringify({ tombstones: [] }) });
  await app.clock?.runFor(20_000);
  await app.waitFor("text:a message to lose", { state: "gone" });
  // And what is sent afterwards shows as usual.
  await app.type("id:composer", "a fresh start");
  await app.press("id:send");
  await app.waitFor("text:a fresh start");
});

test("a refusal keeps the draft and says why; a conversation that is busy is not cleared", async () => {
  const f = chatWith("still here");
  const key = `POST ${BASE}/v1/*`;
  const post = f.network[key]!;
  f.network[key] = req => new URL(req.url).pathname === "/v1/chat/clear"
    ? { status: 409, body: { error: "Wait for the current reply to finish", code: "reply_running" } }
    : post(req);
  const app = await signIn(f);
  await app.type("id:composer", "/clear");
  await app.submit("id:composer");
  await app.press("id:confirm-command-confirm");
  await app.waitFor("text:Wait for the current reply to finish.");
  expect(app.value("id:composer")).toBe("/clear");
  expect(app.shows("text:still here")).toBe(true);
});

test("/clear with extra words and /clear in a Space room are not commands that run", async () => {
  const f = chatWith("kept");
  const app = await signIn(f);
  await app.type("id:composer", "/clear everything");
  await app.submit("id:composer");
  await app.waitFor("text:Type /clear on its own.");
  expect(app.shows("id:confirm-command")).toBe(false);
  await app.clear("id:composer");
  await app.press("id:space:acme");
  await app.waitFor("text:hello from bob in acme");
  await app.type("id:composer", "/");
  await app.waitFor("id:command-suggestions");
  expect(app.shows("id:command-option:clear")).toBe(false);
  expect(app.shows("id:command-option:compact")).toBe(true);
  await app.type("id:composer", "clear");
  await app.submit("id:composer");
  await app.waitFor("text:Unknown command /clear. To send text that starts with /, begin with //.");
  expect(app.shows("id:confirm-command")).toBe(false);
  expect(clears(f)).toHaveLength(0);
  expect(sent(f)).toHaveLength(0);
});
