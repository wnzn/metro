import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, TOKENS, world } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";
import { libraryWorld } from "../library/test/fixtures";
import { parseMetroUrl, readRefs } from "../../api/refs";
import type { RoomEvent } from "../../api/client";
import { pickRef, refSuggestion, removeRef, updateRefDraft, wireRefs } from "./draft";
import type { RefDraft } from "./draft";
import { refPieces } from "./sent";

const design = { kind: "space" as const, id: "s_design", name: "Design" };
const utf8 = (s: string) => new TextEncoder().encode(s).length;

test("a pick binds #Name; edits keep untouched tags and drop touched ones", () => {
  const empty: RefDraft = { text: "ask #De", anchors: [] };
  const typed = refSuggestion(empty, 7);
  expect(typed).toEqual({ start: 4, end: 7, query: "De" });
  const picked = pickRef(empty, typed!, design)!;
  expect(picked.draft.text).toBe("ask #Design ");
  expect(picked.caret).toBe(12);
  expect(picked.draft.anchors).toEqual([{ start: 4, end: 11, literal: "#Design", kind: "space", id: "s_design" }]);
  // Typing after the tag shifts nothing; typing before shifts it.
  const after = updateRefDraft(picked.draft, "ask #Design now");
  expect(after.anchors[0]!.start).toBe(4);
  const before = updateRefDraft(after, "please ask #Design now");
  expect(before.anchors[0]!.start).toBe(11);
  // Editing the label unbinds it: never retargeted.
  expect(updateRefDraft(before, "please ask #Desig now").anchors).toEqual([]);
  // Not a tag: a Markdown heading, a word's #, inside a tag.
  expect(refSuggestion({ text: "# Title", anchors: [] }, 2)).toBe(null);
  expect(refSuggestion({ text: "C#", anchors: [] }, 2)).toBe(null);
  expect(refSuggestion(picked.draft, 8)).toBe(null);
  expect(removeRef(picked.draft, 4)).toEqual({ text: "ask ", anchors: [] });
});

test("tags are sent as UTF-8 byte ranges of exactly what is sent", () => {
  const picked = pickRef({ text: "  🌿 see ", anchors: [] }, { start: 8, end: 8 }, design)!;
  const text = picked.draft.text; // "  🌿 see #Design "
  const sent = text.trim();
  const from = text.length - text.trimStart().length;
  expect(wireRefs(picked.draft, from, sent)).toEqual([
    { kind: "space", id: "s_design", start: utf8("🌿 see "), end: utf8("🌿 see #Design") },
  ]);
  // A tag outside what is sent, or a changed draft, sends nothing.
  expect(wireRefs(picked.draft, from, "🌿")).toBe(null);
  expect(wireRefs({ ...picked.draft, text: "changed" }, 0, "changed")).toBe(null);
});

test("stored refs and agent links read as chips, never from code or malformed data", () => {
  const text = "see #Design";
  expect(readRefs([{ kind: "space", id: "s_design", start: 4, end: 11 }], text)).toEqual([
    { kind: "space", id: "s_design", start: 4, end: 11, literal: "#Design" },
  ]);
  expect(readRefs([{ kind: "space", id: "s_design", start: 3, end: 11 }], text)).toBe(undefined);
  expect(readRefs([{ kind: "bogus", id: "x", start: 4, end: 11 }], text)).toBe(undefined);
  expect(parseMetroUrl("metro:file/as_1")).toEqual({ kind: "file", id: "as_1" });
  expect(parseMetroUrl("https://x")).toBe(null);
  const agent: RoomEvent = {
    id: 1, kind: "agent", actor: "agent",
    text: "Here: [the spec](metro:file/as_spec) and `[code](metro:page/pg_x)`, [bad](metro:nope/1).",
  };
  expect(refPieces(agent).map(p => [p.kind, p.id, p.literal])).toEqual([["file", "as_spec", "the spec"]]);
  // A person's message never turns link text into chips.
  expect(refPieces({ ...agent, kind: "message" })).toEqual([]);
});

async function signedIn(f: ReturnType<typeof world>, network = f.network): Promise<App> {
  const app = await open("../../../App.tsx", { modules: launched(), network: network as any, platform: "linux", width: 1200, height: 800 });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:chat-view");
  return app;
}

test("in Chat, # lists Spaces; a pick is a chip and is sent as a ref with its byte range", async () => {
  const f = world();
  f.state.events.set("chat:alice", []);
  const app = await signedIn(f);
  await app.type("id:composer", "post to #Ac");
  await app.waitFor("id:tag-option:space:acme");
  await app.press("id:tag-option:space:acme");
  await app.waitFor("id:tag-chip:space:acme");
  expect(app.shows("id:tag-picker")).toBe(false);
  await app.press("id:send");
  await app.waitFor("id:ref-token:" + String(f.state.events.get("chat:alice")![0]?.id ?? 0) + ":0");
  const sent = f.state.log.find(l => l.method === "POST" && l.path.startsWith("/v1/chat/messages"))!;
  expect(sent.body.text).toBe("post to #Acme");
  expect(sent.body.refs).toEqual([{ kind: "space", id: "acme", start: 8, end: 13 }]);
  // The draft is retired and its tags with it.
  expect(app.shows("id:tag-chips")).toBe(false);
});

