// A typed client for the desktop bridge (contract v1): the loopback HTTP API
// of the packaged Metro launcher, which runs this computer's device
// connections. The UI never sees a device token: the bridge asks the Metro
// server for it (pair, rotate) and keeps it on this device. Vendor keys typed
// here go to the bridge only, and are bound there to their endpoint.
//
// Every request: the per-launch bearer, `redirect: "error"`, a deadline, and
// JSON. Errors carry the bridge's short safe text plus its `code`, scrubbed
// once more so a token-shaped string never reaches the UI.

import { parseMonitoringEvents } from "../api/monitoring";
import type { MonitoringList } from "../api/monitoring";
import type { BridgeEndpoint } from "./env";
import type { WebProvider } from "../api/webSearch";
import { parseLocalWebSearch, parseWebProvider } from "./webSearch";
import type { LocalWebSearch, WebProviderRow, WebUpdate } from "./webSearch";

export type DeviceKind =
  | "device-openai-oauth"
  | "device-claude-code"
  | "device-openai-compatible"
  | "device-systemone"
  | "device-embeddings"
  | "device-embeddinggemma-2"
  | "device-transcription"
  | "device-speech";

/** Endpoint kinds take a base URL and an optional key; the others a sign-in or a key. */
export const ENDPOINT_KINDS: readonly string[] = [
  "device-openai-compatible", "device-systemone", "device-embeddings", "device-embeddinggemma-2", "device-transcription", "device-speech",
];
export const isEndpointKind = (kind: string) => ENDPOINT_KINDS.includes(kind);
/** Voice kinds: an OpenAI-compatible `/audio/transcriptions` or `/audio/speech` server this computer reaches. */
export const VOICE_KINDS: readonly string[] = ["device-transcription", "device-speech"];
export const isVoiceKind = (kind: string) => VOICE_KINDS.includes(kind);
/** The short example URL shown for a voice server on this computer. */
export const VOICE_EXAMPLE_URL = "http://localhost:8000/v1";

export type Credential = "signed_in" | "signed_out" | "key_saved" | "no_key" | "missing";
export type Worker = "stopped" | "needs_setup" | "starting" | "online" | "offline" | "unauthorized" | "error";
type LoginStage = "storage" | "discovery" | "callback" | "waiting" | "response" | "exchange";
export type LoginState = {
  state: "waiting" | "done" | "failed";
  browserReady: boolean;
  browser: "not_requested" | "opening" | "opened" | "failed" | null;
  browserError: string | null;
  stage: LoginStage | null;
  beforeBrowser: boolean;
  error: string | null;
};

/** One connection paired on this computer, for the current session. */
export type LocalConnection = {
  connectionId: string;
  kind: string;
  baseUrl: string | null;
  models: string[];
  credential: Credential;
  worker: Worker;
  detail: string | null;
  login: LoginState | null;
};

export type LocalState = "unavailable" | "stopped" | "starting" | "running" | "failed";

export type BridgeStatus = {
  version: string;
  /** `secondary`: another Metro window of this user already serves device connections. */
  instance: "primary" | "secondary";
  kinds: string[];
  session: { serverUrl: string; accountId: string; generation?: number } | null;
  connections: LocalConnection[];
  /** The desktop-hosted solo workspace, when the bridge reports it. */
  local: LocalState | null;
};

export type BridgeErrorCode =
  | "no_session"
  | "other_instance"
  | "not_paired"
  | "not_your_connection"
  | "kind_mismatch"
  | "invalid"
  | "session_rejected"
  | "server_unreachable"
  | "server_error"
  | "login_in_progress"
  | "unsupported"
  | "unauthorized"
  | "local_unavailable"
  | "local_failed"
  /** The bridge didn't answer (not running, timed out). */
  | "unreachable"
  /** It answered something this client doesn't understand. */
  | "protocol"
  | (string & {});

export class BridgeError extends Error {
  constructor(
    readonly code: BridgeErrorCode,
    message: string,
    readonly status = 0,
  ) {
    super(message);
    this.name = "BridgeError";
  }
}

/** Drops anything shaped like a bearer or a vendor key from text shown to the user. */
export function scrub(text: string): string {
  return text
    .replace(/\b[0-9a-f]{32,}\b/gi, "[hidden]")
    .replace(/\b(sk|rk|pk)-[A-Za-z0-9_-]{6,}/g, "[hidden]")
    .replace(/\bmetro_[a-z0-9_]{6,}/gi, "[hidden]")
    .replace(/Bearer\s+\S+/gi, "Bearer [hidden]");
}

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const str = (v: unknown): string | null => (typeof v === "string" ? v : null);
const strs = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);

