// The agent browser's executor (browser.ts), the host loop (browserHost.ts)
// and the address rules (addresses.ts), with a fake web view: what each job
// does to the tab, Take over, approvals, and which pages a tab stays on.

import { expect, test } from "nsh/test";
import type { WebViewNavigation } from "nsh";
import vectors from "../../../../../crates/url-policy/testdata/host_vectors.json";
import { addressFromInput, checkPage, developmentOrigins, exactOrigin, MAX_ENV_BROWSER_ORIGINS, privateHost, siteFromInput } from "./addresses";
import {
  activeTabId, agentTabOf, approvals, attachView, browserSlot, closeTab, decide, forgetRunOrigins, go, loadFailed, navigated, openTab,
  pageMessage, release, releaseTab, reload, resetBrowser, runJob, setRevealer, takeOver, tabs,
} from "./browser";
import type { PageView } from "./browser";
import { browserJobs, browserPolicyChanging, MAX_APPROVED_RUNS, serveBrowser } from "./browserHost";
import { createBrowserSites, MAX_SAVED_SITE_BYTES, parseSavedSites, SITES_KEY } from "./browserSites";
import type { BrowserJob, BrowserMode, BrowserPrefs } from "../../api/browser";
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
      setTimeout(() => navigated(tabs()[0]!.id, { url: "https://example.org/", title: "New Page", loading: false, canGoBack: true, canGoForward: false }), 0);
      return { ok: true };
    }
    return { url, title: "Ex" };
  });
  await run(job("open", { url: "https://example.com/" }));
  const field = (await run(job("snapshot")) as any).response.fields[0].ref;
  expect(await run(job("type", { ref: field, text: "Example", submit: true }))).toEqual({ ok: true, response: { v: 1 } });
  expect(await run(job("type", { ref: field, text: "Try Again", submit: true }))).toEqual({ ok: false, error: "unknown_ref" });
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

