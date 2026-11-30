// Voice in the app (real NSH engine, fake server, stand-in microphone):
// dictation inserts into the draft and never sends; Cancel and a
// conversation switch insert nothing; without a speech to text connection
// it says so and records nothing; Read aloud asks the server for the
// message's text and stops on a second press; agent replies are read aloud
// only when opted in, and only new ones; the web app's Settings explain
// where recording works.

import { expect, open, test } from "nsh/test";
import { BASE, TOKENS, header, world } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";
import { BRIDGE, BRIDGE_TOKEN, bridgeEnv, fakeBridge } from "../../device/test/fakeBridge";

type F = ReturnType<typeof world>;
type Req = { method: string; url: string; headers: unknown; body?: string | null };

function voiceWorld(opts: { stt?: boolean; tts?: boolean; auto?: boolean } = {}) {
  const f = world();
  const calls: { path: string; query: string; body: string | null; type: string | undefined }[] = [];
  const settings = {
    transcription: { connection_id: null, effective: opts.stt === false ? null : { connection_id: "pc-stt", name: "Whisper", model: "whisper-1", owned: true } },
    speech: { connection_id: null, effective: opts.tts === false ? null : { connection_id: "pc-tts", name: "Voice", model: "tts-1", owned: true } },
    voice: null, default_voice: "alloy", read_replies_aloud: opts.auto === true,
    max_recording_seconds: 300, max_audio_bytes: 20971520, max_speech_chars: 4096,
  };
  const network = { ...f.network } as Record<string, (req: Req) => unknown>;
  for (const method of ["GET", "POST", "PUT"]) {
    const next = network[`${method} ${BASE}/v1/*`]!;
    network[`${method} ${BASE}/v1/*`] = (req: Req) => {
      const u = new URL(req.url);
      if (!u.pathname.startsWith("/v1/voice/")) return next(req);
      calls.push({ path: u.pathname, query: u.search, body: req.body ?? null, type: header(req as never, "content-type") });
      if (u.pathname === "/v1/voice/settings") {
        if (method === "PUT") Object.assign(settings, { read_replies_aloud: JSON.parse(req.body!).read_replies_aloud ?? settings.read_replies_aloud });
        return { status: 200, body: settings };
      }
      if (u.pathname === "/v1/voice/transcribe") return { status: 200, body: { text: "dictated words" } };
      if (u.pathname === "/v1/voice/speech") return { status: 200, headers: { "content-type": "audio/mpeg" }, body: "ID3fake" };
      return { status: 404, body: { error: "no" } };
    };
  }
  return { f, network, calls, settings };
}

async function inChat(w: ReturnType<typeof voiceWorld>) {
  const app = await open("./Voice.fixture.tsx", { modules: launched(), network: w.network as any, platform: "linux", width: 1200, height: 800 });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:chat-view");
  return app;
}

/** An agent reply already in Alice's Chat before she opens it. */
function seedChat(w: ReturnType<typeof voiceWorld>, text: string) {
  if (!w.f.state.events.has("chat:alice")) w.f.state.events.set("chat:alice", []);
  w.f.post("chat:alice", { kind: "agent", actor: "agent", text });
}

const chatPosts = (f: F) => f.posts().filter((p) => p.path.startsWith("/v1/chat/"));
const voiceCalls = (w: ReturnType<typeof voiceWorld>, path: string) => w.calls.filter((c) => c.path === path);

