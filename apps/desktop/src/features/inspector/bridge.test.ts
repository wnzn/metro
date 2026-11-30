// The agent browser's message bridge (bridge.ts) with a fake page: the
// handshake, one-shot ids bound to their web view, size and shape checks,
// generations, abandoning, the device check, and how browser.ts turns
// lost click/type answers into "outcome unknown" without retrying.

import { expect, test } from "nsh/test";
import type { WebViewNavigation } from "nsh";
import { bridgeAbandon, bridgeCall, bridgeMessage, bridgePending, CALL_MS, HANDSHAKE_MS, MAX_REPLY_CHARS } from "./bridge";
import type { BridgeView } from "./bridge";
import { approvalRequest, approvals, attachView, decide, navigated, pageMessage, resetBrowser, runJob, takeOver, tabs } from "./browser";
import type { PageView } from "./browser";
import { fakeBridgePage, parseInjected } from "../../../test/fakePage";

const URL_A = "https://dev.example.com/a";
const tick = (ms = 0) => new Promise<void>(r => setTimeout(r, ms));
const env = (id: string, o: Record<string, unknown>) => JSON.stringify({ metro_bridge: 1, id, ...o });

/** A view whose page answers through the fake; `view` is what the bridge sees. */
function page(opts: Partial<Parameters<typeof fakeBridgePage>[0]> = {}) {
  let url = URL_A;
  const holder: { view: BridgeView } = { view: null! };
  const fake = fakeBridgePage({ url: () => url, post: data => bridgeMessage(holder.view, data), ...opts });
  holder.view = { injectJavaScript: s => fake.injectJavaScript(s) };
  return { view: holder.view, fake, go: (u: string) => { url = u; } };
}

/** A view that never answers by itself: the test posts what it wants. */
function manual() {
  const sent: string[] = [];
  const view: BridgeView = { injectJavaScript: s => { sent.push(s); } };
  const last = () => parseInjected(sent[sent.length - 1]!)!;
  return { view, sent, last };
}

test("bridge: handshake first, then the fixed body under the exact top-frame address guard", async () => {
  const p = page({ answer: (body) => ({ seen: body }) });
  const r = await bridgeCall(p.view, `({ x: 1 })`, URL_A);
  expect(r).toEqual({ ok: true, value: { seen: "({ x: 1 })" } });
  expect(p.fake.injected.map(c => c.hello)).toEqual([true, false]);
  for (const c of p.fake.injected) {
    expect(c.scope).toEqual({ origin: "https://dev.example.com", url: URL_A });
    expect(c.script).toContain("window !== window.top");
  }
  // Same document: no second handshake.
  await bridgeCall(p.view, `({ x: 2 })`, URL_A);
  expect(p.fake.injected.map(c => c.hello)).toEqual([true, false, false]);
  // A new generation (any navigation report) needs a new one.
  bridgeAbandon(p.view);
  await bridgeCall(p.view, `({ x: 3 })`, URL_A);
  expect(p.fake.injected.map(c => c.hello)).toEqual([true, false, false, true, false]);
  // Ids are random and never reused.
  const ids = new Set(p.fake.injected.map(c => c.id));
  expect(ids.size).toBe(5);
  for (const id of ids) expect(/^[0-9a-f]{32}$/.test(id)).toBe(true);
  expect(bridgePending()).toBe(0);
});

test("bridge: a page somewhere else answers scope, and no body is sent", async () => {
  const p = page();
  p.go("https://dev.example.com/b");
  expect(await bridgeCall(p.view, `({})`, URL_A)).toEqual({ ok: false, error: "scope" });
  expect(p.fake.injected.length).toBe(1);
  expect(p.fake.injected[0]!.hello).toBe(true);
});

