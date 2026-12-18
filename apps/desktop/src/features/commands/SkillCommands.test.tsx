// Skill commands (Metro 0.7.7): the / list offers Metro's commands first and
// then the enabled runner and project skills; `/name input` and `/skill
// [project:]name input` send the text as typed with `skill`; a refused skill
// keeps the draft; a message's skill shows as a badge. Real NSH engine
// against the shared fake server, with the new routes stubbed here.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, TOKENS, world } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";
import { decodeEvent } from "../../api/client";
import { parseSkillList } from "../../api/skills";
import type { SkillList } from "../../api/skills";
import { resolveSkillDraft, slashSuggestions } from "./skillCommands";
import type { SkillListState } from "./skillCommands";

type F = ReturnType<typeof world>;

const LIST = {
  skills: [
    { name: "review", description: "Review a change.", source: "runner", command: "review" },
    { name: "compact", description: "A skill named like a built-in.", source: "runner", command: null },
    { name: "review", description: "The project's own review.", source: "project", command: null },
    { name: "lint", description: "Lint the project.", source: "project", command: "lint" },
  ],
  project: { available: true, reason: null },
};
const ready = (v: unknown = LIST): SkillListState => ({ state: "ready", list: parseSkillList(v) as SkillList });

// ---------------------------------------------------------------- pure parts

test("the skill list is read strictly; an event's skill decodes", () => {
  const list = parseSkillList({ skills: [...LIST.skills, { name: "Bad Name", source: "runner", command: "x" }, { name: "ok", source: "weird", command: "../x" }], project: { available: false, reason: "timeout" } })!;
  expect(list.skills.map(s => `${s.source}:${s.name}:${s.command}`)).toEqual([
    "runner:review:review", "runner:compact:null", "project:review:null", "project:lint:lint", "runner:ok:null",
  ]);
  expect(list.project).toEqual({ available: false, reason: "timeout" });
  expect(parseSkillList({})).toBe(null);
  expect(decodeEvent({ id: 1, kind: "message", actor: "Alice", text: "/lint now", skill: { name: "lint", source: "project" } })?.skill).toEqual({ name: "lint", source: "project" });
  expect(decodeEvent({ id: 2, kind: "message", actor: "Alice", text: "/x", skill: { name: "../x" } })?.skill).toBeUndefined();
  expect(decodeEvent({ id: 3, kind: "agent", actor: "agent", text: "x", skill: { name: "lint" } })?.skill).toBeUndefined();
});

test("Metro's commands keep their names; collisions and the generic form", () => {
  const skills = ready();
  // Built-ins win: /compact is Metro's even with a skill of that name.
  expect(resolveSkillDraft("/compact focus", "chat", skills)).toBe(null);
  expect(resolveSkillDraft("/skill compact go", "chat", skills)).toEqual({ kind: "skill", skill: { name: "compact", source: "runner" }, entry: parseSkillList(LIST)!.skills[1] });
  // /review is the runner's; the project's same-named skill only by its generic form.
  expect(resolveSkillDraft("/review the login flow", "room", skills)).toMatchObject({ kind: "skill", skill: { name: "review", source: "runner" } });
  expect(resolveSkillDraft("/skill project:review it", "thread", skills)).toMatchObject({ kind: "skill", skill: { name: "review", source: "project" } });
  expect(resolveSkillDraft("/lint", "chat", skills)).toMatchObject({ kind: "skill", skill: { name: "lint", source: "project" } });
  // /skill lint names a runner skill: there is none, and the hint says how to reach the project's.
  expect(resolveSkillDraft("/skill lint", "chat", skills)).toEqual({ kind: "problem", hint: "There's no runner skill named lint here. Use /skill project:lint for the project's." });
  // /skill project:compact names a project skill; only a runner one exists: point to the runner's form.
  expect(resolveSkillDraft("/skill project:compact", "chat", skills)).toEqual({ kind: "problem", hint: "There's no project skill named compact here. Use /skill compact for the runner's." });
  expect(resolveSkillDraft("/skill project:nothing", "chat", skills)).toEqual({ kind: "problem", hint: "No skill named nothing is turned on here." });
  expect(resolveSkillDraft("/skill", "chat", skills)?.kind).toBe("problem");
  expect(resolveSkillDraft("/skill Bad", "chat", skills)?.kind).toBe("problem");
  // The runner's name rule: no double hyphen, no edge hyphen (the server refuses them).
  expect(resolveSkillDraft("/skill a--b", "chat", { state: "loading" })?.kind).toBe("problem");
  expect(resolveSkillDraft("/skill -ab", "chat", { state: "loading" })?.kind).toBe("problem");
  expect(resolveSkillDraft("/skill a-b", "chat", { state: "loading" })?.kind).toBe("skill");
  expect(resolveSkillDraft("/nope", "chat", skills)).toBe(null);
  expect(resolveSkillDraft("//review", "chat", skills)).toBe(null);
  // Not read yet: the generic form still sends (the server checks); a bare name waits.
  expect(resolveSkillDraft("/skill deploy", "chat", { state: "loading" })).toEqual({ kind: "skill", skill: { name: "deploy", source: "runner" }, entry: null });
  expect(resolveSkillDraft("/deploy", "chat", { state: "loading" })?.kind).toBe("problem");
  expect(resolveSkillDraft("/deploy", "chat", null)).toBe(null);
});

