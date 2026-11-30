// The Web tab's browser: a few private tabs for the person, and the agent's
// tab for each run that uses the browser (Metro's `browser_*` tools). The
// server relays each tool call to this app as a job (see browserHost.ts);
// this module runs it on the agent's tab, which is an ordinary tab in the
// Web tab the person watches live.
//
// - One agent tab per run. The first approved open selects it. Later
//   jobs require it to stay in the foreground and never select it for the user.
// - Take over pauses the agent: its jobs wait up to 20 s for Release, then
//   fail with `taken_over`. While the person browses, nothing of theirs is
//   sent anywhere.
// - Every action runs through the web view's `evaluate` (scripts in the
//   page); where the platform gives trusted input (`sendInput`, macOS), clicks
//   and typing use it instead.
// - The agent's tab stays on exact development origins authorized for
//   the run. Other navigation is stopped when NSH reports it (addresses.ts).
// - Approvals reach this app as jobs too: the Web tab shows the request and
//   the person's choice answers it.
//
// No page content is kept: snapshots go to the server as the job's answer,
// and console lines stay in memory with their tab (at most 100).

import { batch, signal, untracked } from "nsh";
import type { WebViewNavigation } from "nsh";
import { checkPage } from "./addresses";

export const MAX_TABS = 4;
/** How long an agent job waits for the person to release a tab they took over. */
export const TAKE_OVER_WAIT_MS = 20_000;
/** How long a job waits for its tab's web view to be on screen. */
export const VIEW_WAIT_MS = 10_000;
const LOAD_WAIT_MS = 30_000;
const SETTLE_MS = 400;
const MAX_CONSOLE = 100;
const MAX_CONSOLE_TEXT = 500;
const APPROVAL_MS = 600_000;

export type BrowserTab = {
  id: string;
  /** What the tab shows (its web view loads it as `src`). */
  src: string;
  url: string;
  title: string;
  loading: boolean;
  canGoBack: boolean;
  canGoForward: boolean;
  /** The run driving it; null for the person's own tab. */
  agent: { runId: string; name: string } | null;
  /** The person took it over: the agent waits. */
  takenOver: boolean;
  /** The agent is acting on it right now. */
  busy: boolean;
  /** A navigation the tab stopped, for the person. */
  notice: string | null;
  /** The page couldn't load. */
  error: string | null;
};

export type ApprovalRequest = {
  jobId: string;
  approvalId: string;
  /** The exact development origin proposed for this run. */
  kind: "origin";
  url: string | null;
  agent: string;
};

export const tabs = signal<BrowserTab[]>([]);
export const activeTabId = signal<string | null>(null);
export const approvals = signal<ApprovalRequest[]>([]);
/** The Web tab shows its list instead of the tabs (they keep their pages meanwhile). */
export const listShown = signal(false);
export const browserVisible = signal(false);
/**
 * Where the Web tab shows the pages, in the window; null while it doesn't.
 * The web views live in one layer at the app's level (BrowserLayer), placed
 * here, so they survive the Web tab closing, the inspector minimizing and
 * the person moving between conversations.
 */
export const browserSlot = signal<{ x: number; y: number; width: number; height: number } | null>(null);

/** What the agent's actions need of a tab's web view (a fake in tests). */
export type PageView = {
  evaluate(script: string, options?: { timeout?: number }): Promise<{ value: unknown }>;
  load(options: { src: string }): void;
  goBack(): void;
  goForward(): void;
  reload(): void;
  stopLoading(): void;
  /** Trusted input, where the platform has it. */
  sendInput?: (input: { type: "click"; x: number; y: number } | { type: "text"; text: string } | { type: "key"; key: "Enter" }) => void;
};

let nextTab = 1;
const views = new Map<string, PageView>();
const viewWaiters = new Map<string, (() => void)[]>();
const navWaiters = new Map<string, (() => void)[]>();
const releaseWaiters = new Map<string, (() => void)[]>();
const navSeq = new Map<string, number>();
const consoles = new Map<string, { entries: { level: string; text: string }[]; dropped: number }>();
const guards = new Map<string, readonly string[]>();
const blocked = new Map<string, { url: string; reason: "origin" | "scheme" }>();
const decisions = new Map<string, { resolve: (d: "approve" | "deny") => void; timer: ReturnType<typeof setTimeout> }>();
let trustedInput = false;
/** Shows the inspector's Web tab; false when no conversation is on screen (Inspector.tsx sets it). */
let reveal: () => boolean = () => false;

