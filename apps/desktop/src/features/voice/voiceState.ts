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
import { readdir, unlink, writeFile } from "fs/promises";
import proc from "process";
import { VoiceError } from "../../api/voice";
import type { VoicePatch, VoiceSettings } from "../../api/voice";
import { isWebApp } from "../../platform";
import { BridgeError } from "../../device/bridge";
import { desktopBridge } from "../../device/state";
import { activeEvents, activeLoaded, activeSpaceId, apiClient, composerScope, mainPlace, onSessionEnd, sessionGuard, status } from "../../store";
import { ensurePrivateDir } from "../library/privateDir";

// ------------------------------------------------------------------ settings

export const voiceSettings = signal<VoiceSettings | null>(null);
export const voiceSettingsError = signal<string | null>(null);
export const voiceSaving = signal(false);
let loading: Promise<void> | null = null;

/** Loads the person's voice settings once per session (again with `force`). */
export function loadVoiceSettings(force = false): Promise<void> {
  if (loading && !force) return loading;
  const c = apiClient();
  if (!c) return Promise.resolve();
  const still = sessionGuard();
  loading = c.voiceSettings().then(
    (s) => { if (still()) batch(() => { voiceSettings.set(s); voiceSettingsError.set(null); }); },
    (e) => { if (still()) voiceSettingsError.set(e instanceof Error ? e.message : String(e)); loading = null; },
  );
  return loading;
}

export async function saveVoiceSettings(patch: VoicePatch): Promise<boolean> {
  const c = apiClient();
  if (!c) return false;
  const still = sessionGuard();
  voiceSaving.set(true);
  try {
    const s = await c.setVoiceSettings(patch);
    if (still()) batch(() => { voiceSettings.set(s); voiceSettingsError.set(null); });
    return true;
  } catch (e) {
    if (still()) voiceSettingsError.set(e instanceof Error ? e.message : String(e));
    return false;
  } finally {
    if (still()) voiceSaving.set(false);
  }
}

// ------------------------------------------------------------------ recording

/** A recording in progress: `stop` resolves with its bytes, `cancel` drops them. Both release the microphone. */
export type Recorder = { stop(): Promise<{ data: Blob; mime: string }>; cancel(): void };
export type RecorderFactory = () => Promise<Recorder>;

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
  navigator?: { mediaDevices?: { getUserMedia?: (c: { audio: boolean }) => Promise<MediaStreamLike> } };
  MediaRecorder?: MediaRecorderClass;
};

const browser = () => globalThis as unknown as BrowserGlobals;

/** Recording works in this browser page (the web app); never on NSH's native hosts. */
function browserCanRecord(): boolean {
  const g = browser();
  return isWebApp() && typeof g.navigator?.mediaDevices?.getUserMedia === "function" && typeof g.MediaRecorder === "function";
}

/** The browser's own words for a refused or missing microphone, as a sentence for the person. */
function micProblem(error: unknown): string {
  const name = (error as { name?: string })?.name;
  if (name === "NotAllowedError" || name === "SecurityError") return "Microphone access is blocked. Allow it for this site in your browser, then try again.";
  if (name === "NotFoundError" || name === "OverconstrainedError") return "No microphone was found.";
  if (name === "NotReadableError") return "The microphone is in use by another app.";
  return "The microphone couldn't be started.";
}

const browserRecorder: RecorderFactory = async () => {
  const g = browser();
  let stream: MediaStreamLike;
  try {
    stream = await g.navigator!.mediaDevices!.getUserMedia!({ audio: true });
  } catch (e) {
    throw new VoiceError(micProblem(e), false);
  }
  const Rec = g.MediaRecorder!;
  const type = ["audio/webm;codecs=opus", "audio/webm", "audio/ogg;codecs=opus", "audio/mp4"].find((t) => Rec.isTypeSupported?.(t));
  const release = () => stream.getTracks().forEach((t) => t.stop());
  let rec: MediaRecorderLike;
  try {
    rec = new Rec(stream, type ? { mimeType: type } : undefined);
  } catch (e) {
    release();
    throw new VoiceError(micProblem(e), false);
  }
  const chunks: Blob[] = [];
  rec.ondataavailable = (e) => { if (e.data && e.data.size > 0) chunks.push(e.data); };
  rec.start();
  return {
    stop: () => new Promise((resolve, reject) => {
      rec.onstop = () => {
        release();
        const mime = (rec.mimeType || type || "audio/webm").split(";")[0];
        resolve({ data: new Blob(chunks, { type: mime }), mime });
      };
      rec.onerror = () => { release(); reject(new VoiceError("The recording failed.", false)); };
      if (rec.state === "inactive") rec.onstop();
      else rec.stop();
    }),
    cancel: () => {
      rec.onstop = null;
      chunks.length = 0;
      try { if (rec.state !== "inactive") rec.stop(); } catch { /* already stopped */ }
      release();
    },
  };
};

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
  browserCanRecord() ? browserRecorder : !isWebApp() && desktopBridge() ? bridgeRecorder : null;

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

// ------------------------------------------------------------------ dictation

export type DictationState =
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

