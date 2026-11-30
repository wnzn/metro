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
// - Fixed DOM actions check the live page and its snapshot in the same
//   script as the action, sent through the message bridge (bridge.ts); no
//   `evaluate`, and no native or trusted input. A click or type whose
//   answer is lost is reported as such (`action_uncertain`), never retried.
// - The agent's tab stays on exact origins authorized for
//   the run. Other navigation is stopped when NSH reports it (addresses.ts).
// - Approvals reach this app as jobs too: the Web tab shows the request and
//   the person's choice answers it.
//
// No page content is kept: snapshots go to the server as the job's answer,
// and console lines stay in memory with their tab (at most 100).

import { batch, signal, untracked } from "nsh";
import type { WebViewNavigation } from "nsh";
import { checkPage, exactOrigin, privateAgentHost } from "./addresses";
import { bridgeAbandon, bridgeCall, bridgeMessage } from "./bridge";
import type { BridgeView } from "./bridge";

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
  /** Its web view exists (a new agent tab gets one only once its page is on screen). */
  mounted: boolean;
  /** The page couldn't load. */
  error: string | null;
};

export type ApprovalRequest = {
  jobId: string;
  approvalId: string;
  kind: "origin";
  /** The page the agent asked to open there. */
  url: string;
  /** The exact origin proposed for this run (the URL's own). */
  origin: string;
  agent: string;
  /** Whether this is a private development site. */
  privateSite: boolean;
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
/** The shown tab's page is on screen: placed, with room to draw. */
export const pageOnScreen = () => { const s = untracked(browserSlot); return !!s && s.width > 0 && s.height > 0; };

/** What the agent's actions need of a tab's web view (a fake in tests). */
export type PageView = BridgeView & {
  load(options: { src: string }): void;
  goBack(): void;
  goForward(): void;
  reload(): void;
  stopLoading(): void;
};

let nextTab = 1;
let nextRef = 0;
const views = new Map<string, PageView>();
const viewWaiters = new Map<string, (() => void)[]>();
const navWaiters = new Map<string, (() => void)[]>();
const releaseWaiters = new Map<string, (() => void)[]>();
const navSeq = new Map<string, number>();
const controlSeq = new Map<string, number>();
const snapshots = new Map<string, { seed: number; token: string }>();
const guards = new Map<string, readonly string[]>();
// Stay blocked even if NSH goes back after a refused navigation. Only an
// explicit address load starts over; a late history event cannot unblock.
const blocked = new Set<string>();
const decisions = new Map<string, { resolve: (d: "approve" | "deny") => void; timer: ReturnType<typeof setTimeout> }>();
/** Shows the inspector's Web tab; false when no conversation is on screen (Inspector.tsx sets it). */
let reveal: () => boolean = () => false;

export function setRevealer(fn: () => boolean) { reveal = fn; }
export function revealBrowser() { return reveal(); }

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

export const CLOSE_A_TAB = "All four browser tabs are open. Close a tab first.";

/** Opens a tab without replacing anyone's existing tab. */
export function openTab(src = "", agent: BrowserTab["agent"] = null, mounted = true): string | null {
  const list = untracked(tabs);
  if (list.length >= MAX_TABS) return null;
  const id = `t${nextTab++}`;
  src ||= "about:blank";
  const t: BrowserTab = { id, src, url: src === "about:blank" ? "" : src, title: "", loading: src !== "about:blank", canGoBack: false, canGoForward: false, agent, takenOver: false, busy: false, notice: null, error: null, mounted };
  batch(() => {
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
  bridgeAbandon(views.get(id));
  views.delete(id);
  snapshots.delete(id);
  guards.delete(id);
  blocked.delete(id);
  navSeq.delete(id);
  controlSeq.delete(id);
  wake(viewWaiters, id);
  wake(navWaiters, id);
  wake(releaseWaiters, id);
}

function invalidateDocument(id: string) {
  bridgeAbandon(views.get(id));
  snapshots.delete(id);
  navSeq.set(id, (navSeq.get(id) ?? 0) + 1);
}

/** Loads `url` in tab `id` (the address bar). */
export function go(id: string, url: string) {
  const t = tab(id);
  if (!t || !checkPage(url, t.agent ? guards.get(id) ?? [] : null).ok) return;
  invalidateDocument(id);
  blocked.delete(id);
  patch(id, { src: url, url, title: "", loading: true, notice: null, error: null });
  views.get(id)?.load({ src: url });
}

export function back(id: string) { if (tab(id)) invalidateDocument(id); views.get(id)?.goBack(); }
export function forward(id: string) { if (tab(id)) invalidateDocument(id); views.get(id)?.goForward(); }
export function reload(id: string) {
  if (tab(id)) invalidateDocument(id);
  patch(id, { error: null });
  views.get(id)?.reload();
}
/** The tab's page failed to load (null: it loaded again). */
export function loadFailed(id: string, message: string | null) {
  if (!tab(id)) return;
  invalidateDocument(id);
  patch(id, { error: message, loading: false });
  wake(navWaiters, id);
}

export function takeOver(id: string) {
  if (tab(id)) invalidateControl(id);
  patch(id, { takenOver: true });
}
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

/** A finished run's visible page stays, without its accumulated grants. */
export function forgetRunOrigins(run: string) {
  for (const t of untracked(tabs)) {
    if (t.agent?.runId !== run) continue;
    const allowed = guards.get(t.id) ?? [];
    const current = approvedOrigin(t.url, allowed);
    guards.set(t.id, current ? [current] : []);
    snapshots.delete(t.id);
  }
}

// ---------------------------------------------------------------- what the web view reports

function invalidateControl(id: string) {
  controlSeq.set(id, (controlSeq.get(id) ?? 0) + 1);
  invalidateDocument(id);
}

export function attachView(id: string, view: PageView | null) {
  const old = views.get(id);
  if (old && old !== view) bridgeAbandon(old);
  if (tab(id) && old !== (view ?? undefined)) invalidateControl(id);
  if (view && tab(id)) {
    views.set(id, view);
    wake(viewWaiters, id);
  } else {
    views.delete(id);
  }
}

/**
 * A message the page in web view `from` posted (its `onMessage`), shown in
 * tab `id`. Untrusted. It counts only while `from` is still that tab's
 * view: the sender is the view that emitted it, never looked up by tab.
 */
export function pageMessage(id: string, from: PageView | null, data: unknown) {
  if (from && views.get(id) === from) bridgeMessage(from, data);
}

/**
 * A navigation of tab `id`. Returns false when the tab stops it (the page
 * isn't one it may show), after stopping it and going back.
 */
export function navigated(id: string, e: WebViewNavigation): boolean {
  const t = tab(id);
  if (!t) return true;
  invalidateDocument(id);
  const check = checkPage(e.url, t.agent ? guards.get(id) ?? [] : null);
  if (!check.ok) {
    blocked.add(id);
    const view = views.get(id);
    view?.stopLoading();
    if (e.canGoBack) view?.goBack();
    patch(id, {
      loading: false,
      notice: check.reason === "origin"
        ? "Stopped a page outside the origins authorized for this agent."
        : "Only https pages, or http on this computer or your network, open here, so that page was stopped.",
    });
    wake(navWaiters, id);
    return false;
  }
  patch(id, { url: e.url === "about:blank" ? "" : e.url, title: e.title, loading: e.loading, canGoBack: e.canGoBack, canGoForward: e.canGoForward, ...(e.loading ? { notice: null, error: null } : {}) });
  wake(navWaiters, id);
  return true;
}

/**
 * Keeps a bounded console buffer in this document, not on the host.
 * Only a guarded read returns it; the page content is untrusted.
 */
export const CONSOLE_SCRIPT = `(function(){
if (window !== window.top || document.__metroConsole) return;
var log = document.__metroConsole = { entries: [], dropped: 0 };
["pagehide", "popstate", "hashchange"].forEach(function(event) {
  window.addEventListener(event, function() {
    delete document.__metroSnapshot;
    log.entries.length = 0; log.dropped = 0;
  });
});
var post = function(level, args) { try {
  var text = Array.prototype.map.call(args, function(a) { try { return typeof a === "string" ? a : (a instanceof Error ? (a.stack || String(a)) : JSON.stringify(a)); } catch (e) { return String(a); } }).join(" ").slice(0, ${MAX_CONSOLE_TEXT});
  log.entries.push({ level: level, text: text });
  if (log.entries.length > ${MAX_CONSOLE}) { log.entries.shift(); log.dropped++; }
} catch (e) {} };
["log", "info", "warn", "error", "debug"].forEach(function(l) { var o = console[l]; console[l] = function() { post(l, arguments); return o && o.apply(console, arguments); }; });
window.addEventListener("error", function(e) { post("exception", [e.message + (e.filename ? " (" + e.filename + ":" + e.lineno + ")" : "")]); });
window.addEventListener("unhandledrejection", function(e) { var r = e.reason; post("exception", ["Unhandled rejection: " + (r && (r.stack || r.message) || String(r))]); });
})();`;

// ---------------------------------------------------------------- page scripts

// Shared by the fixed read and action scripts. Never infer secrets from
// arbitrary page text; these are explicit HTML hints for credential fields.
const CREDENTIAL_FIELD = `var credential = function(el) {
  return el.type === "password" || /(?:^|\\s)(?:username|current-password|new-password|one-time-code|webauthn)(?:\\s|$)/i.test(el.getAttribute("autocomplete") || "");
};`;

/** Reads the page and gives each element a ref the next actions use. */
const SNAPSHOT_SCRIPT = (seed: number, token: string) => `(function(){
${CREDENTIAL_FIELD}
var refs = Object.create(null), n = ${seed};
document.__metroSnapshot = { token: ${JSON.stringify(token)}, refs: refs };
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
  var v = credential(f) ? null : (t === "checkbox" || t === "radio") ? (f.checked ? "checked" : "unchecked") : f.isContentEditable ? f.innerText : f.value;
  var item = { ref: ref(f), text: clean(t + " " + label(f), 160) };
  if (v !== null && v !== undefined && v !== "") item.value = clean(v, 200);
  fields.push(item);
});
document.querySelectorAll("button,[role=button],input[type=submit],input[type=button],input[type=reset]").forEach(function(b) { if (buttons.length < 60 && shown(b)) buttons.push({ ref: ref(b), text: name(b) }); });
var text = document.body ? document.body.innerText : "";
text = text.replace(/\\n{3,}/g, "\\n\\n");
return { v: 1, url: location.href, title: document.title, text: text.slice(0, 16000), truncated: text.length > 16000, headings: headings, links: links, fields: fields, buttons: buttons };
})()`;

// Recheck after focus and page handlers, which can change the URL, replace
// the target, or move it into another form even within one evaluation.
const TARGET = `(function(r, token, text, submit) {
  ${CREDENTIAL_FIELD}
  var doc = document, url = location.href, state = doc.__metroSnapshot;
  var el = state && state.refs[r], form = el && el.form;
  var current = function() { return document === doc && location.href === url &&
    doc.__metroSnapshot === state && state.token === token && el.isConnected &&
    el.ownerDocument === doc && el.form === form; };
  var samePageDestination = function(address, target) {
    var base = doc.querySelector("base[target]");
    target = target || (base && base.target);
    var dest = new URL(address || url, doc.baseURI);
    return (!target || target.toLowerCase() === "_self") && dest.origin === location.origin &&
      (dest.protocol === "http:" || dest.protocol === "https:") && !dest.username && !dest.password;
  };
  var localForm = function(button) {
    return !form || samePageDestination(
      button && el.hasAttribute("formaction") ? el.formAction : form.action,
      button && el.hasAttribute("formtarget") ? el.formTarget : form.target);
  };
  if (!el || !current()) return { error: "unknown_ref" };
  if (credential(el)) return { error: "credential_field" };
  el.scrollIntoView({ block: "center", inline: "center" });
  if (el.focus) el.focus();
  if (!current()) return { error: "unknown_ref" };
  if (credential(el)) return { error: "credential_field" };
  if (text === null) {
    if (typeof el.click !== "function" || el.disabled) return { error: "unknown_ref" };
    var link = el.closest("a[href]");
    if ((link && (link.hasAttribute("download") || !samePageDestination(link.href, link.target))) ||
        (form && (el.type === "submit" || el.type === "image") && !localForm(true)) ||
        (el.tagName === "INPUT" && el.type === "file")) return { error: "no_page" };
    el.click();
    return { ok: true };
  }
  var tag = el.tagName;
  if (submit && !localForm(false)) return { error: "no_page" };
  if (el.isContentEditable) {
    el.innerText = text;
    el.dispatchEvent(new InputEvent("input", { bubbles: true }));
  } else {
    if ((tag !== "INPUT" && tag !== "TEXTAREA" && tag !== "SELECT") || el.disabled || el.readOnly ||
        (tag === "INPUT" && ["password", "file"].includes(el.type))) return { error: "not_editable" };
    var proto = tag === "TEXTAREA" ? HTMLTextAreaElement.prototype : tag === "SELECT" ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, "value").set.call(el, text);
    el.dispatchEvent(new Event("input", { bubbles: true }));
    if (!current()) return submit ? { error: "unknown_ref" } : { ok: true };
    el.dispatchEvent(new Event("change", { bubbles: true }));
  }
  if (!submit) return { ok: true };
  if (!current()) return { error: "unknown_ref" };
  if (!localForm(false)) return { error: "no_page" };
  var opts = { key: "Enter", code: "Enter", bubbles: true, cancelable: true };
  var go = el.dispatchEvent(new KeyboardEvent("keydown", opts));
  if (!current()) return { error: "unknown_ref" };
  el.dispatchEvent(new KeyboardEvent("keyup", opts));
  if (!current()) return { error: "unknown_ref" };
  if (go && form) {
    if (!localForm(false)) return { error: "no_page" };
    HTMLFormElement.prototype.requestSubmit.call(form);
  }
  return { ok: true };
})`;

// ---------------------------------------------------------------- agent jobs

export type Job = { id: string; op: string; request: Record<string, unknown> };
export type JobAnswer = { ok: true; response: Record<string, unknown> } | { ok: false; error: string };

const fail = (error: string): JobAnswer => ({ ok: false, error });

async function viewOf(id: string): Promise<PageView | null> {
  await waitOn(viewWaiters, id, VIEW_WAIT_MS, () => views.has(id) || !tab(id));
  return views.get(id) ?? null;
}

/** Waits for the page to settle: any navigation the action started has loaded. */
async function settle(id: string, before: number, opening = false) {
  await sleep(SETTLE_MS);
  const t = tab(id);
  if (!t) return;
  if (opening || t.loading || (navSeq.get(id) ?? 0) !== before) {
    await waitOn(navWaiters, id, LOAD_WAIT_MS, () => {
      const current = tab(id);
      // GTK can report a finished about:blank before committing a new
      // WebView's first real page. It isn't the end of browser_open.
      return !current || !!current.error || blocked.has(id)
        || (!current.loading && (!opening || !!current.url));
    });
  }
}

const PAGE = `({ url: location.href, title: document.title })`;
const LOG = `(function() {
  var log = document.__metroConsole;
  return { url: location.href, title: document.title,
    entries: log ? log.entries.slice(-${MAX_CONSOLE}) : [], dropped: log ? log.dropped : 0 };
})()`;

// What each read answers besides its address and title, with its types.
// The page can forge the whole reply, so a wrong type fails the read.
type Check = (v: unknown) => boolean;
const str: Check = v => typeof v === "string";
const optStr: Check = v => v === undefined || typeof v === "string";
const list = (max: number, item: Record<string, Check>): Check => v =>
  Array.isArray(v) && v.length <= max && v.every(x =>
    x !== null && typeof x === "object" && !Array.isArray(x) &&
    Object.keys(x).every(k => Object.prototype.hasOwnProperty.call(item, k)) &&
    Object.entries(item).every(([k, c]) => c((x as Record<string, unknown>)[k])));
const ITEM = { ref: str, text: str };
const SNAPSHOT_FIELDS: Record<string, Check> = {
  text: str, truncated: v => typeof v === "boolean",
  headings: list(40, { ...ITEM, level: str }), links: list(80, { ...ITEM, url: str }),
  fields: list(40, { ...ITEM, value: optStr }), buttons: list(60, ITEM),
};
const CONSOLE_FIELDS: Record<string, Check> = {
  entries: list(MAX_CONSOLE, { level: str, text: str }), dropped: v => Number.isInteger(v) && (v as number) >= 0,
};

/** What a click or type answers when its outcome is unknown: it may have happened. */
export const OUTCOME_UNKNOWN = "action_uncertain";
const ACTION_ERRORS = ["unknown_ref", "no_page", "not_editable", "credential_field"];

const ref = (r: unknown) => typeof r === "string" && /^e\d{1,7}$/.test(r) ? r : null;

/** Runs one agent job on its run's tab. */
export async function runJob(job: Job, watching?: () => boolean, shown: () => boolean = () => true): Promise<JobAnswer> {
  const req = job.request;
  if (job.op === "approve") return askApproval(job);
  const runId = typeof req.run_id === "string" ? req.run_id : "";
  if (!runId) return fail("failed");
  if (!watching?.()) return fail("hidden");
  const g = (req.guard as { origins?: unknown } | undefined)?.origins;
  const origins = Array.isArray(g) ? g.filter((o): o is string => typeof o === "string") : [];
  const url = typeof req.url === "string" ? req.url : "";
  if (!origins.length || job.op === "open" && !approvedOrigin(url, origins)) return fail("no_page");
  const existing = untracked(tabs).find(t => t.agent?.runId === runId);
  if (!existing && job.op !== "open") return fail("no_page");
  if (existing?.busy) return fail("busy");
  // A new tab starts at the approved page itself (its web view's first
  // `src`). On Linux GTK, a load() sent as a new about:blank view attached
  // never reached the site (NSH 0.6.1, WebKitGTK 2.54), so open failed.
  // It mounts (and so loads) only once its page is on screen (act).
  const id = existing?.id ?? openTab(job.op === "open" ? url : "", { runId, name: typeof req.agent === "string" ? req.agent : "Agent" }, false);
  if (!id) return fail("tabs_full");
  if (!existing) listShown.set(false);
  patch(id, { busy: true });
  try {
    if (existing?.takenOver) {
      const released = await waitOn(releaseWaiters, id, TAKE_OVER_WAIT_MS, () => !tab(id)?.takenOver);
      if (!released) return fail("taken_over");
      if (!tab(id)) return fail("closed");
    }
    guards.set(id, origins);
    return await act(id, job, () => watching() && shown(), origins, url, !existing);
  } finally {
    if (tab(id)) patch(id, { busy: false });
  }
}

function approvedOrigin(url: string, origins: readonly string[]): string | null {
  if (!url || url === "about:blank" || !checkPage(url, origins).ok) return null;
  return new URL(url).origin;
}

async function act(id: string, job: Job, watching: () => boolean, origins: readonly string[], openUrl: string, fresh = false): Promise<JobAnswer> {
  const req = job.request;
  const visible = () => watching() && !untracked(listShown) && untracked(activeTabId) === id;
  // A tab this job just opened gets a moment for its first layout; its web
  // view (and so its first request) comes only once it's on screen. Never
  // shown: it goes, having loaded nothing.
  if (fresh) {
    for (const end = Date.now() + VIEW_WAIT_MS; !visible() && Date.now() < end && tab(id);) await sleep(50);
    if (!visible()) { if (tab(id)) closeTab(id); return fail("hidden"); }
    // Taken over meanwhile: the person gets the tab, blank, never the
    // agent's page.
    if (tab(id)?.takenOver) {
      patch(id, { src: "about:blank", url: "", loading: false, mounted: true });
      return fail("taken_over");
    }
    patch(id, { mounted: true });
  }
  if (!visible()) return fail("hidden");
  const view = await viewOf(id);
  if (!view) return fail(tab(id) ? "hidden" : "closed");
  const control = controlSeq.get(id);
  const ready = () => visible() && views.get(id) === view && controlSeq.get(id) === control &&
    !!tab(id) && !tab(id)?.takenOver;
  const t = tab(id);
  if (!t) return fail("closed");
  if (!ready()) return fail(visible() ? "taken_over" : "hidden");
  const origin = approvedOrigin(t.url, origins);
  const seq = () => navSeq.get(id) ?? 0;
  const before = seq();
  const current = () => ready() && seq() === before;
  const read = async (script: string, url: string, fields: Record<string, Check>): Promise<JobAnswer> => {
    const n = seq();
    const r = await bridgeCall(view, script, url, () => ready() && seq() === n);
    if (!ready()) return fail("hidden");
    if (seq() !== n) return fail("no_page");
    if (!r.ok) return fail(r.error === "timeout" ? "timeout" : r.error === "no_bridge" ? "unavailable" : "script_failed");
    const v = r.value;
    if (v.url !== url || typeof v.title !== "string") return fail("script_failed");
    // A fresh answer from this read's own fields only, each of its type:
    // anything else the page put in never reaches the server.
    const response: Record<string, unknown> = { v: 1, url, title: v.title };
    for (const [k, check] of Object.entries(fields)) {
      if (!check(v[k])) return fail("script_failed");
      response[k] = v[k];
    }
    return { ok: true, response };
  };
  if (job.op === "open" || job.op === "back" || job.op === "forward") {
    const expected = job.op === "open" ? approvedOrigin(openUrl, origins) : origin;
    if (!expected || job.op !== "open" && blocked.has(id)) return fail("no_page");
    // A tab this open just made is already loading openUrl.
    if (job.op === "open") { if (!fresh) go(id, openUrl); }
    else if (job.op === "back") back(id);
    else forward(id);
    const landedPage = async () => {
      await settle(id, before, job.op === "open");
      const landed = tab(id);
      if (!landed) return fail("closed");
      if (!ready()) return fail("hidden");
      if (landed.error) return fail("navigation_failed");
      if (landed.loading || (job.op === "open" && !landed.url && !blocked.has(id))) return fail("timeout");
      if (blocked.has(id) || approvedOrigin(landed.url, origins) !== expected) return fail("no_page");
      return read(PAGE, landed.url, {});
    };
    const answer = await landedPage();
    // A trailing navigation notice can invalidate the page read after it
    // loaded. Read again if it is still the approved page; never load or
    // replay an action a second time.
    const landed = tab(id);
    if (job.op === "open" && !answer.ok && answer.error === "no_page" &&
        ready() && landed && !blocked.has(id) && approvedOrigin(landed.url, origins) === expected) {
      return landedPage();
    }
    return answer;
  }
  if (!origin || t.loading || t.error || blocked.has(id)) return fail("no_page");
  switch (job.op) {
    case "snapshot": {
      snapshots.delete(id);
      const seed = nextRef;
      // Each snapshot emits at most 220 refs. Never recycle stale ref names.
      if (seed + 256 >= 10_000_000) return fail("unavailable");
      nextRef += 256;
      const token = Array.from(crypto.getRandomValues(new Uint8Array(16)), b => b.toString(16).padStart(2, "0")).join("");
      const answer = await read(SNAPSHOT_SCRIPT(seed, token), t.url, SNAPSHOT_FIELDS);
      if (answer.ok && !current()) return fail("no_page");
      if (answer.ok) snapshots.set(id, { seed, token });
      return answer;
    }
    case "console": return read(LOG, t.url, CONSOLE_FIELDS);
    case "click":
    case "type": {
      const r = ref(req.ref);
      const snapshot = snapshots.get(id);
      const n = r ? Number(r.slice(1)) : 0;
      if (!r || !snapshot || n <= snapshot.seed || n > snapshot.seed + 220) return fail("unknown_ref");
      const text = job.op === "click" ? null : typeof req.text === "string" ? req.text : "";
      const args = [r, snapshot.token, text, req.submit === true].map(x => JSON.stringify(x)).join(", ");
      const a = await bridgeCall(view, `${TARGET}(${args})`, t.url, current);
      if (!a.ok && a.sent && a.error !== "scope") {
        // The script went in but its answer didn't come back as agreed: the
        // action may have happened. Say so; never send it again.
        return fail(OUTCOME_UNKNOWN);
      }
      if (!a.ok) {
        if (!ready()) return fail(visible() ? "taken_over" : "hidden");
        return fail(a.error === "no_bridge" ? "unavailable" : a.error === "abandoned" ? "no_page" : "unknown_ref");
      }
      const v = a.value, keys = Object.keys(v).join(",");
      if (keys === "error" && ACTION_ERRORS.includes(v.error as string)) return fail(v.error as string);
      if (keys !== "ok" || v.ok !== true) return fail(OUTCOME_UNKNOWN);
      await settle(id, before);
      if (!ready()) return fail("hidden");
      // A resulting page (even another approved origin) is not the target
      // of this action. Never return its title or URL with the action.
      return { ok: true, response: { v: 1 } };
    }
    default:
      return fail("failed");
  }
}

// ---------------------------------------------------------------- approvals

const APPROVAL_ID = /^[A-Za-z0-9_-]{1,128}$/;

/**
 * An approval request as the Web tab may show it: an exact origin that is
 * the URL's own, on an address the browser may open; null otherwise (then
 * it's denied without being shown).
 */
export function approvalRequest(job: Job): ApprovalRequest | null {
  const r = job.request;
  if (r.kind !== "origin" || typeof r.approval_id !== "string" || !APPROVAL_ID.test(r.approval_id)) return null;
  const exact = exactOrigin(r.origin);
  if (!exact.ok || exact.origin !== r.origin) return null;
  if (typeof r.url !== "string" || !checkPage(r.url, null).ok) return null;
  let url: URL;
  try { url = new URL(r.url); } catch { return null; }
  if (url.origin !== exact.origin) return null;
  const privateSite = privateAgentHost(url.hostname);
  return {
    jobId: job.id,
    approvalId: r.approval_id,
    kind: "origin",
    url: url.href,
    origin: exact.origin,
    agent: typeof r.agent === "string" && r.agent.trim() ? r.agent.trim().slice(0, 64) : "An agent",
    privateSite,
  };
}

async function askApproval(job: Job): Promise<JobAnswer> {
  const request = approvalRequest(job);
  if (!request || decisions.has(job.id)) return { ok: true, response: { v: 1, decision: "deny" } };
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