test("dictation inserts into the draft and never sends; Cancel inserts nothing", async () => {
  const w = voiceWorld();
  const app = await inChat(w);
  await app.type("id:composer", "Hello");
  await app.press("id:dictate");
  await app.waitFor("id:dictation-time");
  expect(app.shows("id:dictation-done")).toBe(true);
  await app.press("id:dictation-done");
  await app.waitUntil(() => app.value("id:composer") === "Hello dictated words");
  expect(app.shows("id:dictation")).toBe(false);
  const sent = voiceCalls(w, "/v1/voice/transcribe");
  expect(sent).toHaveLength(1);
  expect(sent[0]!.type).toBe("audio/webm");
  expect(sent[0]!.query).toBe(""); // personal Chat: no Space scope
  await app.wait(300);
  expect(chatPosts(w.f)).toHaveLength(0); // nothing was sent

  // Cancel while recording: no transcription, the draft as it was.
  await app.press("id:dictate");
  await app.waitFor("id:dictation-cancel");
  await app.press("id:dictation-cancel");
  await app.waitUntil(() => !app.shows("id:dictation"));
  expect(voiceCalls(w, "/v1/voice/transcribe")).toHaveLength(1);
  expect(app.value("id:composer")).toBe("Hello dictated words");
});

test("without a speech to text connection the mic says so and records nothing", async () => {
  const w = voiceWorld({ stt: false });
  const app = await inChat(w);
  await app.waitUntil(() => voiceCalls(w, "/v1/voice/settings").length > 0);
  await app.press("id:dictate");
  await app.waitFor("id:dictation-setup");
  expect(app.texts().join(" ")).toContain("Dictation isn't set up yet.");
  expect(voiceCalls(w, "/v1/voice/transcribe")).toHaveLength(0);
  await app.press("id:dictation-setup");
  await app.waitFor("id:speech-to-text-settings");
});

test("Read aloud speaks a message and stops on a second press; replies are read only when opted in", async () => {
  const w = voiceWorld();
  seedChat(w, "An **earlier** reply");
  const app = await inChat(w);
  await app.waitFor("text:An earlier reply");
  const id = w.f.state.events.get("chat:alice")!.at(-1)!.id;
  await app.wait(300);
  expect(voiceCalls(w, "/v1/voice/speech")).toHaveLength(0); // history is never read by itself

  await app.press(`id:read-aloud:${id}`);
  await app.waitUntil(() => voiceCalls(w, "/v1/voice/speech").length === 1);
  expect(JSON.parse(voiceCalls(w, "/v1/voice/speech")[0]!.body!)).toEqual({ text: "An earlier reply" });
  await app.waitFor("label:Stop reading aloud");
  await app.press(`id:read-aloud:${id}`);
  await app.waitFor("label:Read this message aloud");

  // Off by default: a new reply isn't read.
  await app.type("id:composer", "first");
  await app.press("id:send");
  await app.waitFor("text:(agent) re: first");
  await app.wait(300);
  expect(voiceCalls(w, "/v1/voice/speech")).toHaveLength(1);
});

test("with the opt-in, only new agent replies in the open conversation are read aloud", async () => {
  const w = voiceWorld({ auto: true });
  seedChat(w, "Old reply");
  const app = await inChat(w);
  await app.waitFor("text:Old reply");
  await app.wait(300);
  expect(voiceCalls(w, "/v1/voice/speech")).toHaveLength(0);
  await app.type("id:composer", "second");
  await app.press("id:send");
  await app.waitUntil(() => voiceCalls(w, "/v1/voice/speech").length === 1);
  expect(JSON.parse(voiceCalls(w, "/v1/voice/speech")[0]!.body!).text).toBe("(agent) re: second");
});

test("Settings › Voice: the desktop app says where recording works, and the reply opt-in saves", async () => {
  const w = voiceWorld();
  // An unpackaged UI: no stand-in microphone and no launcher, so it can't record.
  const app = await open("../../../App.tsx", { modules: launched(), network: w.network as any, platform: "linux", width: 1200, height: 800 });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:chat-view");
  expect(app.shows("id:dictate")).toBe(false); // no mic where it can't record

  if (!app.shows("id:nav-settings:speech-to-text")) await app.press("id:nav-settings");
  await app.press("id:nav-settings:speech-to-text");
  await app.waitFor("id:speech-to-text-settings");
  expect(app.texts().join(" ")).toContain("Recording needs the installed Metro app");
  expect(app.texts().join(" ")).toContain("Whisper · whisper-1");
  expect(app.shows("id:stt-test")).toBe(false);

  await app.press("id:nav-settings:text-to-speech");
  await app.waitFor("id:tts-auto");
  await app.press("id:tts-auto");
  await app.waitUntil(() => w.settings.read_replies_aloud === true);
  const put = w.calls.filter((c) => c.path === "/v1/voice/settings" && c.body).at(-1)!;
  expect(JSON.parse(put.body!)).toEqual({ read_replies_aloud: true });
});

