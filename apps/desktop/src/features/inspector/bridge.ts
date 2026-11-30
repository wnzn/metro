// The one transport between this app and a page in the agent's browser:
// Metro's fixed scripts go in with `injectJavaScript`, and each posts one
// JSON answer back with `window.nsh.postMessage`, which NSH reports to the
// web view's `onMessage`. It never uses `WebView.evaluate` (even where it's
// advertised), so it works the same on every platform that shows pages.
//
// - Only fixed scripts from browser.ts run (snapshot, click, type, console,
//   page); a job's arguments go in as JSON data, never as code.
// - Each call has a random one-shot id, bound to the web view instance it
//   was sent to. A message is accepted only for a pending id from that same
//   view; anything else (unknown, duplicate, late, from another view or of
//   the wrong shape) is ignored. The id only correlates: the page can read
//   or forge what it posts, so every answer is untrusted data.
// - Size is checked before parsing (MAX_REPLY_CHARS), in the page and here.
// - Every navigation report, Take over, view change, tab close and timeout
//   abandons the view's pending calls; a late answer is then ignored. The
//   caller never retries a click or type whose answer didn't arrive: it may
//   already have happened.
// - Before its first DOM call, each web view must answer a harmless
//   handshake (no page access beyond posting). bridgeSupport() does the same
//   in a dedicated off-screen about:blank web view (BridgeProbe.tsx), with
//   no network, so the app can say whether it supports agent actions before
//   any agent tab exists.

import { signal, untracked, WebView } from "nsh";

/**
 * Largest answer accepted, in UTF-16 code units (JavaScript string length,
 * never more than its UTF-8 bytes). The server takes at most 256 KiB of
 * normalized result; the raw snapshot (16,000 characters of text, 80 links
 * of up to 2,048, 220 short items, JSON escapes) and console (100 × 500
 * characters, escaped) stay below this, and NSH 0.6.1 and 0.7.2 on Linux
 * delivered 1 MiB intact.
 */
export const MAX_REPLY_CHARS = 512 * 1024;
/** How long a page has to answer one call. */
export const CALL_MS = 15_000;
/** How long a web view has to answer the handshake. */
export const HANDSHAKE_MS = 5_000;

/** What the bridge needs of a web view (NSH's WebViewRef; a fake in tests). */
export type BridgeView = { injectJavaScript(script: string): void };

export type BridgeError =
  /** No answer in time. For an action, it may still have happened. */
  | "timeout"
  /** A navigation, Take over, view change or close came first. */
  | "abandoned"
  /** The page isn't the expected top-level document and address. */
  | "scope"
  /** The answer would have been larger than MAX_REPLY_CHARS. */
  | "too_large"
  /** The script threw, or its value wasn't JSON. */
  | "script"
  /** The answer had our id but not the agreed shape. */
  | "invalid"
  /** This web view didn't answer the handshake. */
  | "no_bridge";
/**
 * `sent` on a failure: whether the fixed script itself went into the page
 * (not just the handshake). A failed action that was sent may have happened.
 */
export type BridgeReply = { ok: true; value: Record<string, unknown> } | { ok: false; error: BridgeError; sent?: boolean };

type Pending = { view: BridgeView; resolve: (r: BridgeReply) => void; timer: ReturnType<typeof setTimeout> };

const pending = new Map<string, Pending>();
/**
 * Each web view's document generation: it advances on every bridgeAbandon
 * (each navigation report, Take over, view change, close), even when the
 * address comes back to the same value.
 */
const generations = new WeakMap<object, number>();
const generationOf = (view: BridgeView) => generations.get(view) ?? 0;
/** The generation in which each web view last answered the handshake. */
const greeted = new WeakMap<object, number>();
const PAGE_ERRORS: readonly BridgeError[] = ["scope", "too_large", "script"];

