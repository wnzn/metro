// This desktop app as the signed-in person's browser host: while a session
// is on, it long-polls Metro for the person's own `browser_*` jobs and runs
// each on the Web tab's agent tab (browser.ts). Only the desktop app does
// this, and only where it can show web pages and run scripts in them; the
// web app never claims, so agents are told the browser isn't available.
//
// Readiness depends on the WebView handshake, not saved sites. New hosts
// advertise automatic public browsing separately. An unknown-field refusal
// falls back to the 0.7.2 claim, then the 0.7.1 ready-only claim. A
// permission refusal never selects a fallback.
//
// The host id is random per app start and never stored; jobs for a run
// stick to the host that started serving them while it stays online.

import { lifecycle, signal, untracked } from "nsh";
import { ApiError } from "../../api/client";
import type { BrowserCapability, BrowserJob, BrowserPrefs } from "../../api/browser";
import { isWebApp } from "../../platform";
import { apiClient, onSessionEnd, onSessionStart, sessionGuard } from "../../store";
import { checkPage, exactOrigin, privateAgentHost } from "./addresses";
import { browserVisible, closeTab, jobGone, pageOnScreen, resetBrowser, revealBrowser, runJob, tabs } from "./browser";
import { bridgeSupport } from "./bridge";
import { browserSitesReady, isBrowserSite } from "./browserSites";

/** Jobs run at once (approvals wait for the person, so they mustn't block the rest). */
const MAX_RUNNING = 4;
/** Shortest time between two claims that brought nothing. */
const MIN_POLL_MS = 1_000;
/** Runs whose approvals one session keeps (oldest forgotten first). */
export const MAX_APPROVED_RUNS = 64;
/** Run consent state, not a limit on the saved sites list. */
export const MAX_RUN_ORIGINS = 32;

export type HostClient = {
  /** `capability` null: the older claim, `{host}` only (servers before 0.7.2). */
  browserClaim(host: string, capability: BrowserCapability | null, signal?: AbortSignal): Promise<BrowserJob | null>;
  browserResult(id: string, host: string, answer: Awaited<ReturnType<typeof runJob>>): Promise<unknown>;
};

/**
 * Where this app's browser host is, for Settings: not started (signed out,
 * or the web app), starting, claiming, or refused by the server.
 */
export type HostStatus = "off" | "starting" | "serving" | "refused";
export const browserHostStatus = signal<HostStatus>("off");

/**
 * Whether this app's web view can run agent actions: null until known. One
 * answer for Settings and every claim; set from bridgeSupport (a real web
 * view answered the bridge handshake). A person's own tabs don't depend on
 * it.
 */
export const browserSupported = signal<boolean | null>(null);

/** A 0.7.1 server refusing the claim's newer fields (not a permission refusal). */
export const olderClaimRefused = (e: unknown) =>
  e instanceof ApiError && e.kind === "http" && e.status === 422 && /unknown field/i.test(e.message);

const hex = (n: number) => Array.from(crypto.getRandomValues(new Uint8Array(n)), b => b.toString(16).padStart(2, "0")).join("");

const UNAVAILABLE = { ok: false as const, error: "unavailable" };
const canServe = (c: BrowserCapability) => c.configured && c.supported;

/**
 * Serves jobs until `live()` turns false or `signal` aborts: "refused" when
 * the server won't serve this session's browser, else "stopped". `run`
 * executes one job (browser.runJob in the app). `capability` is read for
 * every claim; `watch` (called on changes) lets a claim sent unable to take
 * jobs end early once it can, so the next says so. A claim sent able isn't
 * cut short (a job it was given would be lost); a job it brings after the
 * app became unable is answered `unavailable`.
 */