export function setRevealer(fn: () => boolean) { reveal = fn; }
export function setTrustedInput(on: boolean) { trustedInput = on; }

const tab = (id: string) => untracked(tabs).find(t => t.id === id) ?? null;
function patch(id: string, change: Partial<BrowserTab>) {
  tabs.set(untracked(tabs).map(t => t.id === id ? { ...t, ...change } : t));
}
function wake(map: Map<string, (() => void)[]>, id: string) {
  const list = map.get(id);
  map.delete(id);
  list?.forEach(f => f());
}
function waitOn(map: Map<string, (() => void)[]>, id: string, ms: number, done: () => boolean): Promise<boolean> {
  if (done()) return Promise.resolve(true);
  return new Promise(resolve => {
    const timer = setTimeout(() => {
      const remaining = map.get(id)?.filter(fn => fn !== check);
      if (remaining?.length) map.set(id, remaining); else map.delete(id);
      resolve(done());
    }, ms);
    const check = () => {
      if (done()) { clearTimeout(timer); resolve(true); } else map.set(id, [...(map.get(id) ?? []), check]);
    };
    map.set(id, [...(map.get(id) ?? []), check]);
  });
}
const sleep = (ms: number) => new Promise<void>(r => setTimeout(r, ms));

// ---------------------------------------------------------------- the person's tabs

/** Opens a tab (the person's, unless `agent`), closing the oldest when four are open; its id. */
export function openTab(src = "", agent: BrowserTab["agent"] = null): string {
  const id = `t${nextTab++}`;
  src ||= "about:blank";
  const t: BrowserTab = { id, src, url: src === "about:blank" ? "" : src, title: "", loading: src !== "about:blank", canGoBack: false, canGoForward: false, agent, takenOver: false, busy: false, notice: null, error: null };
  batch(() => {
    let list = untracked(tabs);
    if (list.length >= MAX_TABS) {
      // The oldest tab nobody is using goes first.
      const drop = list.find(x => !x.busy && x.id !== untracked(activeTabId)) ?? list[0]!;
      list = list.filter(x => x.id !== drop.id);
      forget(drop.id);
    }
    tabs.set([...list, t]);
    activeTabId.set(id);
  });
  return id;
}

export function closeTab(id: string) {
  batch(() => {
    const list = untracked(tabs);
    const i = list.findIndex(t => t.id === id);
    if (i < 0) return;
    const rest = list.filter(t => t.id !== id);
    tabs.set(rest);
    if (untracked(activeTabId) === id) activeTabId.set(rest[Math.min(i, rest.length - 1)]?.id ?? null);
  });
  forget(id);
}

function forget(id: string) {
  views.delete(id);
  consoles.delete(id);
  guards.delete(id);
  blocked.delete(id);
  navSeq.delete(id);
  wake(viewWaiters, id);
  wake(navWaiters, id);
  wake(releaseWaiters, id);
}

/** Loads `url` in tab `id` (the address bar). */
export function go(id: string, url: string) {
  const t = tab(id);
  if (!t || !checkPage(url, t.agent ? guards.get(id) ?? [] : null).ok) return;
  patch(id, { src: url, url, title: "", loading: true, notice: null, error: null });
  views.get(id)?.load({ src: url });
}

export function back(id: string) { views.get(id)?.goBack(); }
export function forward(id: string) { views.get(id)?.goForward(); }
export function reload(id: string) {
  patch(id, { error: null });
  views.get(id)?.reload();
}
/** The tab's page failed to load (null: it loaded again). */
export function loadFailed(id: string, message: string | null) {
  if (!tab(id)) return;
  patch(id, { error: message, loading: false });
  wake(navWaiters, id);
}

export function takeOver(id: string) { patch(id, { takenOver: true }); }
export function release(id: string) {
  patch(id, { takenOver: false });
  wake(releaseWaiters, id);
}

/** Every tab and request goes with the session. */
export function resetBrowser() {
  batch(() => {
    for (const t of untracked(tabs)) forget(t.id);
    tabs.set([]);
    activeTabId.set(null);
    listShown.set(false);
    browserVisible.set(false);
    browserSlot.set(null);
    for (const id of decisions.keys()) decide(id, "deny");
  });
}

// ---------------------------------------------------------------- what the web view reports

export function attachView(id: string, view: PageView | null) {
  if (view && tab(id)) {
    views.set(id, view);
    wake(viewWaiters, id);
  } else {
    views.delete(id);
  }
}

