// What the Web tab lists for a conversation, read from the events already
// loaded for it: the agents' web searches and the pages they read (their
// `tool_call` activity: the query and keywords, or the page addresses), and
// the https links people and agents wrote in messages. Nothing here loads a
// page; the tab opens one only when the user presses it.

import type { RoomEvent } from "../../api/client";
import { httpsLink } from "../../ui/pageMarkdown";
import { webResultCount } from "../activity/web";
import { checkPage } from "./addresses";

export type WebSearchItem = { kind: "search"; id: string; query: string; keywords: string[]; result: string; failed: boolean };
export type WebPageItem = { kind: "page"; id: string; url: string; host: string; source: "fetched" | "browser" | "message"; by: string };
export type WebItems = { searches: WebSearchItem[]; pages: WebPageItem[] };

const MAX_ITEMS = 50;
/** Addresses in plain text and Markdown links; the trailing punctuation of prose isn't part of one. */
const URL_IN_TEXT = /https:\/\/[^\s<>()\[\]"'`]+/gi;

export function hostOf(url: string): string {
  try { return new URL(url).hostname; } catch { return url; }
}

/** The https addresses in a message's text, in order, without repeats. */
export function linksIn(text: string): string[] {
  const out: string[] = [];
  for (const m of text.matchAll(URL_IN_TEXT)) {
    const raw = m[0].replace(/[.,;:!?*_~]+$/, "");
    const url = httpsLink(raw);
    if (url && !out.includes(url)) out.push(url);
  }
  return out;
}

/** The quoted strings of a web_search call text: the query first, then its keywords. */
function quoted(text: string): string[] {
  return [...text.matchAll(/"((?:[^"\\]|\\.)*)"/g)].map(m => m[1]!);
}