export async function serveBrowser(
  client: HostClient, live: () => boolean, signal: AbortSignal,
  run: (job: BrowserJob) => ReturnType<typeof runJob>,
  host = `bh_${hex(16)}`,
  capability: () => BrowserCapability = () => ({ configured: true, supported: true }),
  watch?: (changed: () => void) => () => void,
): Promise<"stopped" | "refused"> {
  let running = 0;
  let backoff = 1_000;
  let protocol: "current" | "readiness" | "legacy" = "current";
  let freed: (() => void) | null = null;
  const sleep = (ms: number) => new Promise<void>(r => { const t = setTimeout(r, ms); signal.addEventListener("abort", () => { clearTimeout(t); r(); }, { once: true }); });
  const answer = (id: string, a: Awaited<ReturnType<typeof runJob>>) =>
    client.browserResult(id, host, a).catch(e => { if (e instanceof ApiError && e.status === 410) jobGone(id); });
  while (live() && !signal.aborted) {
    if (running >= MAX_RUNNING) {
      await new Promise<void>(r => { freed = r; });
      continue;
    }
    const sent = capability();
    const able = sent.configured && sent.supported;
    if (protocol === "legacy" && !able) {
      // The older server can't be told: don't claim until this app is able.
      await new Promise<void>(r => {
        const unwatch = watch ? watch(() => { if (canServe(capability())) done(); }) : () => {};
        const t = setTimeout(() => done(), 2_000);
        function done() { clearTimeout(t); unwatch(); signal.removeEventListener("abort", done); r(); }
        signal.addEventListener("abort", done, { once: true });
      });
      continue;
    }
    const claim = new AbortController();
    const abort = () => claim.abort();
    signal.addEventListener("abort", abort, { once: true });
    const unwatch = !able && watch ? watch(() => { if (canServe(capability())) claim.abort(); }) : () => {};
    let job: BrowserJob | null;
    const began = Date.now();
    try {
      job = await client.browserClaim(host, protocol === "legacy" ? null
        : protocol === "readiness" ? { configured: sent.configured, supported: sent.supported } : sent, claim.signal);
      backoff = 1_000;
    } catch (e) {
      if (signal.aborted || !live()) return "stopped";
      if (claim.signal.aborted) continue; // it became able: claim again, saying so
      if (protocol !== "legacy" && olderClaimRefused(e)) {
        protocol = protocol === "current" && sent.publicAlways ? "readiness" : "legacy";
        continue;
      }
      // 401/403/404: this server can't serve the browser for this session.
      if (e instanceof ApiError && e.kind !== "network" && e.kind !== "timeout" && !e.transient) return "refused";
      await sleep(backoff);
      backoff = Math.min(backoff * 2, 30_000);
      continue;
    } finally {
      unwatch();
      signal.removeEventListener("abort", abort);
    }
    if (!job) {
      // A long poll that ends at once (not a real server's 20 s): don't spin.
      if (!claim.signal.aborted && Date.now() - began < MIN_POLL_MS) await sleep(MIN_POLL_MS - (Date.now() - began));
      continue;
    }
    if (!live()) continue;
    if (!able || !canServe(capability())) {
      void answer(job.id, UNAVAILABLE);
      continue;
    }
    running++;
    const j = job;
    void run(j).catch(() => ({ ok: false as const, error: "failed" })).then(async a => {
      if (!live()) return;
      await answer(j.id, a);
    }).finally(() => {
      running--;
      const f = freed;
      freed = null;
      f?.();
    });
  }
  return "stopped";
}

let stop: AbortController | null = null;
let policyGeneration = 0;
let editingPolicy = false;
const automaticRuns = new Set<string>();

/** Cancel local automatic work as soon as a policy edit starts/finishes. */
export function browserPolicyChanging(editing = false) {
  editingPolicy = editing;
  policyGeneration++;
  for (const tab of untracked(tabs)) {
    if (tab.agent && automaticRuns.has(tab.agent.runId) && !tab.takenOver) closeTab(tab.id);
  }
  automaticRuns.clear();
}

onSessionStart(() => {
  stop?.abort();
  browserHostStatus.set("off");
  if (isWebApp()) return;
  const controller = new AbortController();
  stop = controller;
  const live = sessionGuard();
  const current = () => live() && !controller.signal.aborted;
  browserHostStatus.set("starting");
  const capability = (): BrowserCapability => ({
    configured: true,
    supported: untracked(browserSupported) === true,
    publicAlways: true,
  });
  const ready = () => canServe(capability());
  void bridgeSupport().then(async supported => {
    const client = apiClient();
    if (!client || !current()) return;
    browserSupported.set(supported);
    browserHostStatus.set("serving");
    const ended = await serveBrowser(client, current, controller.signal, browserJobs(ready,
      () => current() && untracked(lifecycle) === "active",
      () => untracked(browserVisible), pageOnScreen, client.browserPrefs), undefined, capability);
    if (stop === controller) browserHostStatus.set(ended === "refused" ? "refused" : "off");
  }).catch(() => { if (stop === controller) browserHostStatus.set("off"); });
});

/**
 * Local consent, bound to this desktop session, the run and one exact
 * canonical origin. An approval needs a well-formed exact origin matching
 * its URL, the app in use, an explicit Approve and the Web tab still shown;
 * only private origins must be configured. Automatic authorization uses
 * only public HTTPS and rechecks the current policy before each job. The
 * host still fences all jobs to the exact origins and foreground tab.
 */
