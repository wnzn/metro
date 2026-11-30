// The agent browser's executor (browser.ts), the host loop (browserHost.ts)
// and the address rules (addresses.ts), with a fake web view: what each job
// does to the tab, Take over, approvals, and which pages a tab stays on.

import { expect, test } from "nsh/test";
import type { WebViewNavigation } from "nsh";
import { addressFromInput, checkPage, developmentOrigins, privateHost } from "./addresses";
import {
  activeTabId, approvals, attachView, browserSlot, closeTab, decide, go, loadFailed, MAX_TABS, navigated, openTab,
  release, reload, resetBrowser, runJob, setRevealer, takeOver, tabs,
} from "./browser";
import type { PageView } from "./browser";
import { developmentJobs, serveBrowser } from "./browserHost";
import type { BrowserJob } from "../../api/browser";
import { parseBrowserJob, parseBrowserPrefs } from "../../api/browser";

type Call = { kind: string; arg?: unknown };

/** A web view that "loads" synchronously and answers scripts with `answer`. */
function fakeView(id: string, answer?: (script: string, url: string) => unknown) {
  const calls: Call[] = [];
  let url = "about:blank";
  const nav = (url: string, loading: boolean): WebViewNavigation => ({ url, title: loading ? "" : `Title of ${url}`, loading, canGoBack: true, canGoForward: false });
  const view: PageView = {
    evaluate: async (script) => {
      calls.push({ kind: "evaluate", arg: script });
      return { value: answer ? await answer(script, url) : { url, title: `Title of ${url}` } };
    },
    load: ({ src }) => {
      calls.push({ kind: "load", arg: src });
      setTimeout(() => { url = new URL(src).href; navigated(id, nav(url, true)); navigated(id, nav(url, false)); }, 10);
    },
    goBack: () => calls.push({ kind: "back" }),
    goForward: () => calls.push({ kind: "forward" }),
    reload: () => calls.push({ kind: "reload" }),
    stopLoading: () => calls.push({ kind: "stop" }),
  };
  return { view, calls };
}

/** The tab a run's first job opens gets a fake view as soon as it exists. */
function autoView(answer?: (script: string, url: string) => unknown, sendInput?: () => void) {
  const made: Record<string, Call[]> = {};
  const run = (j: BrowserJob) => {
    const result = runJob(j, () => true);
    for (const t of tabs()) {
      if (!made[t.id]) {
        const f = fakeView(t.id, answer);
        if (sendInput) Object.assign(f.view, { sendInput });
        made[t.id] = f.calls;
        attachView(t.id, f.view);
      }
    }
    return result;
  };
  return { run, made };
}

const job = (op: string, request: Record<string, unknown> = {}): BrowserJob =>
  ({ id: `bj_${"0".repeat(31)}${op.length}`, op, request: { v: 1, run_id: "run-1", agent: "Scout", guard: { origins: ["https://example.com", "https://example.org"] }, ...request } });

test("addresses: https anywhere, http only on a private address, nothing else", () => {
  for (const h of ["localhost", "127.0.0.1", "10.0.0.5", "192.168.1.1", "172.20.1.1", "169.254.169.254", "100.100.1.1", "[::1]", "[fd7a:115c:a1e0::1]", "[fe80::1]", "[::ffff:a00:1]", "printer.local", "intranet", "nas.home.arpa"]) {
    expect(privateHost(h)).toBe(true);
  }
  for (const h of ["example.com", "8.8.8.8", "[2606:4700::1]", "metro.dev"]) expect(privateHost(h)).toBe(false);
  expect(checkPage("https://example.com/", null).ok).toBe(true);
  expect(checkPage("http://localhost:3000/", null).ok).toBe(true);
  expect(checkPage("http://example.com/", null)).toEqual({ ok: false, reason: "scheme" });
  expect(checkPage("file:///etc/passwd", null)).toEqual({ ok: false, reason: "scheme" });
  expect(checkPage("https://u:p@example.com/", null)).toEqual({ ok: false, reason: "scheme" });
  // Every agent origin (including HTTPS) must be approved.
  expect(checkPage("http://localhost:3000/a", [])).toEqual({ ok: false, reason: "origin" });
  expect(checkPage("http://localhost:3000/a", ["http://localhost:3000"]).ok).toBe(true);
  expect(checkPage("http://localhost:4000/a", ["http://localhost:3000"])).toEqual({ ok: false, reason: "origin" });
  expect(checkPage("https://example.com/", ["https://example.org"])).toEqual({ ok: false, reason: "origin" });
  expect(addressFromInput("example.com/docs")).toBe("https://example.com/docs");
  expect(addressFromInput("localhost:3000")).toBe("http://localhost:3000/");
  expect(addressFromInput("http://example.com")).toBe(null);
  expect(addressFromInput("two words")).toBe(null);
  expect([...developmentOrigins('["http://localhost:3000", "https://dev.example.com/"]')]).toEqual(["http://localhost:3000", "https://dev.example.com"]);
  expect(developmentOrigins('["https://dev.example.com/path"]').size).toBe(0);
  expect(developmentOrigins(undefined).size).toBe(0);
});

