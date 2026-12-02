import type { TextViewBlock, TextViewDocument, TextViewInline } from "nsh/base";
import { pageRichText, utf8Prefix } from "./pageMarkdown";

/** Rich rendering handles one chunk at a time. A chunk is cut at a block boundary once it passes
 * `CHUNK_BYTES`, and by `CHUNK_HARD_BYTES` inside a table or list (`CHUNK_FENCE_BYTES` in a fence). */
export const CHUNK_BYTES = 6 * 1024;
export const CHUNK_HARD_BYTES = 8 * 1024;
/** A fence is one node however long, so it may run longer before it is reopened in the next chunk. */
export const CHUNK_FENCE_BYTES = 16 * 1024;
/** More nodes than this in one chunk (or nesting deeper than pages allow) shows as plain text. */
export const MAX_CHUNK_NODES = 12_000;

type Span = { start: number; end: number; literal: string };
const marker = /(\d+)/g;
// Neither typed markers nor Markdown character references may create a chip.
const clean = (value: string) => value.replace(/[]/g, "").replace(/&#(?:0*5734[45]|x0*e00[01]);/gi, "�");

const fenceOpen = /^ {0,3}(`{3,}|~{3,})(.*)$/;
const fenceClose = /^ {0,3}(`{3,}|~{3,})\s*$/;
const tableDivider = /^\s*\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)*\|?\s*$/;
const listMarker = /^(?:[-*+]|\d{1,9}[.)])\s/;
const bytesOf = (text: string) => utf8Prefix(text, Number.MAX_SAFE_INTEGER).bytes;

/**
 * Splits Markdown at block boundaries into pieces that rich rendering takes one at a time, so a long
 * reply renders in full without one huge native text view. A boundary is a blank line outside a
 * fence, a long fence's own line (the fence is closed and reopened with its info string), a long
 * table's row (the header repeats) or a long list's item. No text is lost at a boundary.
 */
export function markdownChunks(text: string): string[] {
  if (bytesOf(text) <= CHUNK_BYTES) return [text];
  const lines = text.split("\n");
  const chunks: string[] = [];
  let current: string[] = [], size = 0;
  let fence: { mark: string; open: string } | null = null;
  let header: [string, string] | null = null;
  let rows = 0;
  let previous = "";
  const flush = (carry: string[] = []) => {
    if (current.length) chunks.push(current.join("\n"));
    current = [...carry];
    size = carry.reduce((n, l) => n + bytesOf(l) + 1, 0);
  };
  for (const line of lines) {
    const width = bytesOf(line) + 1;
    if (fence) {
      if (size >= CHUNK_FENCE_BYTES) {
        current.push(fence.mark);
        flush([fence.open]);
      }
      current.push(line);
      size += width;
      const close = line.match(fenceClose);
      if (close && close[1]![0] === fence.mark[0] && close[1]!.length >= fence.mark.length) fence = null;
      previous = line;
      continue;
    }
    const blank = line.trim() === "";
    const column0 = !blank && !/^\s/.test(line);
    if (blank) { header = null; rows = 0; }
    const tableStart = !blank && header === null && tableDivider.test(line) && previous.includes("|");
    const tableRow = !blank && header !== null && line.includes("|");
    if (size >= CHUNK_BYTES && previous.trim() === "" && column0) flush();
    else if (size >= CHUNK_HARD_BYTES && column0 && listMarker.test(line)) flush();
    else if (size >= CHUNK_HARD_BYTES && tableRow && rows > 0) flush(header!);
    if (tableStart) { header = [previous, line]; rows = 0; }
    else if (tableRow) rows++;
    current.push(line);
    size += width;
    const open = line.match(fenceOpen);
    // A backtick fence's info string has no backtick; otherwise the line is inline code.
    if (open && !(open[1]![0] === "`" && open[2]!.includes("`"))) fence = { mark: open[1]!, open: line };
    previous = line;
  }
  flush();
  return chunks.filter(chunk => chunk.trim() !== "");
}

