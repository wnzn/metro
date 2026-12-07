import { TextView } from "nsh/base";
import { expect, open, test } from "nsh/test";
import { BASE, TOKENS, world } from "../../test/fakeServer";
import { launched } from "../../test/launched";
import { CHUNK_BYTES, markdownChunks, messageMarkdown as chunked } from "./messageMarkdown";
import { pageRichText } from "./pageMarkdown";

/** The documents of a message as one: the tests below look at blocks, not chunks. */
const messageMarkdown = (text: string, spans: Parameters<typeof chunked>[1] = []) => {
  const view = chunked(text, spans);
  return { ...view, document: view.documents.length ? { blocks: view.documents.flatMap(d => d.blocks) } : undefined };
};

const span = (source: string, literal: string, from = 0) => {
  const start = source.indexOf(literal, from);
  return { start, end: start + literal.length, literal };
};

test("message Markdown keeps formatting, clamps headings and keeps every table row and column", () => {
  const row = Array(14).fill("one").join(" | ");
  const divider = Array(14).fill("---").join(" | ");
  const source = ["###### Headline", "", "> **Bold** and *italic*", "", "- item with `code`", "", row, divider,
    ...Array(52).fill(row)].join("\n");
  const view = messageMarkdown(source);
  const blocks = view.document!.blocks;
  expect(blocks.map(b => b.type)).toEqual(["heading", "blockquote", "list", "table"]);
  expect(blocks[0]).toMatchObject({ level: 3 });
  expect(JSON.stringify(blocks[1])).toContain('"type":"strong"');
  expect(JSON.stringify(blocks[1])).toContain('"type":"emphasis"');
  expect(JSON.stringify(blocks[2])).toContain('"type":"code"');
  expect(blocks[3]?.type === "table" && blocks[3].head.length).toBe(14);
  expect(blocks[3]?.type === "table" && blocks[3].rows?.length).toBe(52);
  expect(view.plain).toBe(0);
  const tall = messageMarkdown(["one | two", "--- | ---", ...Array(52).fill("one | two")].join("\n"));
  expect(tall.document!.blocks[0]).toMatchObject({ type: "table" });
  const tallTable = tall.document!.blocks[0];
  expect(tallTable?.type === "table" && tallTable.rows?.length).toBe(52);
});

test("only selected spans become inline chips; typed and entity sentinels cannot forge a chip", () => {
  const source = "**@bob** then `@coder` and [*@ada*](https://example.invalid)\n\n```\n@zed\n```\n\n"
    + "Unbound @bob \uE0000\uE001 &#xE000;0&#57345; &\uE000#xE000;0&#57345;";
  const { document } = messageMarkdown(source, ["@bob", "@coder", "@ada", "@zed"].map(s => span(source, s)));
  const encoded = JSON.stringify(document);
  expect(encoded.match(/"name":"mention"/g)?.length).toBe(2);
  expect(encoded).toContain('"type":"strong","content":[{"type":"custom","name":"mention","attributes":{"ordinal":"0"}');
  expect(encoded).toContain('"ordinal":"2"');
  expect(encoded).toContain('"code":"@coder"');
  expect(encoded).toContain('"code":"@zed"');
  expect(encoded).toContain("Unbound @bob");
  expect(encoded).not.toContain('"type":"link"');
  expect(encoded).not.toContain("\uE000");
  expect(encoded).not.toContain("\uE001");
  // A span that doesn't fit the text is ignored; the text itself still shows whole.
  const cut = "**@bo";
  expect(TextView.plainText(messageMarkdown(cut, [span("**@bob**", "@bob")]).document!)).toBe("**@bo");
});