test("a run's first job opens its own tab and shows it; open waits for the page and reports it", async () => {
  resetBrowser();
  const { run, made } = autoView();
  const answer = await run(job("open", { url: "https://example.com/a" }));
  expect(answer).toEqual({ ok: true, response: { v: 1, url: "https://example.com/a", title: "Title of https://example.com/a" } });
  expect(tabs().length).toBe(1);
  expect(tabs()[0]!.agent).toEqual({ runId: "run-1", name: "Scout" });
  expect(activeTabId()).toBe(tabs()[0]!.id);
  expect(made[tabs()[0]!.id]!.map(c => c.kind)).toEqual(["load", "evaluate"]);
  // The same run keeps its tab; another run gets its own.
  await run(job("open", { url: "https://example.com/b" }));
  await run(job("open", { url: "https://example.org/", run_id: "run-2" }));
  expect(tabs().length).toBe(2);
  expect(tabs().map(t => t.agent?.runId)).toEqual(["run-1", "run-2"]);
  resetBrowser();
});

test("a private address needs the run's approval; the tab stops a navigation it wasn't allowed", async () => {
  resetBrowser();
  const { run } = autoView();
  const refused = await run(job("open", { url: "http://localhost:3000/" }));
  expect(refused).toEqual({ ok: false, error: "no_page" });
  expect(tabs()).toEqual([]);
  const ok = await run(job("open", { url: "http://localhost:3000/", guard: { origins: ["http://localhost:3000"] } }));
  expect((ok as any).response.url).toBe("http://localhost:3000/");
  // A page that redirects the agent's tab to another private origin is stopped and goes back.
  const id = tabs()[0]!.id;
  expect(navigated(id, { url: "http://10.0.0.9/", title: "", loading: true, canGoBack: true, canGoForward: false })).toBe(false);
  expect(tabs()[0]!.notice).toContain("development origins");
  navigated(id, { url: "http://localhost:3000/", title: "Back", loading: false, canGoBack: false, canGoForward: false });
  expect(await run(job("snapshot", { guard: { origins: ["http://localhost:3000"] } }))).toEqual({ ok: false, error: "no_page" });
  // A person's tab may go there, but never to public http.
  const mine = openTab("https://example.com/")!;
  expect(navigated(mine, { url: "http://10.0.0.9/", title: "", loading: true, canGoBack: false, canGoForward: false })).toBe(true);
  expect(navigated(mine, { url: "http://example.com/", title: "", loading: true, canGoBack: false, canGoForward: false })).toBe(false);
  resetBrowser();
});

