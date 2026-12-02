// Which pages the Web tab's browser stays on. One rule for every tab:
// https anywhere, or plain http on a private address (a dev server on this
// computer or the network); any other scheme is stopped. The agent's tab
// also stops navigation outside the exact origins approved for the run.
//
// "Private" is decided from the address alone, as Metro's server does
// (crates/model-protocol/src/web_privacy.rs): loopback, private, link-local,
// CGNAT and reserved IP ranges, and names that only resolve locally. DNS is
// never looked up, so a public name that resolves to a private address is
// not recognized.

function privateV4(o: number[]): boolean {
  const [a, b, c] = o as [number, number, number, number];
  return a === 0 || a === 10 || a === 127 || a >= 224
    || (a === 100 && b >= 64 && b <= 127)
    || (a === 169 && b === 254)
    || (a === 172 && b >= 16 && b <= 31)
    || (a === 192 && b === 168)
    || (a === 192 && b === 0 && (c === 0 || c === 2))
    || (a === 198 && (b === 18 || b === 19))
    || (a === 198 && b === 51 && c === 100)
    || (a === 203 && b === 0 && c === 113);
}

function v4(host: string): number[] | null {
  const m = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(host);
  if (!m) return null;
  const o = m.slice(1).map(Number);
  return o.every(n => n <= 255) ? o : null;
}

/**
 * An IPv6 literal (without brackets) as eight 16-bit groups, or null. URL
 * parsing already serializes literals in hex (`::ffff:a00:1`, never dotted).
 */
function v6(host: string): number[] | null {
  if (!host.includes(":")) return null;
  const parse = (s: string) => s === "" ? [] : s.split(":").map(g => /^[0-9a-f]{1,4}$/i.test(g) ? parseInt(g, 16) : NaN);
  const halves = host.split("::");
  if (halves.length > 2) return null;
  const head = parse(halves[0]!);
  const back = halves.length === 2 ? parse(halves[1]!) : [];
  const missing = 8 - head.length - back.length;
  if (missing < 0 || (halves.length === 1 && missing !== 0)) return null;
  const out = [...head, ...Array<number>(halves.length === 2 ? missing : 0).fill(0), ...back];
  return out.length === 8 && out.every(n => Number.isInteger(n) && n >= 0 && n <= 0xffff) ? out : null;
}

function privateV6(s: number[]): boolean {
  const embedded = (hi: number, lo: number) => privateV4([hi >> 8, hi & 255, lo >> 8, lo & 255]);
  if (s.every(g => g === 0)) return true; // unspecified
  if (s.slice(0, 7).every(g => g === 0) && s[7] === 1) return true; // loopback
  if (s.slice(0, 5).every(g => g === 0) && (s[5] === 0xffff || s[5] === 0)) return embedded(s[6]!, s[7]!);
  if (s[0] === 0x64 && s[1] === 0xff9b) return true;
  if (s[0] === 0x2002 && embedded(s[1]!, s[2]!)) return true;
  const g = s[0]!;
  return (g & 0xff00) === 0xff00 || (g & 0xfe00) === 0xfc00 || (g & 0xffc0) === 0xfe80 || (g & 0xffc0) === 0xfec0
    || (g === 0x2001 && s[1] === 0x0db8);
}

const LOCAL_SUFFIXES = [".localhost", ".local", ".internal", ".lan", ".home.arpa", ".intranet", ".corp"];

/** Whether a URL's hostname (as `new URL(…).hostname` gives it) is private. */
export function privateHost(hostname: string): boolean {
  const host = hostname.toLowerCase().replace(/^\[|\]$/g, "").replace(/\.$/, "");
  if (!host) return true;
  const four = v4(host);
  if (four) return privateV4(four);
  const six = v6(host);
  if (six) return privateV6(six);
  if (host.includes(":")) return true; // a malformed literal: never treat it as public
  return !host.includes(".") || host === "localhost" || LOCAL_SUFFIXES.some(s => host.endsWith(s));
}

/**
 * A local or private destination for the agent: loopback, private and
 * link-local ranges, local names and `*.ts.net`. The person's Local and
 * Private Sites setting decides whether an agent may reach these without a
 * saved site; they otherwise follow the same policy as public sites.
 */
export function privateAgentHost(hostname: string): boolean {
  return privateHost(hostname) || hostname.toLowerCase().replace(/\.$/, "").endsWith(".ts.net");
}

export type PageCheck = { ok: true } | { ok: false; reason: "origin" | "scheme" };

/**
 * Whether a tab may stay on `url`. `guard` is null for a person's tab, and
 * the run's approvals for the agent's tab. The blank page a web view starts
 * on is always fine.
 */
export function checkPage(url: string, guard: readonly string[] | null): PageCheck {
  if (url === "" || url === "about:blank") return { ok: true };
  let u: URL;
  try { u = new URL(url); } catch { return { ok: false, reason: "scheme" }; }
  if (u.protocol !== "https:" && u.protocol !== "http:") return { ok: false, reason: "scheme" };
  if (u.username || u.password) return { ok: false, reason: "scheme" };
  // Plain http only on this computer or a network it can reach: loopback,
  // private ranges, local names and Tailscale (`*.ts.net`).
  if (u.protocol === "http:" && !privateAgentHost(u.hostname)) return { ok: false, reason: "scheme" };
  if (guard !== null && !guard.includes(u.origin)) return { ok: false, reason: "origin" };
  return { ok: true };
}

