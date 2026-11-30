// Browser smoke test for the web app: the real metro-server serving the
// packaged NSH web build (`nsh package App.tsx --target web`) at `/`, driven
// by a headless Chromium over the DevTools protocol. No npm dependencies.
//
//   CHROME=/usr/bin/chromium node tests/e2e/webapp.browser-test.mjs \
//     --server-bin target/debug/metro-server --web-dir apps/desktop/.nsh/out/Metro [--shots DIR]
//
// It signs in with a dev token (random per run, written to a mode-600 users
// file, never printed), sees the Space it created through the API, checks
// where the token is kept (this tab only, or this browser when asked) and
// that signing out clears it, and fails on any console error, such as a
// Content-Security-Policy violation.
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const args = process.argv.slice(2);
const opt = (name) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
};
const serverBin = resolve(opt("--server-bin") ?? "target/debug/metro-server");
const webDir = resolve(opt("--web-dir") ?? "apps/desktop/.nsh/out/Metro");
const shotDir = opt("--shots") ? resolve(opt("--shots")) : null;
const chromeBin = process.env.CHROME || "chromium";
for (const [what, path] of [["--server-bin", serverBin], ["--web-dir", join(webDir, "index.html")]]) {
  if (!existsSync(path)) throw new Error(`${what}: ${path} not found`);
}
if (shotDir) mkdirSync(shotDir, { recursive: true });

const work = mkdtempSync(join(process.env.METRO_TEST_TMP || tmpdir(), "metro-webapp-test-"));
const TOKEN = "jm-web-" + randomBytes(16).toString("hex");
const redact = (s) => String(s).replaceAll(TOKEN, "<token>");
let server, chrome, ws;

// ------------------------------------------------------------------ server

async function startServer() {
  const users = join(work, "users.json");
  writeFileSync(users, JSON.stringify({ jm: TOKEN }), { mode: 0o600 });
  chmodSync(users, 0o600);
  const ready = join(work, "ready.json");
  server = spawn(serverBin, [], {
    cwd: work,
    stdio: ["ignore", "ignore", "pipe"],
    env: {
      PATH: process.env.PATH ?? "",
      METRO_BIND: "127.0.0.1:0",
      METRO_DB: join(work, "metro.sqlite3"),
      METRO_DEV_USERS_FILE: users,
      METRO_ORG_ADMINS: '["jm"]',
      METRO_WEB_DIR: webDir,
      METRO_READY_FILE: ready,
      RUST_LOG: "warn",
    },
  });
  let log = "";
  server.stderr.on("data", (d) => { log += d; });
  for (let i = 0; i < 300; i++) {
    if (server.exitCode !== null) throw new Error("metro-server exited: " + redact(log.slice(-2000)));
    if (existsSync(ready)) {
      try { return "http://" + JSON.parse(readFileSync(ready, "utf8")).addr; } catch { /* half written */ }
    }
    await delay(100);
  }
  throw new Error("metro-server did not start");
}

async function api(base, method, path, body) {
  const r = await fetch(base + path, {
    method,
    headers: { authorization: `Bearer ${TOKEN}`, ...(body ? { "content-type": "application/json" } : {}) },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status}`);
  return r.status === 204 ? null : r.json();
}

// ------------------------------------------------------------------ chrome + CDP

async function startChrome() {
  const profile = join(work, "chrome");
  chrome = spawn(chromeBin, [
    "--headless=new", "--no-sandbox", "--disable-gpu", "--no-first-run", "--no-default-browser-check",
    "--disable-extensions", `--user-data-dir=${profile}`, "--remote-debugging-port=0", "about:blank",
  ], { stdio: "ignore" });
  for (let i = 0; i < 600; i++) {
    if (chrome.exitCode !== null) throw new Error("Chrome exited during startup");
    let contents = "";
    try { contents = readFileSync(join(profile, "DevToolsActivePort"), "utf8").trim(); } catch { /* not yet */ }
    const [port, path] = contents.split(/\r?\n/);
    if (/^\d{1,5}$/.test(port ?? "") && /^\/devtools\/browser\//.test(path ?? "")) {
      ws = new WebSocket(`ws://127.0.0.1:${port}${path}`);
      await once(ws, "open");
      return;
    }
    await delay(100);
  }
  throw new Error("Chrome DevTools did not start");
}