/**
 * A navigation of tab `id`. Returns false when the tab stops it (the page
 * isn't one it may show), after stopping it and going back.
 */
export function navigated(id: string, e: WebViewNavigation): boolean {
  const t = tab(id);
  if (!t) return true;
  const check = checkPage(e.url, t.agent ? guards.get(id) ?? [] : null);
  if (!check.ok) {
    const view = views.get(id);
    view?.stopLoading();
    if (e.canGoBack) view?.goBack();
    blocked.set(id, { url: e.url.slice(0, 2048), reason: check.reason });
    patch(id, {
      loading: false,
      notice: check.reason === "origin"
        ? "Stopped a page outside the development origins approved for this agent."
        : "Only https pages, or http on this computer or your network, open here, so that page was stopped.",
    });
    wake(navWaiters, id);
    return false;
  }
  navSeq.set(id, (navSeq.get(id) ?? 0) + 1);
  patch(id, { url: e.url === "about:blank" ? "" : e.url, title: e.title, loading: e.loading, canGoBack: e.canGoBack, canGoForward: e.canGoForward, ...(e.loading ? { notice: null, error: null } : {}) });
  wake(navWaiters, id);
  return true;
}

/** A message the page's console script posted (`{"metroConsole":{level,text}}`); anything else is ignored. */
export function pageMessage(id: string, data: string) {
  if (!tab(id)?.agent) return;
  let entry: { level: string; text: string } | null = null;
  try {
    const v = JSON.parse(data) as { origin?: unknown; metroConsole?: { level?: unknown; text?: unknown } };
    if (typeof v.origin !== "string" || !guards.get(id)?.includes(v.origin)) return;
    const c = v?.metroConsole;
    if (c && typeof c.text === "string") entry = { level: typeof c.level === "string" ? c.level.slice(0, 16) : "log", text: c.text.slice(0, MAX_CONSOLE_TEXT) };
  } catch { /* not ours */ }
  if (!entry) return;
  const log = consoles.get(id) ?? { entries: [], dropped: 0 };
  log.entries.push(entry);
  if (log.entries.length > MAX_CONSOLE) { log.entries.shift(); log.dropped++; }
  consoles.set(id, log);
}

/**
 * Runs before each page's own scripts in every tab: forwards console calls
 * and uncaught errors to the app (bounded there). Pages can post the same
 * messages themselves; they're page data either way.
 */
export const CONSOLE_SCRIPT = `(function(){
if (window.__metroConsole) return; window.__metroConsole = 1;
var post = function(level, args) { try {
  var text = Array.prototype.map.call(args, function(a) { try { return typeof a === "string" ? a : (a instanceof Error ? (a.stack || String(a)) : JSON.stringify(a)); } catch (e) { return String(a); } }).join(" ").slice(0, ${MAX_CONSOLE_TEXT});
  if (window.nsh && window.nsh.postMessage) window.nsh.postMessage(JSON.stringify({ origin: location.origin, metroConsole: { level: level, text: text } }));
} catch (e) {} };
["log", "info", "warn", "error", "debug"].forEach(function(l) { var o = console[l]; console[l] = function() { post(l, arguments); return o && o.apply(console, arguments); }; });
window.addEventListener("error", function(e) { post("exception", [e.message + (e.filename ? " (" + e.filename + ":" + e.lineno + ")" : "")]); });
window.addEventListener("unhandledrejection", function(e) { var r = e.reason; post("exception", ["Unhandled rejection: " + (r && (r.stack || r.message) || String(r))]); });
})();`;

// ---------------------------------------------------------------- page scripts