test("bridge: no handshake means no DOM script, and says no_bridge", async () => {
  const p = page({ noBridge: true });
  const started = Date.now();
  const r = await bridgeCall(p.view, `({})`, URL_A);
  expect(r).toEqual({ ok: false, error: "no_bridge" });
  expect(Date.now() - started >= HANDSHAKE_MS - 50).toBe(true);
  expect(p.fake.injected.length).toBe(1);
  expect(p.fake.injected[0]!.hello).toBe(true);
  // A view that throws on injection is the same.
  expect(await bridgeCall({ injectJavaScript: () => { throw new Error("gone"); } }, `({})`, URL_A)).toEqual({ ok: false, error: "no_bridge" });
});

test("bridge: only the pending id from the same view settles; the rest is ignored", async () => {
  const a = manual(), b = manual();
  const call = bridgeCall(a.view, `({})`, URL_A);
  const hello = a.last();
  // Wrong view, unknown id, wrong marker, malformed, non-string: ignored.
  bridgeMessage(b.view, env(hello.id, { ok: true, value: { metro: "hello" } }));
  bridgeMessage(a.view, env("f".repeat(32), { ok: true, value: { metro: "hello" } }));
  bridgeMessage(a.view, JSON.stringify({ metro_bridge: 2, id: hello.id, ok: true, value: { metro: "hello" } }));
  bridgeMessage(a.view, `{"metro_bridge":1,"id":"${hello.id}"`);
  bridgeMessage(a.view, 42);
  bridgeMessage(a.view, `[${env(hello.id, { ok: true, value: { metro: "hello" } })}]`);
  await tick();
  expect(a.sent.length).toBe(1);
  expect(bridgePending()).toBe(1);
  bridgeMessage(a.view, env(hello.id, { ok: true, value: { metro: "hello" } }));
  await tick();
  expect(a.sent.length).toBe(2);
  const body = a.last();
  expect(body.hello).toBe(false);
  bridgeMessage(a.view, env(body.id, { ok: true, value: { n: 1 } }));
  // A duplicate (say a page replaying it) changes nothing.
  bridgeMessage(a.view, env(body.id, { ok: true, value: { n: 2 } }));
  expect(await call).toEqual({ ok: true, value: { n: 1 } });
  expect(bridgePending()).toBe(0);
});

test("bridge: an answer over the size limit is never parsed; the page side refuses too", async () => {
  const a = manual();
  const call = bridgeCall(a.view, `({})`, URL_A);
  const hello = a.last();
  expect(hello.script).toContain(`s.length > ${MAX_REPLY_CHARS}`);
  bridgeMessage(a.view, env(hello.id, { ok: true, value: { metro: "hello" } }));
  await tick();
  const body = a.last();
  const big = env(body.id, { ok: true, value: { pad: "x".repeat(MAX_REPLY_CHARS) } });
  expect(big.length > MAX_REPLY_CHARS).toBe(true);
  bridgeMessage(a.view, big);
  expect(bridgePending()).toBe(1);
  bridgeMessage(a.view, env(body.id, { ok: false, error: "too_large" }));
  expect(await call).toEqual({ ok: false, error: "too_large", sent: true });
  // Just under the limit is fine.
  const b = manual();
  const fine = bridgeCall(b.view, `({})`, URL_A);
  bridgeMessage(b.view, env(b.last().id, { ok: true, value: { metro: "hello" } }));
  await tick();
  const id = b.last().id;
  const shell = env(id, { ok: true, value: { pad: "" } });
  bridgeMessage(b.view, env(id, { ok: true, value: { pad: "x".repeat(MAX_REPLY_CHARS - shell.length) } }));
  expect((await fine).ok).toBe(true);
});

test("bridge: the envelope's shape is checked; a bad one with our id is invalid", async () => {
  for (const bad of [
    { ok: true, value: [1] }, { ok: true, value: null }, { ok: true, value: "x" }, { ok: true },
    { ok: true, value: {}, extra: 1 }, { ok: false, error: "timeout" }, { ok: false, error: "script", value: {} }, { ok: "yes", value: {} },
  ]) {
    const a = manual();
    const call = bridgeCall(a.view, `({})`, URL_A);
    bridgeMessage(a.view, env(a.last().id, { ok: true, value: { metro: "hello" } }));
    await tick();
    bridgeMessage(a.view, env(a.last().id, bad));
    expect(await call).toEqual({ ok: false, error: "invalid", sent: true });
  }
  // A handshake answered with anything else isn't a bridge.
  const a = manual();
  const call = bridgeCall(a.view, `({})`, URL_A);
  bridgeMessage(a.view, env(a.last().id, { ok: true, value: { metro: "hello", more: 1 } }));
  expect(await call).toEqual({ ok: false, error: "no_bridge" });
  expect(a.sent.length).toBe(1);
});

