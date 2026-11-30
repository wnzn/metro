// The agent browser's executor (browser.ts), the host loop (browserHost.ts)
// and the address rules (addresses.ts), with a fake web view: what each job
// does to the tab, Take over, approvals, and which pages a tab stays on.

import { expect, test } from "nsh/test";
import type { WebViewNavigation } from "nsh";
import { addressFromInput, checkPage, developmentOrigins, privateHost } from "./addresses";
import {
  activeTabId, approvals, attachView, browserSlot, closeTab, decide, go, loadFailed, MAX_TABS, navigated, openTab,
  pageMessage, release, reload, resetBrowser, runJob, setRevealer, setTrustedInput, takeOver, tabs,
} from "./browser";
import type { PageView } from "./browser";
import { developmentJobs, serveBrowser } from "./browserHost";
import type { BrowserJob } from "../../api/browser";
import { parseBrowserJob, parseBrowserPrefs } from "../../api/browser";

type Call = { kind: string; arg?: unknown };

/** A web view that "loads" synchronously and answers scripts with `answer`. */
function fakeView(id: string, answer: (script: string) => unknown = () => ({ ok: true })) {
  const calls: Call[] = [];
  const nav = (url: string, loading: boolean): WebViewNavigation => ({ url, title: loading ? "" : `Title of ${url}`, loading, canGoBack: true, canGoForward: false });
  const view: PageView = {
    evaluate: async (script) => { calls.push({ kind: "evaluate", arg: script }); return { value: answer(script) }; },
    load: ({ src }) => {
      calls.push({ kind: "load", arg: src });
      setTimeout(() => { navigated(id, nav(src, true)); navigated(id, nav(src, false)); }, 10);
    },
    goBack: () => calls.push({ kind: "back" }),
    goForward: () => calls.push({ kind: "forward" }),
    reload: () => calls.push({ kind: "reload" }),
    stopLoading: () => calls.push({ kind: "stop" }),
  };
  return { view, calls };
}

/** The tab a run's first job opens gets a fake view as soon as it exists. */
function autoView(answer?: (script: string) => unknown) {
  const made: Record<string, Call[]> = {};
  setRevealer(() => {
    for (const t of tabs()) {
      if (!made[t.id]) {
        const f = fakeView(t.id, answer);
        made[t.id] = f.calls;
        attachView(t.id, f.view);
      }
    }
    return true;
  });
  return made;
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
  const made = autoView();
  const answer = await runJob(job("open", { url: "https://example.com/a" }));
  expect(answer).toEqual({ ok: true, response: { v: 1, url: "https://example.com/a", title: "Title of https://example.com/a" } });
  expect(tabs().length).toBe(1);
  expect(tabs()[0]!.agent).toEqual({ runId: "run-1", name: "Scout" });
  expect(activeTabId()).toBe(tabs()[0]!.id);
  expect(made[tabs()[0]!.id]!.map(c => c.kind)).toEqual(["load"]);
  // The same run keeps its tab; another run gets its own.
  await runJob(job("open", { url: "https://example.com/b" }));
  await runJob(job("open", { url: "https://example.org/", run_id: "run-2" }));
  expect(tabs().length).toBe(2);
  expect(tabs().map(t => t.agent?.runId)).toEqual(["run-1", "run-2"]);
  resetBrowser();
});

test("a private address needs the run's approval; the tab stops a navigation it wasn't allowed", async () => {
  resetBrowser();
  autoView();
  const refused = await runJob(job("open", { url: "http://localhost:3000/" }));
  expect(refused).toEqual({ ok: true, response: { v: 1, url: "", title: "", blocked: { url: "http://localhost:3000/", reason: "origin" } } });
  const ok = await runJob(job("open", { url: "http://localhost:3000/", guard: { origins: ["http://localhost:3000"] } }));
  expect((ok as any).response.url).toBe("http://localhost:3000/");
  // A page that redirects the agent's tab to another private origin is stopped and goes back.
  const id = tabs()[0]!.id;
  expect(navigated(id, { url: "http://10.0.0.9/", title: "", loading: true, canGoBack: true, canGoForward: false })).toBe(false);
  expect(tabs()[0]!.notice).toContain("development origins");
  // A person's tab may go there, but never to public http.
  const mine = openTab("https://example.com/");
  expect(navigated(mine, { url: "http://10.0.0.9/", title: "", loading: true, canGoBack: false, canGoForward: false })).toBe(true);
  expect(navigated(mine, { url: "http://example.com/", title: "", loading: true, canGoBack: false, canGoForward: false })).toBe(false);
  resetBrowser();
});

