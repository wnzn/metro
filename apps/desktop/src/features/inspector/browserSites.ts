// Optional exact origins on this computer only, plus the legacy read-only
// environment list. With Local and Private Sites off, listing a private
// origin makes it eligible to ask; with it on (the default) local sites need
// no listing. Listing a public origin changes neither readiness nor approval
// policy.

import { computed, signal, Storage, untracked } from "nsh";
import proc from "process";
import { developmentOrigins, siteFromInput } from "./addresses";

export type BrowserSite = { origin: string; source: "device" | "environment" };

type SiteStorage = Pick<typeof Storage, "getItem" | "setItem">;

export const SITES_KEY = "metro.browser.sites.v1";
// Bound the stored bytes, not the number of sites. Don't truncate a list
// read from disk, even if it exceeds the current write budget.
export const MAX_SAVED_SITE_BYTES = 64 * 1024 + 128;
const FULL = "The saved sites use all the available storage. Remove a site first.";

/** Saved text as a list of exact origins: anything malformed is dropped, never repaired into something else. */
export function parseSavedSites(text: string | null): string[] {
  if (!text) return [];
  try {
    const v: unknown = JSON.parse(text);
    if (!Array.isArray(v)) return [];
    const out = new Set<string>();
    for (const item of v) {
      if (typeof item !== "string") continue;
      const c = siteFromInput(item);
      if (c.ok && c.origin === item) out.add(item);
    }
    return [...out];
  } catch { return []; }
}

/** A site list over `storage`, with the environment's origins (read-only) from `env`. */
export function createBrowserSites(storage: SiteStorage, env: string | undefined) {
  const environment = [...developmentOrigins(env)];
  const device = signal<string[]>([]);
  let readable = false;
  const ready = storage.getItem(SITES_KEY).then(saved => {
    device.set(parseSavedSites(saved));
    readable = true;
  }, () => {});
  let writes = ready;

  const sites = computed<BrowserSite[]>(() => [
    ...environment.map(origin => ({ origin, source: "environment" as const })),
    ...device().filter(o => !environment.includes(o)).map(origin => ({ origin, source: "device" as const })),
  ]);

  /** Whether `origin` (exact) is listed, from either source. Reads untracked. */
  const has = (origin: string) => environment.includes(origin) || untracked(device).includes(origin);
  const change = (edit: (list: string[]) => string[], adding: boolean) => {
    const result = writes.then(async () => {
      if (!readable) return "Couldn’t load the saved sites.";
      const current = untracked(device);
      const next = edit(current);
      if (next === current) return null;
      const text = JSON.stringify(next);
      if (adding && new TextEncoder().encode(text).length > MAX_SAVED_SITE_BYTES) return FULL;
      try { await storage.setItem(SITES_KEY, text); } catch { return "Couldn’t save the site list."; }
      device.set(next);
      return null;
    });
    writes = result.then(() => {});
    return result;
  };

  return {
    sites,
    /** Resolves once the saved list was read (or couldn't be). */
    ready,
    has,
    deviceCount: () => device().length,
    /**
     * Add a site (an exact origin, or what a person typed, normalized to
     * one). Null when it's listed afterwards,
     * already listed included; else the reason, for the person.
     */
    async add(text: string): Promise<string | null> {
      const c = siteFromInput(text);
      if (!c.ok) return c.error;
      return change(list => has(c.origin) ? list : [...list, c.origin], true);
    },
    /** Remove a device site; environment sites stay (they're read-only). */
    remove(origin: string) {
      return change(list => list.includes(origin) ? list.filter(o => o !== origin) : list, false);
    },
  };
}

function environmentValue(): string | undefined {
  try { return proc.env.METRO_BROWSER_DEV_ORIGINS; } catch { return undefined; }
}

const store = createBrowserSites(Storage, environmentValue());

/** This device's saved sites: the environment's first, then the person's. */
export const browserSites = store.sites;
export const browserSitesReady = store.ready;
export const browserDeviceSiteCount = store.deviceCount;
/** Whether an exact origin is listed on this device. */
export const isBrowserSite = store.has;
export const removeBrowserSite = store.remove;

/**
 * Add `origin` to this device's list. Null on success, also when already listed;
 * otherwise a reason to show. It approves nothing by itself.
 */
export function addBrowserSite(origin: string): Promise<string | null> {
  return store.add(origin);
}
