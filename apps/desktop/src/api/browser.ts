// The agent browser (Metro 0.7.1, in the source): the person's own policy,
// and this desktop app's side of the relay that runs the `browser_*` tools.
//
// - `GET|PUT /v1/browser/prefs`: `{personal_chat, mode, spaces, online}`;
//   the personal Chat opt-in (off by default) and the default policy
//   (`off` / `approve` / `public_always`, default `approve`; legacy `allow` asks).
// - `PUT /v1/browser/spaces/{sid}/policy` `{mode}`: the person's own override
//   in a Space they're in; `null` inherits.
// - `POST /v1/browser/claim` `{host, configured, supported}` waits up to
//   20 s for a job. `configured` is true on new apps regardless of saved
//   sites; `supported` means the web view can run actions. `public_always`
//   advertises support for public-only automatic authorization.
//   `POST /v1/browser/jobs/{id}/result` answers it. Only the person's own
//   session claims and answers their jobs; the web app never claims.
// - 0.7.5: `local_sites` (default on) and `local_sites_spaces` in the prefs are
//   the person's **Local and Private Sites** setting and its per-Space
//   overrides (`PUT /v1/browser/spaces/{sid}/local-sites` `{local_sites}`;
//   `null` inherits). `localSites` in the claim says this app enforces it.
//   Two more ops: `tabs` (list open tabs) and `use_tab` (bind one to a run).

import type { RequestFn } from "./client";

export type BrowserMode = "off" | "approve" | "allow" | "public_always";
export const BROWSER_MODES: readonly BrowserMode[] = ["off", "approve", "allow", "public_always"];
export type BrowserPrefs = {
  personalChat: boolean;
  mode: BrowserMode;
  /** The person's own overrides, by Space id. */
  spaces: Record<string, BrowserMode>;
  /** This app (or another of theirs) is ready to run the browser now. */
  online: boolean;
  publicAlwaysSupported?: boolean;
  /** Local and Private Sites: the person's default (on unless they turned it off). */
  localSites: boolean;
  /** Their own per-Space overrides of it; a Space not listed inherits. */
  localSpaces: Record<string, boolean>;
  /** The server has the setting (older servers don't). */
  localSitesSupported?: boolean;
};
/** What a claim says about this app; never its sites. */
export type BrowserCapability = { configured: boolean; supported: boolean; publicAlways?: boolean; localSites?: boolean };

/** Whether Local and Private Sites applies to runs in `space` (null: personal Chat). */
export function localSitesFor(prefs: Pick<BrowserPrefs, "localSites" | "localSpaces">, space: string | null): boolean {
  return space !== null && prefs.localSpaces[space] !== undefined ? prefs.localSpaces[space]! : prefs.localSites;
}
export type BrowserJob = { id: string; op: string; request: Record<string, unknown> };
export type BrowserClaim = BrowserJob | { finishedRuns: string[] };

const record = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);
const isMode = (v: unknown): v is BrowserMode => typeof v === "string" && (BROWSER_MODES as readonly string[]).includes(v);
const OPS = ["open", "snapshot", "click", "type", "console", "back", "forward", "approve", "tabs", "use_tab"];

export function parseBrowserPrefs(v: unknown): BrowserPrefs | null {
  if (!record(v) || typeof v.personal_chat !== "boolean" || !isMode(v.mode)) return null;
  const spaces: Record<string, BrowserMode> = Object.create(null);
  for (const s of Array.isArray(v.spaces) ? v.spaces : []) {
    if (record(s) && typeof s.space_id === "string" && isMode(s.mode)) spaces[s.space_id] = s.mode;
  }
  const localSpaces: Record<string, boolean> = Object.create(null);
  for (const s of Array.isArray(v.local_sites_spaces) ? v.local_sites_spaces : []) {
    if (record(s) && typeof s.space_id === "string" && typeof s.local_sites === "boolean") localSpaces[s.space_id] = s.local_sites;
  }
  return { personalChat: v.personal_chat, mode: v.mode, spaces, online: v.online === true,
    // Servers before 0.7.5 have no setting: private sites need a saved site there.
    localSites: v.local_sites_supported === true && v.local_sites !== false, localSpaces,
    ...(v.local_sites_supported === true ? { localSitesSupported: true } : {}),
    ...(v.public_always_supported === true ? { publicAlwaysSupported: true } : {}) };
}

export function parseBrowserJob(v: unknown): BrowserJob | null {
  if (!record(v) || typeof v.id !== "string" || !/^bj_[0-9a-f]{32}$/.test(v.id) || typeof v.op !== "string" || !OPS.includes(v.op)) return null;
  return { id: v.id, op: v.op, request: record(v.request) ? v.request : {} };
}

export function browserApi(request: RequestFn) {
  const prefs = async (pending: Promise<unknown>) => {
    const p = parseBrowserPrefs(await pending);
    if (!p) throw new Error("The server's browser settings didn't make sense.");
    return p;
  };
  return {
    browserPrefs: () => prefs(request("GET", "/v1/browser/prefs")),
    setBrowserPrefs: (change: { personalChat?: boolean; mode?: BrowserMode; localSites?: boolean }) =>
      prefs(request("PUT", "/v1/browser/prefs", {
        ...(change.personalChat !== undefined ? { personal_chat: change.personalChat } : {}),
        ...(change.mode !== undefined ? { mode: change.mode } : {}),
        ...(change.localSites !== undefined ? { local_sites: change.localSites } : {}),
      })),
    /** The person's own Local and Private Sites override in a Space; null inherits. */
    setBrowserSpaceLocalSites: (spaceId: string, localSites: boolean | null) =>
      prefs(request("PUT", `/v1/browser/spaces/${encodeURIComponent(spaceId)}/local-sites`, { local_sites: localSites })),
    setBrowserSpaceMode: (spaceId: string, mode: BrowserMode | null) =>
      prefs(request("PUT", `/v1/browser/spaces/${encodeURIComponent(spaceId)}/policy`, { mode })),
    /** One long poll: a job, or null after about 20 s. */
    browserClaim: async (host: string, capability: BrowserCapability | null, signal?: AbortSignal,
      approvedRuns: string[] = []): Promise<BrowserClaim | null> => {
      const value = await request("POST", "/v1/browser/claim",
        capability ? { host, configured: capability.configured, supported: capability.supported,
          ...(capability.publicAlways ? { public_always: true, ...(approvedRuns.length ? { approved_runs: approvedRuns } : {}) } : {}),
          ...(capability.localSites && capability.publicAlways ? { local_sites: true } : {}) }
          : { host }, signal, 35_000);
      if (record(value) && Array.isArray(value.finished_runs)) {
        const finishedRuns = approvedRuns.filter(id => (value.finished_runs as unknown[]).includes(id));
        if (finishedRuns.length) return { finishedRuns };
      }
      return parseBrowserJob(value);
    },
    browserResult: (id: string, host: string, answer: { ok: true; response: Record<string, unknown> } | { ok: false; error: string }) =>
      request("POST", `/v1/browser/jobs/${encodeURIComponent(id)}/result`, { host, ...answer }),
  };
}
