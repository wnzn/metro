// Adding voice connections (real NSH engine, fake server, fake desktop
// bridge): Settings › Voice lists the three ways this server offers (OpenAI,
// a custom endpoint the server calls, a server on this computer) and opens
// each one's form in Model connections. A custom endpoint with nothing
// approved says the operator approves it and points to this computer; a
// server on this computer is set up in-app with an optional key and a model
// typed by hand when it lists none; the web app says that way is in the
// desktop app. Each connection is tested from Voice, through whichever way
// it connects. Fake keys only.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, TOKENS, VOICE_PROVIDERS, world } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";
import { BRIDGE, BRIDGE_DEVICE_SECRET, bridgeEnv, fakeBridge } from "../../device/test/fakeBridge";

type F = ReturnType<typeof world>;
type Req = { method: string; url: string; headers: unknown; body?: string | null };

const VOICE_KEY = "sk-voice-fixture-not-real-123456";
const KINDS = ["device-openai-compatible", "device-systemone", "device-embeddings", "device-transcription", "device-speech"];

/** A world offering the voice ways, with Voice settings and the voice endpoints stubbed. */
function voiceWorld(opts: { approved?: string[] } = {}) {
  const f = world();
  f.state.extraProviders = [...VOICE_PROVIDERS];
  if (opts.approved) f.state.allowedBaseUrls = opts.approved;
  const chosen = { transcription: null as string | null, speech: null as string | null };
  const voice: { method: string; path: string; body: unknown }[] = [];
  const effective = (cap: "transcription" | "speech") => {
    const all = [...f.state.connections.values()].filter((c) => c.owner === "alice" && c.capability === cap && c.model);
    const c = all.find((x) => x.id === chosen[cap]) ?? all.find((x) => x.is_default) ?? null;
    return c ? { connection_id: c.id, name: c.name, model: c.model, owned: true } : null;
  };
  const settings = () => ({
    transcription: { connection_id: chosen.transcription, effective: effective("transcription") },
    speech: { connection_id: chosen.speech, effective: effective("speech") },
    voice: null, default_voice: "alloy", read_replies_aloud: false, automatic_revision: 1,
    max_recording_seconds: 300, max_audio_bytes: 20971520, max_speech_chars: 4096,
  });
  const network = { ...f.network } as Record<string, (req: Req) => unknown>;
  for (const method of ["GET", "POST", "PUT"]) {
    const next = network[`${method} ${BASE}/v1/*`]!;
    network[`${method} ${BASE}/v1/*`] = (req: Req) => {
      const u = new URL(req.url);
      if (!u.pathname.startsWith("/v1/voice/")) return next(req);
      const body = req.body ? JSON.parse(req.body) : null;
      voice.push({ method, path: u.pathname, body });
      if (u.pathname === "/v1/voice/settings") {
        if (method === "PUT") {
          if (body.transcription_connection_id !== undefined) chosen.transcription = body.transcription_connection_id;
          if (body.speech_connection_id !== undefined) chosen.speech = body.speech_connection_id;
        }
        return { status: 200, body: settings() };
      }
      if (u.pathname === "/v1/voice/speech") return { status: 200, headers: { "content-type": "audio/mpeg" }, body: "ID3fake" };
      return { status: 404, body: { error: "no" } };
    };
  }
  return { f, network, voice, chosen };
}

async function signIn(app: App) {
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:nav-settings");
}

/** The installed app: its launcher's bridge runs voice servers on this computer. */
async function packaged(w: ReturnType<typeof voiceWorld>) {
  const b = fakeBridge(w.f, { kinds: KINDS });
  const app = await open("../../../App.tsx", { modules: bridgeEnv() as any, network: { ...w.network, ...b.network } as any, platform: "linux", width: 1280, height: 900 });
  await signIn(app);
  return { app, b };
}

async function voicePage(app: App, page: "speech-to-text" | "text-to-speech") {
  if (!app.shows(`id:nav-settings:${page}`)) await app.press("id:nav-settings");
  await app.press(`id:nav-settings:${page}`);
  await app.waitFor(`id:${page}-settings`);
}

const text = (app: App) => app.texts().join(" | ");
const connectionNamed = (f: F, name: string) => [...f.state.connections.values()].find((c) => c.name === name)!;