test("bridge: navigation, Take over or a lost live check between handshake and body sends no body", async () => {
  // A new generation while the handshake is out.
  const a = manual();
  const first = bridgeCall(a.view, `({})`, URL_A);
  const hello = a.last();
  bridgeAbandon(a.view);
  expect(await first).toEqual({ ok: false, error: "abandoned" });
  // Its late answer (a back/forward-cached document, say) is ignored.
  bridgeMessage(a.view, env(hello.id, { ok: true, value: { metro: "hello" } }));
  await tick();
  expect(a.sent.length).toBe(1);
  // The caller's live check fails while the handshake is out.
  let live = true;
  const b = manual();
  const second = bridgeCall(b.view, `({})`, URL_A, () => live);
  live = false;
  bridgeMessage(b.view, env(b.last().id, { ok: true, value: { metro: "hello" } }));
  expect(await second).toEqual({ ok: false, error: "abandoned" });
  expect(b.sent.length).toBe(1);
  // Not live from the start: nothing at all.
  const c = manual();
  expect(await bridgeCall(c.view, `({})`, URL_A, () => false)).toEqual({ ok: false, error: "abandoned" });
  expect(c.sent.length).toBe(0);
});

test("bridge: a body abandoned or timed out after it was sent says sent", async () => {
  const a = manual();
  const call = bridgeCall(a.view, `({})`, URL_A);
  bridgeMessage(a.view, env(a.last().id, { ok: true, value: { metro: "hello" } }));
  await tick();
  const body = a.last();
  bridgeAbandon(a.view);
  expect(await call).toEqual({ ok: false, error: "abandoned", sent: true });
  bridgeMessage(a.view, env(body.id, { ok: true, value: {} }));
  expect(bridgePending()).toBe(0);
  const b = page({ answer: () => ({ silent: true }) });
  const started = Date.now();
  expect(await bridgeCall(b.view, `({})`, URL_A)).toEqual({ ok: false, error: "timeout", sent: true });
  expect(Date.now() - started >= CALL_MS - 50).toBe(true);
  expect(b.fake.injected.length).toBe(2);
});

// ---------------------------------------------------------------- through browser.ts

type Opts = { onBody?: (body: string, url: string, view: { id: string }) => unknown };

/** An agent tab on URL_A with a bridge page; jobs run as the host would. */
async function agentTab(opts: Opts = {}) {
  resetBrowser();
  let url = "about:blank";
  const calls: string[] = [];
  let id = "";
  const nav = (u: string, loading: boolean): WebViewNavigation => ({ url: u, title: loading ? "" : "T", loading, canGoBack: true, canGoForward: false });
  const fake = fakeBridgePage({
    url: () => url,
    post: data => pageMessage(id, view, data),
    answer: (body, here) => {
      calls.push(body);
      return opts.onBody ? opts.onBody(body, here, { id }) : { url: here, title: "T" };
    },
  });
  const view: PageView = {
    injectJavaScript: s => fake.injectJavaScript(s),
    load: ({ src }) => { setTimeout(() => { url = src; navigated(id, nav(url, true)); navigated(id, nav(url, false)); }, 5); },
    goBack() {}, goForward() {}, reload() {}, stopLoading() {},
  };
  const guard = { origins: ["https://dev.example.com"] };
  const job = (op: string, request: Record<string, unknown> = {}) =>
    ({ id: `bj_${"1".repeat(32)}`, op, request: { run_id: "run-b", agent: "Scout", guard, ...request } });
  const run = (op: string, request: Record<string, unknown> = {}) => {
    const p = runJob(job(op, request), () => true);
    const t = tabs()[0];
    if (t && !id) {
      id = t.id;
      attachView(id, view);
      // A real web view loads its tab's first `src` once mounted.
      const first = t.src;
      if (first !== "about:blank") setTimeout(() => { url = first; navigated(id, nav(url, true)); navigated(id, nav(url, false)); }, 5);
    }
    return p;
  };
  expect(await run("open", { url: URL_A })).toEqual({ ok: true, response: { url: URL_A, title: "T", v: 1 } });
  return { run, calls, fake, id: () => id, nav: (u: string) => { url = u; navigated(id, nav(u, false)); } };
}