test("snapshot, click and type run page scripts; typed text and refs go only into the script", async () => {
  resetBrowser();
  const made = autoView(script => script.includes("__metroRefs = refs")
    ? { v: 1, url: "https://example.com/", title: "Ex", text: "Hello", headings: [], links: [], fields: [], buttons: [] }
    : { ok: true });
  await runJob(job("open", { url: "https://example.com/" }));
  const snap = await runJob(job("snapshot"));
  expect((snap as any).response.text).toBe("Hello");
  await runJob(job("click", { ref: "e3" }));
  await runJob(job("type", { ref: "e4", text: "a \"quoted\" </script>", submit: true }));
  const scripts = made[tabs()[0]!.id]!.filter(c => c.kind === "evaluate").map(c => String(c.arg));
  expect(scripts.length).toBe(4); // snapshot, click, fill, submit
  expect(scripts[1]).toContain('("e3")');
  expect(scripts[2]).toContain(JSON.stringify("a \"quoted\" </script>"));
  // A ref that isn't one is refused before any script runs.
  expect(await runJob(job("click", { ref: "document.body" }))).toEqual({ ok: false, error: "unknown_ref" });
  resetBrowser();
});

test("where trusted input exists, clicks and typing use it", async () => {
  resetBrowser();
  const inputs: unknown[] = [];
  setRevealer(() => {
    for (const t of tabs()) {
      const f = fakeView(t.id, s => s.includes("return { x:") ? { x: 10, y: 20 } : { ok: true });
      f.view.sendInput = i => inputs.push(i);
      attachView(t.id, f.view);
    }
    return true;
  });
  setTrustedInput(true);
  await runJob(job("open", { url: "https://example.com/" }));
  await runJob(job("click", { ref: "e1" }));
  await runJob(job("type", { ref: "e2", text: "hi", submit: true }));
  expect(inputs).toEqual([
    { type: "click", x: 10, y: 20 },
    { type: "click", x: 10, y: 20 }, { type: "text", text: "hi" }, { type: "key", key: "Enter" },
  ]);
  setTrustedInput(false);
  resetBrowser();
});

test("Take over pauses the agent until Release; jobs then go on", async () => {
  resetBrowser();
  autoView();
  await runJob(job("open", { url: "https://example.com/" }));
  const id = tabs()[0]!.id;
  takeOver(id);
  const waiting = runJob(job("back"));
  await new Promise(r => setTimeout(r, 30));
  release(id);
  expect((await waiting as any).ok).toBe(true);
  resetBrowser();
});

test("console lines are kept per tab, bounded, and only from the console script's messages", async () => {
  resetBrowser();
  autoView();
  await runJob(job("open", { url: "https://example.com/" }));
  const id = tabs()[0]!.id;
  const origin = "https://example.com";
  pageMessage(id, JSON.stringify({ origin, metroConsole: { level: "error", text: "boom" } }));
  pageMessage(id, JSON.stringify({ origin: "https://unapproved.test", metroConsole: { text: "ignore" } }));
  pageMessage(id, "not json");
  pageMessage(id, JSON.stringify({ other: 1 }));
  for (let i = 0; i < 120; i++) pageMessage(id, JSON.stringify({ origin, metroConsole: { level: "log", text: `line ${i}` } }));
  const answer = await runJob(job("console")) as any;
  expect(answer.response.entries.length).toBe(100);
  expect(answer.response.dropped).toBe(21);
  // browser_open starts a fresh log.
  await runJob(job("open", { url: "https://example.com/next" }));
  expect((await runJob(job("console")) as any).response.entries).toEqual([]);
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
  const id = openTab();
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
  expect(String(f.calls.at(-1)?.arg)).toContain('["https://example.com"].includes(location.origin)');
  visible = false;
  expect(await serve(job("open", { url }))).toEqual({ ok: false, error: "hidden" });
  visible = true;
  active = false;
  expect(await serve(job("open", { url }))).toEqual({ ok: false, error: "hidden" });
  resetBrowser();
});

test("tabs: four at most, the oldest idle one makes room; closing picks a neighbour", () => {
  resetBrowser();
  const ids = Array.from({ length: MAX_TABS }, (_, i) => openTab(`https://example.com/${i}`));
  expect(tabs().length).toBe(MAX_TABS);
  const fifth = openTab("https://example.com/5");
  expect(tabs().length).toBe(MAX_TABS);
  expect(tabs().some(t => t.id === ids[0])).toBe(false);
  closeTab(fifth);
  expect(activeTabId()).toBe(ids[3]);
  resetBrowser();
  expect(tabs()).toEqual([]);
});

test("a job whose tab can't show (no conversation on screen) fails as hidden", async () => {
  resetBrowser();
  setRevealer(() => false);
  // Shortened: the real wait is 10 s.
  const answer = await Promise.race([runJob(job("snapshot")), new Promise(r => setTimeout(() => r("waiting"), 50))]);
  expect(answer).toBe("waiting");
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
