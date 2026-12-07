// Voice in the app: dictation into a composer (record, transcribe, insert
// into the draft; never sent by itself) and Read aloud (one message at a
// time; agent replies too, when the person opted in).
//
// - Recording: the web app uses the browser's MediaRecorder. NSH 0.6.1
//   offers native apps no microphone API, so the desktop app asks its
//   launcher to record (the bridge's /v1/mic routes, cpal), which returns a
//   16 kHz mono WAV. Without the launcher (an unpackaged UI) there is no mic
//   button. `recorderFactory` is the one seam; tests plug a fake in there.
// - One dictation and one reading at a time, app-wide. A dictation belongs
//   to the composer that started it: switching conversations, signing out
//   or Cancel ends it, and its text never lands in another draft.
// - Read aloud fetches MP3 bytes from the server and plays them from a
//   `blob:` URL (or, where the platform's player can't, a private file that
//   is deleted when it ends). Agent replies are read automatically only
//   when the person turned that on, only in the conversation on screen, and
//   only while the app is in use (`lifecycle()`); history (anything older
//   than the newest event when the conversation finished loading) never is.

import { batch, computed, effect, lifecycle, signal, untracked } from "nsh";
import { unlink, writeFile } from "fs/promises";
import proc from "process";
import { VoiceError } from "../../api/voice";
import type { RoomEvent } from "../../api/client";
import type { VoicePatch, VoiceSettings } from "../../api/voice";
import { isWebApp } from "../../platform";
import { BridgeError } from "../../device/bridge";
import { desktopBridge } from "../../device/state";
import {
  activeChatThread, activeChatThreadId, activeEvents, activeLoaded, activeSpaceId, activeTranscriptCheck,
  activeTranscriptOnScreen, activeTranscriptRefused, apiClient, chatUnavailable, composerScope, inSpaceComposer, onSessionEnd, openingReply,
  place, replyAnchor, replyComposerActive, sessionGuard, status, transcriptAttemptNow,
} from "../../store";
import { ensurePrivateDir } from "../library/privateDir";
import { cleanVoiceFiles, voiceScratchDir } from "./voiceFiles";

// ------------------------------------------------------------------ settings

export const voiceSettings = signal<VoiceSettings | null>(null);
export const voiceSettingsError = signal<string | null>(null);
export const voiceSaving = signal(false);
export const voiceSupport = signal<"loading" | "available" | "unavailable">("loading");
let loading: Promise<void> | null = null;
let loadRevision = 0;
const optingOut = signal(false);

/** Loads the person's voice settings once per session (again with `force`). */
export function loadVoiceSettings(force = false): Promise<void> {
  if (loading && !force) return loading;
  const c = apiClient();
  if (!c) return Promise.resolve();
  const still = sessionGuard();
  const revision = ++loadRevision;
  loading = c.voiceSettings().then(
    (s) => { if (still() && revision === loadRevision) batch(() => { voiceSettings.set(s); voiceSupport.set("available"); voiceSettingsError.set(null); }); },
    (e) => {
      if (still() && revision === loadRevision) {
        loading = null;
        batch(() => {
          voiceSupport.set("unavailable");
          voiceSettingsError.set(e instanceof Error ? e.message : String(e));
        });
      }
    },
  );
  return loading;
}

export async function saveVoiceSettings(patch: VoicePatch): Promise<boolean> {
  const c = apiClient();
  if (!c) return false;
  const still = sessionGuard();
  if (patch.readRepliesAloud === false) optingOut.set(true);
  voiceSaving.set(true);
  try {
    const s = await c.setVoiceSettings(patch);
    if (still()) {
      loadRevision++;
      batch(() => { voiceSettings.set(s); voiceSupport.set("available"); voiceSettingsError.set(null); });
    }
    return true;
  } catch (e) {
    if (still()) voiceSettingsError.set(e instanceof Error ? e.message : String(e));
    return false;
  } finally {
    if (still()) batch(() => { voiceSaving.set(false); optingOut.set(false); });
  }
}

// ------------------------------------------------------------------ recording

/** A recording in progress: `stop` resolves with its bytes, `cancel` drops them. Both release the microphone. */
type Recorded = { data: Blob; mime: string };
export type Recorder = { stop(): Promise<Recorded>; cancel(): void; onFailure?(handler: (error: VoiceError) => void): void };
export type RecorderFactory = (signal: AbortSignal) => Promise<Recorder>;

