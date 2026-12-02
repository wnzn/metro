// Browser test for the admin panel (index.html, admin.css, admin.js).
//
// Serves the three files the way metro-server mounts them (/, /admin,
// /admin/assets/admin.{js,css}) next to a mocked admin API, then drives a
// headless Chromium over the DevTools protocol. No npm dependencies.
// Tokens are random per run and never printed.
//
//   CHROME=/path/to/chrome node crates/server/src/admin_web/admin.browser-test.mjs [SHOT_DIR]
//
// CHROME defaults to the newest Playwright Chromium in ~/.cache/ms-playwright.
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const shotDir = process.argv[2] || null;

function findChrome() {
  if (process.env.CHROME) return process.env.CHROME;
  const base = join(homedir(), ".cache/ms-playwright");
  const dirs = existsSync(base) ? readdirSync(base).filter((d) => /^chromium-\d+$/.test(d)).sort().reverse() : [];
  for (const d of dirs) {
    for (const sub of ["chrome-linux64/chrome", "chrome-linux/chrome"]) {
      if (existsSync(join(base, d, sub))) return join(base, d, sub);
    }
  }
  throw new Error("set CHROME to a Chromium binary");
}

// ------------------------------------------------------------------ mock server

const tok = () => "metro_" + randomBytes(18).toString("hex");
const ADMIN = tok();
const PLAIN = tok();
const issued = new Set();
let seq = 0;
const mock = {
  users: [
    { id: "u-alice", name: "Alice", has_token: true },
    { id: "u/slash bob", name: '<img src=x onerror="window.__xss=1">Bob', has_token: false },
  ],
  failUsers: false,
  slowUsers: 0,
  settings: { pages_per_space: 50, versions_per_page: 200,
    ended_tasks_visible_hours: 24, ended_tasks_kept_days: 7,
    prompts: { room: "", chat: "Be brief.", page: "" },
    prompt_defaults: { room: "Room default <b>text</b>", chat: "Chat default", page: "Page default" },
    prompt_max_chars: 40 },
  failSettingsGet: 0,
  failSettingsPatch: 0,
  slowSettingsGet: 0,
  settingsPatches: [],
  log: [],
};
const CSP = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'self'";
const files = {
  "/admin/assets/admin.js": ["admin.js", "text/javascript"],
  "/admin/assets/admin.css": ["admin.css", "text/css"],
};

function send(res, status, body, type = "application/json") {
  res.writeHead(status, { "content-type": type, "cache-control": "no-store", "content-security-policy": CSP });
  res.end(body === undefined ? undefined : typeof body === "string" ? body : JSON.stringify(body));
}

