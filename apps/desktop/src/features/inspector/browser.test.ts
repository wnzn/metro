// The agent browser's executor (browser.ts), the host loop (browserHost.ts)
// and the address rules (addresses.ts), with a fake web view: what each job
// does to the tab, Take over, approvals, and which pages a tab stays on.

import { expect, test } from "nsh/test";
import type { WebViewNavigation } from "nsh";
import vectors from "../../../../../crates/url-policy/testdata/host_vectors.json";
import { addressFromInput, checkPage, developmentOrigins, exactOrigin, MAX_ENV_BROWSER_ORIGINS, privateHost, siteFromInput } from "./addresses";
import {
  activeTabId, approvals, attachView, browserSlot, closeTab, decide, go, loadFailed, MAX_TABS, navigated, openTab,
  pageMessage, release, reload, resetBrowser, runJob, setRevealer, takeOver, tabs,
} from "./browser";
import type { PageView } from "./browser";
import { browserJobs, browserPolicyChanging, MAX_APPROVED_RUNS, serveBrowser } from "./browserHost";
import { createBrowserSites, MAX_SAVED_SITE_BYTES, parseSavedSites, SITES_KEY } from "./browserSites";
import type { BrowserJob, BrowserMode } from "../../api/browser";
import { fakeBridgePage } from "../../../test/fakePage";
import { parseBrowserJob, parseBrowserPrefs } from "../../api/browser";

type Call = { kind: string; arg?: unknown; script?: string };

/** The snapshot script's full shape around a test's partial answer (items get empty text). */
function fullSnapshot(v: unknown) {
  const o = (v ?? {}) as Record<string, unknown>;
  const items = (k: string) => Array.isArray(o[k]) ? (o[k] as Record<string, unknown>[]).map(i => ({ text: "", ...i })) : [];
  return { text: "", truncated: false, ...o, headings: items("headings"), links: items("links"), fields: items("fields"), buttons: items("buttons") };
}