type MediaStreamLike = { getTracks(): { stop(): void }[] };
type MediaRecorderLike = {
  state: string;
  mimeType: string;
  start(): void;
  stop(): void;
  ondataavailable: ((e: { data: Blob }) => void) | null;
  onstop: (() => void) | null;
  onerror: (() => void) | null;
};
type MediaRecorderClass = { new (stream: MediaStreamLike, options?: { mimeType?: string }): MediaRecorderLike; isTypeSupported?(t: string): boolean };
type BrowserGlobals = {
  isSecureContext?: boolean;
  navigator?: { mediaDevices?: { getUserMedia?: (c: { audio: boolean }) => Promise<MediaStreamLike> } };
  MediaRecorder?: MediaRecorderClass;
};

const browser = () => globalThis as unknown as BrowserGlobals;

/** Recording works in this browser page (the web app); never on NSH's native hosts. */
function browserCanRecord(): boolean {
  const g = browser();
  return isWebApp() && g.isSecureContext === true && typeof g.navigator?.mediaDevices?.getUserMedia === "function" && typeof g.MediaRecorder === "function";
}

/** The browser's own words for a refused or missing microphone, as a sentence for the person. */
function micProblem(error: unknown): string {
  const name = (error as { name?: string })?.name;
  if (name === "NotAllowedError" || name === "SecurityError") return "Microphone access is blocked. Allow it for this site in your browser, then try again.";
  if (name === "NotFoundError" || name === "OverconstrainedError") return "No microphone was found.";
  if (name === "NotReadableError") return "The microphone is in use by another app.";
  return "The microphone couldn't be started.";
}

export async function browserRecorder(g = browser(), signal?: AbortSignal): Promise<Recorder> {
  let stream: MediaStreamLike;
  try {
    stream = await g.navigator!.mediaDevices!.getUserMedia!({ audio: true });
  } catch (e) {
    throw new VoiceError(micProblem(e), false);
  }
  let released = false;
  const release = () => {
    if (released) return;
    released = true;
    stream.getTracks().forEach((t) => t.stop());
  };
  if (signal?.aborted) {
    release();
    throw new VoiceError("Recording cancelled.", false);
  }
  try {
    const Rec = g.MediaRecorder!;
    const type = ["audio/webm;codecs=opus", "audio/webm", "audio/ogg;codecs=opus", "audio/mp4"].find((t) => Rec.isTypeSupported?.(t));
    const rec = new Rec(stream, type ? { mimeType: type } : undefined);
    const chunks: Blob[] = [];
    let fault: VoiceError | null = null;
    let pending: { resolve: (value: Recorded) => void; reject: (error: VoiceError) => void } | null = null;
    let onFailure: ((error: VoiceError) => void) | undefined;
    const discard = (error: VoiceError, notify = true) => {
      if (fault) return;
      fault = error;
      rec.ondataavailable = rec.onstop = rec.onerror = null;
      chunks.length = 0;
      release();
      if (pending) pending.reject(error);
      else if (notify) onFailure?.(error);
      pending = null;
    };
    const failed = () => discard(new VoiceError("The recording failed.", false));
    rec.ondataavailable = (e) => { if (e.data && e.data.size > 0) chunks.push(e.data); };
    rec.onerror = failed;
    rec.onstop = () => {
      if (!pending) { failed(); return; }
      release();
      const mime = (rec.mimeType || type || "audio/webm").split(";")[0];
      pending.resolve({ data: new Blob(chunks, { type: mime }), mime });
      pending = null;
      chunks.length = 0;
      rec.ondataavailable = rec.onstop = rec.onerror = null;
    };
    rec.start();
    return {
      stop: () => new Promise((resolve, reject) => {
        if (fault) { reject(fault); return; }
        if (released || pending) {
          reject(new VoiceError("The recording has stopped.", false));
          return;
        }
        pending = { resolve, reject };
        if (rec.state === "inactive") failed();
        else try { rec.stop(); } catch { failed(); }
      }),
      cancel: () => {
        discard(new VoiceError("Recording cancelled.", false), false);
        try { if (rec.state !== "inactive") rec.stop(); } catch { /* tracks already released */ }
      },
      onFailure: (handler) => { onFailure = handler; if (fault) handler(fault); },
    };
  } catch (e) {
    release();
    throw new VoiceError(micProblem(e), false);
  }
}