test("snapshot, click and type use fixed document-scoped scripts, even with native input available", async () => {
  resetBrowser();
  let nativeCalls = 0;
  const { made, run } = autoView((script, url) => {
    const seed = /var refs = Object.create\(null\), n = (\d+)/.exec(script);
    if (seed) return { url, title: "Ex", text: "Hello", buttons: [{ ref: `e${Number(seed[1]) + 1}` }], fields: [{ ref: `e${Number(seed[1]) + 2}` }] };
    return { ok: true, url, title: "Ex" };
  }, () => { nativeCalls++; });
  await run(job("open", { url: "https://example.com/" }));
  const snap = await run(job("snapshot")) as any;
  expect((snap as any).response.text).toBe("Hello");
  const clickRef = snap.response.buttons[0].ref, typeRef = snap.response.fields[0].ref;
  expect(await run(job("click", { ref: clickRef }))).toEqual({ ok: true, response: { v: 1 } });
  expect(await run(job("type", { ref: typeRef, text: "a \"quoted\" </script>", submit: true })))
    .toEqual({ ok: true, response: { v: 1 } });
  const scripts = made[tabs()[0]!.id]!.filter(c => c.kind === "evaluate").map(c => String(c.arg));
  expect(scripts.length).toBe(4); // open, snapshot, click, one evaluation for fill and submit
  expect(scripts[2]).toContain(`("${clickRef}",`);
  expect(scripts[3]).toContain(JSON.stringify("a \"quoted\" </script>"));
  expect(scripts[3]).toContain("HTMLFormElement.prototype.requestSubmit.call(form)");
  expect(scripts[3]).toContain('location.href === "https://example.com/"');
  expect(nativeCalls).toBe(0);
  expect(await run(job("click", { ref: "document.body" }))).toEqual({ ok: false, error: "unknown_ref" });
  resetBrowser();
});

test("a form action reports no destination metadata after a navigation", async () => {
  resetBrowser();
  const { run } = autoView((script, url) => {
    const seed = /var refs = Object.create\(null\), n = (\d+)/.exec(script);
    if (seed) return { url, fields: [{ ref: `e${Number(seed[1]) + 1}` }] };
    if (script.includes("requestSubmit.call(form)")) {
      navigated(tabs()[0]!.id, { url: "https://example.org/", title: "New page", loading: false, canGoBack: true, canGoForward: false });
      return { ok: true, url: "https://example.org/", title: "New page" };
    }
    return { url };
  });
  await run(job("open", { url: "https://example.com/" }));
  const field = (await run(job("snapshot")) as any).response.fields[0].ref;
  expect(await run(job("type", { ref: field, text: "Example", submit: true }))).toEqual({ ok: true, response: { v: 1 } });
  expect(await run(job("type", { ref: field, text: "Try again", submit: true }))).toEqual({ ok: false, error: "unknown_ref" });
  resetBrowser();
});

test("a same-URL reload invalidates refs and a later snapshot never reuses them", async () => {
  resetBrowser();
  const { run, made } = autoView((script, url) => {
    const seed = /var refs = Object.create\(null\), n = (\d+)/.exec(script);
    return { url, buttons: seed ? [{ ref: `e${Number(seed[1]) + 1}` }] : [] };
  });
  const url = "https://example.com/";
  await run(job("open", { url }));
  const id = tabs()[0]!.id;
  const first = (await run(job("snapshot")) as any).response.buttons[0].ref;
  navigated(id, { url, title: "Reloaded", loading: false, canGoBack: true, canGoForward: false });
  expect(await run(job("type", { ref: first, text: "test", submit: true }))).toEqual({ ok: false, error: "unknown_ref" });
  const second = (await run(job("snapshot")) as any).response.buttons[0].ref;
  expect(first === second).toBe(false);
  expect(await run(job("click", { ref: first }))).toEqual({ ok: false, error: "unknown_ref" });
  expect(made[id]!.map(c => c.kind)).toEqual(["load", "evaluate", "evaluate", "evaluate"]);
  resetBrowser();
});

test("Take over pauses the agent until Release; jobs then go on", async () => {
  resetBrowser();
  const { run } = autoView();
  await run(job("open", { url: "https://example.com/" }));
  const id = tabs()[0]!.id;
  takeOver(id);
  const waiting = run(job("back"));
  await new Promise(r => setTimeout(r, 30));
  release(id);
  expect((await waiting as any).ok).toBe(true);
  resetBrowser();
});

test("Take over and Release cannot make an in-flight open report a manual page", async () => {
  resetBrowser();
  const { run } = autoView();
  const open = run(job("open", { url: "https://example.com/" }));
  await new Promise(r => setTimeout(r, 25));
  const id = tabs()[0]!.id;
  takeOver(id);
  go(id, "https://example.com/manual");
  release(id);
  expect(await open).toEqual({ ok: false, error: "hidden" });
  expect(tabs()[0]!.url).toBe("https://example.com/manual");
  resetBrowser();
});

