// This desktop app as the signed-in person's browser host: while a session
// is on, it long-polls Metro for the person's own `browser_*` jobs and runs
// each on the Web tab's agent tab (browser.ts). Only the desktop app does
// this, and only where it can show web pages and run scripts in them; the
// web app never claims, so agents are told the browser isn't available.
//
// The host id is random per app start and never stored; jobs for a run
// stick to the host that started serving them while it stays online.

import { lifecycle, untracked, WebView } from "nsh";
import proc from "process";
import { ApiError } from "../../api/client";
import type { BrowserJob } from "../../api/browser";
import { isWebApp } from "../../platform";
import { apiClient, onSessionEnd, onSessionStart, sessionGuard } from "../../store";
import { checkPage, developmentOrigins } from "./addresses";
import { browserVisible, jobGone, resetBrowser, runJob } from "./browser";

/** Jobs run at once (approvals wait for the person, so they mustn't block the rest). */
const MAX_RUNNING = 4;

export type HostClient = {
  browserClaim(host: string, signal?: AbortSignal): Promise<BrowserJob | null>;
  browserResult(id: string, host: string, answer: Awaited<ReturnType<typeof runJob>>): Promise<unknown>;
};

const hex = (n: number) => Array.from(crypto.getRandomValues(new Uint8Array(n)), b => b.toString(16).padStart(2, "0")).join("");

/**
 * Serves jobs until `live()` turns false or `signal` aborts. `run` executes
 * one job (browser.runJob in the app).
 */
export async function serveBrowser(
  client: HostClient, live: () => boolean, signal: AbortSignal,
  run: (job: BrowserJob) => ReturnType<typeof runJob>,
  host = `bh_${hex(16)}`,
) {
  let running = 0;
  let backoff = 1_000;
  let freed: (() => void) | null = null;
  const sleep = (ms: number) => new Promise<void>(r => { const t = setTimeout(r, ms); signal.addEventListener("abort", () => { clearTimeout(t); r(); }, { once: true }); });
  while (live() && !signal.aborted) {
    if (running >= MAX_RUNNING) {
      await new Promise<void>(r => { freed = r; });
      continue;
    }
    let job: BrowserJob | null;
    try {
      job = await client.browserClaim(host, signal);
      backoff = 1_000;
    } catch (e) {
      if (signal.aborted || !live()) return;
      // 401/403/404: this server can't serve the browser for this session.
      if (e instanceof ApiError && e.kind !== "network" && e.kind !== "timeout" && !e.transient) return;
      await sleep(backoff);
      backoff = Math.min(backoff * 2, 30_000);
      continue;
    }
    if (!job || !live()) continue;
    running++;
    const j = job;
    void run(j).catch(() => ({ ok: false as const, error: "failed" })).then(async answer => {
      if (!live()) return;
      try {
        await client.browserResult(j.id, host, answer);
      } catch (e) {
        if (e instanceof ApiError && e.status === 410) jobGone(j.id);
      }
    }).finally(() => {
      running--;
      const f = freed;
      freed = null;
      f?.();
    });
  }
}

let stop: AbortController | null = null;

onSessionStart(() => {
  stop?.abort();
  if (isWebApp()) return;
  const development = developmentOrigins(proc.env.METRO_BROWSER_DEV_ORIGINS);
  if (!development.size) return;
  const controller = new AbortController();
  stop = controller;
  const live = sessionGuard();
  void Promise.all([WebView.available(), WebView.evaluateAvailable()]).then(([shows, scripts]) => {
    const client = apiClient();
    if (!shows || !scripts || !client || !live() || controller.signal.aborted) return;
    void serveBrowser(client, live, controller.signal, developmentJobs(development,
      () => live() && untracked(lifecycle) === "active",
      () => untracked(browserVisible)));
  }).catch(() => {});
});

/** Local consent is bound to this desktop session, run and exact configured origin. */
export function developmentJobs(
  development: ReadonlySet<string>, active: () => boolean, visible: () => boolean,
) {
  const approved = new Map<string, Set<string>>();
  return async (job: BrowserJob): ReturnType<typeof runJob> => {
    const run = job.request.run_id;
    if (typeof run !== "string" || !run) return { ok: false, error: "failed" };
    const origin = (value: unknown) => {
      if (typeof value !== "string" || !checkPage(value, null).ok) return "";
      try { return new URL(value).origin; } catch { return ""; }
    };
    if (job.op === "approve") {
      const urlOrigin = origin(job.request.url);
      if (!active() || job.request.kind !== "origin" || job.request.origin !== urlOrigin || !development.has(urlOrigin)) {
        return { ok: true, response: { v: 1, decision: "deny" } };
      }
      const answer = await runJob(job);
      if (answer.ok && answer.response.decision === "approve" && active() && visible()) {
        const origins = approved.get(run) ?? new Set<string>();
        origins.add(urlOrigin);
        if (approved.size >= 64 && !approved.has(run)) approved.delete(approved.keys().next().value!);
        approved.set(run, origins);
        return answer;
      }
      return { ok: true, response: { v: 1, decision: "deny" } };
    }
    if (!active() || !visible()) return { ok: false, error: "hidden" };
    const allowed = approved.get(run);
    const proposed = (job.request.guard as { origins?: unknown } | undefined)?.origins;
    const origins = Array.isArray(proposed) ? proposed.filter((o): o is string =>
      typeof o === "string" && development.has(o) && !!allowed?.has(o)) : [];
    if (!origins.length || job.op === "open" && !origins.includes(origin(job.request.url))) {
      return { ok: false, error: "no_page" };
    }
    return runJob({ ...job, request: { ...job.request, guard: { origins } } },
      () => active() && visible() && approved.get(run) === allowed && origins.every(o => development.has(o)));
  };
}

onSessionEnd(() => {
  stop?.abort();
  stop = null;
  resetBrowser();
});