/** A web view that "loads" synchronously and answers scripts with `answer`. */
function fakeView(id: string, answer?: (script: string, url: string) => unknown, firstLoadMs = 10) {
  const calls: Call[] = [];
  let url = "about:blank";
  const nav = (url: string, loading: boolean): WebViewNavigation => ({ url, title: loading ? "" : `Title of ${url}`, loading, canGoBack: true, canGoForward: false });
  // Through the message bridge: each fixed script is recorded as
  // "evaluate" (the handshake isn't), and answers come back as page messages.
  const page = fakeBridgePage({
    url: () => url,
    post: data => pageMessage(id, view, data),
    answer: async (body, here, call) => {
      calls.push({ kind: "evaluate", arg: body, script: call.script });
      const v = answer ? await answer(body, here) : { url: here, title: `Title of ${here}` };
      return { value: /var refs = Object.create/.test(body) ? fullSnapshot(v) : v };
    },
  });
  const view: PageView = {
    injectJavaScript: script => page.injectJavaScript(script),
    load: ({ src }) => {
      calls.push({ kind: "load", arg: src });
      setTimeout(() => { url = new URL(src).href; navigated(id, nav(url, true)); navigated(id, nav(url, false)); }, 10);
    },
    goBack: () => calls.push({ kind: "back" }),
    goForward: () => calls.push({ kind: "forward" }),
    reload: () => calls.push({ kind: "reload" }),
    stopLoading: () => calls.push({ kind: "stop" }),
  };
  // Like a real web view, it loads its tab's first `src` once mounted.
  setTimeout(() => {
    const t = tabs().find(x => x.id === id);
    if (t && t.src !== "about:blank" && url === "about:blank") {
      url = new URL(t.src).href;
      navigated(id, nav(url, true));
      navigated(id, nav(url, false));
    }
  }, firstLoadMs);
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

test("the address field matches the server's browser_open normalization", () => {
  for (const [input, url] of vectors.browser_addresses) {
    expect(addressFromInput(input!)).toBe(url);
  }
});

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

test("one origin rule for the environment, the device list and approvals: exact, canonical, https or private http", () => {
  expect(exactOrigin("http://localhost:3000")).toEqual({ ok: true, origin: "http://localhost:3000" });
  expect(exactOrigin("https://dev.example.com/")).toEqual({ ok: true, origin: "https://dev.example.com" });
  for (const bad of ["", "http://example.com", "https://dev.example.com/path", "https://dev.example.com?q", "https://dev.example.com#x",
    "https://u:p@dev.example.com", "file:///etc", "javascript:alert(1)", "HTTPS://Dev.Example.com", "https://dev.example.com:443", "localhost:3000", 7, null]) {
    expect(exactOrigin(bad).ok).toBe(false);
  }
  // What a person types is normalized like the address bar, never trimmed of a path.
  expect(siteFromInput("localhost:5173")).toEqual({ ok: true, origin: "http://localhost:5173" });
  expect(siteFromInput(" 192.168.1.20:8080/ ")).toEqual({ ok: true, origin: "http://192.168.1.20:8080" });
  expect(siteFromInput("Dev.Example.com")).toEqual({ ok: true, origin: "https://dev.example.com" });
  expect(siteFromInput("https://dev.example.com:443/")).toEqual({ ok: true, origin: "https://dev.example.com" });
  expect(siteFromInput("http://example.com").ok).toBe(false);
  expect(siteFromInput("localhost:3000/app")).toEqual({ ok: false, error: "Enter only the site’s origin: no path, query or #fragment." });
  expect(siteFromInput("localhost:3000?x=1").ok).toBe(false);
  expect(siteFromInput("localhost:3000#top").ok).toBe(false);
  // An explicit port is kept with the scheme it ends up with; a path that
  // a parser would normalize away is still refused.
  expect(siteFromInput("localhost:443")).toEqual({ ok: true, origin: "http://localhost:443" });
  expect(siteFromInput("dev.example.com:80")).toEqual({ ok: true, origin: "https://dev.example.com:80" });
  expect(siteFromInput("localhost:3000/..").ok).toBe(false);
  expect(siteFromInput("https://dev.example.com/a/..").ok).toBe(false);
  expect(siteFromInput("localhost:3000//").ok).toBe(false);
  expect(siteFromInput("localhost:3000\\..").ok).toBe(false);
  expect(siteFromInput("https://dev.example.com\\").ok).toBe(false);
  expect(siteFromInput("https://me:pw@dev.example.com").ok).toBe(false);
  expect(siteFromInput("ftp://dev.example.com").ok).toBe(false);
  expect(siteFromInput("").ok).toBe(false);
  // The environment: at most 32, all or nothing.
  const many = Array.from({ length: MAX_ENV_BROWSER_ORIGINS + 1 }, (_, i) => `http://localhost:${3000 + i}`);
  expect(developmentOrigins(JSON.stringify(many.slice(0, MAX_ENV_BROWSER_ORIGINS))).size).toBe(MAX_ENV_BROWSER_ORIGINS);
  expect(developmentOrigins(JSON.stringify(many)).size).toBe(0);
  expect(developmentOrigins('["http://localhost:3000", "http://example.com"]').size).toBe(0);
});

/** An in-memory Storage that answers when `release()` is called. */
function memoryStorage(initial: Record<string, string> = {}) {
  const data = { ...initial };
  let release = () => {};
  const gate = new Promise<void>(r => { release = r; });
  return {
    data, release,
    getItem: async (k: string) => { await gate; return data[k] ?? null; },
    setItem: async (k: string, v: string) => { data[k] = v; },
  };
}

test("device sites: serialized saves and reload beyond 32 without dropping origins", async () => {
  const storage = memoryStorage({ [SITES_KEY]: JSON.stringify(["http://localhost:3000", "http://example.com", "http://localhost:3000", 5]) });
  const sites = createBrowserSites(storage as any, '["https://env.example.com"]');
  const early = sites.add("localhost:4000");
  storage.release();
  await sites.ready;
  expect(await early).toBe(null);
  expect(sites.sites()).toEqual([
    { origin: "https://env.example.com", source: "environment" },
    { origin: "http://localhost:3000", source: "device" },
    { origin: "http://localhost:4000", source: "device" },
  ]);
  expect(JSON.parse(storage.data[SITES_KEY]!)).toEqual(["http://localhost:3000", "http://localhost:4000"]);
  // Already listed (either source): success, nothing changes.
  expect(await sites.add("http://localhost:3000")).toBe(null);
  expect(await sites.add("https://env.example.com")).toBe(null);
  expect(sites.deviceCount()).toBe(2);
  expect(await sites.add("http://localhost:3000/path")).toBe("Enter only the site’s origin: no path, query or #fragment.");
  // Environment sites can't be removed here.
  await sites.remove("https://env.example.com");
  expect(sites.has("https://env.example.com")).toBe(true);
  await sites.remove("http://localhost:3000");
  expect(JSON.parse(storage.data[SITES_KEY]!)).toEqual(["http://localhost:4000"]);
  const many = Array.from({ length: 49 }, (_, i) => `https://site-${i}.example.com`);
  expect((await Promise.all(many.map(o => sites.add(o)))).every(r => r === null)).toBe(true);
  const reloaded = createBrowserSites(storage as any, undefined);
  await reloaded.ready;
  expect(reloaded.deviceCount()).toBe(50);
  expect(reloaded.sites().map(s => s.origin)).toEqual(["http://localhost:4000", ...many]);
  expect(parseSavedSites("not json")).toEqual([]);
  expect(parseSavedSites('["https://a.example/"]')).toEqual([]);
});

test("saved-site byte budget refuses a write without truncating the loaded list", async () => {
  const many = Array.from({ length: 250 }, (_, i) => `https://${"a".repeat(250)}.${"b".repeat(50)}.${i}.example.com`);
  const initial = JSON.stringify(many);
  expect(initial.length).toBeGreaterThan(MAX_SAVED_SITE_BYTES);
  const storage = memoryStorage({ [SITES_KEY]: initial });
  const sites = createBrowserSites(storage as any, undefined);
  storage.release();
  await sites.ready;
  expect(sites.deviceCount()).toBe(250);
  expect(await sites.add("https://example.org")).toContain("available storage");
  expect(storage.data[SITES_KEY]).toBe(initial);
});

test("a run's first job opens its own tab and shows it; open waits for the page and reports it", async () => {
  resetBrowser();
  const { run, made } = autoView();
  const answer = await run(job("open", { url: "https://example.com/a" }));
  expect(answer).toEqual({ ok: true, response: { v: 1, url: "https://example.com/a", title: "Title of https://example.com/a" } });
  expect(tabs().length).toBe(1);
  expect(tabs()[0]!.agent).toEqual({ runId: "run-1", name: "Scout" });
  expect(activeTabId()).toBe(tabs()[0]!.id);
  // The new tab's web view starts at the page (its first src): no load() call.
  expect(tabs()[0]!.src).toBe("https://example.com/a");
  expect(made[tabs()[0]!.id]!.map(c => c.kind)).toEqual(["evaluate"]);
  // The same run keeps its tab, which loads the next page into the same view.
  await run(job("open", { url: "https://example.com/b" }));
  expect(made[tabs()[0]!.id]!.map(c => c.kind)).toEqual(["evaluate", "load", "evaluate"]);
  await run(job("open", { url: "https://example.org/", run_id: "run-2" }));
  expect(tabs().length).toBe(2);
  expect(tabs().map(t => t.agent?.runId)).toEqual(["run-1", "run-2"]);
  resetBrowser();
});

test("open waits through a completed about:blank before the real page loads", async () => {
  resetBrowser();
  const url = "https://example.com/";
  const open = runJob(job("open", { url }), () => true);
  const id = tabs()[0]!.id;
  attachView(id, fakeView(id, undefined, 550).view);
  navigated(id, { url: "about:blank", title: "", loading: false, canGoBack: false, canGoForward: false });
  expect(await open).toEqual({ ok: true, response: { v: 1, url, title: `Title of ${url}` } });
  resetBrowser();
});

test("open confirms the same approved page after a trailing navigation notice without loading again", async () => {
  resetBrowser();
  const url = "https://example.com/";
  const open = runJob(job("open", { url }), () => true);
  const id = tabs()[0]!.id;
  let reads = 0;
  const { view, calls } = fakeView(id, (_script, here) => {
    if (++reads === 1) navigated(id, { url: here, title: "Ready", loading: false, canGoBack: false, canGoForward: false });
    return { url: here, title: "Ready" };
  });
  attachView(id, view);
  expect(await open).toEqual({ ok: true, response: { v: 1, url, title: "Ready" } });
  expect(reads).toBe(2);
  expect(calls.some(c => c.kind === "load")).toBe(false);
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
  expect(tabs()[0]!.notice).toContain("origins authorized");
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
    // A click or type answers exactly { ok: true }; a read, its address and title.
    return script.includes("__metroSnapshot === state") ? { ok: true } : { url, title: "Ex" };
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
  // The exact top-frame address guard is the bridge wrapper's, around the body.
  const wrapped = made[tabs()[0]!.id]!.filter(c => c.kind === "evaluate").map(c => String(c.script));
  expect(wrapped[3]).toContain('window !== window.top || location.origin !== "https://example.com" || location.href !== "https://example.com/"');
  expect(nativeCalls).toBe(0);
  expect(await run(job("click", { ref: "document.body" }))).toEqual({ ok: false, error: "unknown_ref" });
  resetBrowser();
});

test("a form action reports no destination metadata after a navigation", async () => {
  resetBrowser();
  const { run } = autoView((script, url) => {
    const seed = /var refs = Object.create\(null\), n = (\d+)/.exec(script);
    if (seed) return { url, title: "Ex", fields: [{ ref: `e${Number(seed[1]) + 1}` }] };
    if (script.includes("requestSubmit.call(form)")) {
      // The page navigates as the form submits; the answer was already posted.
      setTimeout(() => navigated(tabs()[0]!.id, { url: "https://example.org/", title: "New page", loading: false, canGoBack: true, canGoForward: false }), 0);
      return { ok: true };
    }
    return { url, title: "Ex" };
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
    return { url, title: "Ex", buttons: seed ? [{ ref: `e${Number(seed[1]) + 1}` }] : [] };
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
  expect(made[id]!.map(c => c.kind)).toEqual(["evaluate", "evaluate", "evaluate"]);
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
    return script.includes("document.__metroConsole") ? { url, title: "Ex", entries: [{ level: "log", text: "Rendered" }], dropped: 0 } : { url, title: "Ex" };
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
  const pending = runJob({ id: "bj_" + "a".repeat(32), op: "approve", request: { approval_id: "ba-1", kind: "origin", url: "http://localhost:3000/", origin: "http://localhost:3000", agent: "Scout" } });
  await new Promise(r => setTimeout(r, 0));
  expect(approvals()).toEqual([{ jobId: "bj_" + "a".repeat(32), approvalId: "ba-1", kind: "origin", url: "http://localhost:3000/", origin: "http://localhost:3000", agent: "Scout", privateSite: true }]);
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

test("desktop Ask jobs require explicit local approval and the foreground", async () => {
  resetBrowser();
  setRevealer(() => true);
  const origin = "https://example.com", url = `${origin}/smoke`;
  let active = true, visible = true, able = true;
  const serve = browserJobs(() => able, () => active, () => visible);
  const deny = { ok: true, response: { v: 1, decision: "deny" } };
  expect(await serve(job("open", { url }))).toEqual({ ok: false, error: "no_page" });
  // Malformed, non-canonical or mismatched origins are denied without asking.
  for (const bad of [
    { kind: "origin", url, origin: "https://example.com/" },
    { kind: "origin", url, origin: "https://EXAMPLE.com" },
    { kind: "origin", url: "https://example.org/", origin },
    { kind: "origin", url: "http://example.com/", origin: "http://example.com" },
    { kind: "private", url, origin },
  ]) {
    expect(await serve(job("approve", bad))).toEqual(deny);
    expect(approvals()).toEqual([]);
  }
  const approval = job("approve", { kind: "origin", url, origin, approval_id: "ba-1" });
  const unobserved = serve(approval);
  visible = false;
  decide(approval.id, "approve");
  expect(await unobserved).toEqual(deny);
  visible = true;
  // Not in use: denied without asking.
  active = false;
  expect(await serve(approval)).toEqual(deny);
  active = true;
  expect(await serve(job("open", { url }))).toEqual({ ok: false, error: "no_page" });
  const refused = serve(approval);
  decide(approval.id, "deny");
  expect(await refused).toEqual(deny);
  const pending = serve(approval);
  decide(approval.id, "approve");
  expect(await pending).toEqual({ ok: true, response: { v: 1, decision: "approve" } });
  expect(await serve(job("open", { url, run_id: "another-run" }))).toEqual({ ok: false, error: "no_page" });
  // The approved origin only: the other guard origin isn't passed on.
  expect(await serve(job("open", { url: "https://example.org/" }))).toEqual({ ok: false, error: "no_page" });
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
  expect(String(f.calls.at(-1)?.script)).toContain('location.origin !== "https://example.com"');
  visible = false;
  expect(await serve(job("open", { url }))).toEqual({ ok: false, error: "hidden" });
  visible = true;
  active = false;
  expect(await serve(job("open", { url }))).toEqual({ ok: false, error: "hidden" });
  active = true;
  // An incapable web view never runs or asks, independent of saved sites.
  able = false;
  expect(await serve(job("snapshot"))).toEqual({ ok: false, error: "unavailable" });
  expect(await serve(job("approve", { kind: "origin", url: "https://example.org/", origin: "https://example.org" }))).toEqual(deny);
  expect(approvals()).toEqual([]);
  able = true;
  expect((await serve(job("snapshot"))).ok).toBe(true);
  resetBrowser();
});

test("approvals are remembered for a bounded number of runs, oldest forgotten first", async () => {
  resetBrowser();
  setRevealer(() => true);
  const origin = "https://example.com";
  const serve = browserJobs(() => true, () => true, () => true);
  const approve = async (run: string) => {
    const a = job("approve", { kind: "origin", url: `${origin}/`, origin, run_id: run, approval_id: `ba-${run}` });
    const p = serve(a);
    decide(a.id, "approve");
    return p;
  };
  for (let i = 0; i <= MAX_APPROVED_RUNS; i++) expect((await approve(`run-${i}`) as any).response.decision).toBe("approve");
  const guard = { origins: [origin] };
  const url = `${origin}/`;
  // run-0 was forgotten (the 65th run pushed it out): refused before any tab opens.
  expect(await serve(job("open", { run_id: "run-0", url, guard }))).toEqual({ ok: false, error: "no_page" });
  expect(tabs()).toEqual([]);
  // run-1 still holds its approval and opens.
  const open = serve(job("open", { run_id: "run-1", url, guard }));
  const id = tabs()[0]!.id;
  attachView(id, fakeView(id).view);
  expect((await open).ok).toBe(true);
  resetBrowser();
});

test("automatic jobs require a live public-always choice, and cannot authorize private addresses", async () => {
  resetBrowser();
  let visible = false, revealed = 0;
  setRevealer(() => { visible = true; revealed++; return true; });
  let mode: BrowserMode = "public_always";
  const origin = "https://www.google.com";
  const local = "https://127.0.0.1:8443";
  const serve = browserJobs(() => true, () => true, () => visible, () => true,
    async () => ({ mode, personalChat: true, spaces: {}, online: true }), o => o === local);
  const automatic = (o: string) => job("open", { url: `${o}/`, guard: { origins: [o] },
    public_always: { origins: [o], space_id: null } });
  expect(await serve(automatic(local))).toEqual({ ok: false, error: "policy_changed" });
  expect(await serve(automatic("https://host.tailnet.ts.net"))).toEqual({ ok: false, error: "policy_changed" });
  expect(approvals()).toEqual([]);
  const opened = serve(automatic(origin));
  await Promise.resolve();
  await Promise.resolve();
  const id = tabs()[0]!.id;
  attachView(id, fakeView(id).view);
  expect((await opened).ok).toBe(true);
  expect(revealed).toBe(1);
  visible = false;
  expect(await serve(automatic(origin))).toEqual({ ok: false, error: "hidden" });
  expect(revealed).toBe(1);
  visible = true;
  expect(approvals()).toEqual([]);
  mode = "approve";
  expect(await serve(automatic(origin))).toEqual({ ok: false, error: "policy_changed" });
  mode = "allow";
  expect(await serve(automatic(origin))).toEqual({ ok: false, error: "policy_changed" });
  // Private remains an explicit, configured, per-run approval even in Always.
  mode = "public_always";
  const approval = (o: string) => job("approve", { kind: "origin", origin: o, url: `${o}/`, approval_id: "ba-private" });
  expect(await serve(approval("https://192.168.0.1"))).toEqual({ ok: false, error: "private_not_configured" });
  const a = approval(local);
  const pending = serve(a);
  await Promise.resolve();
  expect(approvals()[0]?.privateSite).toBe(true);
  decide(a.id, "approve");
  expect(await pending).toEqual({ ok: true, response: { v: 1, decision: "approve" } });
  resetBrowser();
});

test("a run can open more than 32 explicitly approved origins and forgets approvals when it ends", async () => {
  resetBrowser();
  setRevealer(() => true);
  const serve = browserJobs(() => true, () => true, () => true);
  const ask = (i: number) => {
    const origin = `https://s${i}.example.com`;
    return job("approve", { kind: "origin", origin, url: `${origin}/`, approval_id: `ba-site-${i}` });
  };
  const origins = Array.from({ length: 40 }, (_, i) => `https://s${i}.example.com`);
  for (let i = 0; i < origins.length; i++) {
    const a = ask(i);
    const pending = serve(a);
    decide(a.id, "approve");
    expect((await pending).ok).toBe(true);
  }
  expect(approvals()).toEqual([]);
  const open = job("open", { url: `${origins[39]}/`, guard: { origins } });
  const pending = serve(open);
  const id = tabs()[0]!.id;
  attachView(id, fakeView(id).view);
  expect((await pending).ok).toBe(true);
  const run = open.request.run_id as string;
  expect(serve.runs()).toEqual([run]);
  serve.forget([run]);
  expect(serve.runs()).toEqual([]);
  expect(await serve(open)).toEqual({ ok: false, error: "no_page" });
  expect(tabs()[0]?.id).toBe(id);
  resetBrowser();
});

test("unrelated saves and failed reads preserve tabs; revoked automatic tabs close only in the affected scope", async () => {
  resetBrowser();
  setRevealer(() => true);
  const prefs = { mode: "public_always" as const, personalChat: true, spaces: {} as Record<string, BrowserMode>, online: true };
  let failed = false;
  const serve = browserJobs(() => true, () => true, () => true, () => true, async () => {
    if (failed) throw new Error("read failed");
    return prefs;
  });
  const origin = "https://example.com";
  const url = `${origin}/`;
  const guard = { origins: [origin] };
  const auto = (run_id: string, space_id: string | null = null) => job("open", {
    run_id, url, guard, public_always: { origins: [origin], space_id },
  });
  const open = async (j: BrowserJob) => {
    const pending = serve(j);
    await Promise.resolve();
    await Promise.resolve();
    const id = activeTabId()!;
    attachView(id, fakeView(id).view);
    expect((await pending).ok).toBe(true);
    return id;
  };
  const chat = await open(auto("chat"));
  const space = await open(auto("space", "space"));
  const taken = await open(auto("taken", "space"));
  takeOver(taken);
  const approval = job("approve", { run_id: "explicit", kind: "origin", origin, url, approval_id: "ba-explicit" });
  const pending = serve(approval);
  decide(approval.id, "approve");
  expect((await pending).ok).toBe(true);
  const explicit = await open(job("open", { run_id: "explicit", url, guard }));
  const ids = () => tabs().map(t => t.id);
  browserPolicyChanging(true);
  expect(ids()).toEqual([chat, space, taken, explicit]);
  browserPolicyChanging(false, { ...prefs, spaces: { unrelated: "off" } });
  expect(ids()).toEqual([chat, space, taken, explicit]);
  browserPolicyChanging(true);
  browserPolicyChanging(false, { ...prefs, personalChat: false, spaces: { unrelated: "off" } });
  expect(ids()).toEqual([space, taken, explicit]);
  failed = true;
  expect(await serve(auto("explicit", "space"))).toEqual({ ok: false, error: "policy_unverified" });
  expect(await serve(auto("space", "space"))).toEqual({ ok: false, error: "policy_unverified" });
  expect(ids()).toEqual([space, taken, explicit]);
  failed = false;
  prefs.spaces.space = "approve";
  expect(await serve(auto("space", "space"))).toEqual({ ok: false, error: "policy_changed" });
  expect(ids()).toEqual([taken, explicit]);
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
  const sent: unknown[] = [];
  let claims = 0;
  const controller = new AbortController();
  const client = {
    browserClaim: async (_host: string, capability: unknown) => {
      claims++;
      sent.push(capability);
      if (claims === 1) return { id: "bj_" + "1".repeat(32), op: "snapshot", request: {} };
      if (claims === 2) { const { ApiError } = await import("../../api/client"); throw new ApiError("http", "no", 404); }
      return null;
    },
    browserResult: async (id: string, host: string, answer: unknown) => { answered.push({ id, host, answer }); },
  };
  expect(await serveBrowser(client, () => true, controller.signal, async () => ({ ok: true, response: { v: 1 } }), "bh_" + "f".repeat(32)))
    .toBe("refused");
  await new Promise(r => setTimeout(r, 10));
  expect(claims).toBe(2);
  expect(sent).toEqual([{ configured: true, supported: true }, { configured: true, supported: true }]);
  expect(answered).toEqual([{ id: "bj_" + "1".repeat(32), host: "bh_" + "f".repeat(32), answer: { ok: true, response: { v: 1 } } }]);
});

test("every claim says what the app can do now; an unsupported app gets no job run", async () => {
  const controller = new AbortController();
  let cap = { configured: true, supported: false };
  const listeners = new Set<() => void>();
  const watch = (f: () => void) => { listeners.add(f); return () => { listeners.delete(f); }; };
  const sent: { configured: boolean; supported: boolean }[] = [];
  const answered: unknown[] = [];
  const ran: string[] = [];
  let waiting: ((v: BrowserJob | null) => void) | null = null;
  const client = {
    browserClaim: (_host: string, capability: { configured: boolean; supported: boolean }, signal?: AbortSignal) => {
      sent.push(capability);
      return new Promise<BrowserJob | null>((resolve, reject) => {
        waiting = resolve;
        signal?.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
      });
    },
    browserResult: async (id: string, _host: string, answer: unknown) => { answered.push({ id, answer }); },
  };
  const done = serveBrowser(client, () => true, controller.signal,
    async j => { ran.push(j.id); return { ok: true, response: { v: 1 } }; }, "bh_" + "e".repeat(32), () => cap, watch);
  await new Promise(r => setTimeout(r, 5));
  expect(sent).toEqual([{ configured: true, supported: false }]);
  // No change in capability: leave the poll in place.
  for (const l of [...listeners]) l();
  await new Promise(r => setTimeout(r, 5));
  expect(sent.length).toBe(1);
  // A job that still arrives for an unable claim is refused, not run.
  waiting!({ id: "bj_" + "2".repeat(32), op: "snapshot", request: {} });
  await new Promise(r => setTimeout(r, 5));
  expect(ran).toEqual([]);
  expect(answered).toEqual([{ id: "bj_" + "2".repeat(32), answer: { ok: false, error: "unavailable" } }]);
  expect(sent.length).toBe(2);
  // A working bridge ends that claim at once; the next says supported.
  cap = { configured: true, supported: true };
  for (const l of [...listeners]) l();
  await new Promise(r => setTimeout(r, 5));
  expect(sent.at(-1)).toEqual({ configured: true, supported: true });
  // A claim is already waiting when support goes away: refuse its job.
  const pollsBefore = sent.length;
  cap = { configured: true, supported: false };
  for (const l of [...listeners]) l();
  await new Promise(r => setTimeout(r, 5));
  expect(sent.length).toBe(pollsBefore);
  waiting!({ id: "bj_" + "3".repeat(32), op: "snapshot", request: {} });
  await new Promise(r => setTimeout(r, 5));
  expect(ran).toEqual([]);
  expect(answered.at(-1)).toEqual({ id: "bj_" + "3".repeat(32), answer: { ok: false, error: "unavailable" } });
  expect(sent.at(-1)).toEqual({ configured: true, supported: false });
  controller.abort();
  expect(await done).toBe("stopped");
  expect(listeners.size).toBe(0);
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

test("an older server refusing the new claim fields gets {host} only, and only while the app is able", async () => {
  const { ApiError } = await import("../../api/client");
  const controller = new AbortController();
  let cap = { configured: true, supported: true };
  const listeners = new Set<() => void>();
  const watch = (f: () => void) => { listeners.add(f); return () => { listeners.delete(f); }; };
  const sent: unknown[] = [];
  const client = {
    // Metro 0.7.1: deny_unknown_fields on {host}, so the new fields are 422.
    browserClaim: async (_host: string, capability: unknown) => {
      sent.push(capability);
      if (capability !== null) throw new ApiError("http", "POST /v1/browser/claim failed with HTTP 422: Failed to deserialize the JSON body into the target type: unknown field `configured`, expected `host` at line 1 column 52", 422);
      await new Promise(r => setTimeout(r, 2));
      return null;
    },
    browserResult: async () => {},
  };
  const done = serveBrowser(client, () => true, controller.signal, async () => ({ ok: true, response: { v: 1 } }),
    "bh_" + "d".repeat(32), () => cap, watch);
  await new Promise(r => setTimeout(r, 30));
  expect(sent[0]).toEqual({ configured: true, supported: true });
  expect(sent.slice(1).every(c => c === null)).toBe(true);
  expect(sent.length >= 2).toBe(true);
  // Unable: no claim at all, so that server sees it offline.
  cap = { configured: false, supported: true };
  await new Promise(r => setTimeout(r, 1_100));
  const quiet = sent.length;
  await new Promise(r => setTimeout(r, 300));
  expect(sent.length).toBe(quiet);
  // Able again: the change wakes it and it claims {host} at once.
  cap = { configured: true, supported: true };
  for (const l of [...listeners]) l();
  await new Promise(r => setTimeout(r, 20));
  expect(sent.length > quiet).toBe(true);
  expect(sent.at(-1)).toBe(null);
  controller.abort();
  expect(await done).toBe("stopped");
});

test("a 0.7.2 server keeps readiness reporting but does not receive public-always capability", async () => {
  const { ApiError } = await import("../../api/client");
  const sent: unknown[] = [];
  const ctrl = new AbortController();
  const client = {
    browserClaim: async (_: string, capability: unknown) => {
      sent.push(capability);
      if (sent.length === 1) throw new ApiError("http", "unknown field `public_always`", 422);
      ctrl.abort();
      return null;
    },
    browserResult: async () => {},
  };
  expect(await serveBrowser(client, () => true, ctrl.signal, async () => ({ ok: false, error: "failed" }),
    "bh_" + "d".repeat(32), () => ({ configured: true, supported: false, publicAlways: true }))).toBe("stopped");
  expect(sent).toEqual([{ configured: true, supported: false, publicAlways: true }, { configured: true, supported: false }]);
});

test("a permission refusal (403) stops the host and never switches to the older claim", async () => {
  const { ApiError } = await import("../../api/client");
  const sent: unknown[] = [];
  const client = {
    browserClaim: async (_host: string, capability: unknown) => { sent.push(capability); throw new ApiError("forbidden", "unknown field", 403); },
    browserResult: async () => {},
  };
  expect(await serveBrowser(client, () => true, new AbortController().signal, async () => ({ ok: true, response: { v: 1 } }), "bh_" + "c".repeat(32)))
    .toBe("refused");
  expect(sent).toEqual([{ configured: true, supported: true }]);
  // A 422 for another reason isn't the older server either.
  const { olderClaimRefused } = await import("./browserHost");
  expect(olderClaimRefused(new ApiError("http", "host must be bh_ and 32 hex digits", 422))).toBe(false);
  expect(olderClaimRefused(new ApiError("http", "unknown field `supported`", 422))).toBe(true);
  expect(olderClaimRefused(new ApiError("http", "unknown field `supported`", 400))).toBe(false);
});

test("a page message counts only from the web view the tab has now", async () => {
  resetBrowser();
  const id = openTab("https://dev.example.com/a")!;
  const injected: string[] = [];
  const view: PageView = { injectJavaScript: s => { injected.push(s); }, load() {}, goBack() {}, goForward() {}, reload() {}, stopLoading() {} };
  const old: PageView = { ...view, injectJavaScript: () => {} };
  attachView(id, old);
  attachView(id, view);
  const { bridgeCall, bridgePending } = await import("./bridge");
  const call = bridgeCall(view, "({})", "https://dev.example.com/a");
  const hid = /id = "([0-9a-f]{32})"/.exec(injected[0]!)![1]!;
  const hello = JSON.stringify({ metro_bridge: 1, id: hid, ok: true, value: { metro: "hello" } });
  // From the tab's previous view, or with no sender: ignored.
  pageMessage(id, old, hello);
  pageMessage(id, null, hello);
  await new Promise(r => setTimeout(r, 0));
  expect(injected.length).toBe(1);
  pageMessage(id, view, hello);
  await new Promise(r => setTimeout(r, 0));
  expect(injected.length).toBe(2);
  // The tab drops its view: the body's answer from it counts no more.
  const bid = /id = "([0-9a-f]{32})"/.exec(injected[1]!)![1]!;
  attachView(id, null);
  pageMessage(id, view, JSON.stringify({ metro_bridge: 1, id: bid, ok: true, value: {} }));
  expect(await call).toEqual({ ok: false, error: "abandoned", sent: true });
  expect(bridgePending()).toBe(0);
  resetBrowser();
});
