// An agent's reply is never cut short: no fold, no "Show all", every line of a
// 200 KB Markdown reply on screen in order. Thinking and tool activity stay
// collapsed by default; a person's long message keeps its fold. Real NSH
// engine, fake server.

import { expect, open, test } from "nsh/test";
import { BASE, TOKENS, world } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";
import { markdownChunks } from "../../ui/messageMarkdown";

/** About 200 KB: well over 3,000 Markdown nodes with headings, lists, links, code fences and tables. */
export function bigMarkdown(bytes = 200 * 1024) {
  const out: string[] = [];
  let size = 0;
  for (let n = 0; size < bytes; n++) {
    const section = [
      `## Section ${n}`,
      "",
      `Paragraph ${n} with **bold**, *italic*, \`code\` and [a link](https://example.com/${n}).`,
      "",
      ...Array.from({ length: 4 }, (_, i) => `- item ${n}.${i} with \`inline ${i}\``),
      "",
      "```rust",
      ...Array.from({ length: 6 }, (_, i) => `let line_${n}_${i} = ${i};`),
      "```",
      "",
      "| name | value | note |",
      "| --- | --- | --- |",
      ...Array.from({ length: 4 }, (_, i) => `| row ${n}.${i} | ${i} | **n** |`),
      "",
    ].join("\n");
    out.push(section);
    size += section.length + 1;
  }
  out.push("THE-VERY-LAST-LINE");
  return out.join("\n");
}

async function signedIn(width = 1200) {
  const f = world();
  const app = await open("../../../App.tsx", { modules: launched(), network: f.network as any, platform: "linux", width, height: 800 });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:space:acme");
  await app.press("id:space:acme");
  await app.waitFor("text:hello from bob in acme");
  return { f, app };
}

const activity = { id: "run-full", name: "Metro", source: "agent" as const };

test("an agent's 200 KB reply is shown whole, with no fold; thinking and tools stay collapsed", async () => {
  const { f, app } = await signedIn();
  const text = bigMarkdown();
  expect(text.length).toBeGreaterThan(200 * 1024);
  f.post("acme/lobby", { kind: "message", actor: "alice", text: "@agent write it all down", mentions: [{ kind: "agent" }], audience: "agent" } as any);
  f.post("acme/lobby", { kind: "activity", actor: "agent", text: "", activity: { ...activity, phase: "started" } } as any);
  f.post("acme/lobby", { kind: "tool_call", actor: "agent", text: 'workspace.list {"path":"."}', activity } as any);
  f.post("acme/lobby", { kind: "tool_result", actor: "runner", text: "workspace.list ok\nTOOL-OUTPUT-HIDDEN", activity } as any);
  f.post("acme/lobby", { kind: "reasoning_summary", actor: "agent", text: "THINKING-HIDDEN before answering.", activity } as any);
  f.post("acme/lobby", { kind: "activity", actor: "agent", text: "", activity: { ...activity, phase: "completed" } } as any);
  const reply = f.post("acme/lobby", { kind: "agent", actor: "agent", text, activity } as any);
  await app.waitFor(`id:message-body:${reply.id} >> text:Section 0`);
  // Thinking and tool output are collapsed by default.
  expect(app.shows("text:THINKING-HIDDEN")).toBe(false);
  expect(app.shows("text:TOOL-OUTPUT-HIDDEN")).toBe(false);
  // The reply has no fold, no "Show all", and no "showing part" note.
  expect(app.shows(`id:event:${reply.id} >> label:/^Show all/`)).toBe(false);
  expect(app.shows(`id:event:${reply.id} >> label:Show less`)).toBe(false);
  expect(app.shows("text:Showing part")).toBe(false);
  // Its views follow one another: the first, then the rest by part.
  const body = `id:message-body:${reply.id}`;
  expect(app.shows(body)).toBe(true);
  expect(app.shows(`${body}:part:1`)).toBe(true);
  // Every chunk is its own view, in order, with its own first heading and last line on screen,
  // and nothing follows the last.
  const chunks = markdownChunks(text);
  expect(chunks.length).toBeGreaterThan(30);
  for (const [k, chunk] of chunks.entries()) {
    const view = k === 0 ? body : `${body}:part:${k}`;
    expect(app.shows(view)).toBe(true);
    const heading = chunk.match(/^## (Section \d+)/m)?.[1];
    if (heading) expect(app.shows(`${view} >> text:/${heading}/`)).toBe(true);
    const lastLine = chunk.trimEnd().split("\n").at(-1)!;
    const key = lastLine.match(/row \d+\.\d+|let line_\d+_\d+|THE-VERY-LAST-LINE|item \d+\.\d+/)?.[0];
    if (key) expect(app.shows(`${view} >> text:/${key.replace(".", "\\.")}/`)).toBe(true);
  }
  expect(app.shows(`${body}:part:${chunks.length}`)).toBe(false);
  expect(app.shows(`${body}:part:${chunks.length - 1} >> text:THE-VERY-LAST-LINE`)).toBe(true);
  // Copy has the whole text.
  await app.press(`id:copy:${reply.id}`);
  expect(app.clipboard()).toBe(text);
  await app.waitFor(`${body} >> text:Section 0`);
});

test("a thread's result in its parent room is the whole reply too", async () => {
  const { f, app } = await signedIn();
  const text = `Thread "research" (t1) completed:\n${bigMarkdown(60 * 1024)}`;
  const mirror = f.post("acme/lobby", { kind: "thread", actor: "agent", text, activity } as any);
  await app.waitFor(`id:message-body:${mirror.id} >> text:/research/`);
  expect(app.shows(`id:event:${mirror.id} >> label:/^Show all/`)).toBe(false);
  expect(app.shows("text:Showing part")).toBe(false);
});

test("a person's long message keeps its fold", async () => {
  const { f, app } = await signedIn();
  const lines = Array.from({ length: 40 }, (_, i) => `person line ${i}`).join("\n");
  const said = f.post("acme/lobby", { kind: "message", actor: "bob", text: lines } as any);
  await app.waitFor(`id:message-body:${said.id} >> text:/person line 0/`);
  expect(app.shows(`id:event:${said.id} >> label:/^Show all/`)).toBe(true);
  expect(app.shows(`id:message-body:${said.id} >> text:/person line 39/`)).toBe(false);
});
