// This desktop app as the signed-in person's browser host: while a session
// is on, it long-polls Metro for the person's own `browser_*` jobs and runs
// each on the Web tab's agent tab (browser.ts). Only the desktop app does
// this, and only where it can show web pages and run scripts in them; the
// web app never claims, so agents are told the browser isn't available.
//
// Every claim, re-read each time, says whether this app has development
// sites (`configured`; never the list) and whether its web view can run
// agent actions (`supported`: a real web view answered the message bridge's
// handshake, bridgeSupport in bridge.ts). The desktop claims even when
// either is false, so the server sees it online, but it's given no job
// then, and a job that still arrives (say the list emptied during a long
// poll) is refused as `unavailable`.
//
// A server from before these fields (Metro 0.7.1) refuses them as unknown
// (HTTP 422, "unknown field"). The app then claims as older apps did: `{host}` only,
// and only while it is configured and supported; while it isn't, it doesn't
// claim at all, so that server counts it offline. Other refusals (401, 403,
// 404) still stop the host; they never switch it to the older claim.
//
// The host id is random per app start and never stored; jobs for a run
// stick to the host that started serving them while it stays online.

import { lifecycle, signal, untracked } from "nsh";
import { ApiError } from "../../api/client";
import type { BrowserCapability, BrowserJob } from "../../api/browser";
import { isWebApp } from "../../platform";
import { apiClient, onSessionEnd, onSessionStart, sessionGuard } from "../../store";
import { checkPage, exactOrigin, MAX_BROWSER_SITES } from "./addresses";
import { browserVisible, jobGone, pageOnScreen, resetBrowser, runJob } from "./browser";
import { bridgeSupport } from "./bridge";
import { browserSitesConfigured, browserSitesReady, watchBrowserSites } from "./browserSites";

/** Jobs run at once (approvals wait for the person, so they mustn't block the rest). */
const MAX_RUNNING = 4;
/** Shortest time between two claims that brought nothing. */
const MIN_POLL_MS = 1_000;
/** Runs whose approvals one session keeps (oldest forgotten first). */
export const MAX_APPROVED_RUNS = 64;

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
  let older = false;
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
    if (older && !able) {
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
      job = await client.browserClaim(host, older ? null : sent, claim.signal);
      backoff = 1_000;
    } catch (e) {
      if (signal.aborted || !live()) return "stopped";
      if (claim.signal.aborted) continue; // it became able: claim again, saying so
      if (!older && olderClaimRefused(e)) { older = true; continue; }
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
    configured: untracked(browserSitesConfigured),
    supported: untracked(browserSupported) === true,
  });
  const ready = () => canServe(capability());
  const changes = new Set<() => void>();
  const unwatchSites = watchBrowserSites(() => { for (const f of [...changes]) f(); });
  controller.signal.addEventListener("abort", unwatchSites, { once: true });
  const watch = (f: () => void) => { changes.add(f); return () => { changes.delete(f); }; };
  void Promise.all([bridgeSupport(), browserSitesReady]).then(async ([supported]) => {
    const client = apiClient();
    if (!client || !current()) return;
    browserSupported.set(supported);
    browserHostStatus.set("serving");
    const ended = await serveBrowser(client, current, controller.signal, developmentJobs(ready,
      () => live() && untracked(lifecycle) === "active",
      () => untracked(browserVisible), pageOnScreen), undefined, capability, watch);
    if (stop === controller) browserHostStatus.set(ended === "refused" ? "refused" : "off");
  }).catch(() => { if (stop === controller) browserHostStatus.set("off"); });
});

/**
 * Local consent, bound to this desktop session, the run and one exact
 * canonical origin. An approval needs a well-formed exact origin matching
 * its URL, the app in use, an explicit Approve and the Web tab still shown;
 * the origin needn't be listed (the card can allow it for this run only or
 * add it first). Every job needs `able` (sites listed and a capable web
 * view); the others also the app in use and the Web tab shown, and touch
 * only origins approved for their run. Removing a site revokes no run's
 * approvals; emptying the list stops all jobs. At most MAX_APPROVED_RUNS runs and MAX_BROWSER_SITES origins
 * per run are remembered.
 */
export function developmentJobs(
  able: () => boolean, active: () => boolean, visible: () => boolean,
  /** The page itself is on screen (a placed, non-empty slot); approvals need only `visible`. */
  shown: () => boolean = visible,
) {
  const approved = new Map<string, Set<string>>();
  const deny = { ok: true as const, response: { v: 1, decision: "deny" } };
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
      if (!target || job.request.kind !== "origin" || origin(job.request.url) !== target || !able() || !active()
        || (!had?.has(target) && (had?.size ?? 0) >= MAX_BROWSER_SITES)) {
        return deny;
      }
      const answer = await runJob(job);
      if (answer.ok && answer.response.decision === "approve" && able() && active() && visible()) {
        const origins = approved.get(run) ?? new Set<string>();
        if (!origins.has(target) && origins.size >= MAX_BROWSER_SITES) return deny;
        origins.add(target);
        approved.delete(run);
        if (approved.size >= MAX_APPROVED_RUNS) approved.delete(approved.keys().next().value!);
        approved.set(run, origins);
        return answer;
      }
      return deny;
    }
    if (!able()) return UNAVAILABLE;
    if (!active() || !visible()) return { ok: false, error: "hidden" };
    const allowed = approved.get(run);
    const proposed = (job.request.guard as { origins?: unknown } | undefined)?.origins;
    const origins = Array.isArray(proposed) ? proposed.filter((o): o is string =>
      typeof o === "string" && !!allowed?.has(o)) : [];
    if (!origins.length || job.op === "open" && !origins.includes(origin(job.request.url))) {
      return { ok: false, error: "no_page" };
    }
    return runJob({ ...job, request: { ...job.request, guard: { origins } } },
      () => able() && active() && visible() && approved.get(run) === allowed, shown);
  };
}

onSessionEnd(() => {
  stop?.abort();
  stop = null;
  browserHostStatus.set("off");
  resetBrowser();
});