const snapshotRef = (body: string) => {
  const seed = /var refs = Object.create\(null\), n = (\d+)/.exec(body);
  return seed ? `e${Number(seed[1]) + 1}` : null;
};

test("browser: snapshot and click go through the bridge, and never use evaluate", async () => {
  let ref = "";
  const t = await agentTab({ onBody: (body, url) => {
    const r = snapshotRef(body);
    if (r) { ref = r; return { url, title: "T", text: "", truncated: false, headings: [], links: [], fields: [], buttons: [{ ref: r, text: "Go" }] }; }
    if (body.includes("el.click()")) return { ok: true };
    return { url, title: "T" };
  } });
  const snap = await t.run("snapshot");
  expect(snap.ok).toBe(true);
  expect(await t.run("click", { ref })).toEqual({ ok: true, response: { v: 1 } });
  expect(t.fake.injected.filter(c => c.hello).length >= 1).toBe(true);
  for (const c of t.fake.injected) expect(c.script.includes(".evaluate(")).toBe(false);
});

test("browser: a click whose answer is lost is outcome-unknown, sent once, never retried", async () => {
  let ref = "";
  const t = await agentTab({ onBody: (body, url) => {
    const r = snapshotRef(body);
    if (r) { ref = r; return { url, title: "T", text: "", truncated: false, headings: [], links: [], fields: [], buttons: [] }; }
    if (body.includes("el.click()")) return { silent: true };
    return { url, title: "T" };
  } });
  await t.run("snapshot");
  const clicks = () => t.calls.filter(b => b.includes("el.click()")).length;
  expect(await t.run("click", { ref })).toEqual({ ok: false, error: "action_uncertain" });
  expect(clicks()).toBe(1);
});

test("browser: a navigation report (same address too) while a click is out abandons it as outcome-unknown", async () => {
  let ref = "";
  const t = await agentTab({ onBody: (body, url, v) => {
    const r = snapshotRef(body);
    if (r) { ref = r; return { url, title: "T", text: "", truncated: false, headings: [], links: [], fields: [], buttons: [] }; }
    if (body.includes("el.click()")) {
      // The page reloads at the same address before its answer arrives.
      navigated(v.id, { url, title: "T", loading: false, canGoBack: true, canGoForward: false });
      return { ok: true };
    }
    return { url, title: "T" };
  } });
  await t.run("snapshot");
  expect(await t.run("click", { ref })).toEqual({ ok: false, error: "action_uncertain" });
  expect(t.calls.filter(b => b.includes("el.click()")).length).toBe(1);
});

test("browser: Take over while a type is out abandons it as outcome-unknown", async () => {
  let ref = "";
  const t = await agentTab({ onBody: (body, url, v) => {
    const r = snapshotRef(body);
    if (r) { ref = r; return { url, title: "T", text: "", truncated: false, headings: [], links: [], fields: [], buttons: [] }; }
    if (body.includes("HTMLInputElement")) { takeOver(v.id); return { ok: true }; }
    return { url, title: "T" };
  } });
  await t.run("snapshot");
  expect(await t.run("type", { ref, text: "hi" })).toEqual({ ok: false, error: "action_uncertain" });
});