test("Speech to text lists all three ways; a server on this computer is set up in-app with no key and a typed model", async () => {
  const w = voiceWorld();
  const { app, b } = await packaged(w);
  b.state.noListing = true; // many voice servers don't list models
  await voicePage(app, "speech-to-text");
  await app.waitFor("id:stt-ways");
  expect(app.shows("id:stt-add-openai")).toBe(true);
  expect(app.shows("id:stt-add-custom")).toBe(true);
  expect(app.shows("id:stt-add-device")).toBe(true);
  expect(text(app)).toContain("A local Whisper server, such as http://localhost:8000/v1.");

  // On this computer: the form in Model connections, then setup here.
  await app.press("id:stt-add-device");
  await app.waitFor("id:device-form");
  expect(text(app)).toContain("On this computer");
  await app.clear("id:provider-name");
  await app.type("id:provider-name", "Desk Whisper");
  await app.press("id:provider-create-device");
  await app.waitFor("id:device-consent");
  const c = connectionNamed(w.f, "Desk Whisper");
  expect(c.provider_id).toBe("device-transcription");
  expect(c.capability).toBe("transcription");
  expect(text(app)).toContain("such as a local Whisper server");
  await app.type("id:device-endpoint-url", "http://localhost:8000/v1");
  await app.press("id:device-consent-agree");
  await app.press("id:device-pair");
  await app.waitFor("id:device-credentials");
  expect(b.calls(`/v1/connections/${c.id}/pair`)[0]!.body).toEqual({ kind: "device-transcription", base_url: "http://localhost:8000/v1" });

  // The key is optional.
  await app.press("id:device-no-key");
  await app.press("id:device-save-key");
  await app.waitFor("id:device-models");
  expect(b.state.keys.get(c.id)).toBe(null);

  // Listing failed: the model is typed by hand.
  await app.waitFor("id:device-models-error");
  expect(text(app)).toContain("Enter a model ID below instead.");
  await app.type("id:device-model-manual", "whisper-1");
  await app.press("id:device-model-add");
  await app.press("id:device-models-save");
  await app.waitFor("id:device-ready");
  expect(b.calls(`/v1/connections/${c.id}/models`, "PUT")[0]!.body).toEqual({ models: ["whisper-1"] });

  // It's tested where it's used.
  expect(app.shows("id:device-test")).toBe(false);
  await app.press("id:device-voice-test");
  await app.waitFor("id:speech-to-text-settings");
  // The device token stays between the bridge and the server.
  expect(text(app)).not.toContain(BRIDGE_DEVICE_SECRET);
  for (const r of app.requests()) if (r.url.startsWith(BASE)) expect(JSON.stringify(r)).not.toContain(BRIDGE_DEVICE_SECRET);
});

test("a custom endpoint with nothing approved explains operator approval and points to this computer", async () => {
  const w = voiceWorld({ approved: [] });
  const { app } = await packaged(w);
  await voicePage(app, "text-to-speech");
  await app.waitFor("id:tts-ways");
  // The server way always appears, saying why it can't be used yet.
  expect(app.shows("id:tts-add-custom")).toBe(true);
  expect(text(app)).toContain("Your operator has to approve its URL first, and none is approved yet");
  await app.press("id:tts-add-custom");
  await app.waitFor("id:server-form");
  await app.waitFor("id:provider-no-approved-endpoint");
  expect(text(app)).toContain("your server operator has to approve its exact URL first");
  expect(app.shows("id:provider-base-url")).toBe(false);
  expect(app.enabled("id:provider-save")).toBe(false);
  expect(w.f.posts().filter((p) => p.path === "/v1/providers")).toHaveLength(0);

  // Use this computer instead: the device way's form, of the same capability.
  await app.press("id:provider-use-device");
  await app.waitFor("id:device-form");
  await app.press("id:provider-create-device");
  await app.waitFor("id:device-consent");
  const c = [...w.f.state.connections.values()].find((x) => x.provider_id === "device-speech")!;
  expect(c.capability).toBe("speech");
  expect(w.f.posts().filter((p) => p.path === "/v1/providers")).toHaveLength(1);
});