test("HTML is inert, image URLs are dropped, and only safe HTTPS links survive", () => {
  const source = [
    "<img src='https://example.invalid/raw'> <script>not code</script>",
    "",
    "[Secure](https://example.invalid/okay) [No](http://example.invalid/clear) [No](javascript:alert)",
    " [Userinfo](https://alice@example.invalid/) ![Alt](https://example.invalid/pixel)",
    " [Hidden](https://example.invalid/@bob)",
  ].join("\n");
  const encoded = JSON.stringify(messageMarkdown(source, [span(source, "@bob")]).document);
  expect(encoded.match(/"type":"link"/g)?.length).toBe(1);
  expect(encoded).toContain('"url":"https://example.invalid/okay"');
  expect(encoded).not.toContain('"type":"image"');
  expect(encoded).not.toContain("/pixel");
  expect(encoded).not.toContain('"type":"html"');
  expect(encoded).toContain("Alt");
});

test("long, dense and deep messages are shown whole: chunked at block boundaries, plain past rich rendering", () => {
  const sat = "🛰".repeat(20_000);
  const huge = messageMarkdown(sat);
  expect(huge.documents.length).toBeGreaterThan(0);
  expect(huge.documents.map(d => TextView.plainText(d)).join("")).toBe(sat);

  const dense = messageMarkdown("**x**\n\n".repeat(3000));
  expect(dense.plain).toBe(0);
  expect(dense.documents.length).toBeGreaterThan(1);
  expect(dense.document!.blocks.length).toBe(3000);

  // Deeper than rich rendering nests: that chunk shows as plain text, with all of its text.
  const deep = messageMarkdown(`${"> ".repeat(30)}secret`);
  expect(deep.plain).toBe(1);
  expect(TextView.plainText(deep.documents[0]!)).toContain("secret");

  // A mention is still a chip in every chunk, and a plain chunk shows its literal.
  const line = "hey @a there";
  const filler = "**x**\n\n".repeat(1200);
  const source = line + "\n\n" + filler + "and @b";
  const view = messageMarkdown(source, [span(source, "@a"), span(source, "@b", filler.length)]);
  const encoded = JSON.stringify(view.documents);
  expect(encoded.match(/"name":"mention"/g)?.length).toBe(2);
  expect(view.documents.length).toBeGreaterThan(1);
});

test("chunks cut only at block boundaries and lose no text", () => {
  const fence = "```rust\n" + Array.from({ length: 3000 }, (_, i) => `let line_${i} = ${i};`).join("\n") + "\n```\n";
  const table = "| a | b |\n| --- | --- |\n" + Array.from({ length: 3000 }, (_, i) => `| r${i} | v${i} |`).join("\n") + "\n";
  const list = Array.from({ length: 3000 }, (_, i) => `- item ${i}`).join("\n") + "\n";
  const source = ["# Title", "para ".repeat(2000), fence, table, list, "THE-END"].join("\n\n");
  expect(source.length).toBeGreaterThan(CHUNK_BYTES * 4);
  const chunks = markdownChunks(source);
  expect(chunks.length).toBeGreaterThan(5);
  const view = messageMarkdown(source);
  expect(view.plain).toBe(0);
  const blocks = view.document!.blocks;
  // Every code line, table row and list item is in some block.
  const code = blocks.filter(b => b.type === "codeBlock").map(b => b.type === "codeBlock" ? b.code : "").join("\n");
  expect(code.split("\n")).toEqual(Array.from({ length: 3000 }, (_, i) => `let line_${i} = ${i};`));
  expect(blocks.filter(b => b.type === "codeBlock").every(b => b.type === "codeBlock" && b.language === "rust")).toBe(true);
  const rows = blocks.flatMap(b => b.type === "table" ? (b.rows ?? []).map(r => TextView.plainText({ blocks: [{ type: "paragraph", content: r[0]!.content }] })) : []);
  expect(rows).toEqual(Array.from({ length: 3000 }, (_, i) => `r${i}`));
  expect(blocks.filter(b => b.type === "table").every(b => b.type === "table" && b.head.length === 2)).toBe(true);
  const items = blocks.flatMap(b => b.type === "list" ? b.items.length : 0).reduce((a, b) => a + b, 0);
  expect(items).toBe(3000);
  expect(TextView.plainText(view.document!)).toContain("THE-END");
});