test("Take Over pauses the agent until Release; jobs then go on", async () => {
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

test("Take Over and Release cannot make an in-flight open report a manual page", async () => {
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
    async () => ({ mode, personalChat: true, spaces: {}, online: true, localSites: false, localSpaces: {} }), o => o === local);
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
  await new Promise(r => setTimeout(r, 0));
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
  const prefs = { mode: "public_always" as const, personalChat: true, spaces: {} as Record<string, BrowserMode>, online: true, localSites: false, localSpaces: {} as Record<string, boolean> };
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

test("there is no tab limit: one run opening ten sites has ten tabs, and a site it already has is the same tab", async () => {
  resetBrowser();
  const { run } = autoView();
  const sites = Array.from({ length: 10 }, (_, i) => `https://site${i}.example`);
  const guard = { origins: sites };
  for (const site of sites) expect((await run(job("open", { url: `${site}/`, guard }))).ok).toBe(true);
  expect(tabs().length).toBe(10);
  expect(new Set(tabs().map(t => new URL(t.url).origin)).size).toBe(10);
  expect(tabs().every(t => t.agent?.runId === "run-1")).toBe(true);
  // The latest is the run's tab; opening a site it already has goes back to that tab.
  expect(agentTabOf("run-1")?.id).toBe(tabs()[9]!.id);
  expect((await run(job("open", { url: `${sites[3]}/other`, guard }))).ok).toBe(true);
  expect(tabs().length).toBe(10);
  expect(agentTabOf("run-1")?.id).toBe(tabs()[3]!.id);
  // The person's own tabs add to them, without a limit either.
  for (let i = 0; i < 6; i++) openTab(`https://mine${i}.example/`);
  expect(tabs().length).toBe(16);
  expect(openTab()).toBe(`t${Number(tabs()[15]!.id.slice(1)) + 1}`);
  // A finished run's tabs stay open until closed, and nothing closes them.
  forgetRunOrigins("run-1");
  expect(tabs().length).toBe(17);
  expect(tabs().slice(0, 10).every(t => t.agent?.done === true)).toBe(true);
  closeTab(tabs()[0]!.id);
  expect(tabs().length).toBe(16);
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
    .toEqual({ personalChat: true, mode: "allow", spaces: { s1: "off" }, online: true, localSites: false, localSpaces: {} });
  // Local and Private Sites: on unless the server says it's off; overrides per Space.
  expect(parseBrowserPrefs({ personal_chat: true, mode: "approve", local_sites_supported: true, spaces: [] })?.localSites).toBe(true);
  expect(parseBrowserPrefs({ personal_chat: true, mode: "approve", local_sites_supported: true, local_sites: false, spaces: [],
    local_sites_spaces: [{ space_id: "s1", local_sites: true }, { space_id: "s2", local_sites: "?" }] }))
    .toMatchObject({ localSites: false, localSpaces: { s1: true }, localSitesSupported: true });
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

test("a 0.7.4 server refusing local_sites still gets the public-always claim, then older ones as before", async () => {
  const { ApiError } = await import("../../api/client");
  const sent: unknown[] = [];
  const runs: unknown[] = [];
  const ctrl = new AbortController();
  const client = {
    browserClaim: async (_: string, capability: unknown, _signal?: AbortSignal, approved?: string[]) => {
      sent.push(capability);
      runs.push(approved);
      if (sent.length === 1) throw new ApiError("http", "unknown field `local_sites`", 422);
      if (sent.length === 2) throw new ApiError("http", "unknown field `public_always`", 422);
      ctrl.abort();
      return null;
    },
    browserResult: async () => {},
  };
  const cap = { configured: true, supported: true, publicAlways: true, localSites: true };
  expect(await serveBrowser(client, () => true, ctrl.signal, async () => ({ ok: false, error: "failed" }),
    "bh_" + "d".repeat(32), () => cap, undefined, { runs: () => ["run-1"], forget: () => {} })).toBe("stopped");
  // current, then public-always without the new field (and with its remembered runs), then readiness only.
  expect(sent[0]).toEqual(cap);
  expect(sent[1]).toEqual({ configured: true, supported: true, publicAlways: true, localSites: undefined });
  expect(sent[2]).toEqual({ configured: true, supported: true });
  expect(runs).toEqual([["run-1"], ["run-1"], undefined]);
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

// ---------------------------------------------------------------- 0.7.5: Local and Private Sites

const sleep = (ms: number) => new Promise<void>(r => setTimeout(r, ms));
const prefsOf = (over: Partial<BrowserPrefs> = {}): BrowserPrefs =>
  ({ mode: "approve", personalChat: true, spaces: {}, online: true, localSites: true, localSpaces: {}, localSitesSupported: true, ...over });

test("with Local and Private Sites on, Allow always opens localhost and network sites without a saved site; off or a Space override refuses", async () => {
  resetBrowser();
  let prefs = prefsOf({ mode: "public_always" });
  setRevealer(() => true);
  const serve = browserJobs(() => true, () => true, () => true, () => true, async () => prefs, () => false);
  const auto = (run_id: string, origin: string, space_id: string | null = null) =>
    job("open", { run_id, url: `${origin}/`, guard: { origins: [origin] }, public_always: { origins: [origin], space_id } });
  const open = async (j: BrowserJob) => {
    const pending = serve(j);
    await sleep(5);
    const id = activeTabId()!;
    attachView(id, fakeView(id).view);
    return pending;
  };
  // No saved site (the configured check says no), no approval card: the setting is the rule.
  for (const [i, origin] of ["http://localhost:3000", "http://192.168.1.20:8080", "https://box.tailnet.ts.net", "http://nas.local", "http://[::1]:5173"].entries()) {
    expect((await open(auto(`run-${i}`, origin))).ok).toBe(true);
    expect(tabs().some(t => t.url.startsWith(origin))).toBe(true);
  }
  expect(approvals()).toEqual([]);
  expect(tabs().length).toBe(5);
  // Off: refused as a changed policy, and nothing opens.
  prefs = prefsOf({ mode: "public_always", localSites: false });
  expect(await serve(auto("off", "http://localhost:3000"))).toEqual({ ok: false, error: "policy_changed" });
  expect(await serve(auto("off", "http://10.0.0.1"))).toEqual({ ok: false, error: "policy_changed" });
  // The Space override decides in that Space only (null: the personal Chat).
  prefs = prefsOf({ mode: "public_always", localSites: false, localSpaces: { lab: true } });
  expect(await serve(auto("lab", "http://localhost:3000", "other"))).toEqual({ ok: false, error: "policy_changed" });
  expect(await serve(auto("lab", "http://localhost:3000", null))).toEqual({ ok: false, error: "policy_changed" });
  expect((await open(auto("lab", "http://localhost:3000", "lab"))).ok).toBe(true);
  prefs = prefsOf({ mode: "public_always", localSites: true, localSpaces: { lab: false } });
  expect(await serve(auto("lab2", "http://localhost:3000", "lab"))).toEqual({ ok: false, error: "policy_changed" });
  // Public http still isn't a thing, and a public site is unaffected by the setting.
  prefs = prefsOf({ mode: "public_always", localSites: false });
  expect(await serve(auto("p", "http://example.com"))).toEqual({ ok: false, error: "policy_changed" });
  expect((await open(auto("p2", "https://example.com"))).ok).toBe(true);
  // Turning it off closes the automatic local tabs; the public one stays.
  browserPolicyChanging(false, prefs);
  expect(tabs().map(t => t.url)).toEqual(["https://example.com/"]);
  resetBrowser();
});

test("Ask Every Time shows a card for a local site without a saved site; with the setting off it refuses unless the site is saved", async () => {
  resetBrowser();
  setRevealer(() => true);
  let prefs = prefsOf();
  let saved = false;
  let readable = true;
  const serve = browserJobs(() => true, () => true, () => true, () => true,
    async () => { if (!readable) throw new Error("no"); return prefs; }, () => saved);
  const origin = "http://localhost:3000";
  const ask = (space_id: string | null = null) =>
    job("approve", { run_id: "run-1", kind: "origin", origin, url: `${origin}/`, approval_id: "ba-1", space_id });
  const answer = async (j: BrowserJob, decision: "approve" | "deny") => {
    const pending = serve(j);
    await sleep(5);
    expect(approvals().length).toBe(1);
    expect(approvals()[0]).toMatchObject({ kind: "origin", origin, privateSite: true });
    decide(j.id, decision);
    return pending;
  };
  // On (the default): a card, no saved site needed.
  expect(await answer(ask(), "approve")).toEqual({ ok: true, response: { v: 1, decision: "approve" } });
  // Off: refused without a card, and the reason code the server words around the setting.
  prefs = prefsOf({ localSites: false });
  expect(await serve(ask())).toEqual({ ok: false, error: "private_not_configured" });
  expect(approvals()).toEqual([]);
  // Off, but the site is saved on this computer: it still asks, as in 0.7.4.
  saved = true;
  expect(await answer(ask(), "deny")).toEqual({ ok: true, response: { v: 1, decision: "deny" } });
  saved = false;
  // A Space override: this Space is off, the default on.
  prefs = prefsOf({ localSites: true, localSpaces: { lab: false } });
  expect(await serve(ask("lab"))).toEqual({ ok: false, error: "private_not_configured" });
  expect(await answer(ask("elsewhere"), "approve")).toEqual({ ok: true, response: { v: 1, decision: "approve" } });
  // Settings that can't be read count as off: only a saved site may ask.
  readable = false;
  expect(await serve(ask())).toEqual({ ok: false, error: "private_not_configured" });
  expect(approvals()).toEqual([]);
  resetBrowser();
});

test("an older server without the setting keeps the saved-site rule", () => {
  expect(parseBrowserPrefs({ personal_chat: true, mode: "approve", spaces: [] })?.localSites).toBe(false);
});

// ---------------------------------------------------------------- 0.7.5: the agent uses an open tab

/** A person's tab with a loaded page and a view answering reads and actions. */
async function personTab(url: string, answer?: (script: string, url: string) => unknown) {
  const id = openTab(url);
  const f = fakeView(id, answer);
  attachView(id, f.view);
  await sleep(40);
  return { id, ...f };
}

const snapshotAnswer = (script: string, url: string) => {
  const seed = /var refs = Object.create\(null\), n = (\d+)/.exec(script);
  if (seed) return { url, title: "Home", text: "Welcome", buttons: [{ ref: `e${Number(seed[1]) + 1}`, text: "Sign up" }], fields: [] };
  return script.includes("__metroSnapshot === state") ? { ok: true } : { url, title: "Home" };
};

test("browser_tabs lists every tab with title, origin and owner, never page text", async () => {
  resetBrowser();
  const a = await personTab("https://app.example.com/inbox?q=secret#frag");
  const b = await personTab("http://localhost:3000/");
  const blank = openTab();
  const { run } = autoView();
  await run(job("open", { run_id: "other-run", agent: "Scout", url: "https://example.com/" }));
  const mine = await runJob(job("tabs", { run_id: "run-1" }), () => true) as any;
  expect(mine.ok).toBe(true);
  const rows = mine.response.tabs as any[];
  expect(rows.map(r => [r.id === tabs()[3]!.id ? "agent's" : r.id, r.origin, r.owner])).toEqual([
    [a.id, "https://app.example.com", "person"],
    [b.id, "http://localhost:3000", "person"],
    [blank, "", "person"],
    ["agent's", "https://example.com", "agent"],
  ]);
  expect(rows[0].title).toBe("Title of https://app.example.com/inbox?q=secret#frag");
  expect(rows[3].agent).toBe("Scout");
  // Nothing else of a tab leaves: the origin, not its path, query or fragment; no page text.
  expect(rows[0].origin).toBe("https://app.example.com");
  expect(Object.keys(rows[0]).sort()).toEqual(["id", "origin", "owner", "selected", "title"]);
  expect(rows.filter(r => r.selected).map(r => r.id)).toEqual([activeTabId()]);
  // The run that has a tab sees it as its own.
  const other = await runJob(job("tabs", { run_id: "other-run" }), () => true) as any;
  expect(other.response.tabs[3].owner).toBe("this_run");
  resetBrowser();
});

test("using a person's tab: one card for the tab, then snapshot and click act in it; the page keeps its tab, the person can take over and release", async () => {
  resetBrowser();
  setRevealer(() => true);
  const origin = "https://app.example.com";
  const mine = await personTab(`${origin}/signup`, snapshotAnswer);
  const second = await personTab("https://news.example.com/");
  activeTabId.set(second.id);
  const serve = browserJobs(() => true, () => true, () => true, () => true, async () => prefsOf(), () => false);
  // The card names the tab (title and origin) and nothing else of the page.
  const ask = job("approve", { run_id: "run-1", kind: "tab", tab: mine.id, title: "x", origin, url: `${origin}/signup`, approval_id: "ba-tab" });
  const asked = serve(ask);
  await sleep(5);
  expect(approvals()).toEqual([{ jobId: ask.id, approvalId: "ba-tab", kind: "tab", tab: { id: mine.id, title: `Title of ${origin}/signup` },
    url: `${origin}/signup`, origin, agent: "Scout", privateSite: false }]);
  decide(ask.id, "approve");
  expect(await asked).toEqual({ ok: true, response: { v: 1, decision: "approve" } });
  const guard = { origins: [origin] };
  const bound = await serve(job("use_tab", { run_id: "run-1", tab: mine.id, origin, guard })) as any;
  expect(bound.ok).toBe(true);
  expect(bound.response).toMatchObject({ v: 1, url: `${origin}/signup` });
  const t = tabs().find(x => x.id === mine.id)!;
  expect(t).toMatchObject({ agent: { runId: "run-1", name: "Scout" }, borrowed: true, takenOver: false });
  expect(activeTabId()).toBe(mine.id);
  expect(agentTabOf("run-1")?.id).toBe(mine.id);
  // The run's other browser calls now act in that very tab.
  const snap = await serve(job("snapshot", { run_id: "run-1", guard })) as any;
  expect(snap.response.buttons[0].text).toBe("Sign up");
  const ref = snap.response.buttons[0].ref;
  expect(await serve(job("click", { run_id: "run-1", ref, guard }))).toEqual({ ok: true, response: { v: 1 } });
  expect(mine.calls.some(c => c.kind === "evaluate" && String(c.arg).includes(`("${ref}",`))).toBe(true);
  expect(second.calls.filter(c => c.kind === "evaluate")).toEqual([]);
  // Take over pauses it; Release hands it back and the agent's next call fails closed. The tab stays open.
  takeOver(mine.id);
  const paused = serve(job("snapshot", { run_id: "run-1", guard }));
  await sleep(20);
  release(mine.id);
  expect(((await paused) as any).ok).toBe(true);
  const before = tabs().length;
  releaseTab(mine.id);
  expect(tabs().find(x => x.id === mine.id)).toMatchObject({ agent: null, borrowed: false });
  expect(tabs().length).toBe(before);
  expect(await serve(job("snapshot", { run_id: "run-1", guard }))).toEqual({ ok: false, error: "no_page" });
  expect(await serve(job("click", { run_id: "run-1", ref, guard }))).toEqual({ ok: false, error: "no_page" });
  resetBrowser();
});

test("a tab is lent only as asked: a moved, loading, other-run or missing tab is refused", async () => {
  resetBrowser();
  setRevealer(() => true);
  const origin = "https://app.example.com";
  const guard = { origins: [origin] };
  const mine = await personTab(`${origin}/`);
  const serve = browserJobs(() => true, () => true, () => true, () => true, async () => prefsOf(), () => false);
  // The host passes on only origins the person approved for the run.
  for (const run of ["run-1", "run-2"]) {
    const ok = job("approve", { run_id: run, kind: "origin", origin, url: `${origin}/`, approval_id: `ba-${run}` });
    const pending = serve(ok);
    await sleep(5);
    decide(ok.id, "approve");
    await pending;
  }
  const use = (tab: string, over: Record<string, unknown> = {}) =>
    serve(job("use_tab", { run_id: "run-1", tab, origin, guard, ...over }));
  expect(await use("t99")).toEqual({ ok: false, error: "no_tab" });
  // The server asked consent for another origin than the tab shows now (it moved).
  expect(await use(mine.id, { origin: "https://elsewhere.example", guard: { origins: ["https://elsewhere.example"] } })).toEqual({ ok: false, error: "no_page" });
  expect(await use(mine.id, { guard: { origins: ["https://elsewhere.example"] } })).toEqual({ ok: false, error: "no_page" });
  expect(await use(mine.id, { guard: { origins: [] } })).toEqual({ ok: false, error: "no_page" });
  expect(await use(mine.id, { tab: 5 })).toEqual({ ok: false, error: "no_tab" });
  expect(tabs().find(x => x.id === mine.id)?.agent).toBe(null);
  // A blank tab has no page.
  expect(await use(openTab())).toEqual({ ok: false, error: "no_page" });
  // Another run's tab can't be taken; its own can be re-bound; a finished run's can be taken.
  expect((await use(mine.id) as any).ok).toBe(true);
  expect(await serve(job("use_tab", { run_id: "run-2", tab: mine.id, origin, guard }))).toEqual({ ok: false, error: "tab_in_use" });
  forgetRunOrigins("run-1");
  expect(tabs().find(x => x.id === mine.id)).toMatchObject({ agent: null, borrowed: false });
  expect((await serve(job("use_tab", { run_id: "run-2", tab: mine.id, origin, guard })) as any).ok).toBe(true);
  expect(agentTabOf("run-2")?.id).toBe(mine.id);
  // Approval cards are only for tabs that are still there and still at that origin.
  const ask = (tab: string, o = origin) => job("approve", { run_id: "run-3", kind: "tab", tab, origin: o, url: `${o}/`, approval_id: "ba-x" });
  const deny = { ok: true, response: { v: 1, decision: "deny" } };
  expect(await serve(ask("t99"))).toEqual(deny);
  expect(await serve(ask(mine.id))).toEqual(deny); // run-2's tab
  expect(await serve(ask(openTab("https://other.example/"), origin))).toEqual(deny);
  expect(approvals()).toEqual([]);
  resetBrowser();
});

test("under Allow always the agent takes an open tab without a card, and withdrawing the policy hands it back without closing it", async () => {
  resetBrowser();
  setRevealer(() => true);
  const origin = "https://app.example.com";
  const mine = await personTab(`${origin}/`);
  const dev = await personTab("http://localhost:3000/");
  let prefs = prefsOf({ mode: "public_always" });
  const serve = browserJobs(() => true, () => true, () => true, () => true, async () => prefs, () => false);
  const auto = (tab: string, o: string, space_id: string | null = null) =>
    job("use_tab", { run_id: "run-1", tab, origin: o, guard: { origins: [o] }, public_always: { origins: [o], space_id } });
  expect(((await serve(auto(mine.id, origin))) as any).ok).toBe(true);
  expect(approvals()).toEqual([]);
  expect(tabs().find(x => x.id === mine.id)).toMatchObject({ borrowed: true, agent: { runId: "run-1" } });
  expect(serve.runs()).toEqual(["run-1"]);
  // A local tab follows the same rule while Local and Private Sites is on; the earlier lent tab goes back.
  expect(((await serve(auto(dev.id, "http://localhost:3000"))) as any).ok).toBe(true);
  expect(tabs().find(x => x.id === mine.id)).toMatchObject({ borrowed: false, agent: null });
  expect(agentTabOf("run-1")?.id).toBe(dev.id);
  // Local sites off: the lent local tab is released at the policy change, never closed.
  prefs = prefsOf({ mode: "public_always", localSites: false });
  browserPolicyChanging(false, prefs);
  expect(tabs().map(t => t.id)).toEqual([mine.id, dev.id]);
  expect(tabs().find(x => x.id === dev.id)).toMatchObject({ borrowed: false, agent: null });
  expect(await serve(auto(dev.id, "http://localhost:3000"))).toEqual({ ok: false, error: "policy_changed" });
  // Withdrawing Allow always itself: same, for a public tab.
  prefs = prefsOf({ mode: "public_always" });
  expect(((await serve(auto(mine.id, origin))) as any).ok).toBe(true);
  prefs = prefsOf({ mode: "approve" });
  browserPolicyChanging(false, prefs);
  expect(tabs().map(t => t.id)).toEqual([mine.id, dev.id]);
  expect(tabs().find(x => x.id === mine.id)?.agent).toBe(null);
  // A finished run's lent tab goes back at once, the host forgets it.
  prefs = prefsOf({ mode: "public_always" });
  expect(((await serve(auto(mine.id, origin))) as any).ok).toBe(true);
  serve.forget(["run-1"]);
  expect(tabs().find(x => x.id === mine.id)).toMatchObject({ borrowed: false, agent: null });
  expect(serve.runs()).toEqual([]);
  resetBrowser();
});

test("opening a page never navigates a lent tab; it goes back and the run gets a tab of its own", async () => {
  resetBrowser();
  setRevealer(() => true);
  const origin = "https://app.example.com";
  const mine = await personTab(`${origin}/`);
  const serve = browserJobs(() => true, () => true, () => true, () => true, async () => prefsOf({ mode: "public_always" }), () => false);
  expect(((await serve(job("use_tab", { run_id: "run-1", tab: mine.id, origin, guard: { origins: [origin] },
    public_always: { origins: [origin], space_id: null } }))) as any).ok).toBe(true);
  const docs = "https://docs.example.com";
  const open = serve(job("open", { run_id: "run-1", url: `${docs}/`, guard: { origins: [origin, docs] }, public_always: { origins: [origin, docs], space_id: null } }));
  await sleep(10);
  const fresh = tabs().find(t => t.id !== mine.id)!;
  attachView(fresh.id, fakeView(fresh.id).view);
  expect(((await open) as any).ok).toBe(true);
  expect(tabs().find(t => t.id === mine.id)).toMatchObject({ agent: null, borrowed: false, url: `${origin}/` });
  expect(mine.calls.filter(c => c.kind === "load")).toEqual([]);
  expect(agentTabOf("run-1")?.id).toBe(fresh.id);
  resetBrowser();
});

test("credential fields stay refused in a lent tab", async () => {
  resetBrowser();
  const origin = "https://app.example.com";
  const mine = await personTab(`${origin}/login`, (script, url) => {
    const seed = /var refs = Object.create\(null\), n = (\d+)/.exec(script);
    if (seed) return { url, title: "Login", text: "", buttons: [], fields: [{ ref: `e${Number(seed[1]) + 1}`, text: "password" }] };
    if (script.includes("__metroSnapshot === state")) return { error: "credential_field" };
    return { url, title: "Login" };
  });
  const serve = browserJobs(() => true, () => true, () => true, () => true, async () => prefsOf({ mode: "public_always" }), () => false);
  const guard = { origins: [origin] };
  expect(((await serve(job("use_tab", { run_id: "run-1", tab: mine.id, origin, guard, public_always: { origins: [origin], space_id: null } }))) as any).ok).toBe(true);
  const snap = await serve(job("snapshot", { run_id: "run-1", guard, public_always: { origins: [origin], space_id: null } })) as any;
  expect(snap.ok).toBe(true);
  expect(await serve(job("type", { run_id: "run-1", ref: snap.response.fields[0].ref, text: "hunter2", guard, public_always: { origins: [origin], space_id: null } })))
    .toEqual({ ok: false, error: "credential_field" });
  resetBrowser();
});

test("approval activity for a tab names the tab", async () => {
  const { activityOf } = await import("../activity/classify");
  const asked = activityOf({ kind: "browser_approval", text: JSON.stringify({ kind: "tab", origin: "https://mail.example.com", agent: "Scout", requested_by: { name: "Alice" } }) });
  // The event carries the kind and origin only: never the tab's title.
  expect(asked?.details).toBe("Scout asked Alice to use their open tab at https://mail.example.com in this run.");
  expect(activityOf({ kind: "tool_call", text: "browser_use_tab t2" })?.summary).toBe("Tool · Use an open tab · called");
  expect(activityOf({ kind: "tool_result", text: "browser_tabs: 3 open tabs" })?.summary).toBe("Tool · List browser tabs · complete");
});

test("a tab approval lets the run's tools act in that tab but never opens its origin", async () => {
  resetBrowser();
  setRevealer(() => true);
  const origin = "https://app.example.com";
  const mine = await personTab(`${origin}/`, snapshotAnswer);
  const serve = browserJobs(() => true, () => true, () => true, () => true, async () => prefsOf(), () => false);
  const ask = job("approve", { run_id: "run-1", kind: "tab", tab: mine.id, title: "x", origin, url: `${origin}/`, approval_id: "ba-tab" });
  const pending = serve(ask);
  await sleep(5);
  decide(ask.id, "approve");
  await pending;
  const guard = { origins: [origin] };
  // Opening that origin isn't covered: the tab approval is not an origin approval.
  expect(await serve(job("open", { run_id: "run-1", url: `${origin}/other`, guard }))).toEqual({ ok: false, error: "no_page" });
  expect(tabs().length).toBe(1);
  // Using the tab is.
  expect(((await serve(job("use_tab", { run_id: "run-1", tab: mine.id, origin, guard }))) as any).ok).toBe(true);
  expect(((await serve(job("snapshot", { run_id: "run-1", guard }))) as any).ok).toBe(true);
  // And an origin approval is no tab approval's stand-in on the server's side; here it still opens.
  const ok = job("approve", { run_id: "run-1", kind: "origin", origin, url: `${origin}/`, approval_id: "ba-origin" });
  const p2 = serve(ok);
  await sleep(5);
  decide(ok.id, "approve");
  await p2;
  const open = serve(job("open", { run_id: "run-1", url: `${origin}/other`, guard }));
  await sleep(10);
  const fresh = tabs().find(t => t.id !== mine.id)!;
  attachView(fresh.id, fakeView(fresh.id).view);
  expect(((await open) as any).ok).toBe(true);
  resetBrowser();
});

test("a lent tab's page is never hooked: no console script goes in, and browser_console says so", async () => {
  resetBrowser();
  setRevealer(() => true);
  const origin = "https://app.example.com";
  const mine = await personTab(`${origin}/`, snapshotAnswer);
  const serve = browserJobs(() => true, () => true, () => true, () => true, async () => prefsOf({ mode: "public_always" }), () => false);
  const guard = { origins: [origin] };
  const auto = { origins: [origin], space_id: null };
  expect(((await serve(job("use_tab", { run_id: "run-1", tab: mine.id, origin, guard, public_always: auto }))) as any).ok).toBe(true);
  expect(await serve(job("console", { run_id: "run-1", guard, public_always: auto }))).toEqual({ ok: false, error: "lent_tab" });
  expect(mine.calls.filter(c => c.kind === "evaluate")).toEqual([]);
  expect(mine.calls.some(c => String(c.arg ?? "").includes("__metroConsole"))).toBe(false);
  resetBrowser();
});