test("console reads only from a live document and drops results if navigation crosses origins", async () => {
  resetBrowser();
  let change = false;
  const { run } = autoView((script, url) => {
    if (change) navigated(tabs()[0]!.id, { url: "https://example.org/", title: "Elsewhere", loading: false, canGoBack: true, canGoForward: false });
    return script.includes("document.__metroConsole") ? { url, entries: [{ level: "log", text: "Rendered" }], dropped: 0 } : { url };
  });
  await run(job("open", { url: "https://example.com/" }));
  expect((await run(job("console")) as any).response.entries).toEqual([{ level: "log", text: "Rendered" }]);
  change = true;
  expect(await run(job("console"))).toEqual({ ok: false, error: "no_page" });
  resetBrowser();
});

test("approvals show until the person answers; the answer is the job's", async () => {
  resetBrowser();
  setRevealer(() => true);
  const pending = runJob({ id: "bj_" + "a".repeat(32), op: "approve", request: { approval_id: "ba-1", kind: "origin", url: "http://localhost:3000/", agent: "Scout" } });
  await new Promise(r => setTimeout(r, 0));
  expect(approvals()).toEqual([{ jobId: "bj_" + "a".repeat(32), approvalId: "ba-1", kind: "origin", url: "http://localhost:3000/", agent: "Scout" }]);
  decide("bj_" + "a".repeat(32), "approve");
  expect(await pending).toEqual({ ok: true, response: { v: 1, decision: "approve" } });
  expect(approvals()).toEqual([]);
});

test("manual address and reload use the same native ref across slot changes; reset invalidates it", async () => {
  resetBrowser();
  const id = openTab()!;
  const { view, calls } = fakeView(id);
  attachView(id, view);
  const rect = { x: 1, y: 20, width: 300, height: 300 };
  browserSlot.set(rect);
  go(id, "http://localhost:3000/");
  await new Promise(r => setTimeout(r, 20));
  browserSlot.set(null);
  browserSlot.set(rect);
  expect(tabs()[0]!.title).toBe("Title of http://localhost:3000/");
  loadFailed(id, "failed");
  reload(id);
  expect(tabs()[0]!.error).toBe(null);
  expect(calls).toEqual([{ kind: "load", arg: "http://localhost:3000/" }, { kind: "reload" }]);
  resetBrowser();
  reload(id);
  expect(calls.length).toBe(2);
  expect(browserSlot()).toBe(null);
});

test("desktop development jobs require explicit local approval and the foreground", async () => {
  resetBrowser();
  setRevealer(() => true);
  const origin = "https://example.com", url = `${origin}/smoke`;
  let active = true, visible = true;
  const serve = developmentJobs(new Set([origin]), () => active, () => visible);
  expect(await serve(job("open", { url }))).toEqual({ ok: false, error: "no_page" });
  expect(await serve(job("approve", { kind: "origin", url: "https://example.org/", origin: "https://example.org" })))
    .toEqual({ ok: true, response: { v: 1, decision: "deny" } });
  const approval = job("approve", { kind: "origin", url, origin });
  const unobserved = serve(approval);
  visible = false;
  decide(approval.id, "approve");
  expect(await unobserved).toEqual({ ok: true, response: { v: 1, decision: "deny" } });
  visible = true;
  expect(await serve(job("open", { url }))).toEqual({ ok: false, error: "no_page" });
  const pending = serve(approval);
  decide(approval.id, "approve");
  expect(await pending).toEqual({ ok: true, response: { v: 1, decision: "approve" } });
  expect(await serve(job("open", { url, run_id: "another-run" }))).toEqual({ ok: false, error: "no_page" });
  const open = serve(job("open", { url }));
  const agentTab = tabs()[0]!.id;
  const f = fakeView(agentTab);
  attachView(agentTab, f.view);
  expect((await open).ok).toBe(true);
  const manualTab = openTab();
  expect(await serve(job("snapshot"))).toEqual({ ok: false, error: "hidden" });
  expect(activeTabId()).toBe(manualTab);
  activeTabId.set(agentTab);
  expect((await serve(job("snapshot"))).ok).toBe(true);
  expect(String(f.calls.at(-1)?.arg)).toContain('location.origin === "https://example.com"');
  visible = false;
  expect(await serve(job("open", { url }))).toEqual({ ok: false, error: "hidden" });
  visible = true;
  active = false;
  expect(await serve(job("open", { url }))).toEqual({ ok: false, error: "hidden" });
  resetBrowser();
});