const newId = () => Array.from(crypto.getRandomValues(new Uint8Array(16)), b => b.toString(16).padStart(2, "0")).join("");
const ID = /^[0-9a-f]{32}$/;
const plain = (v: unknown): v is Record<string, unknown> =>
  v !== null && typeof v === "object" && !Array.isArray(v) && Object.getPrototypeOf(v) === Object.prototype;

/**
 * The page side: posts exactly one envelope for `id`. The page's own
 * `window.nsh.postMessage` is read before the fixed script runs, so the
 * script's effects can't swap it for the answer (the page could have done so
 * earlier; the answer is untrusted either way).
 */
function wrap(id: string, body: string, scope: { origin: string; url: string } | null): string {
  const check = scope
    ? `if (window !== window.top || location.origin !== ${JSON.stringify(scope.origin)} || location.href !== ${JSON.stringify(scope.url)}) { post({ ok: false, error: "scope" }); return; }`
    : "";
  return `(function(){
var nsh = window.nsh, send = nsh && nsh.postMessage, id = ${JSON.stringify(id)};
if (typeof send !== "function") return;
var post = function(o) {
  var s;
  try { o.metro_bridge = 1; o.id = id; s = JSON.stringify(o); } catch (e) { s = null; }
  if (typeof s !== "string") s = JSON.stringify({ metro_bridge: 1, id: id, ok: false, error: "script" });
  else if (s.length > ${MAX_REPLY_CHARS}) s = JSON.stringify({ metro_bridge: 1, id: id, ok: false, error: "too_large" });
  send.call(nsh, s);
};
${check}
var value;
try { value = (${body}); } catch (e) { post({ ok: false, error: "script" }); return; }
post({ ok: true, value: value });
})();`;
}

function send(view: BridgeView, body: string, scope: { origin: string; url: string } | null, ms: number): Promise<BridgeReply> {
  const id = newId();
  return new Promise<BridgeReply>(resolve => {
    const timer = setTimeout(() => settle(id, { ok: false, error: "timeout" }), ms);
    pending.set(id, { view, resolve, timer });
    try {
      view.injectJavaScript(wrap(id, body, scope));
    } catch {
      settle(id, { ok: false, error: "no_bridge" });
    }
  });
}

function settle(id: string, reply: BridgeReply) {
  const p = pending.get(id);
  if (!p) return;
  pending.delete(id);
  clearTimeout(p.timer);
  p.resolve(reply);
}

const HELLO = `({ metro: "hello" })`;
const greetedBack = (r: BridgeReply) => r.ok && r.value.metro === "hello" && Object.keys(r.value).length === 1;

/**
 * Runs one of Metro's fixed scripts (`body`, an expression) in `view`'s
 * page, only if its top-level document is at exactly `url`, and resolves
 * with the plain object it evaluates to. The view's current document must
 * first answer the handshake (under the same guard). `live` is the caller's
 * check (the tab still has this view, in the foreground, not taken over);
 * the body goes in only if it still holds and the document generation is
 * the one the handshake answered from. Never retries.
 */
export async function bridgeCall(view: BridgeView, body: string, url: string, live: () => boolean = () => true): Promise<BridgeReply> {
  let origin: string;
  try { origin = new URL(url).origin; } catch { return { ok: false, error: "scope" }; }
  const scope = { origin, url };
  const generation = generationOf(view);
  if (!live()) return { ok: false, error: "abandoned" };
  if (greeted.get(view) !== generation) {
    const hello = await send(view, HELLO, scope, HANDSHAKE_MS);
    if (generationOf(view) !== generation || !live()) return { ok: false, error: "abandoned" };
    if (!hello.ok && hello.error === "scope") return hello;
    if (!greetedBack(hello)) return { ok: false, error: "no_bridge" };
    greeted.set(view, generation);
  }
  if (generationOf(view) !== generation || !live()) return { ok: false, error: "abandoned" };
  const reply = await send(view, body, scope, CALL_MS);
  return reply.ok ? reply : { ...reply, sent: true };
}