export function browserJobs(
  able: () => boolean, active: () => boolean, visible: () => boolean,
  /** The page itself is on screen (a placed, non-empty slot); approvals need only `visible`. */
  shown: () => boolean = visible,
  readPrefs?: () => Promise<BrowserPrefs>,
  privateConfigured: (origin: string) => boolean = isBrowserSite,
) {
  const approved = new Map<string, Set<string>>();
  const deny = { ok: true as const, response: { v: 1, decision: "deny" } };
  const limit = { ok: false as const, error: "approval_limit" };
  const changed = { ok: false as const, error: "policy_changed" };
  const generation = () => policyGeneration;
  return async (job: BrowserJob): ReturnType<typeof runJob> => {
    const run = job.request.run_id;
    if (typeof run !== "string" || !run) return { ok: false, error: "failed" };
    const origin = (value: unknown) => {
      if (typeof value !== "string" || !checkPage(value, null).ok) return "";
      try { return new URL(value).origin; } catch { return ""; }
    };
    if (job.op === "approve") {
      const exact = exactOrigin(job.request.origin);
      const target = exact.ok && exact.origin === job.request.origin ? exact.origin : "";
      const had = approved.get(run);
      if (!target || job.request.kind !== "origin" || origin(job.request.url) !== target || !able() || !active() || editingPolicy) {
        return deny;
      }
      const privateSite = privateAgentHost(new URL(target).hostname);
      if (privateSite) {
        await browserSitesReady;
        if (!privateConfigured(target)) return { ok: false, error: "private_not_configured" };
        if (!able() || !active() || editingPolicy) return deny;
      }
      if (!had?.has(target) && (had?.size ?? 0) >= MAX_RUN_ORIGINS) return limit;
      const before = generation();
      const answer = await runJob(job);
      if (answer.ok && answer.response.decision === "approve" && able() && active() && visible() && generation() === before) {
        if (privateSite && !privateConfigured(target)) return { ok: false, error: "private_not_configured" };
        const origins = approved.get(run) ?? new Set<string>();
        if (!origins.has(target) && origins.size >= MAX_RUN_ORIGINS) return limit;
        origins.add(target);
        approved.delete(run);
        if (approved.size >= MAX_APPROVED_RUNS) approved.delete(approved.keys().next().value!);
        approved.set(run, origins);
        return answer;
      }
      return deny;
    }
    if (!able()) return UNAVAILABLE;
    if (!active()) return { ok: false, error: "hidden" };
    const before = generation();
    const publicGuard = job.request.public_always as { origins?: unknown; space_id?: unknown } | undefined;
    if (!visible() && publicGuard === undefined) return { ok: false, error: "hidden" };
    const auto = new Set<string>();
    if (publicGuard !== undefined) {
      if (!publicGuard || !Array.isArray(publicGuard.origins) || !publicGuard.origins.length
        || publicGuard.origins.length > MAX_RUN_ORIGINS
        || (publicGuard.space_id !== null && typeof publicGuard.space_id !== "string")) return changed;
      for (const o of publicGuard.origins) {
        const check = exactOrigin(o);
        if (!check.ok || check.origin !== o || !o.startsWith("https://") || privateAgentHost(new URL(o).hostname)) return changed;
        auto.add(o);
      }
      const prefs = await readPrefs?.().catch(() => null);
      const space = publicGuard.space_id;
      const mode = prefs && (typeof space === "string" ? prefs.spaces[space] ?? prefs.mode : prefs.mode);
      if (mode !== "public_always" || (space === null && !prefs?.personalChat) || editingPolicy || generation() !== before) {
        for (const t of untracked(tabs)) if (t.agent?.runId === run && !t.takenOver) closeTab(t.id);
        return changed;
      }
    }
    const allowed = approved.get(run);
    const proposed = (job.request.guard as { origins?: unknown } | undefined)?.origins;
    const origins = Array.isArray(proposed) ? proposed.filter((o): o is string =>
      typeof o === "string" && (!!allowed?.has(o) || auto.has(o))) : [];
    if (!origins.length || job.op === "open" && !origins.includes(origin(job.request.url))) {
      return { ok: false, error: "no_page" };
    }
    if (origins.length > MAX_RUN_ORIGINS) return limit;
    const watching = () => able() && active() && !editingPolicy && generation() === before && approved.get(run) === allowed;
    if (auto.size) {
      // Only the first automatic open can reveal the Web tab, never a
      // later action in a tab the requester has hidden or switched away from.
      if (!visible() && job.op === "open" && watching()
        && !untracked(tabs).some(t => t.agent?.runId === run) && revealBrowser()) {
        const until = Date.now() + 1_000;
        while (!visible() && watching() && Date.now() < until) await new Promise(r => setTimeout(r, 25));
      }
      // Track only runs with tabs or currently opening one; tab slots and
      // job concurrency are independently bounded.
      for (const id of automaticRuns) if (!untracked(tabs).some(t => t.agent?.runId === id)) automaticRuns.delete(id);
      automaticRuns.add(run);
    }
    if (!watching() || !visible()) return { ok: false, error: "hidden" };
    return runJob({ ...job, request: { ...job.request, guard: { origins } } },
      () => watching() && visible(), shown);
  };
}

onSessionEnd(() => {
  stop?.abort();
  stop = null;
  browserHostStatus.set("off");
  browserPolicyChanging();
  resetBrowser();
});