/** Reads the page and gives each element a ref the next actions use. */
export const SNAPSHOT_SCRIPT = `(function(){
var refs = {}, n = 0; window.__metroRefs = refs;
var shown = function(el) { var r = el.getBoundingClientRect(); if (!r.width && !r.height) return false; var s = getComputedStyle(el); return s.visibility !== "hidden" && s.display !== "none"; };
var ref = function(el) { n++; refs["e" + n] = el; return "e" + n; };
var clean = function(s, max) { return String(s || "").replace(/\\s+/g, " ").trim().slice(0, max); };
var name = function(el) { return clean(el.getAttribute("aria-label") || el.innerText || el.value || el.getAttribute("title") || el.getAttribute("alt"), 160); };
var label = function(el) {
  var l = el.getAttribute("aria-label"); if (l) return l;
  if (el.id) { try { var f = document.querySelector('label[for="' + CSS.escape(el.id) + '"]'); if (f) return f.innerText; } catch (e) {} }
  var p = el.closest("label"); if (p) return p.innerText;
  return el.getAttribute("placeholder") || el.getAttribute("name") || "";
};
var headings = [], links = [], fields = [], buttons = [];
document.querySelectorAll("h1,h2,h3,h4,h5,h6").forEach(function(h) { if (headings.length < 40 && shown(h)) headings.push({ ref: ref(h), level: h.tagName.toLowerCase(), text: name(h) }); });
document.querySelectorAll("a[href]").forEach(function(a) { if (links.length < 80 && shown(a) && a.href.length <= 2048) links.push({ ref: ref(a), text: name(a), url: a.href }); });
document.querySelectorAll("input,textarea,select,[contenteditable=true],[contenteditable='']").forEach(function(f) {
  var t = (f.getAttribute("type") || (f.isContentEditable ? "editable" : f.tagName)).toLowerCase();
  if (fields.length >= 40 || !shown(f) || ["hidden", "submit", "button", "reset", "image"].indexOf(t) >= 0) return;
  var v = t === "password" ? null : (t === "checkbox" || t === "radio") ? (f.checked ? "checked" : "unchecked") : f.isContentEditable ? f.innerText : f.value;
  var item = { ref: ref(f), text: clean(t + " " + label(f), 160) };
  if (v !== null && v !== undefined && v !== "") item.value = clean(v, 200);
  fields.push(item);
});
document.querySelectorAll("button,[role=button],input[type=submit],input[type=button],input[type=reset]").forEach(function(b) { if (buttons.length < 60 && shown(b)) buttons.push({ ref: ref(b), text: name(b) }); });
var text = document.body ? document.body.innerText : "";
text = text.replace(/\\n{3,}/g, "\\n\\n");
return { v: 1, url: location.href, title: document.title, text: text.slice(0, 16000), truncated: text.length > 16000, headings: headings, links: links, fields: fields, buttons: buttons };
})()`;

const call = (body: string, ...args: unknown[]) =>
  `(function(){ var refs = window.__metroRefs || {}; return (${body})(${args.map(a => JSON.stringify(a)).join(", ")}); })()`;

/** The element's centre after scrolling it into view, or why there isn't one. */
const POINT = `function(r) { var el = refs[r]; if (!el || !el.isConnected) return { error: "unknown_ref" };
  el.scrollIntoView({ block: "center", inline: "center" }); var b = el.getBoundingClientRect();
  return { x: b.left + b.width / 2, y: b.top + b.height / 2 }; }`;

const CLICK = `function(r) { var el = refs[r]; if (!el || !el.isConnected) return { error: "unknown_ref" };
  el.scrollIntoView({ block: "center", inline: "center" }); if (el.focus) el.focus(); el.click(); return { ok: true }; }`;

/** Sets a field's value as a person's typing would (React and others listen to `input`). */
const FILL = `function(r, text, focusOnly) { var el = refs[r]; if (!el || !el.isConnected) return { error: "unknown_ref" };
  el.scrollIntoView({ block: "center" });
  if (el.isContentEditable) { el.focus(); if (!focusOnly) { el.innerText = text; el.dispatchEvent(new InputEvent("input", { bubbles: true })); } return { ok: true }; }
var tag = el.tagName; if ((tag !== "INPUT" && tag !== "TEXTAREA" && tag !== "SELECT") || el.disabled || el.readOnly) return { error: "not_editable" };
  if (tag === "INPUT" && ["password", "file"].includes(el.type)) return { error: "not_editable" };
  el.focus();
  var proto = tag === "TEXTAREA" ? HTMLTextAreaElement.prototype : tag === "SELECT" ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value").set.call(el, focusOnly ? "" : text);
  el.dispatchEvent(new Event("input", { bubbles: true })); el.dispatchEvent(new Event("change", { bubbles: true }));
  return { ok: true }; }`;

const SUBMIT = `function(r) { var el = refs[r]; if (!el || !el.isConnected) return { error: "unknown_ref" };
  var opts = { key: "Enter", code: "Enter", keyCode: 13, which: 13, bubbles: true, cancelable: true };
  var go = el.dispatchEvent(new KeyboardEvent("keydown", opts)); el.dispatchEvent(new KeyboardEvent("keyup", opts));
  if (go && el.form) { if (el.form.requestSubmit) el.form.requestSubmit(); else el.form.submit(); }
  return { ok: true }; }`;