/** A message `view`'s page posted (`onMessage`). Untrusted: most are ignored. */
export function bridgeMessage(view: BridgeView, data: unknown) {
  if (typeof data !== "string" || data.length > MAX_REPLY_CHARS || !data.startsWith("{")) return;
  let m: unknown;
  try { m = JSON.parse(data); } catch { return; }
  if (!plain(m) || m.metro_bridge !== 1 || typeof m.id !== "string" || !ID.test(m.id)) return;
  const p = pending.get(m.id);
  if (!p || p.view !== view) return;
  const keys = Object.keys(m).sort().join(",");
  if (m.ok === true && keys === "id,metro_bridge,ok,value" && plain(m.value)) {
    settle(m.id, { ok: true, value: m.value });
  } else if (m.ok === false && keys === "error,id,metro_bridge,ok" && PAGE_ERRORS.includes(m.error as BridgeError)) {
    settle(m.id, { ok: false, error: m.error as BridgeError });
  } else {
    settle(m.id, { ok: false, error: "invalid" });
  }
}

/**
 * Abandons `view`'s pending calls and starts a new document generation:
 * on every navigation report (the same address included), Take over, a
 * view change, tab close and sign-out.
 */
export function bridgeAbandon(view: BridgeView | null | undefined) {
  if (!view) return;
  // A new document needs its own handshake.
  generations.set(view, generationOf(view) + 1);
  for (const [id, p] of [...pending]) if (p.view === view) settle(id, { ok: false, error: "abandoned" });
}

/** Pending calls (tests). */
export const bridgePending = () => pending.size;

// ---------------------------------------------------------------- the device check

/**
 * The off-screen probe: BridgeProbe.tsx shows a real about:blank web view
 * while `probing` is true, and reports its ref, its load and its messages.
 */
export const probing = signal(false);
let probeView: BridgeView | null = null;
let probeLoaded: (() => void) | null = null;
let probeRun: Promise<boolean> | null = null;
let probeResult = false;

export function probeAttached(view: BridgeView | null) {
  if (probeView && probeView !== view) bridgeAbandon(probeView);
  probeView = view;
}
export function probeLoad() { probeLoaded?.(); }
export function probeMessage(data: unknown) { if (probeView) bridgeMessage(probeView, data); }

/** The whole device check, from mounting the probe. */
export const PROBE_MS = 8_000;
const PROBE_LOAD_MS = 1_500;
const delay = (ms: number) => new Promise<void>(r => setTimeout(r, ms));

/**
 * Whether this app's web view can run agent actions: it shows pages and a
 * real web view, made just for this, answered the handshake. Instance
 * independent (no agent tab needed) and without network. A pass is kept
 * for the app's run; a failure is checked again on the next call.
 */
export function bridgeSupport(available: () => Promise<boolean> = () => WebView.available()): Promise<boolean> {
  if (probeResult) return Promise.resolve(true);
  probeRun ??= (async () => {
    try {
      if (await available() !== true) return false;
      const deadline = Date.now() + PROBE_MS;
      const loaded = new Promise<void>(r => { probeLoaded = r; });
      probing.set(true);
      // about:blank may not report a load everywhere: try anyway after a moment.
      await Promise.race([loaded, delay(PROBE_LOAD_MS)]);
      // The handshake touches nothing in the page, so trying again is harmless.
      while (Date.now() < deadline) {
        const view = probeView;
        if (!view) { await delay(100); continue; }
        if (greetedBack(await send(view, HELLO, null, Math.min(1_000, Math.max(1, deadline - Date.now()))))) {
          return probeResult = true;
        }
        // A wrong or instant answer mustn't spin: pause before trying again.
        await delay(250);
      }
      return false;
    } catch {
      return false;
    } finally {
      probeLoaded = null;
      bridgeAbandon(probeView);
      probeView = null;
      if (untracked(probing)) probing.set(false);
      probeRun = null;
    }
  })();
  return probeRun;
}

/** Forgets the device check (tests). */
export function resetBridgeSupport() { probeResult = false; }