test("suggestions: commands first, then /skill, slash names, then generic-only skills", () => {
  const skills = ready();
  expect(slashSuggestions("/", "chat", skills).map(s => s.title)).toEqual([
    "/compact [focus]", "/clear", "/skill <name> [input]", "/review", "/lint", "/skill compact", "/skill project:review",
  ]);
  expect(slashSuggestions("/", "room", skills).map(s => s.title)).not.toContain("/clear");
  expect(slashSuggestions("/re", "room", skills).map(s => [s.title, s.note])).toEqual([["/review", "Runner"], ["/skill project:review", "Project"]]);
  expect(slashSuggestions("/co", "chat", skills).map(s => s.title)).toEqual(["/compact [focus]", "/skill compact"]);
  expect(slashSuggestions("/skill ", "chat", skills).map(s => s.insert)).toEqual([
    "/skill review ", "/skill compact ", "/skill project:review ", "/skill project:lint ",
  ]);
  expect(slashSuggestions("/skill project:", "chat", skills).map(s => s.title)).toEqual(["/skill project:review", "/skill project:lint"]);
  expect(slashSuggestions("/review now", "chat", skills)).toEqual([]);
  // Without skills only Metro's commands.
  expect(slashSuggestions("/", "chat", ready({ skills: [], project: {} })).map(s => s.title)).toEqual(["/compact [focus]", "/clear"]);
});

// ---------------------------------------------------------------- the app

/** The fake server plus the skill list and a message POST that records and echoes `skill`. */
function serve(f: F, opts: { list?: unknown; refuse?: boolean; plain?: { status: number; text: string } } = {}) {
  let list: object = (opts.list ?? LIST) as object;
  const posts: { path: string; body: any }[] = [];
  const reads: string[] = [];
  const get = f.network[`GET ${BASE}/v1/*`]!;
  f.network[`GET ${BASE}/v1/*`] = (req: any) => {
    const path = new URL(req.url).pathname;
    if (path === "/v1/chat/skills" || /^\/v1\/spaces\/[^/]+\/skills$/.test(path)) {
      reads.push(path);
      return { status: 200, body: list };
    }
    return get(req);
  };
  const post = f.network[`POST ${BASE}/v1/*`]!;
  f.network[`POST ${BASE}/v1/*`] = (req: any) => {
    const path = new URL(req.url).pathname;
    if (!path.endsWith("/messages")) return post(req);
    const body = JSON.parse(req.body ?? "{}");
    posts.push({ path, body });
    if (opts.plain) return { status: opts.plain.status, body: opts.plain.text, headers: { "content-type": "text/plain" } };
    if (opts.refuse && body.skill) return { status: 409, body: { error: "that skill isn't available here now", code: "skill_unavailable" } };
    const answer = post(req) as any;
    if (body.skill) {
      const scope = path === "/v1/chat/messages" ? "chat:alice" : `acme/${path.split("/")[5]}`;
      const mine = [...(f.state.events.get(scope) ?? [])].reverse().find(e => e.kind === "message");
      if (mine) (mine as any).skill = body.skill;
    }
    return answer;
  };
  return { posts, reads, setList: (next: object) => { list = next; } };
}