/** Says, in composer `key`, that dictation needs a connection first (nothing is recorded). */
export function dictationNotSetUp(key: string) {
  cancelDictation();
  dictation.set({ key, state: { phase: "error", message: "Dictation isn't set up yet.", setUp: true } });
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
  stopReading();
  const factory = recorderFactory ?? platformRecorder();
  if (!factory) {
    dictation.set({ key, state: { phase: "error", message: "Recording isn't available here.", setUp: false } });
    return;
  }
  void loadVoiceSettings();
  const s: Session = { key, spaceId, insert, recorder: null, abort: new AbortController(), startedAt: Date.now() };
  current = s;
  dictation.set({ key, state: { phase: "recording", seconds: 0 } });
  let recorder: Recorder;
  try {
    recorder = await factory();
  } catch (e) {
    if (current === s) {
      current = null;
      dictation.set({ key, state: { phase: "error", message: e instanceof Error ? e.message : String(e), setUp: false } });
    }
    return;
  }
  if (current !== s) { recorder.cancel(); return; }
  s.recorder = recorder;
  s.startedAt = Date.now();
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

export type Reading = { key: string; phase: "loading" | "playing"; url: string | null; auto: boolean };
export const reading = signal<Reading | null>(null);
export const readingError = signal<{ key: string; message: string; setUp: boolean } | null>(null);
let readAbort: AbortController | null = null;
let readBytes: Uint8Array | null = null;
let readFile: string | null = null;

const voiceDir = () => (proc.dataDir ? `${proc.dataDir}/voice` : null);
const RUN = crypto.randomUUID().slice(0, 8);

// Files an earlier run left behind (a crash) go at start.
{
  const dir = voiceDir();
  if (dir && !isWebApp()) {
    void readdir(dir)
      .then((names) => Promise.all(names.filter((n) => !n.startsWith(RUN)).map((n) => unlink(`${dir}/${n}`).catch(() => {}))))
      .catch(() => {});
  }
}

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
export async function readAloud(key: string, text: string, spaceId: string | null, auto = false): Promise<void> {
  if (untracked(reading)?.key === key) { stopReading(); return; }
  stopReading();
  readingError.set(null);
  const c = apiClient();
  if (!c) return;
  const max = untracked(voiceSettings)?.maxSpeechChars ?? 4096;
  const spoken = speakable(text, max);
  if (!spoken) return;
  const abort = new AbortController();
  readAbort = abort;
  const still = sessionGuard();
  reading.set({ key, phase: "loading", url: null, auto });
  try {
    const bytes = await c.speak(spoken, spaceId, abort.signal);
    if (readAbort !== abort || !still()) return;
    readBytes = bytes;
    const url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: "audio/mpeg" }));
    reading.set({ key, phase: "playing", url, auto });
  } catch (e) {
    if (readAbort !== abort || !still()) return;
    readAbort = null;
    reading.set(null);
    readingError.set({ key, message: e instanceof Error ? e.message : String(e), setUp: e instanceof VoiceError && e.setUp });
  }
}

/** The player reached the end. */
export function readingEnded() {
  stopReading();
}

/**
 * The player couldn't play the `blob:` source. Where a private file is
 * possible (the desktop app's data folder), the bytes go there once and play
 * from it; it's deleted when reading stops.
 */
export async function readingFailed(message: string): Promise<void> {
  const r = untracked(reading);
  if (!r) return;
  const dir = voiceDir();
  const bytes = readBytes;
  readBytes = null;
  if (!r.url?.startsWith("blob:") || !bytes || !dir || isWebApp()) {
    stopReading();
    readingError.set({ key: r.key, message: message || "This audio can't be played here.", setUp: false });
    return;
  }
  const refusal = await ensurePrivateDir(dir);
  if (untracked(reading)?.key !== r.key) return;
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
    if (untracked(reading)?.key === r.key) {
      stopReading();
      readingError.set({ key: r.key, message: "This audio can't be played here.", setUp: false });
    }
    return;
  }
  if (untracked(reading)?.key !== r.key) { void unlink(path).catch(() => {}); return; }
  URL.revokeObjectURL(r.url);
  readFile = path;
  reading.set({ ...r, url: `file://${path}` });
}

export const readingKey = computed(() => reading()?.key ?? null);

// ------------------------------------------------------------------ agent replies read aloud

/** The conversation on screen: the Chat (main or a thread) or a Space room; DMs have no agents. */
const conversationKey = () => (mainPlace() === "dm" ? null : composerScope() || null);
let watched: { key: string; newest: number } | null = null;

effect(() => {
  const on = voiceSettings()?.readRepliesAloud === true;
  const key = conversationKey();
  const loaded = activeLoaded();
  const events = activeEvents();
  if (!on || !key || !loaded || status().phase === "signedOut") { watched = null; return; }
  untracked(() => {
    const newest = events.reduce((n, e) => Math.max(n, e.id), 0);
    // What was there when the conversation opened (or the option was turned on) is history.
    if (!watched || watched.key !== key) { watched = { key, newest }; return; }
    const before = watched.newest;
    watched.newest = Math.max(before, newest);
    if (lifecycle() !== "active") return;
    // Only events newer than any seen: earlier pages loading in are never read.
    const reply = [...events].reverse().find((e) => e.id > before && e.kind === "agent" && e.text.trim());
    if (reply) void readAloud(`${key}:${reply.id}`, reply.text, mainPlace() === "space" ? activeSpaceId() : null, true);
  });
});

// Leaving the app stops a reply it started reading by itself.
effect(() => {
  if (lifecycle() !== "active" && untracked(reading)?.auto) untracked(stopReading);
});

onSessionEnd(() => {
  cancelDictation();
  stopReading();
  loading = null;
  watched = null;
  batch(() => {
    voiceSettings.set(null);
    voiceSettingsError.set(null);
    readingError.set(null);
  });
});