/** A web_fetch call text: `web_fetch <url>, <url> focus: "…"`. */
function fetchedUrls(text: string): string[] {
  const body = text.replace(/^web_fetch\s+/, "").replace(/\s+focus:\s+"[\s\S]*$/, "");
  return body.split(/,\s*/).flatMap(u => {
    const url = httpsLink(u.trim());
    return url ? [url] : [];
  });
}

/** The conversation's searches and pages, newest first, at most 50 of each. */
export function webItems(events: readonly RoomEvent[]): WebItems {
  const searches: WebSearchItem[] = [];
  const pages: WebPageItem[] = [];
  const seen = new Set<string>();
  // Results answer the newest call of their run that has none yet.
  const open = new Map<string, WebSearchItem[]>();
  for (const e of events) {
    const browserPage = e.kind === "tool_result" && !e.actorId && e.activity &&
      /^browser_open: (https?:\/\/\S+)$/.exec(e.text)?.[1];
    if (browserPage && checkPage(browserPage, null).ok && !seen.has(browserPage)) {
      seen.add(browserPage);
      pages.push({ kind: "page", id: `b:${e.id}:${browserPage}`, url: browserPage, host: hostOf(browserPage),
        source: "browser", by: e.activity?.agent?.name ?? "An agent" });
      continue;
    }
    const tool = e.activity?.tool;
    if (tool && !e.actorId) {
      const run = e.activity!.id;
      if (e.kind === "tool_call" && tool.name === "web_search") {
        const [query = "", ...keywords] = quoted(e.text);
        const item: WebSearchItem = { kind: "search", id: `s:${e.id}`, query: query || "Web search", keywords, result: "", failed: !!tool.failure };
        searches.push(item);
        open.set(run, [...(open.get(run) ?? []), item]);
      } else if (e.kind === "tool_call" && tool.name === "web_fetch") {
        for (const url of fetchedUrls(e.text)) {
          if (seen.has(url)) continue;
          seen.add(url);
          pages.push({ kind: "page", id: `f:${e.id}:${url}`, url, host: hostOf(url), source: "fetched", by: e.activity?.agent?.name ?? "An agent" });
        }
      } else if ((e.kind === "tool_result" || e.kind === "error") && tool.name === "web_search") {
        const pending = open.get(run);
        const item = pending?.shift();
        if (item) {
          item.failed ||= e.kind === "error" || !!tool.failure;
          item.result = item.failed ? "Failed" : webResultCount(e.text);
        }
      }
      continue;
    }
    if (e.kind !== "message" && e.kind !== "agent") continue;
    for (const url of linksIn(e.text)) {
      if (seen.has(url)) continue;
      seen.add(url);
      pages.push({ kind: "page", id: `m:${e.id}:${url}`, url, host: hostOf(url), source: "message", by: e.kind === "agent" ? (e.activity?.agent?.name ?? "Agent") : e.actor });
    }
  }
  return { searches: searches.reverse().slice(0, MAX_ITEMS), pages: pages.reverse().slice(0, MAX_ITEMS) };
}

/**
 * Whether a person's tab may stay on `url`: an https page, http on a
 * private address, or the blank page a web view starts on. Anything else
 * (public http, file, data, a custom scheme) is stopped as soon as the web
 * view reports it (addresses.ts).
 */
export function webViewMayShow(url: string): boolean {
  return checkPage(url, null).ok;
}

/**
 * The folder a web view's download was staged in (`<dataDir>/downloads/<id>`),
 * when `path` is exactly one file directly inside it; otherwise null, and
 * nothing is removed.
 */
const DOWNLOAD_ID = /^[A-Za-z0-9_-]{1,128}$/;
const S_IFMT = 0o170000, S_IFREG = 0o100000, S_IFDIR = 0o040000;

export type DownloadFs = {
  readdir(path: string): Promise<string[]>;
  lstat(path: string): Promise<{ mode: number }>;
  unlink(path: string): Promise<void>;
  rmdir(path: string): Promise<void>;
};

/**
 * Removes what an earlier run left in `<dataDir>/downloads/` (a crash, or a
 * transfer still running when the app quit): each `<id>` folder whose name
 * could be a download id, the regular files directly inside it, then the
 * folder. Links and anything else are left alone, and so is a folder that
 * isn't empty afterwards. Errors are ignored: this is best effort.
 */
export async function sweepStagedDownloads(dataDir: string | null, fs: DownloadFs): Promise<number> {
  if (!dataDir) return 0;
  const sep = dataDir.includes("\\") && !dataDir.includes("/") ? "\\" : "/";
  const root = `${dataDir.replace(/[\\/]+$/, "")}${sep}downloads`;
  let removed = 0;
  let ids: string[];
  try { ids = await fs.readdir(root); } catch { return 0; }
  for (const id of ids) {
    if (!DOWNLOAD_ID.test(id)) continue;
    const dir = `${root}${sep}${id}`;
    try {
      if (((await fs.lstat(dir)).mode & S_IFMT) !== S_IFDIR) continue;
      for (const name of await fs.readdir(dir)) {
        if (name === "." || name === ".." || name.includes("/") || name.includes("\\")) continue;
        const file = `${dir}${sep}${name}`;
        if (((await fs.lstat(file)).mode & S_IFMT) !== S_IFREG) continue;
        await fs.unlink(file);
        removed++;
      }
      await fs.rmdir(dir);
    } catch { /* best effort */ }
  }
  return removed;
}

export function stagedDownload(dataDir: string | null, id: string, path: string): { file: string; dir: string } | null {
  if (!dataDir || !DOWNLOAD_ID.test(id)) return null;
  const norm = (p: string) => p.replace(/\\/g, "/").replace(/\/+$/, "");
  const dir = `${norm(dataDir)}/downloads/${id}`;
  const file = norm(path);
  if (!file.startsWith(`${dir}/`)) return null;
  const name = file.slice(dir.length + 1);
  if (!name || name.includes("/") || name === "." || name === "..") return null;
  // Remove the paths as the platform wrote them.
  const sep = path.includes("\\") ? "\\" : "/";
  return { file: path, dir: path.slice(0, path.length - name.length - 1) || dir.replace(/\//g, sep) };
}