function parseLogin(v: unknown): LoginState | null {
  if (!isObj(v)) return null;
  const state = v.state === "waiting" || v.state === "done" || v.state === "failed" ? v.state : null;
  if (!state) return null;
  const { stage, browser } = v;
  const safe = (text: unknown) => typeof text === "string" ? scrub(text.replace(/https?:\/\/\S+/gi, "[link hidden]")) : null;
  return {
    state, error: safe(v.error), browserError: safe(v.browser_error),
    browserReady: v.browser_ready === true, beforeBrowser: v.before_browser === true,
    stage: stage === "storage" || stage === "discovery" || stage === "callback" || stage === "waiting" || stage === "response" || stage === "exchange" ? stage : null,
    browser: browser === "opening" || browser === "opened" || browser === "failed" || browser === "not_requested" ? browser : null,
  };
}

export function parseConnection(v: unknown): LocalConnection {
  if (!isObj(v) || typeof v.connection_id !== "string" || typeof v.kind !== "string") {
    throw new BridgeError("protocol", "Metro's device helper sent a connection this app doesn't understand.");
  }
  const detail = str(v.detail);
  return {
    connectionId: v.connection_id,
    kind: v.kind,
    baseUrl: str(v.base_url),
    models: strs(v.models),
    credential: (str(v.credential) ?? "missing") as Credential,
    worker: (str(v.worker) ?? "error") as Worker,
    detail: detail === null ? null : scrub(detail),
    login: parseLogin(v.login),
  };
}

export function parseStatus(v: unknown): BridgeStatus {
  if (!isObj(v) || v.bridge !== 1) throw new BridgeError("protocol", "Metro's device helper speaks a version this app doesn't know.");
  const session = isObj(v.session) && typeof v.session.server_url === "string" && typeof v.session.account_id === "string"
    ? { serverUrl: v.session.server_url, accountId: v.session.account_id,
        ...(typeof v.session.generation === "number" && Number.isSafeInteger(v.session.generation) && v.session.generation > 0
          ? { generation: v.session.generation } : {}) }
    : null;
  const local = str(v.local);
  return {
    version: str(v.version) ?? "",
    instance: v.instance === "secondary" ? "secondary" : "primary",
    kinds: strs(v.kinds),
    session,
    connections: Array.isArray(v.connections) ? v.connections.map(parseConnection) : [],
    local: local === "unavailable" || local === "stopped" || local === "starting" || local === "running" || local === "failed" ? local : null,
  };
}

export type CredentialsBody = { open_browser?: boolean } | { api_key: string } | { no_api_key: true };

export type Bridge = {
  status(): Promise<BridgeStatus>;
  /** Reserve a single-use bind intent, or null for an older helper. */
  reserveBindIntent(): Promise<string | null>;
  /** Invalidate just this bind, without waiting for lifecycle cleanup. */
  cancelBindIntent(intent: string): Promise<void>;
  /** Binds the signed-in session: the bridge learns the account and starts its paired workers. */
  bindSession(serverUrl: string, sessionToken: string, intent?: string): Promise<BridgeStatus>;
  /** Stops every worker and drops the session (sign-out, account switch). */
  unbindSession(): Promise<BridgeStatus>;
  pair(connectionId: string, body: { kind: string; base_url?: string; models?: string[] }): Promise<LocalConnection>;
  rotate(connectionId: string): Promise<LocalConnection>;
  setCredentials(connectionId: string, body: CredentialsBody): Promise<LocalConnection>;
  clearCredentials(connectionId: string): Promise<LocalConnection>;
  openLogin(connectionId: string): Promise<LocalConnection>;
  cancelLogin(connectionId: string): Promise<LocalConnection>;
  availableModels(connectionId: string): Promise<string[]>;
  setModels(connectionId: string, models: string[]): Promise<LocalConnection>;
  setEndpoint(connectionId: string, baseUrl: string): Promise<LocalConnection>;
  forget(connectionId: string, revoke: boolean): Promise<void>;
  /**
   * Starts (or reuses) the desktop-hosted solo workspace and returns its URL
   * and a session bearer for it, in memory. For the local-workspace lane:
   * connect with them, never store or show the token.
   */
  openLocalWorkspace(): Promise<{ serverUrl: string; token: string }>;
  /**
   * This computer's own monitoring events (GET /v1/monitoring/events), newest
   * first. An older helper answers 404: callers show that as unsupported.
   */
  monitoringEvents(): Promise<MonitoringList>;
  webSearch(): Promise<LocalWebSearch>;
  updateWebSearch(update: WebUpdate): Promise<LocalWebSearch>;
  setWebSearchKey(id: WebProvider, key: string): Promise<WebProviderRow>;
  removeWebSearchKey(id: WebProvider): Promise<WebProviderRow>;
  resetWebSearchKeys(): Promise<LocalWebSearch>;
  testWebSearchProvider(id: WebProvider, generation: number): Promise<WebProviderRow>;
  clearWebSearchCooldown(id: WebProvider): Promise<WebProviderRow>;
  /** Starts recording from this computer's microphone (one at a time); its id. */
  micStart(): Promise<{ recording: string; maxSeconds: number }>;
  /** Stops recording `id` and returns it as a 16 kHz mono WAV. */
  micStop(recording: string): Promise<Uint8Array>;
  /** Drops recording `id`; nothing is kept. */
  micCancel(recording: string): Promise<void>;
};