// ---------------------------------------------------------------- agent jobs

export type Job = { id: string; op: string; request: Record<string, unknown> };
export type JobAnswer = { ok: true; response: Record<string, unknown> } | { ok: false; error: string };

const fail = (error: string): JobAnswer => ({ ok: false, error });

/** The agent tab of `runId`, opened (and shown) when it has none. */
function agentTab(runId: string, name: string, foreground: boolean): string {
  const existing = untracked(tabs).find(t => t.agent?.runId === runId);
  if (existing) {
    if (!foreground) { listShown.set(false); activeTabId.set(existing.id); }
    return existing.id;
  }
  listShown.set(false);
  return openTab("", { runId, name });
}

async function viewOf(id: string): Promise<PageView | null> {
  await waitOn(viewWaiters, id, VIEW_WAIT_MS, () => views.has(id) || !tab(id));
  return views.get(id) ?? null;
}

/** Waits for the page to settle: any navigation the action started has loaded. */
async function settle(id: string, before: number) {
  await sleep(SETTLE_MS);
  const t = tab(id);
  if (!t) return;
  if (t.loading || (navSeq.get(id) ?? 0) !== before) {
    await waitOn(navWaiters, id, LOAD_WAIT_MS, () => !tab(id)?.loading);
  }
}

function page(id: string): Record<string, unknown> {
  const t = tab(id);
  const out: Record<string, unknown> = { v: 1, url: t?.url ?? "", title: t?.title ?? "" };
  const b = blocked.get(id);
  if (b) {
    out.blocked = b;
    blocked.delete(id);
  }
  return out;
}

async function evaluate(view: PageView, script: string, origins: readonly string[] | undefined): Promise<Record<string, unknown> | null> {
  try {
    const scoped = origins ? `(${JSON.stringify(origins)}.includes(location.origin) ? (${script}) : null)` : script;
    const { value } = await view.evaluate(scoped, { timeout: 15_000 });
    return value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : null;
  } catch {
    return null;
  }
}

const ref = (r: unknown) => typeof r === "string" && /^e\d{1,7}$/.test(r) ? r : null;

/** Runs one agent job on its run's tab. */
export async function runJob(job: Job, watching?: () => boolean): Promise<JobAnswer> {
  const req = job.request;
  if (job.op === "approve") return askApproval(job);
  const runId = typeof req.run_id === "string" ? req.run_id : "";
  if (!runId) return fail("failed");
  if (watching && !watching()) return fail("hidden");
  if (watching && job.op !== "open" && !untracked(tabs).some(t => t.agent?.runId === runId)) return fail("no_page");
  const id = agentTab(runId, typeof req.agent === "string" ? req.agent : "Agent", !!watching);
  if (!watching && !reveal()) {
    // Not in a conversation: the tab can't be on screen until they are.
    if (!(await viewOf(id))) return fail("hidden");
  }
  const t0 = tab(id);
  if (t0?.takenOver) {
    const released = await waitOn(releaseWaiters, id, TAKE_OVER_WAIT_MS, () => !tab(id)?.takenOver);
    if (!released) return fail(tab(id) ? "taken_over" : "closed");
  }
  const g = (req.guard as { origins?: unknown } | undefined)?.origins;
  guards.set(id, Array.isArray(g) ? g.filter((o): o is string => typeof o === "string") : []);
  patch(id, { busy: true });
  try {
    return await act(id, job, watching);
  } finally {
    if (tab(id)) patch(id, { busy: false });
  }
}