test("in a Space room, the # button lists that Space's items; a refused tag keeps the draft", async () => {
  const f = world();
  const base = f.network[`POST ${BASE}/v1/*`]!;
  let refuse = true;
  f.network[`POST ${BASE}/v1/*`] = req => refuse && new URL(req.url).pathname.endsWith("/messages") && JSON.parse(req.body ?? "{}").refs
    ? { status: 409, body: { error: "an item you tagged isn't available here any more or was renamed; tag it again" } }
    : base(req);
  const app = await signedIn(f);
  await app.press("id:space:acme");
  await app.waitFor("text:hello from bob in acme");
  await app.type("id:composer", "see ");
  await app.press("id:tag");
  await app.waitFor("id:tag-option:file:as_spec");
  expect(app.shows("id:tag-option:space:acme")).toBe(false);
  await app.press("id:tag-option:file:as_spec");
  await app.waitFor("id:tag-chip:file:as_spec");
  await app.press("id:send");
  await app.waitFor("text:An item you tagged isn't available here any more, or was renamed. Remove it or tag it again with #. Nothing was sent.");
  expect(app.shows("id:tag-chip:file:as_spec")).toBe(true);
  refuse = false;
  await app.press("id:send");
  await app.waitFor("id:tag-chips", { state: "gone" });
  const sent = f.state.log.filter(l => l.method === "POST" && l.path.endsWith("/messages")).at(-1)!;
  expect(sent.body.refs).toEqual([{ kind: "file", id: "as_spec", start: 4, end: 13 }]);
});

test("an agent's tagged image (and an attached image) is a chip and an inline preview read through the Library; one the reader can't open shows its name only", async () => {
  const w = libraryWorld();
  const spec = w.addAsset("bob", "acme", "spec.png", "PNG-BYTES");
  const hidden = w.addAsset("bob", null, "private.png", "PNG-BYTES");
  const ev = w.f.post("acme/lobby", {
    kind: "agent", actor: "agent",
    text: `See [the spec](metro:file/${spec.id}) and [bob's](metro:file/${hidden.id}).`,
  });
  const shot = w.addAsset("bob", "acme", "shot.png", "PNG-BYTES");
  const attached = w.f.post("acme/lobby", {
    kind: "message", actor: "bob", actor_id: "bob", text: "a screenshot",
    attachments: [{ asset_id: shot.id, name: "shot.png", mime_type: "image/png", kind: "png", size_bytes: 9 }],
  } as any);
  const app = await open("../../../App.tsx", { modules: launched(), network: w.network as any, platform: "linux", width: 1200, height: 800 });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:space:acme");
  await app.press("id:space:acme");
  await app.waitFor(`label:the spec, File. Open.`);
  await app.waitFor(`label:bob's, File. Unavailable.`);
  expect(app.shows(`label:bob's, File. Open.`)).toBe(false);
  // The raw link never shows.
  expect(app.texts().join(" ")).not.toContain("metro:");
  await app.waitFor(`id:ref-images:${ev.id}`);
  const reads = w.l.log.filter((r: { path: string }) => r.path === `/v1/library/assets/${spec.id}/content`);
  expect(reads.length).toBe(1);
  expect(w.l.log.some((r: { path: string }) => r.path === `/v1/library/assets/${hidden.id}/content`)).toBe(false);
  // An attached image previews the same way.
  await app.waitFor(`id:ref-images:${attached.id}`);
});

test("Chat keeps a tagged image's name, not its preview, after Space access ends during loading", async () => {
  const w = libraryWorld();
  const app = await signedIn(w.f, w.network);
  const file = w.addAsset("bob", "acme", "shot.png", "PNG-BYTES");
  // The fake answers the authorized request late, even after a newer
  // membership read says the Space is gone.
  w.delayContent(12_000);
  const event = w.f.post("chat:alice", {
    kind: "agent", actor: "agent", text: `See [the screenshot](metro:file/${file.id}).`,
  });
  await app.waitUntil(() => w.l.log.some(r => r.path === `/v1/library/assets/${file.id}/content`));
  expect(app.shows("label:shot.png. Loading preview.")).toBe(true);
  w.f.state.spaces.get("acme")!.members.delete("alice");
  await app.waitFor("label:the screenshot, File. Unavailable.", { timeout: 15_000 });
  await app.wait(3_000);
  expect(app.shows(`id:ref-images:${event.id}`)).toBe(false);
});