/** The launcher's words for a refused microphone, or ours for an older launcher. */
function bridgeProblem(error: unknown): VoiceError {
  if (error instanceof BridgeError) {
    if (error.code === "not_found" || error.code === "mic_unavailable") return new VoiceError("This version of Metro can't record. Update the app, then try again.", false);
    return new VoiceError(error.message, false);
  }
  return new VoiceError("The microphone couldn't be started.", false);
}

/** The desktop app: the launcher records, and hands back a WAV. */
const bridgeRecorder: RecorderFactory = async () => {
  const bridge = desktopBridge();
  if (!bridge) throw new VoiceError("Recording isn't available here.", false);
  let recording: string;
  try {
    ({ recording } = await bridge.micStart());
  } catch (e) {
    throw bridgeProblem(e);
  }
  return {
    stop: async () => {
      try {
        const wav = await bridge.micStop(recording);
        return { data: new Blob([wav as BlobPart], { type: "audio/wav" }), mime: "audio/wav" };
      } catch (e) {
        throw bridgeProblem(e);
      }
    },
    cancel: () => { void bridge.micCancel(recording).catch(() => {}); },
  };
};

/** How this app records here, if it can. */
const platformRecorder = (): RecorderFactory | null =>
  browserCanRecord() ? (signal) => browserRecorder(browser(), signal) : !isWebApp() && desktopBridge() ? bridgeRecorder : null;

let recorderFactory: RecorderFactory | null = null;
/** Tests (and a future native recorder): how recordings are made; null: as the platform allows. */
export function setRecorderForTests(factory: RecorderFactory | null | undefined) {
  recorderFactory = factory ?? null;
  canRecordOverride = factory === undefined ? null : factory !== null;
}
let canRecordOverride: boolean | null = null;

/** Whether this app can record the microphone here. */
export function canRecord(): boolean {
  return canRecordOverride ?? platformRecorder() !== null;
}

/** Why the app cannot start capturing now, independent of permission prompts. */
export function dictationBlock(): { message: string; setUp: boolean } | null {
  if (!canRecord()) return { message: isWebApp()
    ? "Dictation needs a secure page (HTTPS or localhost) and browser microphone support."
    : "Recording needs the installed Metro app.", setUp: false };
  if (voiceSupport() === "loading") return { message: "Checking whether dictation is available…", setUp: false };
  if (voiceSupport() === "unavailable") return { message: "Couldn't confirm dictation on this server. A server with voice support is required.", setUp: false };
  if (!voiceSettings()?.transcription.effective?.model.trim()) return { message: "Dictation isn't set up yet.", setUp: true };
  return null;
}

// ------------------------------------------------------------------ dictation

export type DictationState =
  | { phase: "ready"; start: () => void }
  | { phase: "starting" }
  | { phase: "recording"; seconds: number }
  | { phase: "transcribing" }
  | { phase: "error"; message: string; setUp: boolean };

type Session = {
  key: string;
  spaceId: string | null;
  insert: (text: string) => void;
  recorder: Recorder | null;
  abort: AbortController;
  startedAt: number;
};

const dictation = signal<{ key: string; state: DictationState } | null>(null);
let current: Session | null = null;
let ticker: ReturnType<typeof setInterval> | null = null;

/** The dictation of composer `key`, if it has one. */
export const dictationFor = (key: string): DictationState | null => {
  const d = dictation();
  return d && d.key === key ? d.state : null;
};

const maxSeconds = () => untracked(voiceSettings)?.maxRecordingSeconds ?? 300;

function stopTicker() {
  if (ticker) clearInterval(ticker);
  ticker = null;
}

/** Ends whatever dictation runs, without inserting anything. */
export function cancelDictation(key?: string) {
  const s = current;
  if (!s || (key !== undefined && s.key !== key)) {
    if (key === undefined || untracked(dictation)?.key === key) dictation.set(null);
    return;
  }
  current = null;
  stopTicker();
  s.recorder?.cancel();
  s.abort.abort();
  dictation.set(null);
}

/** Show the upload terms before asking for the microphone. */
export function prepareDictation(key: string, start: () => void) {
  cancelDictation();
  const block = untracked(dictationBlock);
  if (block) {
    dictation.set({ key, state: { phase: "error", ...block } });
    void loadVoiceSettings();
    return;
  }
  dictation.set({ key, state: { phase: "ready", start } });
}