test("browser: action answers must match their schema; page errors pass only from the fixed set", async () => {
  for (const [answer, expected] of [
    [{ error: "not_editable" }, { ok: false, error: "not_editable" }],
    [{ error: "credential_field" }, { ok: false, error: "credential_field" }],
    [{ error: "unknown_ref" }, { ok: false, error: "unknown_ref" }],
    [{ error: "no_page" }, { ok: false, error: "no_page" }],
    [{ error: "hidden" }, { ok: false, error: "action_uncertain" }],
    [{ ok: true, url: "https://elsewhere.example/" }, { ok: false, error: "action_uncertain" }],
    [{ ok: 1 }, { ok: false, error: "action_uncertain" }],
  ] as const) {
    let ref = "";
    const t = await agentTab({ onBody: (body, url) => {
      const r = snapshotRef(body);
      if (r) { ref = r; return { url, title: "T", text: "", truncated: false, headings: [], links: [], fields: [], buttons: [] }; }
      if (body.includes("el.click()")) return answer;
      return { url, title: "T" };
    } });
    await t.run("snapshot");
    expect(await t.run("click", { ref })).toEqual(expected);
  }
});

test("browser: reads check the answer's address; a read lost to navigation is no_page", async () => {
  const t = await agentTab({ onBody: (body, url) => body.includes("__metroConsole") ? { url: "https://dev.example.com/other", title: "T", entries: [], dropped: 0 } : { url, title: "T" } });
  expect(await t.run("console")).toEqual({ ok: false, error: "script_failed" });
  const u = await agentTab({ onBody: (body, url, v) => {
    if (body.includes("__metroConsole")) { navigated(v.id, { url, title: "T", loading: false, canGoBack: true, canGoForward: false }); return { url, title: "T", entries: [], dropped: 0 }; }
    return { url, title: "T" };
  } });
  expect(await u.run("console")).toEqual({ ok: false, error: "no_page" });
  resetBrowser();
});

// ---------------------------------------------------------------- approvals

const approve = (request: Record<string, unknown>) =>
  ({ id: `bj_${"a".repeat(32)}`, op: "approve", request: { approval_id: "ba-1", run_id: "run-1", kind: "origin", agent: "Scout", ...request } });

test("approvals: an exact origin that is the URL's own is shown, with its private-site flag", () => {
  const r = approvalRequest(approve({ url: "http://localhost:5173/app?x=1", origin: "http://localhost:5173" }));
  expect(r).toEqual({
    jobId: `bj_${"a".repeat(32)}`, approvalId: "ba-1", kind: "origin", url: "http://localhost:5173/app?x=1",
    origin: "http://localhost:5173", agent: "Scout", privateSite: true,
  });
  for (const bad of [
    { url: "http://localhost:5173/" },
    { url: "http://localhost:5173/", origin: "http://localhost:5174" },
    { url: "http://localhost:5173/", origin: "http://localhost:5173/" },
    { url: "http://localhost:5173/", origin: "HTTP://LOCALHOST:5173" },
    { url: "http://example.org/", origin: "http://example.org" },
    { url: "https://u:p@dev.example.com/", origin: "https://dev.example.com" },
    { url: "javascript:alert(1)", origin: "https://dev.example.com" },
    { url: 7, origin: "https://dev.example.com" },
    { url: "https://dev.example.com/", origin: "https://dev.example.com", kind: "shell" },
    { url: "https://dev.example.com/", origin: "https://dev.example.com", approval_id: "" },
    { url: "https://dev.example.com/", origin: "https://dev.example.com", approval_id: "ba-<b>" },
  ]) expect(approvalRequest(approve(bad))).toBe(null);
});

test("approvals: a malformed request is denied without showing a card", async () => {
  resetBrowser();
  expect(await runJob(approve({ url: "http://localhost:5173/", origin: "http://localhost:9999" }))).toEqual({ ok: true, response: { v: 1, decision: "deny" } });
  expect(approvals().length).toBe(0);
  const pending = runJob(approve({ url: "http://localhost:5173/", origin: "http://localhost:5173" }));
  await tick();
  expect(approvals().map(a => [a.origin, a.privateSite])).toEqual([["http://localhost:5173", true]]);
  decide(`bj_${"a".repeat(32)}`, "approve");
  expect(await pending).toEqual({ ok: true, response: { v: 1, decision: "approve" } });
});