/** The app as installed: the launcher's bridge records; `refuse` makes it say why it can't. */
function withLauncher(w: ReturnType<typeof voiceWorld>, refuse?: { status: number; code: string; message: string }) {
  const b = fakeBridge(w.f);
  const mic: { path: string; body: unknown; auth: string | undefined }[] = [];
  const base = b.network[`POST ${BRIDGE}/v1/*`]!;
  b.network[`POST ${BRIDGE}/v1/*`] = (req: Req) => {
    const path = new URL(req.url).pathname;
    if (!path.startsWith("/v1/mic/")) return base(req as never);
    mic.push({ path, body: req.body ? JSON.parse(req.body) : null, auth: header(req as never, "authorization") });
    if (refuse) return { status: refuse.status, body: { error: { code: refuse.code, message: refuse.message } } };
    if (path === "/v1/mic/start") return { status: 200, body: { recording: "rec-1", max_seconds: 600, rate: 16000 } };
    if (path === "/v1/mic/stop") return { status: 200, headers: { "content-type": "audio/wav" }, body: "RIFF$fakeWAVEfmt " };
    return { status: 204, body: "" };
  };
  return { network: { ...w.network, ...b.network } as any, mic };
}

async function signedIn(network: unknown) {
  const app = await open("../../../App.tsx", { modules: bridgeEnv() as any, network: network as any, platform: "linux", width: 1200, height: 800 });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:chat-view");
  return app;
}

test("the installed desktop app records through its launcher and uploads a WAV", async () => {
  const w = voiceWorld();
  const l = withLauncher(w);
  const app = await signedIn(l.network);
  await app.press("id:dictate");
  await app.waitFor("id:dictation-time");
  await app.press("id:dictation-cancel");
  await app.waitUntil(() => l.mic.some((m) => m.path === "/v1/mic/cancel"));
  expect(l.mic.find((m) => m.path === "/v1/mic/cancel")!.body).toEqual({ recording: "rec-1" });

  await app.press("id:dictate");
  await app.waitFor("id:dictation-done");
  await app.press("id:dictation-done");
  await app.waitUntil(() => app.value("id:composer") === "dictated words");
  expect(l.mic.every((m) => m.auth === `Bearer ${BRIDGE_TOKEN}`)).toBe(true);
  expect(l.mic.find((m) => m.path === "/v1/mic/stop")!.body).toEqual({ recording: "rec-1" });
  const sent = voiceCalls(w, "/v1/voice/transcribe");
  expect(sent).toHaveLength(1);
  expect(sent[0]!.type).toBe("audio/wav");
});

test("a refused or missing microphone says so in the composer, and nothing is uploaded", async () => {
  const w = voiceWorld();
  const l = withLauncher(w, { status: 403, code: "mic_denied", message: "Metro isn't allowed to use the microphone. Allow it in your system's privacy settings, then try again." });
  const app = await signedIn(l.network);
  await app.press("id:dictate");
  await app.waitFor("id:dictation-error");
  expect(app.texts().join(" ")).toContain("Metro isn't allowed to use the microphone");
  expect(voiceCalls(w, "/v1/voice/transcribe")).toHaveLength(0);
  await app.press("id:dictation-dismiss");
  await app.waitUntil(() => !app.shows("id:dictation"));
});
