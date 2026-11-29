// Where this app runs: the desktop app (NSH's native host, usually started by
// the packaged launcher) or the web app (the same code, packaged with
// `nsh package --target web` and served by a Metro server at `/`).
//
// The web app talks only to the server that served it (same origin, so the
// browser needs no CORS), never to a launcher bridge, local files or another
// server. Features that need this computer (the desktop bridge, the built-in
// runner, local tools, Use locally, updates, files on disk) are hidden there,
// or say `DESKTOP_ONLY` where hiding them would leave a gap. Feature code asks
// `isWebApp()` or one of the capabilities below; nothing else checks
// `platform.os`.

import { platform, UrlScheme } from "nsh";
import proc from "process";
import { classifyHost } from "./api/serverUrl";

/** What a feature says on the web app when it needs the desktop app. */
export const DESKTOP_ONLY = "Available in the desktop app";

let forced: { origin: string } | null | undefined;

/** Tests only: run as the web app served from `origin` (null: as the desktop app; undefined: as detected). */
export function setWebAppForTests(origin: string | null | undefined): void {
  forced = origin === undefined ? undefined : origin === null ? null : { origin };
}

/** This is the web app, in a browser page. */
export function isWebApp(): boolean {
  if (forced !== undefined) return forced !== null;
  return platform.os === "web";
}

type PageGlobals = { origin?: unknown; parent?: { location?: { origin?: unknown } } };

const ORIGIN = /^https?:\/\/[^/?#\s]+$/;

/**
 * The page's origin (`https://metro.example.com`), the only server the web
 * app signs in to; null on the desktop app. NSH runs the app in a
 * same-origin frame of the page whose own address is `about:blank`, so it
 * is the origin that frame inherits, else the page's address
 * (`UrlScheme.url()`). Headless `nsh test` runs have neither: their
 * `modules` stub gives `METRO_TEST_WEB_ORIGIN` (a browser's `process.env`
 * is always empty, and nsh.json never lists the name).
 */
export function webOrigin(): string | null {
  if (forced !== undefined) return forced?.origin ?? null;
  if (!isWebApp()) return null;
  const g = globalThis as unknown as PageGlobals;
  const reads = [
    () => g.origin,
    () => g.parent?.location?.origin,
    () => { const url = UrlScheme.url(); return url ? new URL(url).origin : null; },
    () => (proc.env as Record<string, string | undefined> | undefined)?.METRO_TEST_WEB_ORIGIN,
  ];
  for (const read of reads) {
    try {
      const value = read();
      if (typeof value === "string" && ORIGIN.test(value)) return value;
    } catch {
      /* not readable here: try the next */
    }
  }
  return null;
}

/**
 * The web app is on plain HTTP to a host that is neither loopback nor
 * Tailscale (the hosts the desktop app also uses without asking): the
 * browser already chose the address, so the page only says so.
 */
export function webNotSecure(origin: string | null = webOrigin()): boolean {
  if (!origin?.startsWith("http://")) return false;
  try {
    return classifyHost(new URL(origin).hostname) === "other";
  } catch {
    return true;
  }
}

/** Features that need this computer. All false on the web app. */
export const desktopOnly = {
  /** The packaged launcher's bridge: device connections, web search devices, local pairing. */
  bridge: () => !isWebApp(),
  /** Use locally: the bundled local server. */
  localWorkspace: () => !isWebApp(),
  /** The built-in runner and local tools. */
  builtInRunner: () => !isWebApp(),
  /** Checking for and installing desktop updates. */
  updates: () => !isWebApp(),
  /** Saving files to this computer's disk. */
  localFiles: () => !isWebApp(),
  /** Choosing among several servers. */
  serverChoice: () => !isWebApp(),
} as const;