/** Clears a shown error of composer `key`. */
export function dismissDictation(key: string) {
  if (untracked(dictation)?.key === key && !current) dictation.set(null);
}

/**
 * Starts recording for composer `key`. `insert` receives the text once it's
 * transcribed (never empty); the composer decides where it goes.
 */
export async function startDictation(key: string, spaceId: string | null, insert: (text: string) => void): Promise<void> {
  cancelDictation();
  const block = untracked(dictationBlock);
  const factory = recorderFactory ?? platformRecorder();
  if (block || !factory) {
    dictation.set({ key, state: { phase: "error", ...(block ?? { message: "Recording isn't available here.", setUp: false }) } });
    return;
  }
  stopReading();
  const s: Session = { key, spaceId, insert, recorder: null, abort: new AbortController(), startedAt: Date.now() };
  current = s;
  dictation.set({ key, state: { phase: "starting" } });
  let recorder: Recorder;
  try {
    recorder = await factory(s.abort.signal);
  } catch (e) {
    if (current === s) {
      current = null;
      dictation.set({ key, state: { phase: "error", message: e instanceof Error ? e.message : String(e), setUp: false } });
    }
    return;
  }
  if (current !== s) { recorder.cancel(); return; }
  s.recorder = recorder;
  recorder.onFailure?.((e) => {
    if (current !== s) return;
    current = null;
    stopTicker();
    dictation.set({ key, state: { phase: "error", message: e.message, setUp: false } });
  });
  if (current !== s) return;
  s.startedAt = Date.now();
  dictation.set({ key, state: { phase: "recording", seconds: 0 } });
  ticker = setInterval(() => {
    if (current !== s) return stopTicker();
    const seconds = Math.floor((Date.now() - s.startedAt) / 1000);
    if (seconds >= maxSeconds()) void finishDictation();
    else dictation.set({ key, state: { phase: "recording", seconds } });
  }, 250);
}

/** Stops recording and transcribes it; the text goes to the composer that started it. */
export async function finishDictation(): Promise<void> {
  const s = current;
  if (!s || !s.recorder || untracked(dictation)?.state.phase !== "recording") return;
  stopTicker();
  const still = sessionGuard();
  dictation.set({ key: s.key, state: { phase: "transcribing" } });
  try {
    const { data, mime } = await s.recorder.stop();
    if (current !== s) return;
    if (data.size === 0) throw new VoiceError("Nothing was recorded.", false);
    const c = apiClient();
    if (!c) throw new VoiceError("You're signed out.", false);
    const text = (await c.transcribe(data, mime, s.spaceId, s.abort.signal)).trim();
    if (current !== s || !still()) return;
    if (!text) throw new VoiceError("Nothing was heard. Try again, closer to the microphone.", false);
    current = null;
    dictation.set(null);
    s.insert(text);
  } catch (e) {
    if (current !== s || !still()) return;
    current = null;
    const setUp = e instanceof VoiceError && e.setUp;
    dictation.set({ key: s.key, state: { phase: "error", message: e instanceof Error ? e.message : String(e), setUp } });
  }
}

/** `text` joined to the end of `draft` with one space, as dictation inserts it. */
export function withDictated(draft: string, text: string): string {
  if (!draft) return text;
  return /\s$/.test(draft) ? draft + text : `${draft} ${text}`;
}

// ------------------------------------------------------------------ read aloud

export type Reading = { key: string; phase: "loading" | "playing"; url: string | null };
export const reading = signal<Reading | null>(null);
export const readingError = signal<{ key: string; message: string; setUp: boolean } | null>(null);
let readAbort: AbortController | null = null;
let readAllowed: (() => boolean) | undefined;
let verifyAutomatic: (() => Promise<boolean>) | undefined;
let readBytes: Uint8Array | null = null;
let readFile: string | null = null;

// Only the launcher's lock holder may stage files here. Other windows (and
// older builds using /voice) never write where this startup sweep runs.
const voiceDir = () => isWebApp() ? null : voiceScratchDir(proc.dataDir, proc.env.METRO_VOICE_SCRATCH);
const RUN = crypto.randomUUID().slice(0, 8);

let cleanupFiles: Promise<void> | undefined;
function cleanAtStart() {
  const dir = voiceDir();
  if (dir) return cleanupFiles ??= cleanVoiceFiles(dir, RUN);
}
effect(() => { void cleanAtStart(); });