async function act(id: string, job: Job, watching?: () => boolean): Promise<JobAnswer> {
  const req = job.request;
  const visible = () => !watching || watching() && !untracked(listShown) && untracked(activeTabId) === id;
  const ready = () => visible() && !!tab(id) && !tab(id)?.takenOver;
  const origins = watching ? guards.get(id) ?? [] : undefined;
  if (job.op === "open") {
    const url = typeof req.url === "string" ? req.url : "";
    const check = checkPage(url, guards.get(id) ?? []);
    if (!check.ok) return { ok: true, response: { ...page(id), blocked: { url, reason: check.reason } } };
    consoles.delete(id);
    const view = await viewOf(id);
    if (!view) return fail(tab(id) ? "hidden" : "closed");
    if (!ready()) return fail(visible() ? "taken_over" : "hidden");
    const before = navSeq.get(id) ?? 0;
    go(id, url);
    await settle(id, before);
    const t = tab(id);
    if (!t) return fail("closed");
    if (t.error) return fail("navigation_failed");
    if (t.loading) return fail("timeout");
    return { ok: true, response: page(id) };
  }
  const view = await viewOf(id);
  if (!view) return fail(tab(id) ? "hidden" : "closed");
  const t = tab(id);
  if (!t) return fail("closed");
  if (!ready()) return fail(visible() ? "taken_over" : "hidden");
  if (origins && !checkPage(t.url, origins).ok) return fail("no_page");
  if ((!t.url || t.url === "about:blank") && job.op !== "back" && job.op !== "forward") {
    if (job.op !== "console") return fail("no_page");
  }
  const before = navSeq.get(id) ?? 0;
  switch (job.op) {
    case "snapshot": {
      const v = await evaluate(view, SNAPSHOT_SCRIPT, origins);
      return !ready() ? fail("hidden") : v ? { ok: true, response: { ...v, v: 1 } } : fail("script_failed");
    }
    case "console": {
      const log = consoles.get(id) ?? { entries: [], dropped: 0 };
      return { ok: true, response: { ...page(id), entries: log.entries, dropped: log.dropped } };
    }
    case "back":
    case "forward": {
      if (job.op === "back") view.goBack(); else view.goForward();
      await settle(id, before);
      return { ok: true, response: page(id) };
    }
    case "click": {
      const r = ref(req.ref);
      if (!r) return fail("unknown_ref");
      if (trustedInput && view.sendInput) {
        const p = await evaluate(view, call(POINT, r), origins);
        if (!p) return fail("script_failed");
        if (typeof p.error === "string") return fail(p.error);
        if (!ready()) return fail("hidden");
        view.sendInput({ type: "click", x: Number(p.x), y: Number(p.y) });
      } else {
        const v = await evaluate(view, call(CLICK, r), origins);
        if (!v) return fail("script_failed");
        if (typeof v.error === "string") return fail(v.error);
      }
      await settle(id, before);
      return { ok: true, response: page(id) };
    }
    case "type": {
      const r = ref(req.ref);
      const text = typeof req.text === "string" ? req.text : "";
      if (!r) return fail("unknown_ref");
      const trusted = trustedInput && !!view.sendInput;
      const v = await evaluate(view, call(FILL, r, text, trusted), origins);
      if (!v) return fail("script_failed");
      if (typeof v.error === "string") return fail(v.error);
      if (trusted) {
        const p = await evaluate(view, call(POINT, r), origins);
        if (!p || typeof p.x !== "number") return fail("script_failed");
        if (!ready()) return fail("hidden");
        view.sendInput!({ type: "click", x: p.x, y: Number(p.y) });
        await sleep(50);
        if (!ready()) return fail("hidden");
        if (text) view.sendInput!({ type: "text", text });
        if (req.submit === true) view.sendInput!({ type: "key", key: "Enter" });
      } else if (req.submit === true) {
        if (!ready()) return fail("hidden");
        const s = await evaluate(view, call(SUBMIT, r), origins);
        if (!s) return fail("script_failed");
      }
      await settle(id, before);
      return { ok: true, response: page(id) };
    }
    default:
      return fail("failed");
  }
}

// ---------------------------------------------------------------- approvals

async function askApproval(job: Job): Promise<JobAnswer> {
  const r = job.request;
  const request: ApprovalRequest = {
    jobId: job.id,
    approvalId: typeof r.approval_id === "string" ? r.approval_id : "",
    kind: "origin",
    url: typeof r.url === "string" ? r.url : null,
    agent: typeof r.agent === "string" && r.agent.trim() ? r.agent.trim().slice(0, 64) : "An agent",
  };
  const decision = await new Promise<"approve" | "deny">(resolve => {
    const timer = setTimeout(() => decide(job.id, "deny"), APPROVAL_MS);
    decisions.set(job.id, { resolve, timer });
    approvals.set([...untracked(approvals), request]);
    reveal();
  });
  return { ok: true, response: { v: 1, decision } };
}

/** The person's answer to an approval shown in the Web tab. */
export function decide(jobId: string, decision: "approve" | "deny") {
  const pending = decisions.get(jobId);
  if (!pending) return;
  decisions.delete(jobId);
  clearTimeout(pending.timer);
  approvals.set(untracked(approvals).filter(a => a.jobId !== jobId));
  pending.resolve(decision);
}

/** The server gave up on a job (its run stopped or the approval expired): drop what it shows. */
export function jobGone(jobId: string) {
  decide(jobId, "deny");
}
