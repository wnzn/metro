// Voice: dictation (speech to text) and read aloud (text to speech) on the
// person's own `transcription` and `speech` connections, or ones shared
// with them (GET|PUT /v1/voice/settings, POST /v1/voice/transcribe,
// POST /v1/voice/speech). Recordings and audio travel only as bytes on the
// authenticated transport; the server keeps neither.

import { ApiError } from "./client";
import type { RequestFn } from "./client";
import type { RawFn } from "./profile";

/** One capability's choice: the saved connection (null: your default) and what is used now. */
export type VoiceChoice = {
  connectionId: string | null;
  effective: { connectionId: string; name: string; model: string; owned: boolean; providerName: string | null } | null;
};

export type VoiceSettings = {
  transcription: VoiceChoice;
  speech: VoiceChoice;
  /** null: `defaultVoice`. */
  voice: string | null;
  defaultVoice: string;
  readRepliesAloud: boolean;
  automaticRevision: number | null;
  maxRecordingSeconds: number;
  maxAudioBytes: number;
  maxSpeechChars: number;
};

export type VoicePatch = {
  transcriptionConnectionId?: string | null;
  speechConnectionId?: string | null;
  voice?: string | null;
  readRepliesAloud?: boolean;
};

/** Voices OpenAI's speech models offer; other endpoints take any name they list. */
export const SUGGESTED_VOICES = ["alloy", "ash", "ballad", "coral", "echo", "fable", "nova", "onyx", "sage", "shimmer", "verse"] as const;
export const VOICE_NAME = /^[A-Za-z0-9_.+:-]{1,64}$/;

/** Why a voice call failed, in words for the person. `setUp`: nothing usable is chosen. */
export class VoiceError extends Error {
  constructor(message: string, readonly setUp: boolean, readonly automaticStale = false) {
    super(message);
    this.name = "VoiceError";
  }
}

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const num = (v: unknown, fallback: number) => (typeof v === "number" && Number.isFinite(v) && v > 0 ? v : fallback);

function choice(v: unknown): VoiceChoice {
  const c = isObject(v) ? v : {};
  const e = isObject(c.effective) ? c.effective : null;
  return {
    connectionId: typeof c.connection_id === "string" ? c.connection_id : null,
    effective: e && typeof e.connection_id === "string"
      ? {
        connectionId: e.connection_id,
        name: typeof e.name === "string" ? e.name : "",
        model: typeof e.model === "string" ? e.model : "",
        owned: e.owned === true,
        providerName: typeof e.provider_name === "string" ? e.provider_name : null,
      }
      : null,
  };
}

export function parseVoiceSettings(v: unknown): VoiceSettings {
  if (!isObject(v) || !isObject(v.transcription) || !isObject(v.speech) || typeof v.read_replies_aloud !== "boolean") {
    throw new ApiError("protocol", "The server did not return voice settings.");
  }
  return {
    transcription: choice(v.transcription),
    speech: choice(v.speech),
    voice: typeof v.voice === "string" && v.voice ? v.voice : null,
    defaultVoice: typeof v.default_voice === "string" && v.default_voice ? v.default_voice : "alloy",
    readRepliesAloud: v.read_replies_aloud === true,
    automaticRevision: typeof v.automatic_revision === "number" && Number.isSafeInteger(v.automatic_revision) ? v.automatic_revision : null,
    maxRecordingSeconds: num(v.max_recording_seconds, 300),
    maxAudioBytes: num(v.max_audio_bytes, 20 * 1024 * 1024),
    maxSpeechChars: num(v.max_speech_chars, 4096),
  };
}

/** The server's own sentence from an ApiError's message ("... failed with HTTP 409: <sentence>"). */
function reason(error: ApiError): string {
  const m = /failed with HTTP \d+: (.+)$/.exec(error.message);
  return (m ? m[1] : error.message).replace(/\.$/, "");
}

/** An ApiError as a VoiceError; anything else unchanged. */
export function voiceError(error: unknown): unknown {
  if (!(error instanceof ApiError) || error.kind === "aborted") return error;
  if (error.status === 409) return new VoiceError(reason(error), true);
  if (error.status === 413) return new VoiceError("That's too long for one go.", false);
  if (error.status === 415) return new VoiceError("This recording format isn't supported.", false);
  if (error.kind === "network" || error.kind === "timeout") return new VoiceError(error.message, false);
  return new VoiceError(reason(error), false);
}

export function voiceApi(request: RequestFn, raw: RawFn) {
  return {
    async voiceSettings(signal?: AbortSignal): Promise<VoiceSettings> {
      return parseVoiceSettings(await request("GET", "/v1/voice/settings", undefined, signal));
    },

    async setVoiceSettings(patch: VoicePatch): Promise<VoiceSettings> {
      const body: Record<string, unknown> = {};
      if (patch.transcriptionConnectionId !== undefined) body.transcription_connection_id = patch.transcriptionConnectionId;
      if (patch.speechConnectionId !== undefined) body.speech_connection_id = patch.speechConnectionId;
      if (patch.voice !== undefined) body.voice = patch.voice;
      if (patch.readRepliesAloud !== undefined) body.read_replies_aloud = patch.readRepliesAloud;
      try {
        return parseVoiceSettings(await request("PUT", "/v1/voice/settings", body));
      } catch (error) {
        throw voiceError(error);
      }
    },

    /** The text of one recording; `spaceId` lets a connection shared with that Space be used. */
    async transcribe(audio: Blob | Uint8Array, mime: string, spaceId: string | null, signal?: AbortSignal): Promise<string> {
      const query = spaceId ? `?space_id=${encodeURIComponent(spaceId)}` : "";
      try {
        const res = await raw("POST", `/v1/voice/transcribe${query}`, { body: audio, contentType: mime, accept: "application/json", timeoutMs: 180_000, signal });
        const data: unknown = JSON.parse(new TextDecoder().decode(res.bytes));
        if (!isObject(data) || typeof data.text !== "string") throw new ApiError("protocol", "POST /v1/voice/transcribe did not return { text }.");
        return data.text;
      } catch (error) {
        throw voiceError(error);
      }
    },

    /** MP3 bytes of `text` read aloud. */
    async speak(text: string, spaceId: string | null, signal?: AbortSignal, automaticRevision?: number): Promise<Uint8Array> {
      const body = new TextEncoder().encode(JSON.stringify({ text, space_id: spaceId ?? undefined, automatic_revision: automaticRevision }));
      try {
        const res = await raw("POST", "/v1/voice/speech", { body, contentType: "application/json", accept: "audio/mpeg", timeoutMs: 120_000, signal });
        return res.bytes;
      } catch (error) {
        if (automaticRevision !== undefined && error instanceof ApiError && error.status === 403) {
          throw new VoiceError("Automatic reading is no longer allowed.", false, true);
        }
        throw voiceError(error);
      }
    },
  };
}