function releaseAudio(r: Reading | null) {
  if (r?.url?.startsWith("blob:")) URL.revokeObjectURL(r.url);
  if (readFile) {
    const f = readFile;
    readFile = null;
    void unlink(f).catch(() => {});
  }
  readBytes = null;
}

/** Stops what is being read, if anything. */
export function stopReading() {
  readAbort?.abort();
  readAbort = null;
  readAllowed = undefined;
  verifyAutomatic = undefined;
  const r = untracked(reading);
  reading.set(null);
  releaseAudio(r);
}

/**
 * Markdown as it reads aloud: code blocks, link targets and markup left
 * out, at most `max` characters, cut at a sentence or word end.
 */
export function speakable(markdown: string, max: number): string {
  let t = markdown
    .replace(/```[\s\S]*?```/g, " (code) ")
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/`([^`]*)`/g, "$1")
    .replace(/^\s{0,3}(#{1,6}|>|[-*+]|\d+\.)\s+/gm, "")
    .replace(/(\*\*|__|~~|\*|_)(\S[\s\S]*?\S|\S)\1/g, "$2")
    .replace(/https?:\/\/\S+/g, "a link")
    .replace(/\s+/g, " ")
    .trim();
  if (t.length > max) {
    const cut = t.slice(0, max);
    const end = Math.max(cut.lastIndexOf(". "), cut.lastIndexOf("! "), cut.lastIndexOf("? "));
    t = end > max / 2 ? cut.slice(0, end + 1) : cut.slice(0, cut.lastIndexOf(" ") > 0 ? cut.lastIndexOf(" ") : max);
  }
  return t;
}

/** Reads `text` aloud as `key` (a message); pressing it again while it reads stops it. */
export async function readAloud(key: string, text: string, spaceId: string | null, autoAllowed?: () => boolean): Promise<void> {
  if (autoAllowed && !autoAllowed()) return;
  if (untracked(reading)?.key === key) { if (!autoAllowed) stopReading(); return; }
  stopReading();
  readingError.set(null);
  const c = apiClient();
  if (!c) return;
  const revision = autoAllowed ? untracked(voiceSettings)?.automaticRevision : undefined;
  if (autoAllowed && revision == null) return;
  const max = untracked(voiceSettings)?.maxSpeechChars ?? 4096;
  const spoken = speakable(text, max);
  if (!spoken) return;
  const abort = new AbortController();
  readAbort = abort;
  readAllowed = autoAllowed;
  const still = sessionGuard();
  const currentRead = () => readAbort === abort && still() && (autoAllowed?.() ?? true);
  const verify = revision == null ? undefined : async () => {
    if (!currentRead()) return false;
    const s = await c.voiceSettings(abort.signal);
    if (!currentRead()) return false;
    if (s.readRepliesAloud && s.automaticRevision === revision) return true;
    void loadVoiceSettings(true);
    return false;
  };
  verifyAutomatic = verify;
  reading.set({ key, phase: "loading", url: null });
  try {
    if (autoAllowed && !autoAllowed()) { if (readAbort === abort) stopReading(); return; }
    const bytes = await c.speak(spoken, spaceId, abort.signal, revision ?? undefined);
    if (verify && !(await verify())) { if (readAbort === abort) stopReading(); return; }
    if (readAbort !== abort || !still()) return;
    if (autoAllowed && !autoAllowed()) { stopReading(); return; }
    readBytes = bytes;
    const url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: "audio/mpeg" }));
    reading.set({ key, phase: "playing", url });
  } catch (e) {
    if (readAbort !== abort || !still()) return;
    if (autoAllowed && !autoAllowed()) { stopReading(); return; }
    if (autoAllowed && e instanceof VoiceError && e.automaticStale) {
      stopReading();
      void loadVoiceSettings(true);
      return;
    }
    readAbort = null;
    readAllowed = undefined;
    verifyAutomatic = undefined;
    reading.set(null);
    readingError.set({ key, message: e instanceof Error ? e.message : String(e), setUp: e instanceof VoiceError && e.setUp });
  }
}

/** The player reached the end. */
export function readingEnded(url: string) {
  if (untracked(reading)?.url === url) stopReading();
}

/**
 * The player couldn't play the `blob:` source. Where a private file is
 * possible (the desktop app's data folder), the bytes go there once and play
 * from it; it's deleted when reading stops.
 */
export async function readingFailed(url: string, message: string): Promise<void> {
  const r = untracked(reading);
  if (!r || r.url !== url) return;
  const dir = voiceDir();
  const bytes = readBytes;
  readBytes = null;
  if (!r.url?.startsWith("blob:") || !bytes || !dir || isWebApp()) {
    stopReading();
    readingError.set({ key: r.key, message: message || "This audio can't be played here.", setUp: false });
    return;
  }
  const sameRead = () => untracked(reading) === r && (readAllowed?.() ?? true);
  await cleanAtStart();
  if (!sameRead()) return;
  const refusal = await ensurePrivateDir(dir);
  if (!sameRead()) return;
  if (refusal !== null) {
    stopReading();
    readingError.set({ key: r.key, message: "This audio can't be played here.", setUp: false });
    return;
  }
  const path = `${dir}/${RUN}-${crypto.randomUUID()}.mp3`;
  try {
    await writeFile(path, bytes);
  } catch {
    void unlink(path).catch(() => {});
    if (sameRead()) {
      stopReading();
      readingError.set({ key: r.key, message: "This audio can't be played here.", setUp: false });
    }
    return;
  }
  if (!sameRead()) { void unlink(path).catch(() => {}); return; }
  const verify = verifyAutomatic;
  if ((verify && !(await verify().catch(() => false))) || !sameRead()) {
    void unlink(path).catch(() => {});
    if (sameRead()) stopReading();
    return;
  }
  URL.revokeObjectURL(r.url);
  readFile = path;
  reading.set({ ...r, url: `file://${path}` });
}