/** Preserve the legacy environment configuration's all-or-nothing limit. */
export const MAX_ENV_BROWSER_ORIGINS = 32;
const MAX_ORIGIN_BYTES = 2048;
const EXPLICIT_SCHEME = /^[a-z][a-z0-9+.-]*:\/\//i;

// Same input rules as the server's browser_open. Parse with the final
// scheme so a port like localhost:443 is not lost as HTTPS's default.
function urlFromInput(text: string): URL {
  if (EXPLICIT_SCHEME.test(text)) return new URL(text);
  const url = new URL(`https://${text}`);
  return privateHost(url.hostname) ? new URL(`http://${text}`) : url;
}

export type OriginCheck = { ok: true; origin: string } | { ok: false; error: string };

const ORIGIN_ERRORS = {
  empty: "Enter a site address, such as https://example.com.",
  length: "Use a site address of at most 2,048 bytes.",
  address: "That isn't a web address.",
  scheme: "Use https, or http only for a private address such as localhost or 192.168.x.x.",
  credentials: "Leave out the user name and password.",
  exact: "Enter only the site’s origin: no path, query or #fragment.",
} as const;

/**
 * The one rule for an agent-browser site, as an exact canonical origin
 * (`scheme://host[:port]`, the form `URL.origin` gives): https anywhere, or
 * http on a private address; no user name, password, path, query or
 * fragment. `text` must already be canonical (a trailing `/` is allowed);
 * anything else is refused, never rewritten. Used for the environment's
 * list, the device list and the origin of every approval.
 */
export function exactOrigin(text: unknown): OriginCheck {
  if (typeof text !== "string" || !text) return { ok: false, error: ORIGIN_ERRORS.empty };
  if (new TextEncoder().encode(text).length > MAX_ORIGIN_BYTES) return { ok: false, error: ORIGIN_ERRORS.length };
  let url: URL;
  try { url = new URL(text); } catch { return { ok: false, error: ORIGIN_ERRORS.address }; }
  if (url.username || url.password) return { ok: false, error: ORIGIN_ERRORS.credentials };
  if (!checkPage(url.href, null).ok) return { ok: false, error: ORIGIN_ERRORS.scheme };
  if (text !== url.origin && text !== `${url.origin}/`) return { ok: false, error: ORIGIN_ERRORS.exact };
  return { ok: true, origin: url.origin };
}

/**
 * What a person typed as a site, as an exact origin: like the address bar,
 * a missing scheme becomes `http://` for a private host and `https://`
 * otherwise, and letter case and default ports are normalized. A path,
 * query or fragment is refused rather than dropped, so the site is exactly
 * what they meant.
 */
export function siteFromInput(input: string): OriginCheck {
  const text = input.trim();
  if (!text) return { ok: false, error: ORIGIN_ERRORS.empty };
  if (new TextEncoder().encode(text).length > MAX_ORIGIN_BYTES) return { ok: false, error: ORIGIN_ERRORS.length };
  // A backslash reads as a path separator in http(s) addresses.
  if (/[\s\\]/.test(text)) return { ok: false, error: ORIGIN_ERRORS.address };
  // Only an authority and at most one trailing slash, checked on the raw
  // text: a URL parser would drop a path such as "/.." on its own.
  const rest = text.replace(EXPLICIT_SCHEME, "");
  const authority = rest.replace(/[/?#].*$/s, "");
  if (rest !== authority && rest !== `${authority}/`) return { ok: false, error: ORIGIN_ERRORS.exact };
  if (!authority) return { ok: false, error: ORIGIN_ERRORS.address };
  let url: URL;
  try { url = urlFromInput(text); } catch { return { ok: false, error: ORIGIN_ERRORS.address }; }
  if (!url.hostname) return { ok: false, error: ORIGIN_ERRORS.address };
  if (url.username || url.password) return { ok: false, error: ORIGIN_ERRORS.credentials };
  if (url.pathname !== "/" || url.search || url.hash) return { ok: false, error: ORIGIN_ERRORS.exact };
  return exactOrigin(url.origin);
}

/**
 * The exact origins `METRO_BROWSER_DEV_ORIGINS` (a JSON array) names. All
 * or nothing: one invalid entry, or more than MAX_ENV_BROWSER_ORIGINS, and the
 * environment adds none.
 */
export function developmentOrigins(value: string | undefined): ReadonlySet<string> {
  const origins = new Set<string>();
  if (!value) return origins;
  try {
    const values: unknown = JSON.parse(value);
    if (!Array.isArray(values) || values.length > MAX_ENV_BROWSER_ORIGINS) return origins;
    for (const text of values) {
      const check = exactOrigin(text);
      if (!check.ok) return new Set();
      origins.add(check.origin);
    }
  } catch { return new Set(); }
  return origins;
}

/**
 * What the address bar makes of what the person typed: the URL, with
 * `https://` added when there's no scheme (`http://` for a private host,
 * where dev servers usually are), or null when it isn't an address the
 * browser opens.
 */
export function addressFromInput(input: string): string | null {
  const text = input.trim();
  if (!text || /\s/.test(text)) return null;
  let url: URL;
  try {
    url = urlFromInput(text);
  } catch {
    return null;
  }
  if (!url.hostname) return null;
  return checkPage(url.href, null).ok ? url.href : null;
}
