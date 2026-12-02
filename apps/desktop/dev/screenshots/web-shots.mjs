// Screenshots of the web app and /admin: the real metro-server serving the
// packaged NSH web build (`nsh package App.tsx --target web`) at `/`, driven
// by headless Chromium over the DevTools protocol. No npm dependencies. Run
// it through capture-web.sh (the Playwright image's Chromium).
//
//   CHROME=… node web-shots.mjs --server-bin …/metro-server --web-dir …/Metro --shots DIR [--review DIR] [--token-file F]
//
// Writes web-app.png (1440 wide, light, the inspector open), web-app-phone.png
// (390 wide, dark: the room, the drawer and the inspector side by side) plus
// admin-overview.png and admin-prompts.png (/admin: the top of the page and the Agent Prompts card, dark) into --shots; with
// --review, every screen at 1440, 768 and 390 in both schemes too. The dev
// token is random per run (or read from --token-file), kept in a mode-600
// users file, typed only into password fields and never shown in a shot.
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
const shotDir = resolve(opt("--shots"));
const reviewDir = opt("--review") ? resolve(opt("--review")) : null;
const archiveOnly = process.env.ARCHIVE_ONLY === "1";
if (reviewDir) mkdirSync(reviewDir, { recursive: true });
const chromeBin = process.env.CHROME || "chromium";
for (const [what, path] of [["--server-bin", serverBin], ["--web-dir", join(webDir, "index.html")]]) {
  if (!existsSync(path)) throw new Error(`${what}: ${path} not found`);
}
if (shotDir) mkdirSync(shotDir, { recursive: true });

const work = mkdtempSync(join(process.env.METRO_TEST_TMP || tmpdir(), "metro-webapp-test-"));
// capture-web.sh passes its own token file, so it can scan the output for the token afterwards.
const TOKEN = opt("--token-file") ? readFileSync(resolve(opt("--token-file")), "utf8").trim()
  : "web-" + randomBytes(16).toString("hex");
if (!/^[A-Za-z0-9_-]{16,128}$/.test(TOKEN)) throw new Error("--token-file: not a 16-128 character token");
const redact = (s) => String(s).replaceAll(TOKEN, "<token>");
let server, chrome, ws;

// ------------------------------------------------------------------ server