type Method = "GET" | "POST" | "PUT" | "DELETE";

/** Generous: pair, session and rotate make the bridge call the Metro server. */
const DEADLINE_MS = 30_000;

export function createBridge(endpoint: BridgeEndpoint): Bridge {
  async function call(method: Method, path: string, body?: unknown, deadline = DEADLINE_MS, fixedErrors = false): Promise<unknown> {
    let response: Response;
    try {
      response = await fetch(endpoint.url + path, {
        method,
        headers: {
          Accept: "application/json",
          Authorization: endpoint.authorization(),
          ...(body === undefined ? {} : { "Content-Type": "application/json" }),
        },
        body: body === undefined ? undefined : JSON.stringify(body),
        redirect: "error",
        signal: AbortSignal.timeout(deadline),
      });
    } catch {
      // Never echo the request (it may hold a key) or the platform error.
      throw new BridgeError("unreachable", "Metro's device helper on this computer didn't answer.");
    }
    let text = "";
    try {
      text = await response.text();
    } catch {
      throw new BridgeError("unreachable", "Metro's device helper on this computer stopped answering.");
    }
    let data: unknown = null;
    try {
      data = text.trim() ? JSON.parse(text) : null;
    } catch {
      throw new BridgeError("protocol", `Metro's device helper answered HTTP ${response.status} with something that isn't JSON.`, response.status);
    }
    if (!response.ok) {
      const e = isObj(data) && isObj(data.error) ? data.error : null;
      const code = (e && str(e.code)) || (response.status === 401 ? "unauthorized" : "protocol");
      const message = (!fixedErrors && e && str(e.message)) || `Metro's device helper refused the request (HTTP ${response.status}).`;
      throw new BridgeError(code, scrub(message), response.status);
    }
    return data;
  }

  /** A call whose success answer is bytes (the recording); errors are JSON as usual. */
  async function bytes(path: string, body: unknown, deadline: number): Promise<Uint8Array> {
    let response: Response;
    try {
      response = await fetch(endpoint.url + path, {
        method: "POST",
        headers: { Accept: "audio/wav, application/json", Authorization: endpoint.authorization(), "Content-Type": "application/json" },
        body: JSON.stringify(body),
        redirect: "error",
        signal: AbortSignal.timeout(deadline),
      });
    } catch {
      throw new BridgeError("unreachable", "Metro's device helper on this computer didn't answer.");
    }
    if (response.ok) {
      try {
        return new Uint8Array(await response.arrayBuffer());
      } catch {
        throw new BridgeError("unreachable", "Metro's device helper on this computer stopped answering.");
      }
    }
    let data: unknown = null;
    try { data = JSON.parse(await response.text()); } catch { /* not JSON */ }
    const e = isObj(data) && isObj(data.error) ? data.error : null;
    throw new BridgeError((e && str(e.code)) || "protocol",
      scrub((e && str(e.message)) || `Metro's device helper refused the request (HTTP ${response.status}).`), response.status);
  }

  const seg = (id: string) => `/v1/connections/${encodeURIComponent(id)}`;
  const conn = async (p: Promise<unknown>) => parseConnection(await p);
  const webPath = "/v1/web-search";
  const webCall = (method: Method, path = "", body?: unknown) => call(method, webPath + path, body, DEADLINE_MS, true);
  const webState = async (p: Promise<unknown>) => {
    const state = parseLocalWebSearch(await p);
    if (!state) throw new BridgeError("protocol", "Metro's helper sent unreadable web search settings.");
    return state;
  };
  const webProvider = async (id: WebProvider, method: Method, action: string, body?: unknown) => {
    const row = parseWebProvider(await webCall(method, `/providers/${encodeURIComponent(id)}/${action}`, body));
    if (row?.id !== id || (action === "test" && !row.test)) throw new BridgeError("protocol", "Metro's helper sent an unreadable web search provider.");
    return row;
  };

  return {
    status: async () => parseStatus(await call("GET", "/v1/status", undefined, 10_000)),
    reserveBindIntent: async () => {
      try {
        const value = await call("POST", "/v1/session/intent", {}, 10_000);
        if (!isObj(value) || typeof value.intent !== "string" || !/^[a-f0-9]{64}$/.test(value.intent)) {
          throw new BridgeError("protocol", "Metro's device helper didn't prepare sign-in.");
        }
        return value.intent;
      } catch (error) {
        if (error instanceof BridgeError && error.status === 404 && error.code === "not_found") return null;
        throw error;
      }
    },
    cancelBindIntent: async (intent) => { await call("DELETE", "/v1/session/intent", { intent }, 10_000); },
    bindSession: async (serverUrl, sessionToken, intent) => parseStatus(await call("POST", "/v1/session", {
      server_url: serverUrl, session_token: sessionToken, ...(intent ? { intent } : {}),
    })),
    unbindSession: async () => parseStatus(await call("DELETE", "/v1/session")),
    pair: (id, body) => conn(call("POST", `${seg(id)}/pair`, body)),
    rotate: (id) => conn(call("POST", `${seg(id)}/rotate`, {})),
    setCredentials: (id, body) => conn(call("POST", `${seg(id)}/credentials`, body)),
    clearCredentials: (id) => conn(call("DELETE", `${seg(id)}/credentials`)),
    openLogin: (id) => conn(call("POST", `${seg(id)}/login/open`, {})),
    cancelLogin: (id) => conn(call("DELETE", `${seg(id)}/login`)),
    availableModels: async (id) => {
      const data = await call("GET", `${seg(id)}/available-models`);
      if (!isObj(data) || !Array.isArray(data.models)) throw new BridgeError("protocol", "Metro's device helper didn't list models.");
      return strs(data.models);
    },
    setModels: (id, models) => conn(call("PUT", `${seg(id)}/models`, { models })),
    setEndpoint: (id, baseUrl) => conn(call("PUT", `${seg(id)}/endpoint`, { base_url: baseUrl })),
    forget: async (id, revoke) => {
      await call("POST", `${seg(id)}/forget`, { revoke });
    },
    openLocalWorkspace: async () => {
      const data = await call("POST", "/v1/local-workspace/open", {}, 120_000);
      if (!isObj(data) || typeof data.server_url !== "string" || typeof data.token !== "string" || !data.token) {
        throw new BridgeError("protocol", "Metro's device helper didn't return the local workspace.");
      }
      return { serverUrl: data.server_url, token: data.token };
    },
    monitoringEvents: async () => {
      const list = parseMonitoringEvents(await call("GET", "/v1/monitoring/events", undefined, 10_000));
      if (!list) throw new BridgeError("protocol", "Metro's device helper sent monitoring events this app doesn't understand.");
      return list;
    },
    webSearch: () => webState(webCall("GET")),
    updateWebSearch: (update) => webState(webCall("PUT", "", update)),
    setWebSearchKey: (id, key) => webProvider(id, "PUT", "key", { api_key: key }),
    removeWebSearchKey: (id) => webProvider(id, "DELETE", "key"),
    resetWebSearchKeys: () => webState(webCall("POST", "/keys/reset", {})),
    testWebSearchProvider: (id, generation) => webProvider(id, "POST", "test", { session_generation: generation }),
    clearWebSearchCooldown: (id) => webProvider(id, "POST", "clear-cooldown", {}),
    micStart: async () => {
      const data = await call("POST", "/v1/mic/start", {}, 15_000);
      if (!isObj(data) || typeof data.recording !== "string" || !data.recording) {
        throw new BridgeError("protocol", "Metro's device helper didn't start recording.");
      }
      return { recording: data.recording, maxSeconds: typeof data.max_seconds === "number" ? data.max_seconds : 600 };
    },
    micStop: (recording) => bytes("/v1/mic/stop", { recording }, 30_000),
    micCancel: async (recording) => { await call("POST", "/v1/mic/cancel", { recording }, 10_000); },
  };
}
