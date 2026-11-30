// The agent browser's development sites on this computer: exact origins the
// person added in Settings → Web search → Agent browser (saved with Storage
// on this device only, never sent to Metro or synced), plus the legacy
// `METRO_BROWSER_DEV_ORIGINS`, shown read-only. The app accepts browser jobs
// only while at least one site is listed; it tells the server just that
// (`configured` on each claim), never the list.
//
// Listing a site approves no run: every origin still asks once per run. The
// approval card may add an unlisted origin ("Always allow this site") with
// addBrowserSite, then approve.

import { computed, signal, Storage, untracked } from "nsh";
import proc from "process";
import { developmentOrigins, MAX_BROWSER_SITES, siteFromInput } from "./addresses";

export type BrowserSite = { origin: string; source: "device" | "environment" };

type SiteStorage = Pick<typeof Storage, "getItem" | "setItem">;

export const SITES_KEY = "metro.browser.sites.v1";
const FULL = `You can add at most ${MAX_BROWSER_SITES} sites. Remove one first.`;

/** Saved text as a list of exact origins: anything malformed is dropped, never repaired into something else. */
export function parseSavedSites(text: string | null): string[] {
  if (!text) return [];
  try {
    const v: unknown = JSON.parse(text);
    if (!Array.isArray(v)) return [];
    const out: string[] = [];
    for (const item of v) {
      if (typeof item !== "string") continue;
      const c = siteFromInput(item);
      if (c.ok && c.origin === item && !out.includes(item)) out.push(item);
      if (out.length >= MAX_BROWSER_SITES) break;
    }
    return out;
  } catch { return []; }
}

/** A site list over `storage`, with the environment's origins (read-only) from `env`. */
export function createBrowserSites(storage: SiteStorage, env: string | undefined) {
  const environment = [...developmentOrigins(env)];
  const device = signal<string[]>([]);
  const listeners = new Set<() => void>();
  const changed = () => { for (const l of [...listeners]) l(); };
  // Changes made before Storage answers, replayed on the saved list.
  let early: { add?: string; remove?: string }[] | null = [];
  let writes: Promise<unknown> = Promise.resolve();
  const persist = (list: string[]) => {
    const text = JSON.stringify(list);
    writes = writes.then(() => storage.setItem(SITES_KEY, text)).catch(() => {});
  };
  const ready: Promise<void> = storage.getItem(SITES_KEY).then(t => t, () => null).then(saved => {
    let list = parseSavedSites(saved);
    const ops = early ?? [];
    early = null;
    for (const op of ops) {
      if (op.add && !list.includes(op.add) && list.length < MAX_BROWSER_SITES) list = [...list, op.add];
      if (op.remove) list = list.filter(o => o !== op.remove);
    }
    device.set(list);
    changed();
    if (ops.length) persist(list);
  });

  const sites = computed<BrowserSite[]>(() => [
    ...environment.map(origin => ({ origin, source: "environment" as const })),
    ...device().filter(o => !environment.includes(o)).map(origin => ({ origin, source: "device" as const })),
  ]);

  /** Whether `origin` (exact) is listed, from either source. Reads untracked. */
  const has = (origin: string) => environment.includes(origin) || untracked(device).includes(origin);

  return {
    sites,
    /** Resolves once the saved list was read (or couldn't be). */
    ready,
    has,
    /** At least one site, so the app accepts browser jobs. Tracked. */
    configured: () => environment.length > 0 || device().length > 0,
    /** Device sites, out of MAX_BROWSER_SITES. Tracked. */
    deviceCount: () => device().length,
    /**
     * Add a site (an exact origin, or what a person typed, normalized to
     * one). Synchronous; saving follows. Null when it's listed afterwards,
     * already listed included; else the reason, for the person.
     */
    add(text: string): string | null {
      const c = siteFromInput(text);
      if (!c.ok) return c.error;
      if (has(c.origin)) return null;
      const list = untracked(device);
      if (list.length >= MAX_BROWSER_SITES) return FULL;
      const next = [...list, c.origin];
      device.set(next);
      changed();
      if (early) early.push({ add: c.origin });
      else persist(next);
      return null;
    },
    /** Remove a device site; environment sites stay (they're read-only). */
    remove(origin: string) {
      const list = untracked(device);
      if (!list.includes(origin)) return;
      const next = list.filter(o => o !== origin);
      device.set(next);
      changed();
      if (early) early.push({ remove: origin });
      else persist(next);
    },
    /** Calls `fn` after every change to the list; returns the unsubscribe. */
    watch(fn: () => void): () => void {
      listeners.add(fn);
      return () => { listeners.delete(fn); };
    },
    /** Waits for pending saves (tests). */
    flushed: () => writes,
  };
}

function environmentValue(): string | undefined {
  try { return proc.env.METRO_BROWSER_DEV_ORIGINS; } catch { return undefined; }
}

const store = createBrowserSites(Storage, environmentValue());

/** This device's development sites: the environment's first, then the person's. */
export const browserSites = store.sites;
export const browserSitesReady = store.ready;
export const browserSitesConfigured = store.configured;
export const browserDeviceSiteCount = store.deviceCount;
/** Whether an exact origin is listed on this device. */
export const isBrowserSite = store.has;
export const removeBrowserSite = store.remove;
export const watchBrowserSites = store.watch;

/**
 * Add `origin` to this device's list (for the approval card's "Always allow
 * this site"). Synchronous: null on success, also when already listed;
 * otherwise a reason to show. It approves nothing by itself.
 */
export function addBrowserSite(origin: string): string | null {
  return store.add(origin);
}