test("full tabs refuse manual and approved agent opens without changing selection or existing tabs", async () => {
  resetBrowser();
  const ids = Array.from({ length: MAX_TABS }, (_, i) => openTab(`https://example.com/${i}`)!);
  expect(tabs().length).toBe(MAX_TABS);
  const before = tabs();
  expect(openTab("https://example.com/5")).toBe(null);
  const { run } = autoView();
  expect(await run(job("open", { url: "https://example.com/5" }))).toEqual({ ok: false, error: "tabs_full" });
  expect(tabs()).toEqual(before);
  expect(activeTabId()).toBe(ids[3]!);
  closeTab(ids[3]!);
  expect(activeTabId()).toBe(ids[2]!);
  expect((await run(job("open", { url: "https://example.com/5" }))).ok).toBe(true);
  resetBrowser();
  expect(tabs()).toEqual([]);
});

test("execution without a foreground predicate fails closed", async () => {
  resetBrowser();
  expect(await runJob(job("open", { url: "https://example.com/" }))).toEqual({ ok: false, error: "hidden" });
  expect(tabs()).toEqual([]);
  resetBrowser();
});

test("the host loop claims, runs and answers; it stops on a refusal and never answers after the session", async () => {
  const answered: unknown[] = [];
  let claims = 0;
  const controller = new AbortController();
  const client = {
    browserClaim: async () => {
      claims++;
      if (claims === 1) return { id: "bj_" + "1".repeat(32), op: "snapshot", request: {} };
      if (claims === 2) { const { ApiError } = await import("../../api/client"); throw new ApiError("http", "no", 404); }
      return null;
    },
    browserResult: async (id: string, host: string, answer: unknown) => { answered.push({ id, host, answer }); },
  };
  await serveBrowser(client, () => true, controller.signal, async () => ({ ok: true, response: { v: 1 } }), "bh_" + "f".repeat(32));
  await new Promise(r => setTimeout(r, 10));
  expect(claims).toBe(2);
  expect(answered).toEqual([{ id: "bj_" + "1".repeat(32), host: "bh_" + "f".repeat(32), answer: { ok: true, response: { v: 1 } } }]);
});

test("the API parses only well-formed jobs and prefs", () => {
  expect(parseBrowserJob({ id: "bj_" + "0".repeat(32), op: "open", request: { url: "https://e.com" } })?.op).toBe("open");
  expect(parseBrowserJob({ id: "x", op: "open" })).toBe(null);
  expect(parseBrowserJob({ id: "bj_" + "0".repeat(32), op: "eval" })).toBe(null);
  expect(parseBrowserPrefs({ personal_chat: true, mode: "allow", spaces: [{ space_id: "s1", mode: "off" }, { space_id: "s2", mode: "?" }], online: true }))
    .toEqual({ personalChat: true, mode: "allow", spaces: { s1: "off" }, online: true });
  expect(parseBrowserPrefs({ personal_chat: true, mode: "classify" })).toBe(null);
});

test("approval records read as browser activity; anyone else's event of that kind is nothing", async () => {
  const { activityOf } = await import("../activity/classify");
  const asked = activityOf({ kind: "browser_approval", text: JSON.stringify({ kind: "private", url: "http://localhost:3000/", agent: "Scout", requested_by: { name: "Alice" } }) });
  expect(asked?.summary).toBe("Browser · approval asked");
  expect(asked?.details).toBe("Scout asked Alice to open http://localhost:3000/, a private address.");
  const done = activityOf({ kind: "browser_approval_resolved", text: JSON.stringify({ decision: "deny", by: { name: "Alice" } }) });
  expect(done?.summary).toBe("Browser · not allowed");
  expect(activityOf({ kind: "browser_approval_resolved", text: "not json" })).toBe(null);
  expect(activityOf({ kind: "browser_approval", text: "{}", actorId: "mallory" })).toBe(null);
  expect(activityOf({ kind: "tool_result", text: "browser_open: https://dev.example.com/" })?.summary)
    .toBe("Tool · Open browser page · complete");
  expect(activityOf({ kind: "tool_result", text: "browser_open: no page\nStopped an unapproved development origin" })?.tone)
    .toBe("danger");
});