// ---------------------------------------------------------------- the device check

import { bridgeSupport, PROBE_MS, probeAttached, probeLoad, probeMessage, probing, resetBridgeSupport } from "./bridge";

test("device check: passes once a real probe view answers the handshake, with no address guard", async () => {
  resetBridgeSupport();
  const seen: string[] = [];
  const view: BridgeView = { injectJavaScript: s => {
    seen.push(s);
    const c = parseInjected(s)!;
    setTimeout(() => probeMessage(env(c.id, { ok: true, value: { metro: "hello" } })), 1);
  } };
  const result = bridgeSupport(async () => true);
  await tick();
  expect(probing()).toBe(true);
  probeAttached(view);
  probeLoad();
  expect(await result).toBe(true);
  expect(probing()).toBe(false);
  expect(seen.length).toBe(1);
  expect(parseInjected(seen[0]!)!.hello).toBe(true);
  expect(parseInjected(seen[0]!)!.scope).toBe(null);
  // Kept for the app's run: no second probe.
  expect(await bridgeSupport(async () => true)).toBe(true);
  expect(seen.length).toBe(1);
  resetBridgeSupport();
});

test("device check: fails without a web view, or when the probe never answers (a forged or other view's answer doesn't count)", async () => {
  resetBridgeSupport();
  expect(await bridgeSupport(async () => false)).toBe(false);
  expect(probing()).toBe(false);
  const other = manual();
  const view: BridgeView = { injectJavaScript: s => {
    const c = parseInjected(s)!;
    // Wrong shape, then the right one from another view: neither passes.
    probeMessage(env(c.id, { ok: true, value: { metro: "hello", x: 1 } }));
    bridgeMessage(other.view, env(c.id, { ok: true, value: { metro: "hello" } }));
  } };
  const started = Date.now();
  const result = bridgeSupport(async () => true);
  await tick();
  probeAttached(view);
  expect(await result).toBe(false);
  expect(Date.now() - started >= PROBE_MS - 100).toBe(true);
  expect(probing()).toBe(false);
  expect(bridgePending()).toBe(0);
  resetBridgeSupport();
});

test("browser: a read's answer keeps only that read's fields; a page can't add others (say `blocked`)", async () => {
  const t = await agentTab({ onBody: (body, url) => {
    if (snapshotRef(body)) return { url, title: "T", text: "hi", truncated: false, headings: [], links: [], fields: [], buttons: [], blocked: "forged", v: 9 };
    if (body.includes("__metroConsole")) return { url, title: "T", entries: [], dropped: 0, blocked: "forged" };
    return { url, title: "T", blocked: "forged" };
  } });
  const snap = await t.run("snapshot");
  expect(snap).toEqual({ ok: true, response: { v: 1, url: URL_A, title: "T", text: "hi", truncated: false, headings: [], links: [], fields: [], buttons: [] } });
  expect(await t.run("console")).toEqual({ ok: true, response: { v: 1, url: URL_A, title: "T", entries: [], dropped: 0 } });
  resetBrowser();
});