export const readingKey = computed(() => reading()?.key ?? null);

// ------------------------------------------------------------------ agent replies read aloud

/** Only the verified, unobscured conversation that owns activeEvents. */
function automaticScope(): string | null {
  const prefs = voiceSettings();
  if (!prefs?.readRepliesAloud || prefs.automaticRevision == null || optingOut() || lifecycle() !== "active" ||
      status().phase !== "online" || activeTranscriptRefused() || !activeTranscriptOnScreen()) return null;
  const where = place();
  if (where === "chat" && !chatUnavailable() && (!activeChatThreadId() || activeChatThread())) return composerScope();
  if (where === "space" && inSpaceComposer() && !openingReply() && (!replyComposerActive() || replyAnchor())) return composerScope();
  return null;
}
let watched: { key: string; newest: number | null; afterAttempt: number; events?: readonly RoomEvent[] } | null = null;

effect(() => {
  const key = automaticScope();
  const loaded = activeLoaded();
  const checked = activeTranscriptCheck();
  const events = key ? activeEvents() : [];
  untracked(() => {
    if (readAllowed && !readAllowed()) stopReading();
    if (!key || watched?.key !== key) watched = null;
    if (!key) return;
    watched ??= { key, newest: null, afterAttempt: transcriptAttemptNow() };
    if (!loaded) {
      if (watched.newest !== null) watched = { key, newest: null, afterAttempt: transcriptAttemptNow() };
      return;
    }
    // A cached transcript may be behind. Baseline only after a fresh poll,
    // including catch-up pages, so replies from while away stay history.
    if (watched.newest === null && !(checked?.scope === key && checked.attempt > watched.afterAttempt)) return;
    if (watched.events === events) return;
    watched.events = events;
    const newest = events.reduce((n, e) => Math.max(n, e.id), 0);
    const before = watched.newest;
    watched.newest = Math.max(before ?? 0, newest);
    if (before === null) return;
    // Only events newer than any seen: earlier pages loading in are never read.
    const reply = [...events].reverse().find((e) => e.id > before && e.kind === "agent" && e.text.trim());
    const revision = voiceSettings()?.automaticRevision;
    if (reply) void readAloud(`${key}:${reply.id}`, reply.text, place() === "space" ? activeSpaceId() : null,
      () => automaticScope() === key && voiceSettings()?.automaticRevision === revision &&
        activeLoaded() && activeEvents().some((e) => e.id === reply.id && e.kind === "agent"));
  });
});

onSessionEnd(() => {
  cancelDictation();
  stopReading();
  loading = null;
  watched = null;
  batch(() => {
    voiceSettings.set(null);
    voiceSettingsError.set(null);
    voiceSupport.set("loading");
    voiceSaving.set(false);
    optingOut.set(false);
    readingError.set(null);
  });
});