/** A chunk rich rendering couldn't take, as plain lines. Nothing is dropped. */
function plainDocument(value: string): TextViewDocument {
  const content: TextViewInline[] = [];
  value.split("\n").forEach((line, i) => {
    if (i > 0) content.push({ type: "break" });
    if (line) content.push({ type: "text", text: line });
  });
  return { blocks: [{ type: "paragraph", content }] };
}

/**
 * The Markdown of one message as documents, in order: all of its text, none dropped. Safety is
 * unchanged: HTML is inert, images show their alt text, only https links survive, and typed or
 * entity forms of a mention marker can't make a chip. A chunk beyond what rich rendering takes
 * shows as plain text.
 */
export function messageMarkdown(text: string, spans: readonly Span[] = []) {
  let cursor = 0;
  const parts: string[] = [];
  const literals = new Map<string, string>();
  for (const [ordinal, span] of spans.entries()) {
    if (span.start < cursor || span.end > text.length) continue;
    parts.push(clean(text.slice(cursor, span.start)), `${ordinal}`);
    literals.set(String(ordinal), clean(span.literal));
    cursor = span.end;
  }
  parts.push(clean(text.slice(cursor)));
  const source = parts.join("");
  const literal = (value: string) => value.replace(marker, (_, ordinal) => literals.get(ordinal) ?? "");
  const mentions = (value: string): TextViewInline[] => {
    if (!value.includes("")) return [{ type: "text", text: value }];
    const out: TextViewInline[] = [];
    let start = 0;
    for (const match of value.matchAll(marker)) {
      if (match.index > start) out.push({ type: "text", text: value.slice(start, match.index) });
      const text = literals.get(match[1]!);
      if (text !== undefined) out.push({ type: "custom", name: "mention", attributes: { ordinal: match[1]! }, text });
      start = match.index + match[0].length;
    }
    if (start < value.length) out.push({ type: "text", text: value.slice(start) });
    return out;
  };
  // Pages supplies the allowlist and depth limits. Never reintroduce a URL.
  const inlines = (values: TextViewInline[]): TextViewInline[] => values.flatMap(n => {
    switch (n.type) {
      case "text": return mentions(n.text);
      case "code": return [{ ...n, code: literal(n.code) }];
      case "strong": case "emphasis": case "strikethrough":
        return [{ ...n, content: inlines(n.content) }];
      case "link": {
        // A marker parsed as part of the destination must not become a link.
        if (/%ee%80%8[01]|[]/i.test(n.url)) return inlines(n.content);
        // An identity chip is itself a link. Don't nest interactive controls.
        if (hasMention(n.content)) return inlines(n.content);
        return [{ ...n, content: inlines(n.content) }];
      }
      default: return [n];
    }
  });
  const hasMention = (values: TextViewInline[]): boolean => values.some(n =>
    n.type === "text" ? n.text.includes("") : "content" in n && !!n.content && hasMention(n.content));
  const blocks = (values: TextViewBlock[]): TextViewBlock[] => values.map(n => {
    switch (n.type) {
      case "heading": return { ...n, level: Math.min(n.level, 3) as 1 | 2 | 3, content: inlines(n.content) };
      case "paragraph": return { ...n, content: inlines(n.content) };
      case "blockquote": return { ...n, children: blocks(n.children) };
      case "list": return { ...n, items: n.items.map(item => ({ children: blocks(item.children) })) };
      case "table": {
        const row = (cells: typeof n.head) => cells.map(cell => ({ content: inlines(cell.content) }));
        return { ...n, head: row(n.head), rows: n.rows?.map(row) };
      }
      case "codeBlock": return { ...n, code: literal(n.code), wrap: true };
      default: return n;
    }
  });
  const documents: TextViewDocument[] = [];
  let plain = 0;
  for (const chunk of markdownChunks(source)) {
    if (chunk.trim() === "") continue;
    const rich = pageRichText(Number.MAX_SAFE_INTEGER, MAX_CHUNK_NODES, { columns: Infinity, rows: Infinity });
    const parsed = rich.document([chunk]);
    if (parsed && !rich.usage().limited) documents.push({ blocks: blocks(parsed.blocks) });
    else {
      plain++;
      documents.push(plainDocument(literal(chunk)));
    }
  }
  return { documents, plain };
}