async function signIn(f: F, user = "alice"): Promise<App> {
  const app = await open("../../../App.tsx", { modules: launched(), network: f.network as any, platform: "linux", width: 1200, height: 840,
    localeSettings: { timeZone: "UTC", hourCycle: "h23" } });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS[user]!);
  await app.press("id:connect");
  await app.waitFor("id:composer");
  return app;
}

test("Chat: / lists commands and skills with their source; /review sends as typed with its skill and shows a badge", async () => {
  const f = world();
  f.state.events.set("chat:alice", []);
  const { posts, reads } = serve(f);
  const app = await signIn(f);
  await app.type("id:composer", "/");
  await app.waitFor("id:command-option:skill:runner:review");
  expect(reads).toEqual(["/v1/chat/skills"]);
  expect(app.shows("id:command-option:compact")).toBe(true);
  await app.waitFor("label:/review (Runner skill) — Review a change.");
  await app.waitFor("label:/skill project:review (Project skill) — The project's own review.");
  expect(app.shows("text:Commands and Skills")).toBe(true);
  // Picking one fills the draft; the rest of the message is its input.
  await app.press("id:command-option:skill:runner:review");
  expect(app.value("id:composer")).toBe("/review ");
  await app.type("id:composer", "the login flow");
  await app.waitFor("id:skill-hint");
  expect(app.shows("id:run-command")).toBe(false);
  await app.submit("id:composer");
  await app.waitUntil(() => posts.length === 1);
  expect(posts[0]!.path).toBe("/v1/chat/messages");
  expect(posts[0]!.body).toMatchObject({ text: "/review the login flow", skill: { name: "review", source: "runner" } });
  await app.waitUntil(() => app.value("id:composer") === "");
  const mine = f.state.events.get("chat:alice")!.find(e => e.kind === "message")!;
  await app.waitFor(`id:skill:${mine.id} >> text:Runner Skill: review`);
  expect(app.shows("text:/review the login flow")).toBe(true);
  // The list is kept for this conversation: a second / doesn't read it again.
  await app.type("id:composer", "/");
  await app.waitFor("id:command-option:skill:runner:review");
  expect(reads).toHaveLength(1);
});

test("Chat: Metro's /compact wins over a skill of that name; /skill compact runs the skill", async () => {
  const f = world();
  f.state.events.set("chat:alice", []);
  const { posts } = serve(f);
  const app = await signIn(f);
  await app.type("id:composer", "/skill compact tidy up");
  await app.waitFor("id:skill-hint");
  await app.submit("id:composer");
  await app.waitUntil(() => posts.length === 1);
  expect(posts[0]!.body).toMatchObject({ text: "/skill compact tidy up", skill: { name: "compact", source: "runner" } });
  await app.waitUntil(() => app.value("id:composer") === "");
  await app.type("id:composer", "/compact x");
  await app.waitFor("id:run-command");
  expect(app.shows("id:skill-hint")).toBe(false);
});

test("Chat: a skill turned off since keeps the draft and says so; Save Note won't run a skill", async () => {
  const f = world();
  f.state.events.set("chat:alice", []);
  const { posts, reads } = serve(f, { refuse: true });
  const app = await signIn(f);
  await app.type("id:composer", "/lint src");
  await app.waitUntil(() => reads.length === 1);
  await app.waitFor("id:skill-hint");
  await app.submit("id:composer");
  await app.waitFor("text:The lint skill isn't available here now. It may have been turned off or removed. Nothing was sent; your draft was kept.");
  expect(posts).toHaveLength(1);
  expect(app.value("id:composer")).toBe("/lint src");
  expect(f.state.events.get("chat:alice")!.filter(e => e.kind === "message")).toHaveLength(0);
  await app.waitUntil(() => reads.length === 2); // read again after the refusal
  await app.press("id:save-note");
  await app.waitFor("text:Save Note can't run a skill. Send it to your agent, or begin with // to save the text as a note.");
  expect(posts).toHaveLength(1);
});