const server = createServer(async (req, res) => {
  const url = new URL(req.url, "http://x");
  const auth = req.headers.authorization || "";
  mock.log.push({ method: req.method, url: req.url, auth: auth ? auth.replace(/\S+$/, "<redacted>") : "",
    authOk: auth === "Bearer " + ADMIN || auth === "Bearer " + PLAIN || [...issued].some((t) => auth === "Bearer " + t),
    cookie: !!req.headers.cookie, origin: req.headers.origin || "", referer: req.headers.referer || "" });
  const p = url.pathname;
  if (p === "/" || p === "/admin" || p === "/admin/") return send(res, 200, readFileSync(join(here, "index.html"), "utf8"), "text/html; charset=utf-8");
  if (files[p]) return send(res, 200, readFileSync(join(here, files[p][0]), "utf8"), files[p][1]);
  if (p === "/frame.html") {
    res.writeHead(200, { "content-type": "text/html" });
    return res.end('<!doctype html><iframe id="f" src="/admin" width="800" height="600"></iframe>');
  }
  if (!p.startsWith("/v1/")) return send(res, 404, { error: "not found" });
  const who = auth === "Bearer " + ADMIN ? "admin" : auth === "Bearer " + PLAIN ? "plain" : null;
  if (!who) { res.setHeader("www-authenticate", "Bearer"); return send(res, 401, { error: "invalid token" }); }
  if (p === "/v1/me") return send(res, 200, { id: who === "admin" ? "jm" : "pat", actor: who === "admin" ? "JM" : "Pat", is_org_admin: who === "admin" });
  if (who !== "admin") return send(res, 403, { error: "only an organization admin can manage users" });
  if (p === "/v1/server/update") return mock.serverUpdate ? send(res, 200, mock.serverUpdate) : send(res, 404, { error: "not found" });
  let body = "";
  for await (const c of req) body += c;
  if (p === "/v1/admin/settings" && req.method === "GET") {
    if (mock.slowSettingsGet) await delay(mock.slowSettingsGet);
    if (mock.failSettingsGet) return send(res, mock.failSettingsGet, { error: "settings unavailable" });
    return send(res, 200, mock.settings);
  }
  if (p === "/v1/admin/settings" && req.method === "PATCH") {
    const patch = JSON.parse(body);
    mock.settingsPatches.push(patch);
    if (mock.failSettingsPatch) return send(res, mock.failSettingsPatch, { error: "could not persist settings" });
    const { prompts, ...limits } = patch;
    Object.assign(mock.settings, limits);
    for (const [k, v] of Object.entries(prompts || {})) mock.settings.prompts[k] = v === null ? "" : v;
    return send(res, 200, mock.settings);
  }
  if (p === "/v1/admin/users" && req.method === "GET") {
    if (mock.slowUsers) await new Promise((r) => setTimeout(r, mock.slowUsers));
    if (mock.failUsers) return send(res, 500, { error: "database is locked" });
    return send(res, 200, { users: mock.users });
  }
  if (p === "/v1/admin/users" && req.method === "POST") {
    const { name } = JSON.parse(body);
    const u = { id: "u-" + ++seq, name, has_token: true };
    mock.users.push(u);
    const t = tok(); issued.add(t); mock.lastToken = t;
    return send(res, 201, { id: u.id, name, token: t });
  }
  const m = /^\/v1\/admin\/users\/([^/]+)\/token$/.exec(p);
  if (m) {
    const id = decodeURIComponent(m[1]);
    const u = mock.users.find((x) => x.id === id);
    if (!u) return send(res, 404, { error: "no such user" });
    if (req.method === "POST") { const t = tok(); issued.add(t); mock.lastToken = t; u.has_token = true; return send(res, 200, { token: t }); }
    if (req.method === "DELETE") { u.has_token = false; res.writeHead(204); return res.end(); }
  }
  send(res, 404, { error: "not found" });
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const port = server.address().port;

// ------------------------------------------------------------------ chrome + CDP

let profile, chrome, chromeClosed, ws;
let nextId = 0;

async function startChrome() {
  const executable = findChrome();
  profile = mkdtempSync(join(tmpdir(), "metro-admin-test-"));
  chrome = spawn(executable, [
    // --disable-extensions: distro packages can preinstall external extensions
    // (Debian's KDE plasma-browser-integration logs from a content script on
    // every page), and the console test below must see only the page.
    "--headless=new", "--no-sandbox", "--disable-gpu", "--no-first-run", "--no-default-browser-check",
    "--disable-extensions",
    `--user-data-dir=${profile}`, "--remote-debugging-port=0",
    "--host-resolver-rules=MAP metro.lan 127.0.0.1, MAP metro.tail1234.ts.net 127.0.0.1", "about:blank",
  ], { stdio: "ignore" });
  chromeClosed = new Promise((resolve) => { chrome.once("close", resolve); });

  const startup = new AbortController();
  const { signal } = startup;
  const abort = (message) => startup.abort(new Error(message));
  chrome.on("error", (error) => abort(`could not start Chrome (${error.code || "spawn error"})`));
  chrome.once("exit", (code, signal) => abort(`Chrome exited during startup (${signal || `code ${code}`})`));
  const timer = setTimeout(() => abort("Chrome startup timed out after 60s waiting for DevTools"), 60_000);
  try {
    for (;;) {
      let contents = "";
      try {
        contents = readFileSync(join(profile, "DevToolsActivePort"), "utf8").trim();
      } catch (error) {
        if (error.code !== "ENOENT") throw new Error("could not read Chrome DevToolsActivePort");
      }
      const [port, path] = contents.split(/\r?\n/);
      // Chrome may not have finished writing both fields yet.
      if (/^\d{1,5}$/.test(port) && +port > 0 && +port <= 65535 &&
          /^\/devtools\/browser\/[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i.test(path)) {
        ws = new WebSocket(`ws://127.0.0.1:${port}${path}`);
        ws.addEventListener("error", () => abort("could not open Chrome DevTools WebSocket"), { once: true });
        await once(ws, "open", { signal });
        return;
      }
      await delay(100, undefined, { signal });
    }
  } catch (error) {
    signal.throwIfAborted();
    throw error;
  } finally {
    clearTimeout(timer);
  }
}

async function cleanup() {
  let killTimer;
  if (chrome?.pid && chrome.exitCode === null && chrome.signalCode === null) {
    if (ws?.readyState === WebSocket.OPEN) {
      // Let Chrome stop its helpers and finish writing the profile before removing it.
      ws.send(JSON.stringify({ id: ++nextId, method: "Browser.close" }));
    } else {
      chrome.kill();
    }
    killTimer = setTimeout(() => chrome.kill("SIGKILL"), 5_000);
  }
  await chromeClosed;
  clearTimeout(killTimer);
  if (ws && ws.readyState < WebSocket.CLOSING) ws.close();
  await new Promise((resolve) => {
    server.close(resolve);
    server.closeAllConnections();
  });
  if (profile) rmSync(profile, { recursive: true, force: true, maxRetries: 3 });
}

async function cleanupAndThrow(error) {
  await cleanup();
  throw error;
}

await startChrome().catch(cleanupAndThrow);
const pending = new Map();
const consoleMsgs = [];
ws.onclose = () => {
  for (const { reject } of pending.values()) reject(new Error("Chrome DevTools WebSocket closed"));
  pending.clear();
};
ws.onmessage = (ev) => {
  const msg = JSON.parse(ev.data);
  if (msg.id && pending.has(msg.id)) {
    const { resolve, reject } = pending.get(msg.id);
    pending.delete(msg.id);
    msg.error ? reject(new Error(msg.error.message)) : resolve(msg.result);
  } else if (msg.method === "Runtime.consoleAPICalled" || msg.method === "Log.entryAdded" || msg.method === "Runtime.exceptionThrown") {
    consoleMsgs.push(msg);
  }
};
const cdp = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
  if (ws.readyState !== WebSocket.OPEN) return reject(new Error("Chrome DevTools WebSocket is not open"));
  const id = ++nextId;
  pending.set(id, { resolve, reject });
  ws.send(JSON.stringify({ id, method, params, sessionId }));
});

const { targetId } = await cdp("Target.createTarget", { url: "about:blank" }).catch(cleanupAndThrow);
const { sessionId } = await cdp("Target.attachToTarget", { targetId, flatten: true }).catch(cleanupAndThrow);
const page = (m, p) => cdp(m, p, sessionId);
await page("Runtime.enable").catch(cleanupAndThrow);
await page("Log.enable").catch(cleanupAndThrow);
await page("Page.enable").catch(cleanupAndThrow);

async function evaluate(expr) {
  const r = await page("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error("eval failed: " + (r.exceptionDetails.exception?.description || r.exceptionDetails.text));
  return r.result.value;
}
async function waitFor(expr, ms = 5000) {
  const end = Date.now() + ms;
  for (;;) {
    if (await evaluate(`!!(${expr})`)) return;
    if (Date.now() > end) throw new Error("timed out waiting for: " + expr);
    await new Promise((r) => setTimeout(r, 40));
  }
}
async function goto(url) {
  await page("Page.navigate", { url });
  await waitFor("document.readyState === 'complete' && document.getElementById('signin')");
  await new Promise((r) => setTimeout(r, 50));
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const vis = (id) => `!document.getElementById(${JSON.stringify(id)}).hidden`;
const text = (id) => evaluate(`document.getElementById(${JSON.stringify(id)}).textContent`);
const click = (sel) => evaluate(`document.querySelector(${JSON.stringify(sel)}).click()`);
async function type(id, value) {
  await evaluate(`(() => { const e = document.getElementById(${JSON.stringify(id)}); e.focus(); e.value = ${JSON.stringify(value)}; e.dispatchEvent(new Event('input', {bubbles:true})); })()`);
}
const submit = (formId) => evaluate(`document.getElementById(${JSON.stringify(formId)}).requestSubmit()`);
async function shot(name, width, height, section) {
  if (!shotDir) return;
  await page("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: width < 600 });
  if (section) {
    await evaluate(`document.querySelector(${JSON.stringify(section)}).scrollIntoView()`);
  }
  await sleep(100);
  const { data } = await page("Page.captureScreenshot", { format: "png", captureBeyondViewport: !section });
  writeFileSync(join(shotDir, name), Buffer.from(data, "base64"));
}

// ------------------------------------------------------------------ tests

let passed = 0;
const failures = [];
async function test(name, fn) {
  try { await fn(); passed++; process.stdout.write(`ok   ${name}\n`); }
  catch (e) {
    failures.push(name);
    process.stdout.write(`FAIL ${name}: ${String(e.message).replace(/metro_[a-f0-9]{36}/g, "<redacted>")}\n`);
  }
}
function assert(cond, msg) { if (!cond) throw new Error(msg); }
const base = `http://127.0.0.1:${port}`;
const apiCalls = () => mock.log.filter((r) => r.url.startsWith("/v1/"));

async function signIn(token) {
  await type("token", token);
  await submit("signin-form");
}

await test("root and /admin serve the sign-in form; assets load under CSP", async () => {
  for (const path of ["/", "/admin"]) {
    await goto(base + path);
    assert(await evaluate(vis("signin")), "sign-in hidden at " + path);
    assert(!(await evaluate(vis("panel"))), "panel visible before sign-in");
    assert(await evaluate("getComputedStyle(document.body).fontFamily.includes('system-ui')"), "CSS not applied");
  }
  assert(apiCalls().length === 0, "API called before sign-in");
  assert(await evaluate("document.activeElement.id") === "token", "token field not focused");
});

await test("empty and malformed tokens are refused without a request", async () => {
  await goto(base + "/admin");
  await signIn("   ");
  assert(await evaluate(vis("signin-error")), "no error for empty");
  await signIn("has space inside");
  assert((await text("signin-error")).includes("doesn't look like"), "no error for malformed");
  assert(apiCalls().length === 0, "request was sent");
});

await test("a rejected token shows an error and no panel", async () => {
  await goto(base + "/admin");
  await signIn(tok());
  await waitFor(vis("signin-error"));
  assert(!(await evaluate(vis("panel"))), "panel shown");
  assert(await evaluate("document.getElementById('token').value") === "", "token left in the field");
});

await test("a non-admin is signed out and never reaches admin routes", async () => {
  mock.log.length = 0;
  await goto(base + "/admin");
  await signIn(PLAIN);
  await waitFor(vis("denied"));
  assert((await text("denied-id")) === "pat", "wrong id");
  assert(!(await evaluate(vis("panel"))), "panel shown to non-admin");
  assert(!apiCalls().some((r) => r.url.startsWith("/v1/admin")), "admin route called");
  await click("#denied-back");
  assert(await evaluate(vis("signin")), "back did not return to sign-in");
});

await test("admin signs in; names render as text", async () => {
  mock.log.length = 0;
  await goto(base + "/admin");
  await signIn("Bearer " + ADMIN);
  await waitFor(vis("panel") + " && document.querySelectorAll('#users-body tr').length === 2");
  assert((await text("who-name")) === "JM", "who-name");
  assert(await evaluate("document.querySelectorAll('#users-body img').length") === 0, "markup injected");
  assert(await evaluate("window.__xss") === undefined, "script ran");
  assert(await evaluate("[...document.querySelectorAll('#users-body td.name')].some(t => t.textContent.startsWith('<img'))"), "name not shown as text");
  for (const r of apiCalls()) {
    assert(r.authOk, "bad auth on " + r.url);
    assert(!r.cookie, "cookie sent");
    assert(!/token|metro_/.test(r.url), "credential in URL " + r.url);
    assert(!r.referer, "referer sent");
  }
  assert(await evaluate("document.getElementById('token').value") === "", "token left in the field");
  assert(!(await evaluate("location.href")).includes("metro_"), "token in URL");
});

await test("the server update notice shows only a verified newer release", async () => {
  const signedInFresh = async () => {
    await goto(base + "/admin");
    await signIn(ADMIN);
    await waitFor(vis("panel") + " && document.querySelectorAll('#users-body tr').length > 0");
    await delay(150);
  };
  mock.serverUpdate = null;
  await signedInFresh();
  assert(!(await evaluate(vis("update-notice"))), "notice shown on a 404");
  assert(await evaluate(vis("panel")), "a 404 ended the session");
  mock.serverUpdate = { current: "0.5.0", available: false, latest: { version: "0.5.0", images: {} } };
  await signedInFresh();
  assert(!(await evaluate(vis("update-notice"))), "notice shown when up to date");
  mock.serverUpdate = { current: "0.5.0", available: true, latest: { historical: false, version: "0.5.1\"><img src=x onerror=window.__xss=1>", images: {} } };
  await signedInFresh();
  assert(!(await evaluate(vis("update-notice"))), "notice shown for a malformed version");
  const image = "ghcr.io/wnzn/metro-server:v0.5.1@sha256:" + "a".repeat(64);
  mock.serverUpdate = { current: "0.5.0", available: true, latest: { historical: true, version: "0.5.1", images: { server: image } } };
  await signedInFresh();
  assert(!(await evaluate(vis("update-notice"))), "historical notice was actionable");
  mock.serverUpdate.latest.historical = false;
  await signedInFresh();
  await waitFor(vis("update-notice"));
  assert((await text("update-latest")) === "0.5.1", "latest");
  assert((await text("update-current")) === "0.5.0", "current");
  assert((await text("update-image")) === image, "image");
  assert(await evaluate("document.getElementById('update-link').href") === "https://github.com/wnzn/metro/releases/tag/v0.5.1", "link");
  assert(await evaluate("window.__xss") === undefined, "script ran");
  await click("#sign-out");
  assert(!(await evaluate(vis("update-notice"))), "notice kept after sign-out");
  mock.serverUpdate = null;
  // Leave the page as "admin signs in" did: signed in, users listed, no
  // notice (the following tests run in that session).
  await signedInFresh();
  assert(!(await evaluate(vis("update-notice"))), "notice shown without an update");
});

await test("every button has an accessible name; inputs have labels", async () => {
  const bad = await evaluate(`[...document.querySelectorAll('button')].filter(b => !(b.getAttribute('aria-label') || b.textContent.trim())).length`);
  assert(bad === 0, bad + " unnamed buttons");
  const unlabeled = await evaluate(`[...document.querySelectorAll('input')].filter(i => !document.querySelector('label[for="' + i.id + '"]')).length`);
  assert(unlabeled === 0, unlabeled + " unlabeled inputs");
});

const value = (id) => `document.getElementById(${JSON.stringify(id)}).value`;

await test("Page limits load, validate with accessible errors, and save only changed settings", async () => {
  await waitFor(vis("page-limits-form"));
  assert(await evaluate(value("pages-per-space")) === "50", "wrong Page count");
  assert(await evaluate(value("versions-per-page")) === "200", "wrong retention");
  const before = mock.settingsPatches.length;
  await submit("page-limits-form");
  assert((await text("page-limits-status")).includes("No changes"), "no unchanged status");
  for (const [input, bad, fix] of [
    ["pages-per-space", "501", "50"],
    ["versions-per-page", "2.5", "200"],
    ["pages-per-space", "", "50"],
    ["versions-per-page", "1", "200"],
  ]) {
    await type(input, bad);
    await submit("page-limits-form");
    assert(await evaluate(vis("page-limits-error")), "validation error missing");
    assert(await evaluate("document.activeElement.id") === input, "invalid input not focused");
    assert(await evaluate("document.activeElement.getAttribute('aria-invalid')") === "true", "field not marked invalid");
    assert(await evaluate("document.activeElement.getAttribute('aria-errormessage')") === "page-limits-error", "error not associated");
    await type(input, fix);
  }
  assert(mock.settingsPatches.length === before, "invalid or unchanged settings were sent");
  // A different admin also changed retention since our GET. Do not overwrite
  // that value, and show the authoritative result of this PATCH.
  mock.settings.versions_per_page = 14;
  await type("pages-per-space", "25");
  await submit("page-limits-form");
  await waitFor("document.getElementById('page-limits-status').textContent === 'Limits and retention saved.'");
  assert(JSON.stringify(mock.settingsPatches.at(-1)) === JSON.stringify({ pages_per_space: 25 }), "sent more than the edited limit");
  assert(await evaluate(value("versions-per-page")) === "14", "ignored the server's saved settings");
  assert(!(await evaluate(vis("page-limits-error"))), "old error still visible");
});

await test("Ended-task retention validates, saves and reloads", async () => {
  assert(await evaluate(value("ended-tasks-visible-hours")) === "24", "wrong visible hours");
  assert(await evaluate(value("ended-tasks-kept-days")) === "7", "wrong kept days");
  const before = mock.settingsPatches.length;
  await type("ended-tasks-visible-hours", "169");
  await type("ended-tasks-kept-days", "0");
  await submit("page-limits-form");
  const err = await text("page-limits-error");
  assert(err.includes("ended_tasks_visible_hours must be 1..=168"), "missing hours bounds");
  assert(err.includes("ended_tasks_kept_days must be 1..=90"), "missing days bounds");
  assert(mock.settingsPatches.length === before, "invalid retention sent");
  await type("ended-tasks-visible-hours", "48");
  await type("ended-tasks-kept-days", "10");
  await submit("page-limits-form");
  await waitFor("document.getElementById('page-limits-status').textContent === 'Limits and retention saved.'");
  assert(JSON.stringify(mock.settingsPatches.at(-1)) === JSON.stringify({
    ended_tasks_visible_hours: 48, ended_tasks_kept_days: 10,
  }), "wrong retention patch");
  await click("#sign-out");
  await goto(base + "/admin");
  await signIn(ADMIN);
  await waitFor(vis("page-limits-form"));
  assert(await evaluate(value("ended-tasks-visible-hours")) === "48", "saved hours not reloaded");
  assert(await evaluate(value("ended-tasks-kept-days")) === "10", "saved days not reloaded");
});

await test("Page limits offer recovery from load and save errors without losing edits", async () => {
  mock.failSettingsGet = 503;
  await goto(base + "/admin");
  await signIn(ADMIN);
  await waitFor(vis("page-limits-retry"));
  assert(!(await evaluate(vis("page-limits-form"))), "showed invented values on load failure");
  assert((await text("page-limits-error")).includes("settings unavailable"), "load error missing");
  mock.failSettingsGet = 0;
  await evaluate("document.getElementById('page-limits-retry').focus()");
  await click("#page-limits-retry");
  await waitFor(vis("page-limits-form"));
  assert(await evaluate("document.activeElement.id") === "pages-per-space", "focus lost on retry");
  assert(await evaluate(value("pages-per-space")) === "25", "saved setting not shown on fresh sign-in");
  mock.failSettingsPatch = 503;
  await type("versions-per-page", "9");
  await submit("page-limits-form");
  await waitFor(vis("page-limits-error"));
  assert((await text("page-limits-error")).includes("retry"), "save retry guidance missing");
  assert(await evaluate(value("versions-per-page")) === "9", "unsaved edit lost");
  assert(mock.settings.versions_per_page === 14, "fixture wrote a failed edit");
  mock.failSettingsPatch = 0;
  await submit("page-limits-form");
  await waitFor("document.getElementById('page-limits-status').textContent === 'Limits and retention saved.'");
  assert(mock.settings.versions_per_page === 9, "retry did not save");
});

await test("agent prompts load, count, show defaults, save only changes and reset after confirming", async () => {
  // The previous test's failed load left a retry; a failed load shows no form.
  assert(!(await evaluate(vis("prompts-form"))) && await evaluate(vis("prompts-retry")), "no prompts retry after a failed load");
  await click("#prompts-retry");
  await waitFor(vis("prompts-form"));
  assert(await evaluate(value("prompt-room")) === "", "room prompt not empty");
  assert(await evaluate(value("prompt-chat")) === "Be brief.", "saved Chat prompt missing");
  assert((await text("prompt-room-count")) === "Using Metro's Default", "no default count");
  assert((await text("prompt-chat-count")) === "9 / 40 characters", "wrong count: " + await text("prompt-chat-count"));
  assert(!(await evaluate(vis("prompt-room-state"))) && await evaluate(vis("prompt-chat-state")), "wrong prompt status badges");
  // Reset to Default shows only while the saved prompt differs from the default.
  assert(await evaluate(`["room", "chat", "page"].map(k => !document.getElementById("prompt-" + k + "-reset").hidden).join()`) === "false,true,false",
    "Reset to Default shown for a prompt that is already the default");
  // Typing doesn't change what is saved, so it doesn't change the button.
  await type("prompt-room", "unsaved edit");
  assert(await evaluate(`document.getElementById("prompt-room-reset").hidden`), "Reset to Default follows unsaved text");
  await type("prompt-room", "");
  // The default is shown as text, never as markup.
  assert(!(await evaluate(vis("prompt-room-default"))), "default open before asked");
  await click("#prompt-room-show");
  assert(await evaluate(vis("prompt-room-default")), "default not shown");
  assert(await evaluate("document.getElementById('prompt-room-show').getAttribute('aria-expanded')") === "true", "not expanded");
  assert((await text("prompt-room-default-text")) === "Room default <b>text</b>", "default rendered as HTML");
  await click("#prompt-room-copy");
  assert(await evaluate(value("prompt-room")) === "Room default <b>text</b>", "default not copied");
  // Over custom text, it asks first; cancelling keeps the text.
  await type("prompt-room", "My own words");
  await click("#prompt-room-copy");
  await waitFor("document.getElementById('confirm').open");
  await click("#confirm-cancel");
  assert(await evaluate(value("prompt-room")) === "My own words", "replaced custom text without asking");
  await click("#prompt-room-copy");
  await waitFor("document.getElementById('confirm').open");
  await click("#confirm-ok");
  await waitFor("document.getElementById('prompt-room').value === 'Room default <b>text</b>'");
  const before = mock.settingsPatches.length;
  await type("prompt-room", "x".repeat(41));
  await submit("prompts-form");
  assert(await evaluate(vis("prompts-error")), "too-long error missing");
  assert(await evaluate("document.activeElement.id") === "prompt-room", "too-long field not focused");
  assert(mock.settingsPatches.length === before, "sent a too-long prompt");
  await type("prompt-room", "Answer in French.");
  await type("prompt-page", "   ");
  await submit("prompts-form");
  await waitFor("document.getElementById('prompts-status').textContent === 'Agent prompts saved.'");
  assert(JSON.stringify(mock.settingsPatches.at(-1)) === JSON.stringify({ prompts: { room: "Answer in French." } }),
    "sent more than the edited prompt: " + JSON.stringify(mock.settingsPatches.at(-1)));
  assert(!(await evaluate(`document.getElementById("prompt-room-reset").hidden`)), "Reset to Default hidden after saving a custom prompt");
  // Reset asks first; cancelling keeps the prompt.
  await click("#prompt-chat-reset");
  await waitFor("document.getElementById('confirm').open");
  await click("#confirm-cancel");
  assert(mock.settings.prompts.chat === "Be brief.", "reset without confirmation");
  // Reopened at once on purpose: the first dialog's close event may still be
  // queued, and it must not answer the second confirmation.
  await evaluate("document.getElementById('prompt-chat-reset').focus()");
  await click("#prompt-chat-reset");
  await waitFor("document.getElementById('confirm').open");
  await click("#confirm-ok");
  await waitFor("document.getElementById('prompts-status').textContent.includes(\"now uses Metro's default\")");
  await waitFor("document.activeElement.id === 'prompt-chat'");
  assert(await evaluate(`document.getElementById("prompt-chat-reset").hidden`), "Reset to Default still shown after resetting");
  assert(JSON.stringify(mock.settingsPatches.at(-1)) === JSON.stringify({ prompts: { chat: null } }), "reset sent the wrong patch");
  assert(await evaluate(value("prompt-chat")) === "", "reset field not empty");
  assert(await evaluate(value("prompt-room")) === "Answer in French.", "reset touched another prompt");
});

await test("brand, text, control edges and focus meet contrast targets in light and dark", async () => {
  try {
    await evaluate("window.scrollTo(0, 0)");
    await click('.panel-nav a[data-section="users"]');
    for (const scheme of ["light", "dark"]) {
      await page("Emulation.setEmulatedMedia", { features: [
        { name: "prefers-color-scheme", value: scheme }, { name: "prefers-reduced-motion", value: "reduce" },
      ] });
      // Check the actual text, control edges and badge colors.
      const checks = await evaluate(`(() => {
        const style = s => getComputedStyle(document.querySelector(s));
        const canvas = document.createElement("canvas");
        canvas.width = canvas.height = 1;
        const ctx = canvas.getContext("2d", { willReadFrequently: true });
        const luminance = color => {
          ctx.fillStyle = color;
          ctx.fillRect(0, 0, 1, 1);
          const rgb = ctx.getImageData(0, 0, 1, 1).data;
          return [0.2126, 0.7152, 0.0722].reduce((sum, weight, i) => {
            const c = rgb[i] / 255;
            return sum + weight * (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
          }, 0);
        };
        const results = [];
        const check = (name, front, back, min) => {
          const [a, b] = [luminance(front), luminance(back)].sort((a, b) => b - a);
          results.push([name, (a + 0.05) / (b + 0.05), min]);
        };
        const bg = s => style(s).backgroundColor;
        const ink = (s, background = s, min = 4.5) => check(s, style(s).color, bg(background), min);
        const edge = (s, background) => check(s + " border", style(s).borderTopColor, bg(background), 3);
        const brandSvg = style(".brand-mark path");
        check("train", brandSvg.fill, bg(".topbar"), 3);
        ink(".brand-lockup", ".topbar");
        ink(".brand-descriptor", ".topbar");
        ink("body");
        ink("#add-title", "#users-card");
        ink("#add-hint", "#users-card");
        ink("#add-name");
        ink("#add-submit");
        ink("#refresh");
        ink(".btn-ghost-danger:not(:disabled)", "#users-card");
        ink(".badge-ok");
        ink(".badge-none");
        ink(".notice-danger");
        ink(".notice-warning");
        ink(".alert-danger");
        ink(".alert-warning");
        ink(".btn-link", "#signin");
        ink(".panel-nav a[href='#agent-prompts']", "body");
        ink(".panel-nav a[aria-current]");
        ink(".segment[aria-pressed='true']");
        ink(".segment[aria-pressed='false']", ".segmented");
        ink(".hint", "#users-card");
        ink(".empty-title", "#users-card");
        ink(".users th", "#users-card");
        ink(".users td.uid", "#users-card");
        check("search placeholder", getComputedStyle(document.querySelector("#user-search"), "::placeholder").color, bg("#user-search"), 4.5);
        edge(".segmented", ".topbar");
        edge(".segment[aria-pressed='true']", ".segmented");
        edge("#user-search", "#users-card");
        check("primary button edge", bg("#add-submit"), bg("#users-card"), 3);
        edge("#add-name", "#users-card");
        edge("#refresh", "#users-card");
        edge(".btn-ghost-danger:not(:disabled)", "#users-card");
        edge(".secret", "body");
        document.getElementById("add-name").focus();
        const input = style("#add-name");
        if (input.outlineStyle !== "solid" || parseFloat(input.outlineWidth) < 2) {
          throw new Error("missing focus-visible outline on text field");
        }
        check("focus outline", input.outlineColor, bg("#users-card"), 3);
        return results;
      })()`);
      // CONTRAST_REPORT=1 lists every measured ratio.
      if (process.env.CONTRAST_REPORT) for (const [name, ratio, min] of checks) process.stdout.write(`contrast ${scheme} ${ratio.toFixed(2)}:1 (min ${min}) ${name}\n`);
      for (const [name, ratio, min] of checks) {
        assert(ratio >= min, `${scheme} ${name}: ${ratio.toFixed(2)}:1, minimum ${min}:1`);
      }
    }
  } finally {
    await page("Emulation.setEmulatedMedia", { features: [] });
  }
});

await test("keyboard focus and the train remain visible in forced colors", async () => {
  try {
    await page("Emulation.setEmulatedMedia", { features: [{ name: "forced-colors", value: "active" }] });
    await evaluate("document.getElementById('add-name').focus()");
    for (const type of ["keyDown", "keyUp"]) {
      await page("Input.dispatchKeyEvent", { type, key: "Tab", code: "Tab", windowsVirtualKeyCode: 9 });
    }
    const styles = await evaluate(`(() => {
      const button = document.getElementById("add-submit");
      const { outlineStyle, outlineWidth } = getComputedStyle(button);
      const mark = document.querySelector(".brand-mark");
      return {
        buttonFocused: document.activeElement === button && button.matches(":focus-visible"),
        outlineStyle, outlineWidth,
        markVisible: mark.getBoundingClientRect().width > 0 &&
          getComputedStyle(mark.querySelector("path")).fill !== getComputedStyle(mark.closest("header")).backgroundColor,
      };
    })()`);
    assert(styles.buttonFocused && styles.outlineStyle === "solid" && parseFloat(styles.outlineWidth) >= 2, "missing button focus outline");
    assert(styles.markVisible, "train not distinguishable from background");
  } finally {
    await page("Emulation.setEmulatedMedia", { features: [] });
  }
});

await test("names over 64 characters are refused without a request", async () => {
  assert(await evaluate("document.getElementById('add-name').maxLength") === 64, "maxlength");
  const before = apiCalls().length;
  await type("add-name", "x".repeat(65));
  await submit("add-form");
  assert((await text("add-error")).includes("64"), "no length error");
  assert(await evaluate("document.getElementById('add-name').getAttribute('aria-invalid')") === "true", "not marked invalid");
  assert(apiCalls().length === before, "request sent");
  await type("add-name", "");
});

await test("add user shows a masked one-time token with reveal/hide", async () => {
  await type("add-name", "Carol <b>x</b>");
  await submit("add-form");
  await waitFor(vis("secret"));
  assert((await text("secret-for")) === "Carol <b>x</b>", "secret-for");
  assert(await evaluate("document.getElementById('secret-value').type") === "password", "not masked");
  assert(await evaluate(`document.getElementById('secret-value').value === ${JSON.stringify(mock.lastToken)}`), "wrong token");
  await click("#secret-reveal");
  assert(await evaluate("document.getElementById('secret-value').type") === "text", "not revealed");
  assert(await evaluate("document.getElementById('secret-reveal').getAttribute('aria-pressed')") === "true", "aria-pressed");
  await click("#secret-reveal");
  assert(await evaluate("document.getElementById('secret-value').type") === "password", "not hidden again");
  await waitFor("document.querySelectorAll('#users-body tr').length === 3");
});

await test("copy uses the clipboard when allowed", async () => {
  await cdp("Browser.grantPermissions", { origin: base, permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"] });
  await page("Page.bringToFront");
  await evaluate("document.getElementById('secret-copy').focus()");
  await click("#secret-copy");
  await waitFor("document.getElementById('secret-status').textContent.length > 0");
  const status = await text("secret-status");
  assert(/Copied/.test(status), "status: " + status);
  if (status.startsWith("Copied to the clipboard.") && !status.includes("shown")) {
    assert(await evaluate("document.getElementById('secret-value').type") === "password", "revealed on clipboard copy");
  }
});

await test("copy falls back to a revealed, selected token without the Clipboard API", async () => {
  await evaluate("Object.defineProperty(navigator, 'clipboard', { value: undefined, configurable: true }); document.execCommand = () => false;");
  await click("#secret-copy");
  await waitFor("document.getElementById('secret-status').textContent.includes('Ctrl+C')");
  assert(await evaluate("document.getElementById('secret-value').type") === "text", "not revealed for manual copy");
  assert(await evaluate("document.activeElement.id") === "secret-value", "not focused");
  assert(await evaluate("(() => { const e = document.getElementById('secret-value'); return e.selectionEnd - e.selectionStart === e.value.length; })()"), "not selected");
  await click("#secret-done");
  assert(!(await evaluate(vis("secret"))), "secret still shown");
  assert(await evaluate("document.getElementById('secret-value').value") === "", "secret kept in DOM");
});

await test("rotate asks first, encodes the id, and shows a new token", async () => {
  mock.log.length = 0;
  // Cancel first.
  await click('#users-body button[aria-label="Rotate Token for Alice"]');
  await waitFor("document.getElementById('confirm').open");
  assert(await evaluate("document.activeElement.id") === "confirm-cancel", "cancel not focused");
  await click("#confirm-cancel");
  await sleep(50);
  assert(!apiCalls().some((r) => r.method === "POST"), "rotated after cancel");
  // Issue for the user with a slash in the id (no confirmation: no token yet).
  await evaluate(`[...document.querySelectorAll('#users-body button')].find(b => b.getAttribute('aria-label').startsWith('Issue Token for <img')).click()`);
  await waitFor(vis("secret"));
  assert(apiCalls().some((r) => r.method === "POST" && r.url === "/v1/admin/users/u%2Fslash%20bob/token"), "id not encoded");
  await click("#secret-done");
  // Rotate Alice for real.
  await click('#users-body button[aria-label="Rotate Token for Alice"]');
  await waitFor("document.getElementById('confirm').open");
  await click("#confirm-ok");
  await waitFor(vis("secret") + " && document.getElementById('secret-for').textContent === 'Alice'");
  assert(await evaluate("document.getElementById('secret-value').type") === "password", "token not masked");
  await shot("admin-secret-desktop.png", 1100, 900);
  await shot("admin-secret-mobile.png", 390, 1100);
  await page("Emulation.clearDeviceMetricsOverride");
});

await test("revoke asks first, sends DELETE, updates the row and clears its secret", async () => {
  await click('#users-body button[aria-label="Revoke Token for Alice"]');
  await waitFor("document.getElementById('confirm').open");
  await click("#confirm-ok");
  await waitFor(`[...document.querySelectorAll('#users-body tr')].find(r => r.querySelector('td.name').textContent === 'Alice').querySelector('.badge').textContent === 'No Token'`);
  assert(apiCalls().some((r) => r.method === "DELETE" && r.url === "/v1/admin/users/u-alice/token"), "no DELETE");
  assert(!(await evaluate(vis("secret"))), "revoked user's secret still shown");
  assert(await evaluate(`document.querySelector('#users-body button[aria-label="Revoke Token for Alice"]').disabled`), "revoke enabled without token");
});

await test("a failed refresh keeps the list and marks it stale", async () => {
  mock.failUsers = true;
  await click("#refresh");
  await waitFor(vis("users-error"));
  const msg = await text("users-error");
  assert(msg.includes("database is locked") && msg.includes("out of date"), msg);
  assert(await evaluate("document.querySelectorAll('#users-body tr').length") === 3, "list dropped");
  mock.failUsers = false;
  await click("#refresh");
  await waitFor("!" + vis("users-error"));
  try {
    for (const width of [1440, 390]) {
      await page("Emulation.setDeviceMetricsOverride", { width, height: 900, deviceScaleFactor: 1, mobile: width < 600 });
      assert(await evaluate("document.documentElement.scrollWidth <= window.innerWidth"), `admin overflows at ${width}px`);
      const nav = await evaluate("(() => { const s = getComputedStyle(document.querySelector('.panel-nav')); return [s.position, s.flexDirection]; })()");
      assert(nav[0] === "sticky" && (nav[1] === "column") === (width >= 1100), `wrong section navigation at ${width}px: ${nav}`);
      for (const scheme of ["dark", "light"]) {
        await page("Emulation.setEmulatedMedia", { features: [
          { name: "prefers-color-scheme", value: scheme }, { name: "prefers-reduced-motion", value: "reduce" },
        ] });
        for (const [name, section, action] of [["users", "#users", "#add-submit"],
          ["limits", "#page-limits", "#page-limits-save"], ["prompts", "#agent-prompts", "#prompts-save"]]) {
          await click(`.panel-nav a[href="${section}"]`);
          assert(await evaluate(`location.hash === ${JSON.stringify(section)}`), "section link did not navigate");
          const filled = await evaluate(`(() => {
            const primary = getComputedStyle(document.querySelector("#signin-submit")).backgroundColor;
            return [...document.querySelectorAll("#add-submit, #page-limits-save, #prompts-save")]
              .filter(button => getComputedStyle(button).backgroundColor === primary)
              .map(button => "#" + button.id);
          })()`);
          assert(filled.length === 1 && filled[0] === action, "wrong primary action: " + filled);
          await shot(`admin-${scheme}-${width}-${name}.png`, width, 900, name === "users" ? "body" : section);
        }
      }
    }
  } finally {
    await evaluate("location.hash = ''; window.scrollTo(0, 0)");
    await page("Emulation.clearDeviceMetricsOverride");
    await page("Emulation.setEmulatedMedia", { features: [] });
  }
});

// ---- 0.7.5 admin refresh ----

const press = async (key, code, vk, extra = {}) => {
  await page("Input.dispatchKeyEvent", { type: "keyDown", key, code, windowsVirtualKeyCode: vk, ...extra });
  await page("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode: vk });
};
const tab = (shift = false) => press("Tab", "Tab", 9, shift ? { modifiers: 8 } : {});

// Same rule as apps/desktop/src/ui/titleCase.ts (a copy: this test runs with
// no TypeScript support; the rule text is the source of truth there).
const SMALL_WORDS = new Set(["a", "an", "the", "and", "or", "for", "of", "on", "in", "to", "with", "at", "by"]);
const capitalize = (w) => w.charAt(0).toUpperCase() + w.slice(1);
function caseWord(word, first) {
  if (word.startsWith("(") && word.length > 1) return "(" + caseWord(word.slice(1), true);
  if (!/^[A-Za-z]/.test(word)) return word;
  if (/[A-Z]/.test(word.slice(1))) return word;
  return word.split("-").map((part, i) => {
    if (!part) return part;
    if (!first && i === 0 && SMALL_WORDS.has(part.toLowerCase())) return part.toLowerCase();
    return capitalize(part);
  }).join("-");
}
function titleCase(t) {
  let first = true;
  return t.split(" ").map((w) => { if (!w) return w; const c = caseWord(w, first); first = false; return c; }).join(" ");
}
const sameAsTitleCase = (t) => titleCase(t) === t;

await test("the title-case rule in this test matches apps/desktop/src/ui/titleCase.ts", async () => {
  const src = readFileSync(join(here, "../../../../apps/desktop/src/ui/titleCase.ts"), "utf8");
  const words = /TITLE_CASE_SMALL_WORDS[^=]*=\s*new Set\(\[([^\]]*)\]\)/.exec(src)[1].match(/"([^"]+)"/g).map((w) => w.slice(1, -1));
  assert(JSON.stringify(words) === JSON.stringify([...SMALL_WORDS]), "small words differ: " + words);
  for (const [a, b] of [["sign in anyway", "Sign in Anyway"], ["use-case routing", "Use-Case Routing"], ["live pages per space", "Live Pages Per Space"],
    ["show ended tasks for (hours)", "Show Ended Tasks for (Hours)"], ["Metro MCP ID", "Metro MCP ID"]]) {
    assert(titleCase(a) === b, `${a} -> ${titleCase(a)}`);
  }
});

await test("titles, labels, buttons, tabs and badges are Title Case; descriptions stay sentence case", async () => {
  // Open the dialog and the one-time token so their texts exist too.
  await click('#users-body button[aria-label^="Rotate Token for Carol"]');
  await waitFor("document.getElementById('confirm').open");
  const dialogTitle = await text("confirm-title");
  const dialogOk = await text("confirm-ok");
  await click("#confirm-cancel");
  const strings = await evaluate(`(() => {
    const out = [];
    const add = (kind, t) => { t = (t || "").replace(/\\s+/g, " ").trim(); if (t) out.push([kind, t]); };
    for (const e of document.querySelectorAll("h1, h2, label, th, .panel-nav a, .skip, .badge, .segment, button, .btn-link")) {
      if (e.id === "secret-title") { add("title", "Token for"); continue; }
      if (e.matches(".prompt-count")) continue;
      if (e.id === "who-name") continue;
      add(e.tagName.toLowerCase() + (e.className ? "." + e.className.split(" ")[0] : ""), e.textContent);
    }
    for (const e of document.querySelectorAll("button[aria-label], nav[aria-label], [role=group][aria-label]")) {
      const label = e.getAttribute("aria-label");
      const i = label.lastIndexOf(" for ");
      add("aria-label", i >= 0 ? label.slice(0, i + 4) : label);
    }
    add("document title", document.title);
    return out;
  })()`);
  const bad = strings.filter(([, t]) => !sameAsTitleCase(t.replace(/…$/, "")));
  assert(bad.length === 0, "not Title Case: " + JSON.stringify(bad));
  assert(strings.length > 60, "too few strings checked: " + strings.length);
  assert(sameAsTitleCase(dialogTitle.replace(/ for .*\?$/, " for")) && sameAsTitleCase(dialogOk), "dialog: " + dialogTitle + " / " + dialogOk);
  // Descriptions are sentences, never Title Case.
  const descs = await evaluate(`[...document.querySelectorAll(".desc, .hint, .card p, .panel-heading p")].map(e => e.textContent.trim()).filter(t => t.length > 25)`);
  assert(descs.length > 5 && descs.every((t) => !(sameAsTitleCase(t) && t.split(" ").length > 4)), "a description is in Title Case");
});

await test("the desktop theme tokens and the panel's variables are the same, light and dark", async () => {
  const theme = JSON.parse(readFileSync(join(here, "../../../../apps/desktop/theme/theme.json"), "utf8")).cssVars;
  const css = readFileSync(join(here, "admin.css"), "utf8");
  const names = [...new Set([...css.matchAll(/^\s*--([a-z0-9-]+):/gm)].map((m) => m[1]))];
  const compare = async (scheme) => {
    const want = { ...theme.theme, ...theme[scheme] };
    const shared = names.filter((n) => n in want);
    assert(shared.length > 60, "too few shared variables: " + shared.length);
    const got = await evaluate(`(() => { const s = getComputedStyle(document.documentElement); const o = {};
      for (const n of ${JSON.stringify(shared)}) o[n] = s.getPropertyValue("--" + n).trim(); return o; })()`);
    const wrong = shared.filter((n) => got[n].toLowerCase() !== String(want[n]).toLowerCase())
      .map((n) => `${scheme} --${n}: ${got[n]} != ${want[n]}`);
    assert(wrong.length === 0, wrong.join("; "));
    // Colors the desktop theme defines for this scheme must all be present.
    for (const n of ["background", "foreground", "card", "muted", "muted-foreground", "border", "input", "ring", "primary",
      "secondary", "accent", "destructive", "tone-success", "tone-warning", "tone-danger", "link"]) {
      assert(shared.includes(n), "missing --" + n);
    }
  };
  try {
    for (const scheme of ["light", "dark"]) {
      // 1) the stored choice, 2) the system setting with no choice.
      await evaluate(`document.documentElement.setAttribute("data-theme", ${JSON.stringify(scheme)})`);
      await compare(scheme);
      await evaluate(`document.documentElement.removeAttribute("data-theme")`);
      await page("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
      await compare(scheme);
    }
  } finally {
    await page("Emulation.setEmulatedMedia", { features: [] });
    await evaluate(`document.documentElement.removeAttribute("data-theme")`);
  }
});

await test("the section navigation marks the current section, works by keyboard and by hash link", async () => {
  await page("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  try {
    await evaluate("location.hash = ''; window.scrollTo(0, 0)");
    await sleep(150);
    const current = () => evaluate(`[...document.querySelectorAll(".panel-nav a[aria-current]")].map(a => a.dataset.section).join()`);
    // (A jump locks the mark for a moment so a smooth scroll can't flicker it.)
    await waitFor(`document.querySelector('.panel-nav a[aria-current]')?.dataset.section === 'users'`, 3000);
    // Keyboard: focus a link, activate it with Enter.
    await evaluate(`document.querySelector('.panel-nav a[data-section="page-limits"]').focus()`);
    await press("Enter", "Enter", 13, { text: "\r" });
    await waitFor("location.hash === '#page-limits'");
    assert(await current() === "page-limits", "not marked after Enter: " + await current());
    assert(await evaluate("document.activeElement.id") === "page-limits", "focus didn't move to the section");
    await tab();
    assert(await evaluate("!!document.activeElement.closest('#page-limits')"), "Tab left the section: " + await evaluate("document.activeElement.id || document.activeElement.tagName"));
    // Hash link in the address bar.
    await evaluate("location.hash = '#agent-prompts'");
    await waitFor("document.activeElement.id === 'agent-prompts'");
    assert(await current() === "agent-prompts", "hash link not marked: " + await current());
    // Scrolling updates the mark.
    await evaluate("document.getElementById('page-limits').scrollIntoView(); null");
    await sleep(1100);
    await evaluate("window.scrollBy(0, 1)");
    await waitFor(`document.querySelector('.panel-nav a[aria-current]').dataset.section === 'page-limits'`);
    await evaluate("window.scrollTo(0, 0)");
    await waitFor(`document.querySelector('.panel-nav a[aria-current]').dataset.section === 'users'`);
    // The nav stays visible on desktop: it sticks while the page scrolls.
    await evaluate("document.getElementById('agent-prompts').scrollIntoView(); null");
    await sleep(300);
    const r = await evaluate(`(() => { const n = document.querySelector(".panel-nav").getBoundingClientRect(); return [n.top, n.bottom, innerHeight]; })()`);
    assert(r[0] >= 0 && r[1] <= r[2], "desktop nav scrolled out of view: " + r);
  } finally {
    await evaluate("location.hash = ''; window.scrollTo(0, 0)");
    await page("Emulation.clearDeviceMetricsOverride");
  }
});

await test("on a phone the section navigation is sticky, scrolls sideways and marks the section", async () => {
  await page("Emulation.setDeviceMetricsOverride", { width: 390, height: 800, deviceScaleFactor: 1, mobile: true });
  try {
    await evaluate("window.scrollTo(0, 0)");
    await click('.panel-nav a[data-section="agent-prompts"]');
    await sleep(900);
    const r = await evaluate(`(() => { const n = document.querySelector(".panel-nav"); const s = getComputedStyle(n);
      const sec = document.getElementById("agent-prompts").getBoundingClientRect();
      return { top: n.getBoundingClientRect().top, bottom: n.getBoundingClientRect().bottom, position: s.position, overflowX: s.overflowX,
        sectionTop: sec.top, current: document.querySelector(".panel-nav a[aria-current]")?.dataset.section }; })()`);
    assert(r.position === "sticky" && Math.abs(r.top) < 1, "phone nav not pinned to the top: " + JSON.stringify(r));
    assert(r.overflowX === "auto", "phone nav can't scroll sideways: " + r.overflowX);
    assert(r.current === "agent-prompts", "phone nav didn't mark the section: " + r.current);
    assert(r.sectionTop >= r.bottom - 1, "the section heading is hidden under the sticky nav: " + JSON.stringify(r));
    // Narrower than the links: it scrolls instead of overflowing the page.
    await page("Emulation.setDeviceMetricsOverride", { width: 320, height: 800, deviceScaleFactor: 1, mobile: true });
    assert(await evaluate("document.documentElement.scrollWidth <= window.innerWidth"), "page overflows at 320px");
  } finally {
    await evaluate("location.hash = ''; window.scrollTo(0, 0)");
    await page("Emulation.clearDeviceMetricsOverride");
  }
});

await test("opening a section link signs in straight to that section", async () => {
  await click("#sign-out");
  await goto(base + "/admin#agent-prompts");
  assert((await evaluate("location.hash")) === "#agent-prompts", "section link scrubbed from the address");
  await signIn(ADMIN);
  await waitFor(vis("panel") + " && " + vis("prompts-form"));
  await sleep(300);
  assert(await evaluate(`document.querySelector(".panel-nav a[aria-current]").dataset.section`) === "agent-prompts", "section not marked");
  assert(await evaluate("document.getElementById('agent-prompts').getBoundingClientRect().top < 300"), "section not scrolled to");
  await evaluate("location.hash = ''; window.scrollTo(0, 0)");
  await waitFor("document.querySelectorAll('#users-body tr').length === 3");
});

await test("user search filters by name or id, says how many match and has a clear empty state", async () => {
  const rows = () => evaluate("[...document.querySelectorAll('#users-body td.name')].map(t => t.textContent)");
  assert(await evaluate("document.querySelector('label[for=user-search]').textContent") === "Search Users", "no search label");
  assert((await text("users-summary")) === "3 users.", "summary: " + await text("users-summary"));
  assert(await evaluate("document.getElementById('users-summary').getAttribute('role')") === "status", "results not a live region");
  await type("user-search", "ALI");
  assert(JSON.stringify(await rows()) === JSON.stringify(["Alice"]), "name search (any case): " + await rows());
  assert((await text("users-summary")).startsWith("1 of 3 users match"), "summary: " + await text("users-summary"));
  await type("user-search", "slash bob");
  assert((await rows()).length === 1 && (await rows())[0].startsWith("<img"), "id search");
  assert(await evaluate("document.querySelectorAll('#users-body img').length") === 0, "markup injected");
  await type("user-search", "no-such-person");
  assert((await rows()).length === 0 && !(await evaluate("document.getElementById('users-table').hidden === false")), "table not hidden");
  assert(await evaluate(vis("users-empty")) && (await text("users-empty-title")) === "No Matching Users", "no empty state");
  assert((await text("users-empty-text")).includes("no-such-person"), "empty state doesn't name the search");
  assert(await evaluate(vis("users-clear-search")), "no Clear Search button");
  assert((await text("users-summary")).startsWith("0 of 3 users match"), "summary: " + await text("users-summary"));
  await click("#users-clear-search");
  assert((await rows()).length === 3 && !(await evaluate(vis("users-empty"))), "clear did not restore the list");
  assert(await evaluate("document.activeElement.id") === "user-search", "focus lost on clear");
  assert(await evaluate(value("user-search")) === "", "search not cleared");
  // The token column states each status in words.
  assert(await evaluate(`[...document.querySelectorAll("#users-body .badge")].every(b => ["Active", "No Token"].includes(b.textContent))`), "status not in words");
  assert(await evaluate("document.querySelector('#users-table th:nth-child(3)').textContent") === "Token Status", "status column header");
});

await test("the confirm dialog traps focus, returns it to the opener and rebuilt rows keep focus", async () => {
  const rotate = '#users-body button[aria-label^="Rotate Token for Carol"]';
  mock.log.length = 0;
  await evaluate(`document.querySelector(${JSON.stringify(rotate)}).focus()`);
  await press("Enter", "Enter", 13, { text: "\r" });
  await waitFor("document.getElementById('confirm').open");
  assert(await evaluate("document.activeElement.id") === "confirm-cancel", "dialog didn't take focus");
  for (let i = 0; i < 5; i++) {
    await tab();
    assert(await evaluate("!!document.activeElement.closest('#confirm')"), "focus left the dialog on Tab " + (i + 1));
  }
  for (let i = 0; i < 3; i++) {
    await tab(true);
    assert(await evaluate("!!document.activeElement.closest('#confirm')"), "focus left the dialog on Shift+Tab " + (i + 1));
  }
  await press("Escape", "Escape", 27);
  await waitFor("!document.getElementById('confirm').open");
  assert(await evaluate(`document.activeElement === document.querySelector(${JSON.stringify(rotate)})`), "focus not returned to the opener");
  // Revoke: the row is rebuilt and its Revoke button disables; focus must land in the row.
  await evaluate(`document.querySelector('#users-body button[aria-label^="Revoke Token for Carol"]').focus()`);
  await press("Enter", "Enter", 13, { text: "\r" });
  await waitFor("document.getElementById('confirm').open");
  await click("#confirm-ok");
  await waitFor(`[...document.querySelectorAll('#users-body tr')].find(r => r.querySelector('td.name').textContent.startsWith('Carol')).querySelector('.badge').textContent === 'No Token'`);
  assert(apiCalls().every((r) => r.method !== "POST") && apiCalls().some((r) => r.method === "DELETE"), "a cancelled dialog's action ran: " + JSON.stringify(mock.log.map((r) => r.method + " " + r.url)));
  const where = await evaluate(`(() => { const a = document.activeElement; return [a.tagName, a.dataset.act, a.closest("tr")?.querySelector("td.name").textContent.slice(0, 5)]; })()`);
  assert(where[0] === "BUTTON" && where[1] === "issue" && where[2] === "Carol", "focus lost after revoking: " + where);
  assert(!(await evaluate("document.getElementById('confirm').open")), "dialog still open");
});

await test("headings, landmarks and live regions are in place", async () => {
  const r = await evaluate(`(() => ({
    banner: document.querySelectorAll("body > header").length,
    main: document.querySelectorAll("main").length,
    nav: [...document.querySelectorAll("nav")].map(n => n.getAttribute("aria-label")),
    unlabeledSections: [...document.querySelectorAll("section")].filter(s => !s.getAttribute("aria-labelledby")).length,
    dialog: document.getElementById("confirm").getAttribute("aria-labelledby"),
    alerts: [...document.querySelectorAll(".alert")].filter(a => a.getAttribute("role") !== "alert").length,
    live: ["announce", "users-summary", "page-limits-status", "prompts-status", "secret-status"].filter(id => !["status", "alert"].includes(document.getElementById(id).getAttribute("role"))),
    h1: [...document.querySelectorAll("h1")].filter(h => h.offsetParent).length,
    skip: document.querySelector(".skip").getAttribute("href"),
    groupLabel: document.getElementById("theme-group").getAttribute("aria-label"),
  }))()`);
  assert(r.banner === 1 && r.main === 1, "banner/main: " + JSON.stringify(r));
  assert(JSON.stringify(r.nav) === '["Admin Sections"]', "nav labels: " + r.nav);
  assert(r.unlabeledSections === 0 && r.dialog === "confirm-title" && r.alerts === 0 && r.live.length === 0, JSON.stringify(r));
  assert(r.h1 === 1 && r.skip === "#main" && r.groupLabel === "Color Theme", JSON.stringify(r));
});

await test("controls are at least 44px on a phone and nothing overflows sideways at 1440, 390 and 320", async () => {
  try {
    for (const width of [1440, 390, 320]) {
      await page("Emulation.setDeviceMetricsOverride", { width, height: 900, deviceScaleFactor: 1, mobile: width < 600 });
      await evaluate("window.scrollTo(0, 0)");
      assert(await evaluate("document.documentElement.scrollWidth <= window.innerWidth"), `overflow at ${width}px`);
      if (width < 600) {
        const small = await evaluate(`[...document.querySelectorAll("button, input, textarea, .panel-nav a, .btn-link")]
          .filter(e => e.getClientRects().length && !e.closest("[hidden]") && !e.classList.contains("visually-hidden") && e.id !== "secret-value")
          .map(e => [e.id || e.textContent.trim().slice(0, 24), Math.round(e.getBoundingClientRect().height)]).filter(([, h]) => h < 44)`);
        assert(small.length === 0, "under 44px at " + width + ": " + JSON.stringify(small));
      }
    }
  } finally {
    await page("Emulation.clearDeviceMetricsOverride");
  }
});

await test("reduced motion turns transitions and smooth scrolling off", async () => {
  try {
    await page("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
    assert(await evaluate(`getComputedStyle(document.getElementById("refresh")).transitionDuration`) === "0s", "button transitions kept");
    assert(await evaluate(`getComputedStyle(document.documentElement).scrollBehavior`) === "auto", "smooth scrolling kept");
    await page("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "no-preference" }] });
    assert(await evaluate(`getComputedStyle(document.documentElement).scrollBehavior`) === "smooth", "no smooth scrolling without the preference");
  } finally {
    await page("Emulation.setEmulatedMedia", { features: [] });
  }
});

await test("sign-out clears data and ignores late responses", async () => {
  mock.slowUsers = 400;
  mock.log.length = 0;
  await click("#refresh");
  await sleep(50);
  await click("#sign-out");
  assert(await evaluate(vis("signin")), "sign-in not shown");
  assert(!(await evaluate(vis("panel"))), "panel still shown");
  assert(!(await evaluate(vis("session-bar"))), "session bar still shown");
  await sleep(600);
  mock.slowUsers = 0;
  assert(await evaluate("document.querySelectorAll('#users-body tr').length") === 0, "stale rows after sign-out");
  assert(!(await evaluate(vis("panel"))), "late response re-opened panel");
  // A later sign-in for someone else must not see the previous list.
  mock.log.length = 0;
  await signIn(PLAIN);
  await waitFor(vis("denied"));
  assert(await evaluate("document.querySelectorAll('#users-body tr').length") === 0, "previous users visible");
});

await test("a 401 mid-session signs out with an explanation", async () => {
  await goto(base + "/admin");
  await signIn(ADMIN);
  await waitFor(vis("panel") + " && !document.getElementById('refresh').disabled");
  // Simulate revocation: from now on the server rejects the token.
  const origEmit = server.listeners("request")[0];
  server.removeAllListeners("request");
  server.on("request", (req, res) => {
    if (req.url.startsWith("/v1/")) { res.writeHead(401, { "content-type": "application/json" }); return res.end('{"error":"invalid token"}'); }
    origEmit(req, res);
  });
  await click("#refresh");
  await waitFor(vis("signin") + " && " + vis("signin-error"));
  assert((await text("signin-error")).includes("revoked"), "no explanation");
  assert(await evaluate("document.querySelectorAll('#users-body tr').length") === 0, "rows kept");
  server.removeAllListeners("request");
  server.on("request", origEmit);
});

await test("a forbidden Page limits request signs out; a late read cannot restore the form", async () => {
  await goto(base + "/admin");
  await signIn(ADMIN);
  await waitFor(vis("page-limits-form"));
  mock.failSettingsPatch = 403;
  await type("pages-per-space", "30");
  await submit("page-limits-form");
  await waitFor(vis("signin") + " && " + vis("signin-error"));
  assert((await text("signin-error")).includes("no longer an organization admin"), "no explanation");
  assert(!(await evaluate(vis("page-limits-form"))), "form survived auth loss");
  assert(await evaluate(value("pages-per-space")) === "", "settings left in DOM");
  mock.failSettingsPatch = 0;

  mock.slowSettingsGet = 400;
  await signIn(ADMIN);
  await waitFor("document.getElementById('page-limits-status').textContent === 'Loading limits and retention…'");
  await click("#sign-out");
  await sleep(500);
  mock.slowSettingsGet = 0;
  assert(!(await evaluate(vis("page-limits-form"))), "late response repopulated the form");
  assert(await evaluate(value("pages-per-space")) === "", "late response kept values");
});

await test("credentials in the URL are ignored and scrubbed", async () => {
  mock.log.length = 0;
  await goto(base + "/admin?token=" + tok());
  assert(!(await evaluate("location.href")).includes("token"), "query kept");
  assert((await text("signin-error")).includes("ignores credentials"), "no warning");
  assert(apiCalls().length === 0, "used the URL token");
});

await test("plain HTTP on a Tailscale name signs in without a warning", async () => {
  mock.log.length = 0;
  const ts = `http://metro.tail1234.ts.net:${port}`;
  await goto(ts + "/admin");
  assert(await evaluate(vis("signin")), "sign-in hidden");
  assert(!(await evaluate(vis("plain-http"))), "warning shown on Tailscale");
  assert(!(await evaluate(vis("unsafe"))), "refused on Tailscale");
  assert(!(await evaluate(vis("plain-http-note"))), "unencrypted note on Tailscale");
  await signIn(ADMIN);
  await waitFor(vis("panel"));
  assert(apiCalls().length > 0 && apiCalls().every((r) => r.authOk), "sign-in didn't reach the server");
  await click("#sign-out");
});

await test("plain HTTP on another host warns first; the token goes out only after Sign in anyway", async () => {
  mock.log.length = 0;
  const lan = `http://metro.lan:${port}`;
  await goto(lan + "/admin");
  await evaluate("localStorage.clear()");
  await goto(lan + "/admin");
  assert(await evaluate(vis("plain-http")), "warning not shown");
  assert(!(await evaluate(vis("signin"))), "token field shown before the warning was accepted");
  assert(!(await evaluate(vis("unsafe"))), "plain HTTP is refused outright");
  const reason = await text("plain-http-reason");
  assert(reason.includes(`metro.lan:${port}`) && reason.includes("could read the admin token"), "warning text: " + reason);
  assert((await text("plain-http-accept")) === "Sign in Anyway", "button label");
  assert(await evaluate("document.activeElement.id") === "plain-http-accept", "warning button not focused");
  // Even if someone un-hides the form, submission sends nothing before the warning is accepted.
  await evaluate("document.getElementById('signin').hidden = false");
  await signIn(ADMIN);
  await sleep(200);
  assert(apiCalls().length === 0, "credential sent before Sign in anyway");
  assert(await evaluate("document.getElementById('token').value") === "", "token left in field");
  assert(await evaluate(vis("plain-http")) && !(await evaluate(vis("signin"))), "warning not back");
  await shot("admin-plain-http.png", 900, 700);
  await page("Emulation.clearDeviceMetricsOverride");

  await click("#plain-http-accept");
  assert(await evaluate(vis("signin")) && !(await evaluate(vis("plain-http"))), "form not shown after accepting");
  assert(await evaluate(vis("plain-http-note")), "no unencrypted note");
  assert(await evaluate("document.activeElement.id") === "token", "token field not focused");
  await signIn(ADMIN);
  await waitFor(vis("panel"));
  assert(apiCalls().every((r) => r.authOk && !r.cookie), "bad request");
  // The choice, never the token, is remembered for this server.
  const stored = await evaluate("JSON.stringify(Object.entries(localStorage))");
  assert(stored === JSON.stringify([["metro.admin.plainHttpAccepted", "1"]]), "storage: " + stored.replace(/metro_[a-f0-9]{36}/g, "<redacted>"));
  await click("#sign-out");
  assert(await evaluate(vis("signin")) && !(await evaluate(vis("plain-http"))), "asked again after sign-out");

  await goto(lan + "/admin");
  assert(await evaluate(vis("signin")) && !(await evaluate(vis("plain-http"))), "asked again on reload");
  assert(await evaluate(vis("plain-http-note")), "no unencrypted note on reload");
  await evaluate("localStorage.clear()");
});

await test("Forget this choice withdraws the plain-HTTP choice; sign-out alone keeps it", async () => {
  mock.log.length = 0;
  const lan = `http://metro.lan:${port}`;
  await goto(lan + "/admin");
  await evaluate("localStorage.clear()");
  await goto(lan + "/admin");
  await click("#plain-http-accept");
  await signIn(ADMIN);
  await waitFor(vis("panel"));
  await click("#sign-out");
  // Signing out keeps the choice.
  assert(await evaluate(vis("signin")) && !(await evaluate(vis("plain-http"))), "sign-out dropped the choice");
  assert(await evaluate(vis("plain-http-note")), "no note after sign-out");
  assert((await text("plain-http-forget")) === "Forget This Choice", "forget label");
  await type("token", "typed-but-not-sent");
  await click("#plain-http-forget");
  assert(await evaluate("localStorage.getItem('metro.admin.plainHttpAccepted')") === null, "choice still stored");
  assert(await evaluate(vis("plain-http")) && !(await evaluate(vis("signin"))), "warning not shown again");
  assert(await evaluate("document.getElementById('token').value") === "", "token left in the field");
  await goto(lan + "/admin");
  assert(await evaluate(vis("plain-http")) && !(await evaluate(vis("signin"))), "warning not shown after reload");
  assert(!(await evaluate(vis("plain-http-note"))), "note shown without a choice");
  assert(apiCalls().filter((r) => r.url === "/v1/me").length === 1, "unexpected sign-in requests");
  await evaluate("localStorage.clear()");
});

await test("withdrawing the choice in another tab signs this one out; the stored choice is checked before every send", async () => {
  const lan = `http://metro.lan:${port}`;
  await goto(lan + "/admin");
  await evaluate("localStorage.clear()");
  await goto(lan + "/admin");
  await click("#plain-http-accept");
  await signIn(ADMIN);
  await waitFor(vis("panel") + " && " + vis("page-limits-form") +
    " && document.querySelectorAll('#users-body tr').length > 0");

  // Same tab: the choice disappears from storage (no event here); the next
  // send is refused before any request.
  mock.log.length = 0;
  await evaluate("localStorage.removeItem('metro.admin.plainHttpAccepted')");
  await click("#refresh");
  await type("pages-per-space", "31");
  await submit("page-limits-form");
  await waitFor(vis("users-error") + " && " + vis("page-limits-error"));
  assert((await text("page-limits-error")).includes("Confirm the unencrypted connection first"), "missing HTTP choice error");
  assert(apiCalls().length === 0, "a request went out without the stored choice");
  await evaluate("localStorage.setItem('metro.admin.plainHttpAccepted', '1')");

  // A second tab of the same server withdraws it.
  const { targetId: other } = await cdp("Target.createTarget", { url: "about:blank" });
  const { sessionId: otherSession } = await cdp("Target.attachToTarget", { targetId: other, flatten: true });
  const tab2 = (m, p) => cdp(m, p, otherSession);
  const eval2 = async (expr) => (await tab2("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true })).result.value;
  await tab2("Runtime.enable");
  await tab2("Page.enable");
  const navigation = await tab2("Page.navigate", { url: lan + "/admin" });
  assert(!navigation.errorText, "second tab navigation failed: " + navigation.errorText);
  const sharedChoice = `location.origin === ${JSON.stringify(lan)} && document.readyState === 'complete'
    && document.getElementById('signin')?.hidden === false
    && document.getElementById('plain-http-note')?.hidden === false`;
  for (const end = Date.now() + 5000; Date.now() < end; await sleep(50)) {
    if (await eval2(sharedChoice)) break;
  }
  assert(await eval2(sharedChoice), "second tab didn't share the choice: " + await eval2(
    `JSON.stringify({origin: location.origin, ready: document.readyState,
      warning: document.getElementById('plain-http')?.hidden === false,
      accepted: location.origin === ${JSON.stringify(lan)} && localStorage.getItem('metro.admin.plainHttpAccepted') === '1'})`
  ));
  mock.log.length = 0;
  await eval2("document.getElementById('plain-http-forget').click()");
  await waitFor(`document.getElementById('panel').hidden && ${vis("plain-http")} && document.getElementById('signin').hidden`);
  assert((await text("plain-http-status")).includes("withdrawn in another tab"), "no explanation: " + (await text("plain-http-status")));
  assert(await evaluate("document.querySelectorAll('#users-body tr').length") === 0, "data kept after sign-out");
  await sleep(300);
  assert(apiCalls().length === 0, "a request went out after the choice was withdrawn");
  await cdp("Target.closeTarget", { targetId: other });
  await evaluate("localStorage.clear()");
});

await test("hostClass matches the shared host vectors (crates/url-policy/testdata/host_vectors.json)", async () => {
  const src = readFileSync(join(here, "admin.js"), "utf8");
  const begin = src.indexOf("// host-class:begin"), end = src.indexOf("// host-class:end");
  assert(begin > 0 && end > begin, "host-class markers missing");
  const hostClass = new Function(src.slice(begin, end) + "\nreturn hostClass;")();
  const { hosts } = JSON.parse(readFileSync(join(here, "../../../url-policy/testdata/host_vectors.json"), "utf8"));
  assert(hosts.length > 40, "too few vectors");
  const wrong = hosts.filter((v) => hostClass(v.host) !== v.class).map((v) => `${JSON.stringify(v.host)}: ${hostClass(v.host)}`);
  assert(wrong.length === 0, "mismatches: " + wrong.join(", "));
});

await test("System / Light / Dark follows the system, is remembered in this browser and keeps no token", async () => {
  try {
    await goto(base + "/admin");
    await evaluate("localStorage.clear()");
    const bg = () => evaluate("getComputedStyle(document.body).backgroundColor");
    const pressed = () => evaluate(`[...document.querySelectorAll("#theme-group button[aria-pressed=true]")].map(b => b.dataset.themeMode).join()`);
    const dark = "rgb(15, 17, 21)", light = "rgb(251, 251, 252)";
    await page("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }] });
    assert(await pressed() === "system" && await bg() === dark, "System doesn't follow a dark system: " + await bg());
    await page("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "light" }] });
    assert(await bg() === light, "System doesn't follow a light system");
    // Dark chosen on a light system.
    await click('#theme-group button[data-theme-mode="dark"]');
    assert(await bg() === dark && await pressed() === "dark", "Dark didn't apply");
    assert(await evaluate("document.documentElement.getAttribute('data-theme')") === "dark", "data-theme");
    assert(await evaluate("localStorage.getItem('metro.admin.theme')") === "dark", "choice not remembered");
    // Remembered after a reload, and applied before the page is shown.
    await goto(base + "/admin");
    assert(await bg() === dark && await pressed() === "dark", "choice lost on reload");
    // Light chosen on a dark system.
    await page("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }] });
    await click('#theme-group button[data-theme-mode="light"]');
    assert(await bg() === light && await pressed() === "light", "Light didn't apply on a dark system");
    // System forgets the choice.
    await click('#theme-group button[data-theme-mode="system"]');
    assert(await evaluate("localStorage.getItem('metro.admin.theme')") === null, "System kept a stored choice");
    assert(await evaluate("document.documentElement.hasAttribute('data-theme')") === false, "data-theme kept");
    assert(await bg() === dark, "System didn't go back to the system setting");
    // The group is keyboard operable and the stored value is the only thing kept.
    await evaluate(`document.querySelector('#theme-group button[data-theme-mode="light"]').focus()`);
    await press(" ", "Space", 32, { text: " " });
    assert(await pressed() === "light", "Space didn't choose Light");
    const stored = await evaluate("JSON.stringify(Object.entries(localStorage))");
    assert(stored === JSON.stringify([["metro.admin.theme", "light"]]), "storage: " + stored);
    // Signed in, the choice still holds and no token is stored.
    mock.log.length = 0;
    await signIn(ADMIN);
    await waitFor(vis("panel"));
    assert(await bg() === light, "choice lost on sign-in");
    const after = await evaluate("JSON.stringify([Object.entries(localStorage), Object.entries(sessionStorage), document.cookie])");
    assert(!after.includes("metro_"), "a token reached browser storage");
    assert(after === JSON.stringify([[["metro.admin.theme", "light"]], [], ""]), "storage after sign-in: " + after);
    await click("#sign-out");
  } finally {
    await page("Emulation.setEmulatedMedia", { features: [] });
    await evaluate("localStorage.clear()");
  }
});

await test("loopback pages never show the plain-HTTP warning", async () => {
  await goto(base + "/admin");
  assert(await evaluate(vis("signin")), "sign-in hidden");
  assert(!(await evaluate(vis("plain-http"))) && !(await evaluate(vis("plain-http-note"))), "warning on loopback");
});

await test("a framed panel refuses sign-in", async () => {
  await page("Page.navigate", { url: base + "/frame.html" });
  // Poll rather than sleep: under load the frame and its script take longer.
  let refused = false;
  for (const end = Date.now() + 5000; !refused && Date.now() < end; await sleep(100)) {
    const { frameTree } = await page("Page.getFrameTree");
    const child = frameTree.childFrames?.[0]?.frame;
    if (!child) continue;
    const { executionContextId } = await page("Page.createIsolatedWorld", { frameId: child.id });
    const r = await page("Runtime.evaluate", { contextId: executionContextId, returnByValue: true,
      expression: "document.readyState === 'complete' && !!document.getElementById('unsafe') && " +
        "!document.getElementById('unsafe').hidden && document.getElementById('signin').hidden" });
    refused = r.result.value === true;
  }
  assert(refused, "framed page offers sign-in");
});

await test("the page never logs to the console and has no CSP violations", async () => {
  const logs = consoleMsgs.filter((m) => m.method === "Runtime.consoleAPICalled");
  const csp = consoleMsgs.filter((m) => m.method === "Log.entryAdded" && /Content Security Policy|Refused/.test(m.params.entry.text));
  const exc = consoleMsgs.filter((m) => m.method === "Runtime.exceptionThrown");
  const where = (m) => m.params.stackTrace?.callFrames?.[0]?.url || "unknown source";
  assert(logs.length === 0, logs.length + " console calls from " + [...new Set(logs.map(where))].join(", "));
  assert(csp.length === 0, "CSP: " + csp.map((m) => m.params.entry.text).join("; "));
  assert(exc.length === 0, "exceptions: " + exc.map((m) => m.params.exceptionDetails.text).join("; "));
});

await cleanup();
process.stdout.write(`\n${passed} passed, ${failures.length} failed\n`);
process.exitCode = failures.length ? 1 : 0;