async function startServer() {
  const users = join(work, "users.json");
  writeFileSync(users, JSON.stringify({ alice: TOKEN }), { mode: 0o600 });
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
      METRO_ORG_ADMINS: '["alice"]',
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
    "--disable-extensions", "--blink-settings=primaryPointerType=4,availablePointerTypes=4,primaryHoverType=2,availableHoverTypes=2", `--user-data-dir=${profile}`, "--remote-debugging-port=0", "about:blank",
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
    } else if (msg.method === "Page.javascriptDialogOpening") {
      console.error("dialog:", msg.params.type, String(msg.params.message).slice(0, 120));
      ws.send(JSON.stringify({ id: ++nextId, method: "Page.handleJavaScriptDialog", params: { accept: true }, sessionId: msg.sessionId }));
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
  const timer = setTimeout(() => { if (pending.has(id)) { pending.delete(id); reject(new Error("cdp timeout: " + method)); } }, 20_000);
  pending.set(id, { resolve: (v) => { clearTimeout(timer); ok(v); }, reject: (e) => { clearTimeout(timer); reject(e); } });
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
      if (!archiveOnly) await shot("timeout.png").catch(() => {});
      const body = await evaluate("document.body?.innerText ?? ''").catch(() => "");
      throw new Error(`timed out waiting for ${what}; page text: ${redact(body).slice(0, 600)}`);
    }
    await delay(100);
  }
}
const bodyHas = (text) => `document.body && document.body.innerText.includes(${JSON.stringify(text)})`;
/** A review shot (only with --review); returns the PNG as base64. */
async function shot(name) {
  const { data } = await page("Page.captureScreenshot", { format: "png" });
  if (reviewDir) writeFileSync(join(reviewDir, name), Buffer.from(data, "base64"));
  return data;
}
/** A docs shot, always written to --shots. */
async function docShot(file, data) {
  if (!data) ({ data } = await page("Page.captureScreenshot", { format: "png" }));
  writeFileSync(join(shotDir, file), Buffer.from(data, "base64"));
}
const phone = {};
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
  if (globalThis.TOUCH) {
    await page("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
    await delay(60);
    await page("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    return;
  }
  for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
    await page("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: type === "mouseMoved" ? 0 : 1 });
  }
}
const storage = () => evaluate(`JSON.stringify({ local: Object.entries(localStorage), session: Object.entries(sessionStorage) })`);



const key = async (k, code, vk) => {
  await page("Input.dispatchKeyEvent", { type: "keyDown", key: k, code, windowsVirtualKeyCode: vk });
  await page("Input.dispatchKeyEvent", { type: "keyUp", key: k, code, windowsVirtualKeyCode: vk });
};
/** A phone (touch, coarse pointer, no hover) below 600, else a mouse; set before the page loads (NSH decides its idiom at start). */
async function device(w, h) {
  const touch = w < 600;
  await page("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: touch });
  await page("Emulation.setTouchEmulationEnabled", touch ? { enabled: true, maxTouchPoints: 5 } : { enabled: false });
  globalThis.TOUCH = touch;
}
const scheme = (s) => page("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: s }] });
async function captureArchive(base) {
  for (const [s, w, h] of reviewDir
    ? [["light", 1440, 900], ["dark", 1440, 900], ["light", 390, 844], ["dark", 390, 844]]
    : [["light", 1440, 900]]) {
    await scheme(s);
    await device(w, h);
    await open(base + "/");
    await typeInto("Access token", TOKEN);
    await press("Sign in");
    await waitFor(`document.querySelector('[data-testid="toggle-navigation"]')`, "signed-in workspace");
    if (w < 720) await press({ suffix: "workspace navigation" });
    await press("Archive");
    await waitFor(
      ["Signage review", "Station survey", "Site visit notes"]
        .map((name) => `document.querySelector('[data-testid="archive-page"]')?.innerText.includes(${JSON.stringify(name)})`)
        .join(" && "),
      "archived Chat thread, Space and Page",
    );
    if (await evaluate("document.scrollingElement.scrollWidth > innerWidth + 1")) {
      throw new Error(`Archive overflows at ${w}px`);
    }
    await delay(350);
    const data = await shot(`archive-${s}-${w}.png`);
    if (s === "light" && w === 1440) await docShot("archive.png", data);
    console.log(`Archive loaded (${s}, ${w}×${h})`);
    await evaluate("sessionStorage.clear(); localStorage.clear(); true");
  }
}
const facts = async (tag) => console.error(tag, JSON.stringify(await evaluate(`(() => {
  const vis = (e) => { const r = e.getBoundingClientRect(); if (!(r.width > 0 && r.height > 0)) return false; for (let n = e; n; n = n.parentElement) { const c = getComputedStyle(n); if (c.visibility === "hidden" || +c.opacity === 0 || c.display === "none") return false; } return true; };
  const named = (n) => [...document.querySelectorAll('[aria-label]')].filter((e) => e.getAttribute('aria-label') === n && vis(e)).length;
  return {
    pointerFine: matchMedia("(pointer: fine) and (hover: hover)").matches,
    scrollX: document.scrollingElement.scrollWidth > innerWidth + 1,
    toolbarsVisible: named("Message actions"),
    inspectorToggle: [...document.querySelectorAll('[aria-label]')].some((e) => /inspector/i.test(e.getAttribute('aria-label')) && /^(Show|Hide) inspector/.test(e.getAttribute('aria-label')) && vis(e)),
  };
})()`)));
let base;
try {
  base = await startServer();
  const sp = await api(base, "POST", "/v1/spaces", { name: "Acme" });
  await api(base, "POST", `/v1/spaces/${sp.id}/rooms/lobby/messages`, { text: "Release notes are due Friday. Can someone check docs/notes.md?", invoke_agent: false });
  await api(base, "POST", `/v1/spaces/${sp.id}/rooms/lobby/messages`, { text: "I'll draft them this afternoon and post the link here.", invoke_agent: false });
  await api(base, "POST", `/v1/spaces/${sp.id}/rooms/lobby/messages`, { text: "Here is a longer note to check how a paragraph wraps on a narrow phone screen: the composer, the header and the inspector must all stay reachable without scrolling sideways.", invoke_agent: false });
  if (archiveOnly) {
    const thread = await api(base, "POST", "/v1/chat/threads", { title: "Signage review" });
    const space = await api(base, "POST", "/v1/spaces", { name: "Station survey" });
    const note = await api(base, "POST", "/v1/pages", {
      scope: "personal",
      source: `export default <Page title="Site visit notes"><Text>Check the signs by the lift.</Text></Page>`,
    });
    for (const [kind, id] of [["chat_thread", thread.id], ["space", space.id], ["page", note.id]]) {
      await api(base, "PUT", `/v1/archive/${kind}/${id}`);
    }
  }
  await startChrome();
  listen();
  const { targetId } = await cdp("Target.createTarget", { url: "about:blank" });
  ({ sessionId } = await cdp("Target.attachToTarget", { targetId, flatten: true }));
  await page("Runtime.enable"); await page("Page.enable");
  if (archiveOnly) await captureArchive(base);
  for (const s of archiveOnly ? [] : ["dark", "light"]) {
    await scheme(s);
    for (const [w, h] of [[1440, 900], [768, 1024], [390, 844]]) {
      await device(w, h);
      await open(base + "/");
      await waitFor(bodyHas("Access token") + " || " + bodyHas("Acme"), "load");
      await delay(1500);
      if (await evaluate(`!!document.querySelector('input[aria-label="Access token"]')`)) {
        await delay(400); await shot(`web-${s}-${w}-signin.png`);
        await typeInto("Access token", TOKEN); await press("Sign in");
      }
      await waitFor("document.querySelector('[aria-label=\"Show workspace navigation\"],[aria-label=\"Hide workspace navigation\"]')", "shell");
      await delay(800);
      if (w < 720) { await press({ suffix: "workspace navigation" }); await delay(700); phone[`${s}-drawer`] = await shot(`web-${s}-${w}-drawer.png`); }
      if (w >= 720 && w < 1024) await shot(`web-${s}-${w}-rail.png`);
      await press(w >= 720 && w < 1024 ? "Space Acme" : "Acme").catch((e) => console.error("acme", e.message));
      await delay(1500);
      phone[`${s}-${w}-room`] = await shot(`web-${s}-${w}-room.png`);
      await facts(`facts ${s} ${w}`);
      if (w < 600) {
        await press("Show message actions").catch((e) => console.error("more", e.message));
        await delay(500); await shot(`web-${s}-${w}-message-actions.png`);
        await key("Escape", "Escape", 27); await delay(300);
      }
      await press({ suffix: "inspector (Ctrl+Shift+B)" }).catch(() => press("Show inspector")).catch((e) => console.error("insp", e.message));
      await delay(900);
      const inspector = await shot(`web-${s}-${w}-inspector.png`);
      if (s === "light" && w === 1440) await docShot("web-app.png", inspector);
      phone[`${s}-${w}-inspector`] = inspector;
      if (w >= 720) {
        await delay(1200); await press("More tabs").catch((e) => console.error("more tabs", e.message));
        await delay(500); await shot(`web-${s}-${w}-inspector-more.png`);
        await key("Escape", "Escape", 27); await delay(300);
      }
      await key("Escape", "Escape", 27); await delay(400);
      if (w < 600) {
        await press({ suffix: "Return searches" }).catch((e) => console.error("search", e.message));
        await delay(600); await shot(`web-${s}-${w}-search.png`);
        await key("Escape", "Escape", 27); await delay(300);
      }
      // Sign out between widths so each starts at the sign-in page in this tab.
      await evaluate("sessionStorage.clear(); localStorage.clear(); true");
    }
    // /admin, signed in (the token field is gone before any shot is taken).
    await device(1440, 1100);
    await open(base + "/admin");
    await waitFor("document.querySelector('#token') && !document.querySelector('#signin').hidden", "admin sign-in");
    await evaluate("document.querySelector('#token').focus()");
    await page("Input.insertText", { text: TOKEN });
    await evaluate("document.querySelector('#signin-submit').click()");
    await waitFor("document.querySelector('#signin').hidden && !document.querySelector('#prompts-form').hidden", "admin prompts");
    await delay(600);
    const top = await shot(`admin-${s}-1440-top.png`);
    if (s === "dark") await docShot("admin-overview.png", top);
    // To the card through its link, like a click; the focus the jump gives the card is dropped, so no ring shows.
    await evaluate("document.querySelector('#prompt-room-show').click(); location.hash = '#agent-prompts'; document.activeElement?.blur(); true");
    await delay(600);
    const prompts = await shot(`admin-${s}-1440-prompts.png`);
    if (s === "dark") await docShot("admin-prompts.png", prompts);
  }
  // The phone shots side by side, drawn by the browser itself.
  const parts = ["dark-390-room", "dark-drawer", "dark-390-inspector"].map((k) => phone[k]);
  if (parts.every(Boolean)) {
    await page("Emulation.setDeviceMetricsOverride", { width: 3 * 390 + 4 * 8, height: 844, deviceScaleFactor: 1, mobile: false });
    await page("Page.navigate", { url: "about:blank" });
    await delay(300);
    await evaluate(`(() => { document.body.style.cssText = "margin:0;padding:0 8px;background:#0b0c0e;display:flex;gap:8px"; for (const d of ${JSON.stringify(parts)}) { const i = new Image(); i.src = "data:image/png;base64," + d; i.width = 390; i.height = 844; document.body.append(i); } return true; })()`);
    await waitFor("[...document.images].every((i) => i.complete)", "the phone images");
    await docShot("web-app-phone.png");
  } else if (!archiveOnly) problems.push("missing a phone shot: " + JSON.stringify(Object.keys(phone)));
  console.error("done; problems:", problems.length, problems.slice(0, 5).map(redact));
  if (problems.length) process.exitCode = 1;
} catch (e) { console.error("ERROR", redact(e.message)); process.exitCode = 1; }
finally {
  try { ws?.send(JSON.stringify({ id: ++nextId, method: "Browser.close" })); } catch {}
  await delay(300); chrome?.kill("SIGKILL"); server?.kill("SIGKILL");
  rmSync(work, { recursive: true, force: true });
}