test("Space room: /skill project:lint sends the typed text with its skill and no Ask Agent flag", async () => {
  const f = world();
  const { posts, reads } = serve(f);
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor("text:hello from bob in acme");
  await app.type("id:composer", "/skill project:");
  await app.waitFor("id:command-option:skill:project:lint:generic");
  expect(reads).toEqual(["/v1/spaces/acme/skills"]);
  await app.press("id:command-option:skill:project:lint:generic");
  await app.type("id:composer", "the parser");
  await app.waitFor("id:skill-hint");
  await app.submit("id:composer");
  await app.waitUntil(() => posts.length === 1);
  expect(posts[0]!.path).toBe("/v1/spaces/acme/rooms/lobby/messages");
  expect(posts[0]!.body).toMatchObject({ text: "/skill project:lint the parser", skill: { name: "lint", source: "project" }, invoke_agent: false });
  const mine = [...f.state.events.get("acme/lobby")!].reverse().find(e => e.kind === "message" && e.actor === "alice")!;
  await app.waitFor(`id:skill:${mine.id} >> text:Project Skill: lint`);
});

test("an older server without skill routes: unknown commands are still refused as before", async () => {
  const f = world();
  f.state.events.set("chat:alice", []);
  const app = await signIn(f);
  await app.type("id:composer", "/review keep");
  await app.submit("id:composer");
  await app.waitFor("text:Unknown command /review. To send text that starts with /, begin with //.");
  expect(app.value("id:composer")).toBe("/review keep");
  expect(f.posts().filter(p => p.path.endsWith("/messages"))).toHaveLength(0);
});

test("Chat: a plain-text refusal of a skill message still shows its text, and keeps the draft", async () => {
  const f = world();
  f.state.events.set("chat:alice", []);
  const { posts } = serve(f, { plain: { status: 413, text: "Failed to buffer the request body: length limit exceeded" } });
  const app = await signIn(f);
  await app.type("id:composer", "/review big");
  await app.waitFor("id:skill-hint");
  await app.submit("id:composer");
  await app.waitFor("text:/Failed to buffer the request body: length limit exceeded/");
  expect(posts).toHaveLength(1);
  expect(app.value("id:composer")).toBe("/review big");
  expect(app.shows("text:/isn't available here now/")).toBe(false);
});

test("Space: saving a skill switch in the Tools tab drops the kept / list, so a newly enabled skill is offered at once", async () => {
  const f = world();
  const { reads, setList } = serve(f, { list: { skills: [], project: { available: true, reason: null } } });
  const caps = { runner: { kind: "registered", name: "Build box", built_in: false, online: true }, reported_at: "2026-11-29T10:00:00Z",
    mcp: { available: true, reason: null }, mcp_servers: [], skills: [{ name: "deploy", description: "Ship it.", enabled: false }], skill_issues: [], can_manage: true };
  for (const method of ["GET", "PATCH"]) {
    const key = `${method} ${BASE}/v1/*`;
    const base = f.network[key]!;
    f.network[key] = (req: any) => new URL(req.url).pathname === "/v1/spaces/acme/capabilities" ? { status: 200, body: caps } : base(req);
  }
  const app = await signIn(f);
  await app.press("id:space:acme");
  await app.waitFor("text:hello from bob in acme");
  await app.type("id:composer", "/");
  await app.waitUntil(() => reads.length === 1);
  expect(app.shows("id:command-option:skill:runner:deploy")).toBe(false);
  await app.clear("id:composer");
  // The owner turns the skill on; the server now lists it.
  setList({ skills: [{ name: "deploy", description: "Ship it.", source: "runner", command: "deploy" }], project: { available: true, reason: null } });
  if (!app.shows("id:inspector")) await app.press("id:inspector-toggle");
  await app.waitFor("id:inspector");
  if (!app.shows("id:inspector-tab:tools")) { await app.press("id:inspector-tabs-more"); await app.press("id:inspector-tabs-more:tools"); }
  else await app.press("id:inspector-tab:tools");
  await app.press("id:tools-skill-toggle:deploy");
  await app.waitUntil(() => app.enabled("id:tools-skill-toggle:deploy"));
  await app.type("id:composer", "/");
  await app.waitFor("id:command-option:skill:runner:deploy");
  expect(reads).toHaveLength(2);
});