test("browser: actions need the page itself on screen; a new tab waits for its first layout", async () => {
  resetBrowser();
  let url = "about:blank";
  let id = "";
  let shown = false;
  const nav = (u: string, loading: boolean): WebViewNavigation => ({ url: u, title: "T", loading, canGoBack: false, canGoForward: false });
  const fake = fakeBridgePage({ url: () => url, post: data => pageMessage(id, view, data) });
  const view: PageView = { injectJavaScript: s => fake.injectJavaScript(s), load() {}, goBack() {}, goForward() {}, reload() {}, stopLoading() {} };
  const job = (op: string) => ({ id: `bj_${"2".repeat(32)}`, op, request: { run_id: "run-s", agent: "Scout", url: URL_A, guard: { origins: ["https://dev.example.com"] } } });
  const opened = runJob(job("open"), () => true, () => shown);
  id = tabs()[0]!.id;
  attachView(id, view);
  setTimeout(() => { url = URL_A; navigated(id, nav(url, true)); navigated(id, nav(url, false)); }, 5);
  // Laid out a moment later: the open goes on.
  setTimeout(() => { shown = true; }, 120);
  expect((await opened).ok).toBe(true);
  // A selected tab whose page isn't placed (no slot) runs nothing.
  shown = false;
  const before = fake.injected.length;
  expect(await runJob(job("snapshot"), () => true, () => shown)).toEqual({ ok: false, error: "hidden" });
  expect(fake.injected.length).toBe(before);
  resetBrowser();
});

test("browser: a new agent tab whose page never gets on screen mounts nothing, loads nothing and goes", async () => {
  resetBrowser();
  const job = { id: `bj_${"3".repeat(32)}`, op: "open", request: { run_id: "run-n", agent: "Scout", url: URL_A, guard: { origins: ["https://dev.example.com"] } } };
  const opened = runJob(job, () => true, () => false);
  await tick(20);
  // Reserved, selected, but no web view (so no request) while not on screen.
  expect(tabs().map(t => [t.agent?.runId, t.mounted])).toEqual([["run-n", false]]);
  expect(await opened).toEqual({ ok: false, error: "hidden" });
  expect(tabs()).toEqual([]);
  resetBrowser();
});

test("browser: a read whose fields have the wrong types fails, extra keys or not", async () => {
  for (const bad of [
    { headings: "x" }, { text: 7 }, { truncated: "no" }, { links: [{ ref: "e1", text: "a" }] },
    { buttons: [{ ref: "e1", text: "Go", onclick: "x" }] }, { fields: [{ ref: "e1", text: "f", value: 3 }] },
    { buttons: Array.from({ length: 61 }, (_, i) => ({ ref: `e${i}`, text: "b" })) },
  ]) {
    const t = await agentTab({ onBody: (body, url) => snapshotRef(body)
      ? { url, title: "T", text: "", truncated: false, headings: [], links: [], fields: [], buttons: [], ...bad }
      : { url, title: "T" } });
    expect(await t.run("snapshot")).toEqual({ ok: false, error: "script_failed" });
  }
  for (const bad of [{ entries: [{ level: "log", text: 1 }] }, { dropped: -1 }, { entries: "x" }]) {
    const t = await agentTab({ onBody: (body, url) => body.includes("__metroConsole")
      ? { url, title: "T", entries: [], dropped: 0, ...bad } : { url, title: "T" } });
    expect(await t.run("console")).toEqual({ ok: false, error: "script_failed" });
  }
  resetBrowser();
});

test("browser: Take over before a new agent tab is on screen gives the person a blank tab, never the agent's page", async () => {
  resetBrowser();
  let shown = false;
  const job = { id: `bj_${"4".repeat(32)}`, op: "open", request: { run_id: "run-t", agent: "Scout", url: URL_A, guard: { origins: ["https://dev.example.com"] } } };
  const opened = runJob(job, () => true, () => shown);
  await tick(20);
  const id = tabs()[0]!.id;
  takeOver(id);
  shown = true;
  expect(await opened).toEqual({ ok: false, error: "taken_over" });
  expect(tabs().map(t => [t.mounted, t.src, t.takenOver])).toEqual([[true, "about:blank", true]]);
  resetBrowser();
});

test("browser: an item key inherited from Object.prototype isn't a schema field", async () => {
  const t = await agentTab({ onBody: (body, url) => snapshotRef(body)
    ? { url, title: "T", text: "", truncated: false, headings: [], links: [], fields: [], buttons: [{ ref: "e1", text: "Go", constructor: "x" }] }
    : { url, title: "T" } });
  expect(await t.run("snapshot")).toEqual({ ok: false, error: "script_failed" });
  resetBrowser();
});