let nextId = 0;
const pending = new Map();
const problems = [];
function listen() {
  ws.onmessage = (ev) => {
    const msg = JSON.parse(ev.data);
    if (msg.id && pending.has(msg.id)) {
      const { resolve: ok, reject } = pending.get(msg.id);
      pending.delete(msg.id);
      msg.error ? reject(new Error(msg.error.message)) : ok(msg.result);
    } else if (msg.method === "Runtime.exceptionThrown") {
      problems.push("exception: " + (msg.params.exceptionDetails.exception?.description ?? msg.params.exceptionDetails.text));
    } else if (msg.method === "Runtime.consoleAPICalled" && ["error", "assert"].includes(msg.params.type)) {
      problems.push("console: " + msg.params.args.map((a) => a.value ?? a.description ?? "").join(" "));
    } else if (msg.method === "Log.entryAdded" && msg.params.entry.level === "error") {
      problems.push("log: " + msg.params.entry.text);
    }
  };
}
const cdp = (method, params = {}, sessionId) => new Promise((ok, reject) => {
  const id = ++nextId;
  pending.set(id, { resolve: ok, reject });
  ws.send(JSON.stringify({ id, method, params, sessionId }));
});

let sessionId;
const page = (m, p) => cdp(m, p, sessionId);
async function evaluate(expr) {
  const r = await page("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error("eval failed: " + (r.exceptionDetails.exception?.description || r.exceptionDetails.text));
  return r.result.value;
}
async function waitFor(expr, what, ms = 30_000) {
  const end = Date.now() + ms;
  for (;;) {
    if (await evaluate(`!!(${expr})`).catch(() => false)) return;
    if (Date.now() > end) {
      await shot("timeout.png");
      const body = await evaluate("document.body?.innerText ?? ''").catch(() => "");
      throw new Error(`timed out waiting for ${what}; page text: ${redact(body).slice(0, 600)}`);
    }
    await delay(100);
  }
}
const bodyHas = (text) => `document.body && document.body.innerText.includes(${JSON.stringify(text)})`;
async function shot(name) {
  if (!shotDir) return;
  const { data } = await page("Page.captureScreenshot", { format: "png" });
  writeFileSync(join(shotDir, name), Buffer.from(data, "base64"));
}
async function open(url) {
  await page("Page.navigate", { url });
  await waitFor("document.readyState === 'complete'", "the page to load");
}
/** Types into the input with this accessible label (NSH renders `<input aria-label>`). */
async function typeInto(label, value) {
  const sel = JSON.stringify(`input[aria-label="${label}"], textarea[aria-label="${label}"]`);
  await waitFor(`document.querySelector(${sel})`, `the ${label} field`);
  await evaluate(`document.querySelector(${sel}).focus()`);
  await page("Input.insertText", { text: value });
}
/**
 * Presses the control whose accessible name is `label` (or ends with
 * `{ suffix }`), with a real mouse click: NSH reads pointer events.
 */
async function press(label) {
  const match = typeof label === "string"
    ? `n === ${JSON.stringify(label)}`
    : `n.endsWith(${JSON.stringify(label.suffix)})`;
  const find = `[...document.querySelectorAll('[role=button],button,[role=switch],[role=checkbox],[role=menuitem],[role=tab],[role=link],a,[role=option]')].find((e) => { const n = (e.getAttribute('aria-label') || e.innerText || '').trim(); const r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0 && ${match}; })`;
  await waitFor(find, `the ${typeof label === "string" ? label : label.suffix} control`);
  // A menu or sheet may still be sliding in: wait until the control stays put.
  const where = () => evaluate(`(() => { const r = (${find}).getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  let { x, y } = await where();
  for (let i = 0; i < 30; i++) {
    await delay(100);
    const next = await where();
    if (next.x === x && next.y === y) break;
    ({ x, y } = next);
  }
  for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
    await page("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: type === "mouseMoved" ? 0 : 1 });
  }
}
const storage = () => evaluate(`JSON.stringify({ local: Object.entries(localStorage), session: Object.entries(sessionStorage) })`);
const byId = (id) => `document.querySelector(${JSON.stringify(`[data-testid="${id}"]`)})`;
async function key(key, windowsVirtualKeyCode) {
  for (const type of ["keyDown", "keyUp"]) {
    await page("Input.dispatchKeyEvent", { type, key, code: key, windowsVirtualKeyCode });
  }
}

// ------------------------------------------------------------------ tests

let passed = 0;
const failures = [];
async function test(name, fn) {
  try {
    await fn();
    passed++;
    process.stdout.write(`ok   ${name}\n`);
  } catch (e) {
    failures.push(name);
    process.stdout.write(`FAIL ${name}: ${redact(e.message)}\n`);
  }
}
function assert(cond, msg) { if (!cond) throw new Error(msg); }

let base;
try {
  base = await startServer();
  await api(base, "POST", "/v1/spaces", { name: "Web smoke Space" });
  const chatThread = await api(base, "POST", "/v1/chat/threads", { title: "Keyboard review" });
  await startChrome();
  listen();
  const { targetId } = await cdp("Target.createTarget", { url: "about:blank" });
  ({ sessionId } = await cdp("Target.attachToTarget", { targetId, flatten: true }));
  await page("Runtime.enable");
  await page("Log.enable");
  await page("Page.enable");
  await page("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });

  await test("the server answers / with the page under a strict policy", async () => {
    const r = await fetch(base + "/", { headers: { accept: "text/html" } });
    assert(r.status === 200, "status " + r.status);
    const csp = r.headers.get("content-security-policy") ?? "";
    assert(csp.includes("script-src 'self' 'wasm-unsafe-eval'") && !csp.includes("unsafe-inline"), csp);
    assert(r.headers.get("cache-control") === "no-store", "index.html is cached");
  });

  await test("the server serves the web app's third-party notices", async () => {
    const r = await fetch(base + "/licenses/NOTICES.txt");
    assert(r.status === 200, "status " + r.status);
    assert((r.headers.get("content-type") ?? "").startsWith("text/plain"), r.headers.get("content-type"));
    const body = await r.text();
    for (const name of ["NSH-LICENSE-APACHE.txt", "BRAND-MARKS.txt", "LUCIDE.txt", "VSCODE-ICONS.txt", "INTER-OFL.txt"]) {
      assert(body.includes(name), "missing " + name);
    }
    assert(body.includes("Copyright (c) 2023 LobeHub") && body.includes("ISC"), "notice text");
  });

  await test("the sign-in screen asks only for the token", async () => {
    await open(base + "/");
    await waitFor(bodyHas("Access token"), "the sign-in screen");
    const text = await evaluate("document.body.innerText");
    assert(!text.includes("Server URL"), "shows a server URL field");
    assert(!text.includes("Use locally"), "offers Use locally");
    assert(!text.includes("Not secure"), "a loopback origin isn't flagged as not secure");
    await shot("signin.png");
  });

  await test("signing in shows the person's Spaces; the token stays in this tab", async () => {
    await typeInto("Access token", TOKEN);
    await press("Sign in");
    await waitFor(bodyHas("Web smoke Space"), "the Space in the sidebar");
    const kept = await storage();
    assert(!JSON.parse(kept).local.some(([, v]) => v.includes(TOKEN)), "token in localStorage without Remember");
    assert(JSON.parse(kept).session.some(([, v]) => v.includes(TOKEN)), "token not in sessionStorage");
    await shot("signed-in.png");
  });

  await test("a reload in the same tab stays signed in", async () => {
    await open(base + "/");
    await waitFor(bodyHas("Web smoke Space"), "the Space after reload");
  });

  await test("no-pointer keyboard skips Chat thread hover actions and can use More", async () => {
    assert(await evaluate("matchMedia('(pointer: none)').matches"), "requires a no-pointer Chromium viewport");
    const id = chatThread.id;
    const row = byId(`chat-thread:${id}`);
    const more = byId(`chat-thread-menu:${id}`);
    await waitFor(row, "the Chat thread in the sidebar");
    await evaluate(`(${row}).focus()`);
    assert(await evaluate(`document.activeElement === (${row})`), "could not focus the thread row");
    await key("Tab", 9);
    await waitFor(`document.activeElement === (${more}) && (${more}).matches(':focus-visible')`,
      "the visible More button immediately after the row", 3000);
    assert(await evaluate(`(() => {
      const e = ${more}, r = e.getBoundingClientRect(), css = getComputedStyle(e);
      return r.width > 0 && r.height > 0 && css.visibility === "visible" && Number(css.opacity) > 0;
    })()`), "More is not visible");
    await key("Enter", 13);
    const archive = byId(`chat-thread-archive:${id}`);
    const del = byId(`chat-thread-delete:${id}`);
    await waitFor(`${archive} && ${del}`, "Archive and Delete in More", 3000);
    await key("End", 35);
    await waitFor(`document.activeElement === (${del})`, "keyboard focus on Delete", 3000);
    await key("Enter", 13);
    await waitFor(byId("delete-chat-thread-confirm"), "the Delete confirmation", 3000);
    await press("Cancel");
  });

  const signOut = async () => {
    await press({ suffix: "Account menu" });
    await press("Sign out");
  };

  await test("signing out clears the token", async () => {
    await signOut();
    await waitFor(bodyHas("Access token"), "the sign-in screen after sign-out");
    const kept = JSON.parse(await storage());
    assert(![...kept.local, ...kept.session].some(([, v]) => v.includes(TOKEN)), "token kept after sign-out");
  });

  await test("Remember on this browser keeps the token in localStorage", async () => {
    await typeInto("Access token", TOKEN);
    await press("Remember on this browser");
    await press("Sign in");
    await waitFor(bodyHas("Web smoke Space"), "the Space");
    const kept = JSON.parse(await storage());
    assert(kept.local.some(([, v]) => v.includes(TOKEN)), "token not remembered");
    await signOut();
    await waitFor(bodyHas("Access token"), "the sign-in screen");
    const after = JSON.parse(await storage());
    assert(![...after.local, ...after.session].some(([, v]) => v.includes(TOKEN)), "token kept after sign-out");
  });

  await test("a refused token shows an error and isn't kept", async () => {
    await typeInto("Access token", "not-a-real-token");
    await press("Sign in");
    await waitFor(bodyHas("refused") + " || " + bodyHas("rejected") + " || " + bodyHas("invalid"), "the refusal");
    const kept = JSON.parse(await storage());
    assert(![...kept.local, ...kept.session].some(([, v]) => v.includes("not-a-real-token")), "refused token kept");
  });

  if (args.includes("--tour") && shotDir) {
    // Screenshots of each settings page, for reviewing what the web app hides.
    await test("tour: settings pages", async () => {
      await typeInto("Access token", TOKEN);
      await press("Sign in");
      await waitFor(bodyHas("Web smoke Space"), "the Space");
      await press("Settings");
      for (const label of ["Profile", "Model connections", "Model choices", "Metro in Chat", "Runners", "Web search", "Appearance", "Monitoring", "About & updates", "About"]) {
        const there = await evaluate(bodyHas(label));
        if (!there) continue;
        await press(label).catch(async (e) => {
          const roles = await evaluate(`[...document.querySelectorAll('*')].filter((e) => e.childElementCount === 0 && e.textContent.trim() === ${JSON.stringify(label)}).map((e) => { let p = e; const chain = []; for (let i = 0; i < 4 && p; i++, p = p.parentElement) chain.push(p.tagName + ':' + (p.getAttribute('role') || '')); return chain.join('<'); }).join(' | ')`);
          process.stdout.write(`  (tour: ${label} not pressed: ${e.message.slice(0, 80)}; ${roles})\n`);
        });
        await delay(800);
        await shot(`tour-${label.replace(/[^A-Za-z]+/g, "-").toLowerCase()}.png`);
      }
      await page("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
      await page("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
      await delay(500);
      await press("Web smoke Space").catch(() => {});
      await delay(1500);
      await shot("tour-space.png");
      await press("More for Web smoke Space");
      await press("Space settings");
      await delay(1000);
      await shot("tour-space-settings.png");
      for (const tab of ["Runner", "Agents"]) {
        await press(tab).catch(() => {});
        await delay(1000);
        await shot(`tour-space-${tab.toLowerCase()}.png`);
      }
    });
  }

  await test("no console errors or policy violations", async () => {
    // The refused-token test's own 401 is expected.
    const unexpected = problems.filter((p) => !/status of 401 \(Unauthorized\)/.test(p));
    assert(unexpected.length === 0, unexpected.map(redact).join("\n"));
  });
} finally {
  try { ws?.send(JSON.stringify({ id: ++nextId, method: "Browser.close" })); } catch { /* closed */ }
  await delay(300);
  chrome?.kill("SIGKILL");
  server?.kill("SIGTERM");
  await delay(200);
  rmSync(work, { recursive: true, force: true, maxRetries: 3 });
}
process.stdout.write(`\n${passed} passed, ${failures.length} failed\n`);
process.exit(failures.length ? 1 : 0);
