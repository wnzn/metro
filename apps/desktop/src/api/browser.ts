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
};
/** What a claim says about this app; never its sites. */
export type BrowserCapability = { configured: boolean; supported: boolean; publicAlways?: boolean };
export type BrowserJob = { id: string; op: string; request: Record<string, unknown> };
export type BrowserClaim = BrowserJob | { finishedRuns: string[] };

const record = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);
const isMode = (v: unknown): v is BrowserMode => typeof v === "string" && (BROWSER_MODES as readonly string[]).includes(v);
const OPS = ["open", "snapshot", "click", "type", "console", "back", "forward", "approve"];

export function parseBrowserPrefs(v: unknown): BrowserPrefs | null {
  if (!record(v) || typeof v.personal_chat !== "boolean" || !isMode(v.mode)) return null;
  const spaces: Record<string, BrowserMode> = Object.create(null);
  for (const s of Array.isArray(v.spaces) ? v.spaces : []) {
    if (record(s) && typeof s.space_id === "string" && isMode(s.mode)) spaces[s.space_id] = s.mode;
  }
  return { personalChat: v.personal_chat, mode: v.mode, spaces, online: v.online === true,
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
    setBrowserPrefs: (change: { personalChat?: boolean; mode?: BrowserMode }) =>
      prefs(request("PUT", "/v1/browser/prefs", {
        ...(change.personalChat !== undefined ? { personal_chat: change.personalChat } : {}),
        ...(change.mode !== undefined ? { mode: change.mode } : {}),
      })),
    setBrowserSpaceMode: (spaceId: string, mode: BrowserMode | null) =>
      prefs(request("PUT", `/v1/browser/spaces/${encodeURIComponent(spaceId)}/policy`, { mode })),
    /** One long poll: a job, or null after about 20 s. */
    browserClaim: async (host: string, capability: BrowserCapability | null, signal?: AbortSignal,
      approvedRuns: string[] = []): Promise<BrowserClaim | null> => {
      const value = await request("POST", "/v1/browser/claim",
        capability ? { host, configured: capability.configured, supported: capability.supported,
          ...(capability.publicAlways ? { public_always: true, ...(approvedRuns.length ? { approved_runs: approvedRuns } : {}) } : {}) }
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
