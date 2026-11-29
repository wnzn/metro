// The web app's sign-in token. The desktop app keeps tokens in memory only;
// a browser tab would lose it on every reload, so the web app keeps it:
//
// - by default in this tab's `sessionStorage` (gone when the tab closes);
// - in this browser's `localStorage` only when the person turns on
//   "Remember on this browser";
// - never both, and never in NSH's `Storage` (which is `localStorage` too,
//   shared with the app's preferences).
//
// Both are scoped by the browser to the page's origin, the one server the
// web app talks to. Signing out, or the server refusing the token, clears
// both. The token is never logged, put in a signal or sent anywhere but
// that server's `Authorization` header.

import { isWebApp } from "./platform";

const KEY = "metro.web.token";

type WebStorage = { getItem(k: string): string | null; setItem(k: string, v: string): void; removeItem(k: string): void };

function area(name: "sessionStorage" | "localStorage"): WebStorage | null {
  try {
    const s = (globalThis as unknown as Record<string, WebStorage | undefined>)[name];
    return s && typeof s.getItem === "function" ? s : null;
  } catch {
    return null; // storage disabled by the browser
  }
}

let fallback: { token: string; remember: boolean } | null = null;

/** Tests only: use this instead of the browser's storage. */
export function useMemoryWebStorageForTests(): { session: Map<string, string>; local: Map<string, string> } {
  const session = new Map<string, string>();
  const local = new Map<string, string>();
  const wrap = (m: Map<string, string>): WebStorage => ({
    getItem: (k) => m.get(k) ?? null,
    setItem: (k, v) => void m.set(k, v),
    removeItem: (k) => void m.delete(k),
  });
  testAreas = { session: wrap(session), local: wrap(local) };
  return { session, local };
}
let testAreas: { session: WebStorage; local: WebStorage } | null = null;
const tab = () => testAreas?.session ?? area("sessionStorage");
const browser = () => testAreas?.local ?? area("localStorage");

function read(s: WebStorage | null): string | null {
  try {
    const v = s?.getItem(KEY);
    return v && !/\s/.test(v) ? v : null;
  } catch {
    return null;
  }
}

/** The kept token, and whether it is remembered on this browser. */
export function readWebToken(): { token: string; remember: boolean } | null {
  if (!isWebApp()) return null;
  const local = read(browser());
  if (local) return { token: local, remember: true };
  const session = read(tab());
  if (session) return { token: session, remember: false };
  return fallback;
}

/** Keep `token` for this tab, or for this browser when `remember`. */
export function keepWebToken(token: string, remember: boolean): void {
  if (!isWebApp()) return;
  clearWebToken();
  const target = remember ? browser() : tab();
  try {
    if (!target) throw new Error("no storage");
    target.setItem(KEY, token);
  } catch {
    // Storage is off or full: keep it for this page only.
    fallback = { token, remember };
  }
}

/** Forget the token everywhere. */
export function clearWebToken(): void {
  fallback = null;
  for (const s of [tab(), browser()]) {
    try {
      s?.removeItem(KEY);
    } catch {
      /* storage is off */
    }
  }
}