test("narrow transcript renders people and agents, confirms links and copies folded source", async () => {
  const f = world();
  const raw = "**First line**\n\n```txt\n" + "very-long-code-".repeat(32) + "\n```\n\n"
    + "seven\n\neight\n\n[Read more](https://example.invalid/read)\n\n**Last line**";
  const person = f.post("acme/lobby", { kind: "message", text: raw, actor: "bob" });
  const agent = f.post("acme/lobby", { kind: "agent", text: "_Agent prose_ and `code`", actor: "agent" });
  const app = await open("../../App.tsx", { modules: launched(), network: f.network as any, platform: "linux", width: 720, height: 850 });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:space:acme");
  await app.press("id:space:acme");
  const body = `id:message-body:${person.id}`, row = `id:event:${person.id}`;
  await app.waitFor(`${body} >> text:First line`);
  expect(app.shows(`${body} >> text:Last line`)).toBe(false);
  expect(app.shows(`id:message-body:${agent.id} >> text:/Agent prose/`)).toBe(true);
  await app.press(`id:copy:${person.id}`);
  expect(app.clipboard()).toBe(raw);
  await app.press(`${row} >> label:/^Show All/`);
  await app.waitFor(`${body} >> text:Last line`);
  await app.press(`${body} >> text:Read more`);
  await app.waitFor("text:Open in Your Browser?");
  expect(app.openedUrls()).toEqual([]);
  expect(app.shows("text:https://example.invalid/read")).toBe(true);
  await app.press("label:Cancel");
  expect(app.openedUrls()).toEqual([]);
  await app.press(`${body} >> text:Read more`);
  await app.press("label:Open Link");
  expect(app.openedUrls()).toEqual(["https://example.invalid/read"]);
  await app.press(`${row} >> label:Show Less`);
  expect(app.shows(`${body} >> text:Last line`)).toBe(false);
  await app.type("id:composer", "**Still plain input**");
  expect(app.shows("text:Markdown supported")).toBe(false);
  expect(app.value("id:composer")).toBe("**Still plain input**");
});

test("a fence's language reaches the code block: rust, ts, json, bash, python and an unknown name", () => {
  const fence = (info: string, code: string) => "```" + info + "\n" + code + "\n```\n\n";
  const source = fence("rust", 'fn main() { println!("hi"); }') + fence("ts", "const x: number = 1;")
    + fence("json", '{"a": [1, 2]}') + fence("bash", "echo hi # note") + fence("python", "def f(): return 1")
    + fence("nonsense-lang", "plain 12") + fence("", "no language");
  const blocks = messageMarkdown(source).document!.blocks;
  expect(blocks.map(b => b.type)).toEqual(Array(7).fill("codeBlock"));
  const languages = blocks.map(b => b.type === "codeBlock" ? b.language : "?");
  expect(languages).toEqual(["rust", "ts", "json", "bash", "python", "nonsense-lang", undefined]);
  expect(blocks.map(b => b.type === "codeBlock" ? b.wrap : null)).toEqual(Array(7).fill(true));
});

test("only the info string's first word is kept, lower-cased; odd names show as plain text", () => {
  const language = (info: string) => {
    const block = messageMarkdown("```" + info + "\nx\n```").document!.blocks[0];
    return block?.type === "codeBlock" ? { language: block.language, meta: block.meta } : null;
  };
  expect(language("Rust title=\"main.rs\"")).toEqual({ language: "rust", meta: undefined });
  expect(language("c++")).toEqual({ language: "c++", meta: undefined });
  expect(language("x".repeat(33))).toEqual({ language: undefined, meta: undefined });
  expect(language("{.rust}")).toEqual({ language: undefined, meta: undefined });
  expect(language("../../etc")).toEqual({ language: undefined, meta: undefined });
});

test("page Markdown keeps the language too, and code in text stays inline", () => {
  const document = pageRichText().document(["```python\nprint(1)\n```\n\nand `inline` code"]);
  expect(document!.blocks[0]).toEqual({ type: "codeBlock", code: "print(1)", language: "python" });
  expect(JSON.stringify(document!.blocks[1])).toContain('"type":"code","code":"inline"');
});