test("OpenAI and an approved custom endpoint are added from Voice and tested there", async () => {
  const w = voiceWorld({ approved: ["http://10.0.0.5:8000/v1"] });
  const app = await open("../../../App.tsx", { modules: launched(), network: w.network as any, platform: "linux", width: 1280, height: 900 });
  await signIn(app);
  await voicePage(app, "speech-to-text");
  await app.waitFor("id:stt-ways");
  expect(text(app)).toContain("An OpenAI-compatible server your operator approved.");

  // OpenAI: a key (stored on the server) and a model.
  await app.press("id:stt-add-openai");
  await app.waitFor("id:server-form");
  await app.clear("id:provider-name");
  await app.type("id:provider-name", "OpenAI Whisper");
  await app.type("id:provider-key", VOICE_KEY);
  await app.type("id:provider-model-id", "whisper-1");
  await app.press("id:provider-model-save");
  await app.press("id:provider-save");
  await app.waitUntil(() => [...w.f.state.connections.values()].some((x) => x.name === "OpenAI Whisper"));
  const openai = connectionNamed(w.f, "OpenAI Whisper");
  expect(openai.provider_id).toBe("openai-transcription");
  expect(openai.key).toBe(VOICE_KEY);
  await app.waitFor(`id:voice-test-section:${openai.id}`);
  expect(text(app)).not.toContain(VOICE_KEY);

  // A custom endpoint the server calls, on the approved URL.
  await app.press(`id:voice-test-open:${openai.id}`);
  await app.waitFor("id:speech-to-text-settings");
  await app.press("id:stt-add-custom");
  await app.waitFor("id:server-form");
  expect(app.shows("id:provider-no-approved-endpoint")).toBe(false);
  expect(app.shows("id:provider-base-url")).toBe(true);
  expect(app.enabled("id:provider-save")).toBe(false);
  await app.type("id:provider-base-url", "http://10.0.0.5:8000/v1/other");
  expect(app.enabled("id:provider-save")).toBe(false);
  await app.press("id:provider-url:http://10.0.0.5:8000/v1");
  await app.clear("id:provider-name");
  await app.type("id:provider-name", "Lab Whisper");
  await app.type("id:provider-model-id", "large-v3");
  await app.press("id:provider-model-save");
  expect(app.enabled("id:provider-save")).toBe(true);
  await app.press("id:provider-save");
  await app.waitUntil(() => [...w.f.state.connections.values()].some((x) => x.name === "Lab Whisper"));
  const custom = connectionNamed(w.f, "Lab Whisper");
  expect(custom.provider_id).toBe("custom-transcription");
  expect(custom.base_url).toBe("http://10.0.0.5:8000/v1");

  // Voice tests the connection chosen there.
  await app.press(`id:voice-test-open:${custom.id}`);
  await app.waitFor("id:speech-to-text-settings");
  await app.press("id:stt-connection");
  await app.press(`id:stt-connection:${custom.id}`);
  await app.waitUntil(() => w.chosen.transcription === custom.id);
  await app.waitFor("id:stt-effective >> text:Lab Whisper · large-v3");
});

test("Play a sample goes through a server on this computer once it's chosen", async () => {
  const w = voiceWorld();
  w.f.addConnection("alice", "openai-speech", "OpenAI voice", "tts-1");
  const desk = w.f.addConnection("alice", "device-speech", "Desk TTS", "kokoro");
  const { app } = await packaged(w);
  await voicePage(app, "text-to-speech");
  await app.press("id:tts-connection");
  await app.press(`id:tts-connection:${desk.id}`);
  await app.waitUntil(() => w.chosen.speech === desk.id);
  await app.waitFor("id:tts-effective >> text:Desk TTS · kokoro");
  await app.press("id:tts-test");
  await app.waitUntil(() => w.voice.some((v) => v.path === "/v1/voice/speech"));
  expect(w.voice.find((v) => v.path === "/v1/voice/speech")!.body).toEqual({ text: "Hello! This is how Metro reads messages aloud." });
});

test("the web app lists the way on this computer as available in the desktop app", async () => {
  const w = voiceWorld();
  const modules = { process: { "default.env": { METRO_TEST_WEB_ORIGIN: BASE } } } as any;
  const app = await open("../../../App.tsx", { network: w.network as any, platform: "web", modules, width: 1200, height: 800 });
  await app.waitFor("id:access-token");
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:nav-settings");
  await voicePage(app, "text-to-speech");
  await app.waitFor("id:tts-ways");
  expect(app.shows("id:tts-add-openai")).toBe(true);
  expect(app.shows("id:tts-add-custom")).toBe(true);
  expect(app.shows("id:tts-add-device")).toBe(false);
  await app.waitFor("id:tts-device-desktop-only");
  expect(text(app)).toContain("On This Computer | A local text to speech server, such as http://localhost:8000/v1. Metro reaches it from this computer while Metro is open; any key stays here. | Available in the desktop app");

  // In Model connections the way is listed too, and says the same.
  await app.press("id:nav-settings:providers");
  await app.press("id:provider-picker");
  await app.press("id:provider-capability:speech");
  await app.waitFor("id:provider:device-speech");
  expect(app.shows("id:provider:device-openai-compatible")).toBe(false);
  expect(text(app)).toContain("Text to Speech on This Computer");
  await app.press("id:provider:device-speech");
  await app.waitFor("id:device-form-desktop-only");
  expect(app.shows("id:provider-create-device")).toBe(false);
});
