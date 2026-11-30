// A fake page behind the agent browser's message bridge (bridge.ts): it
// takes injected scripts and posts answers back as NSH's `onMessage` would.
// Only the bridge's own wrapper is understood: its one-shot id, its
// top-frame/address guard and the fixed body inside.

/** What one injected script was: the handshake, or one of Metro's fixed bodies. */
export type Injected = { id: string; hello: boolean; scope: { origin: string; url: string } | null; body: string; script: string };

/** Reads the bridge's wrapper; null for anything else. */
export function parseInjected(script: string): Injected | null {
  const id = /id = "([0-9a-f]{32})"/.exec(script)?.[1];
  const body = /try \{ value = \(([\s\S]*)\); \} catch \(e\) \{ post\(\{ ok: false, error: "script" \}\); return; \}\npost/.exec(script)?.[1];
  if (!id || body === undefined) return null;
  const guard = /location\.origin !== ("(?:[^"\\]|\\.)*") \|\| location\.href !== ("(?:[^"\\]|\\.)*")\)/.exec(script);
  const scope = guard ? { origin: JSON.parse(guard[1]!) as string, url: JSON.parse(guard[2]!) as string } : null;
  return { id, hello: body === `({ metro: "hello" })`, scope, body, script };
}

export type FakeAnswer =
  /** A value the page's script evaluates to. */
  | { value: unknown }
  /** A raw message posted instead (any text). */
  | { raw: string }
  /** No answer at all (a lost or ignored message). */
  | { silent: true };

/**
 * A fake bridge page: `injectJavaScript` answers through `post` a moment
 * later, like `window.nsh.postMessage`. `answer` sees each fixed body (the
 * handshake is answered unless `noBridge`); a guard that doesn't match
 * `url()` answers `scope`, as the real wrapper does.
 */
export function fakeBridgePage(opts: {
  url: () => string;
  post: (data: string) => void;
  answer?: (body: string, url: string, call: Injected) => FakeAnswer | unknown | Promise<FakeAnswer | unknown>;
  noBridge?: boolean;
  delay?: number;
}) {
  const injected: Injected[] = [];
  const reply = (id: string, o: Record<string, unknown>) => JSON.stringify({ ...o, metro_bridge: 1, id });
  return {
    injected,
    injectJavaScript(script: string) {
      const call = parseInjected(script);
      if (!call) throw new Error("not a bridge script");
      injected.push(call);
      if (opts.noBridge) return;
      setTimeout(async () => {
        const here = opts.url();
        if (call.scope) {
          let origin = "";
          try { origin = new URL(here).origin; } catch { /* about:blank */ }
          if (origin !== call.scope.origin || here !== call.scope.url) { opts.post(reply(call.id, { ok: false, error: "scope" })); return; }
        }
        if (call.hello) { opts.post(reply(call.id, { ok: true, value: { metro: "hello" } })); return; }
        const a = opts.answer ? await opts.answer(call.body, here, call) : { url: here, title: `Title of ${here}` };
        if (a && typeof a === "object" && "silent" in a) return;
        if (a && typeof a === "object" && "raw" in a && typeof (a as { raw: unknown }).raw === "string") { opts.post((a as { raw: string }).raw); return; }
        const value = a && typeof a === "object" && "value" in a ? (a as { value: unknown }).value : a;
        opts.post(reply(call.id, { ok: true, value }));
      }, opts.delay ?? 0);
    },
  };
}
