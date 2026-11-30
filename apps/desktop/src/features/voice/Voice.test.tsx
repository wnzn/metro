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
import { browserRecorder } from "./voiceState";
import { cleanVoiceFiles, voiceScratchDir } from "./voiceFiles";

type F = ReturnType<typeof world>;
type Req = { method: string; url: string; headers: unknown; body?: string | null };

function voiceWorld(opts: { stt?: boolean; tts?: boolean; auto?: boolean; unsupported?: boolean } = {}) {
  const f = world();
  const calls: { path: string; query: string; body: string | null; type: string | undefined }[] = [];
  const settings = {
    transcription: { connection_id: null, effective: opts.stt === false ? null : { connection_id: "pc-stt", name: "Whisper", model: "whisper-1", owned: true } },
    speech: { connection_id: null, effective: opts.tts === false ? null : { connection_id: "pc-tts", name: "Voice", model: "tts-1", owned: true } },
    voice: null, default_voice: "alloy", read_replies_aloud: opts.auto === true,
    automatic_revision: 1,
    max_recording_seconds: 300, max_audio_bytes: 20971520, max_speech_chars: 4096,
  };
  const heldSpeech: (() => void)[] = [];
  let holdSpeech = false;
  const heldTranscription: (() => void)[] = [];
  let holdTranscription = false;
  const providerSpeech: string[] = [];
  const network = { ...f.network } as Record<string, (req: Req) => unknown>;
  for (const method of ["GET", "POST", "PUT"]) {
    const next = network[`${method} ${BASE}/v1/*`]!;
    network[`${method} ${BASE}/v1/*`] = (req: Req) => {
      const u = new URL(req.url);
      if (!u.pathname.startsWith("/v1/voice/")) return next(req);
      calls.push({ path: u.pathname, query: u.search, body: req.body ?? null, type: header(req as never, "content-type") });
      if (u.pathname === "/v1/voice/settings") {
        if (opts.unsupported) return { status: 404, body: { error: "not found" } };
        if (method === "PUT") Object.assign(settings, {
          read_replies_aloud: JSON.parse(req.body!).read_replies_aloud ?? settings.read_replies_aloud,
          automatic_revision: settings.automatic_revision + 1,
        });
        return { status: 200, body: { ...settings } };
      }
      if (u.pathname === "/v1/voice/transcribe") {
        const answer = { status: 200, body: { text: "dictated words" } };
        if (holdTranscription) return new Promise((resolve) => heldTranscription.push(() => resolve(answer)));
        return answer;
      }
      if (u.pathname === "/v1/voice/speech") {
        const r = JSON.parse(req.body!);
        if (r.automatic_revision !== undefined && (!settings.read_replies_aloud || r.automatic_revision !== settings.automatic_revision)) {
          return { status: 403, body: { error: "Automatic reading is off or its settings have changed", code: "voice_automatic_stale" } };
        }
        providerSpeech.push(r.text);
        const answer = { status: 200, headers: { "content-type": "audio/mpeg" }, body: "ID3fake" };
        if (holdSpeech) return new Promise((resolve) => heldSpeech.push(() => resolve(answer)));
        return answer;
      }
      return { status: 404, body: { error: "no" } };
    };
  }
  return { f, network, calls, settings, heldSpeech, providerSpeech, heldTranscription,
    hold: (on = true) => { holdSpeech = on; }, holdTranscription: () => { holdTranscription = true; } };
}

async function inChat(w: ReturnType<typeof voiceWorld>, width = 1200, storage?: Record<string, string>) {
  const app = await open("./Voice.fixture.tsx", { modules: launched(), network: w.network as any, platform: "linux", width, height: 800, storage });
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
  await app.waitFor("id:dictation-record");
  expect(app.texts().join(" ")).toContain("when you press Transcribe or reach the time limit");
  expect(app.shows("id:dictation-time")).toBe(false);
  await app.press("id:dictation-record");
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
  await app.press("id:dictation-record");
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

test("an older server does not offer capture in the composer or Settings", async () => {
  const w = voiceWorld({ unsupported: true });
  const l = withLauncher(w);
  const app = await signedIn(l.network);
  await app.press("id:dictate");
  await app.waitFor("id:dictation-error");
  await app.waitUntil(() => voiceCalls(w, "/v1/voice/settings").length > 0);
  await app.press("id:dictate");
  expect(app.texts().join(" ")).toContain("A server with voice support is required.");
  expect(app.shows("id:dictation-record")).toBe(false);
  await voiceSettingsPage(app, "speech-to-text");
  await expect(app.press("id:stt-test")).rejects.toMatchObject({ code: "ERR_NSH_TEST_DISABLED" });
  expect(l.mic).toHaveLength(0);
  expect(voiceCalls(w, "/v1/voice/transcribe")).toHaveLength(0);
});

test("dictation discloses and uses automatic upload at the recording limit", async () => {
  const w = voiceWorld();
  w.settings.max_recording_seconds = 1;
  const app = await inChat(w);
  await app.press("id:dictate");
  await app.waitFor("id:dictation-consent-cancel");
  await app.press("id:dictation-consent-cancel");
  expect(voiceCalls(w, "/v1/voice/transcribe")).toHaveLength(0);
  await app.press("id:dictate");
  await app.press("id:dictation-record");
  await app.waitUntil(() => app.value("id:composer") === "dictated words");
  expect(voiceCalls(w, "/v1/voice/transcribe")).toHaveLength(1);
  expect(chatPosts(w.f)).toHaveLength(0);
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
  await app.wait(1800); // finish the first checked transcript after voice settings have loaded
  expect(voiceCalls(w, "/v1/voice/speech")).toHaveLength(0);
  await app.type("id:composer", "second");
  await app.press("id:send");
  await app.waitUntil(() => voiceCalls(w, "/v1/voice/speech").length === 1);
  expect(JSON.parse(voiceCalls(w, "/v1/voice/speech")[0]!.body!).text).toBe("(agent) re: second");
});

test("opening Settings cancels delayed automatic speech and hidden replies stay history", async () => {
  const w = voiceWorld({ auto: true });
  const app = await inChat(w);
  w.hold();
  await app.wait(1800);
  seedChat(w, "Visible reply");
  const first = app.wait(2500);
  await pollDriver(() => w.heldSpeech.length === 1);
  const opening = app.press("id:nav-settings");
  await pollDriver(() => app.shows("id:settings-dialog"));
  w.heldSpeech[0]!();
  await Promise.all([first, opening]);
  seedChat(w, "Reply under Settings");
  await app.wait(1800);
  expect(voiceCalls(w, "/v1/voice/speech")).toHaveLength(1);
  await app.press("id:settings-close");
  await app.waitFor("text:Reply under Settings");
  expect(app.shows("label:Stop reading aloud")).toBe(false);
  expect(app.shows("label:Preparing audio. Stop")).toBe(false);
  await app.wait(1800);
  seedChat(w, "After Settings");
  const second = app.wait(2500);
  await pollDriver(() => w.heldSpeech.length === 2);
  expect(JSON.parse(voiceCalls(w, "/v1/voice/speech")[1]!.body!).text).toBe("After Settings");
  const inactive = app.setLifecycle("inactive");
  await pollDriver(() => !app.shows("label:Preparing audio. Stop"));
  w.heldSpeech[1]!();
  await Promise.all([second, inactive]);
  await app.setLifecycle("active");
  expect(app.shows("label:Stop reading aloud")).toBe(false);
  if (!app.shows("id:nav-settings:text-to-speech")) await app.press("id:nav-settings");
  await app.press("id:nav-settings:text-to-speech");
  await app.press("id:tts-auto");
  await app.waitUntil(() => w.settings.read_replies_aloud === false);
  await app.press("id:settings-close");
  await app.wait(1800);
  seedChat(w, "Opted out");
  await app.waitFor("text:Opted out");
  expect(voiceCalls(w, "/v1/voice/speech")).toHaveLength(2);
});

for (const [place, expanded] of [["Chat", false], ["Space", false], ["Chat", true], ["Space", true]] as const) {
  // Expanded: a wide window whose inspector the Web tab's saved Expand fills
  // over the transcript; it covers the transcript as the narrow sheet does.
  test(`${expanded ? "wide expanded" : "narrow Linux"} inspector fences delayed speech and does not read covered ${place} replies`, async () => {
    const w = voiceWorld({ auto: true });
    const app = await inChat(w, expanded ? 1280 : 900, expanded ? { "metro.layout.inspector.expanded": "on" } : undefined);
    if (place === "Space") {
      await app.press("id:space:acme");
      await app.waitFor("text:hello from bob in acme");
    }
    if (expanded) {
      // Open beside the transcript on another tab: not covering yet.
      await app.press("id:inspector-toggle");
      await app.waitFor("id:inspector");
      await app.press("id:inspector-tab:context");
    }
    const reply = (text: string) => place === "Chat" ? seedChat(w, text)
      : w.f.post("acme/lobby", { kind: "agent", actor: "agent", text });
    await app.wait(3200); // checked history, not the first reply after opening
    w.hold();
    reply("Visible, waiting for audio");
    const waiting = app.wait(2400);
    await pollDriver(() => w.heldSpeech.length === 1);
    const cover = app.press(expanded ? "id:inspector-tab:web" : "id:inspector-toggle");
    await pollDriver(() => app.shows(expanded ? "id:inspector-web" : "id:inspector-sheet"));
    const before = voiceCalls(w, "/v1/voice/settings").length;
    w.heldSpeech[0]!();
    w.hold(false);
    await Promise.all([waiting, cover]);
    expect(voiceCalls(w, "/v1/voice/settings")).toHaveLength(before); // no playback verification for the abandoned response
    expect(app.shows("text:Visible, waiting for audio")).toBe(false);
    expect(app.shows("id:composer")).toBe(true);

    reply("Arrived under the inspector");
    await app.wait(2500);
    expect(w.providerSpeech).toEqual(["Visible, waiting for audio"]);
    await app.press(expanded ? "id:inspector-tab:context" : "id:inspector-sheet-close");
    await app.waitFor("text:Arrived under the inspector");
    expect(app.shows("label:Preparing audio. Stop")).toBe(false);
    expect(app.shows("label:Stop reading aloud")).toBe(false);
    await app.wait(1800); // take a fresh checked baseline without replaying
    expect(w.providerSpeech).toEqual(["Visible, waiting for audio"]);
    reply("Visible after uncovering");
    await app.waitFor("label:Stop reading aloud");
    expect(w.providerSpeech).toEqual(["Visible, waiting for audio", "Visible after uncovering"]);
  }, 30_000);
}

async function voiceSettingsPage(app: Awaited<ReturnType<typeof inChat>>, page: "speech-to-text" | "text-to-speech") {
  if (!app.shows(`id:nav-settings:${page}`)) await app.press("id:nav-settings");
  await app.press(`id:nav-settings:${page}`);
  await app.waitFor(`id:${page}-settings`);
}

test("another client can turn off automatic speech without disabling manual Read aloud", async () => {
  const w = voiceWorld({ auto: true });
  const reader = await inChat(w);
  const settings = await inChat(w);
  await voiceSettingsPage(settings, "text-to-speech");
  await reader.wait(1800);
  w.hold();
  seedChat(w, "Pending reply");
  const waiting = reader.wait(3000);
  await pollDriver(() => w.heldSpeech.length === 1);
  const optOut = settings.press("id:tts-auto");
  await pollDriver(() => !w.settings.read_replies_aloud);
  // A successful response already on its way to the reader must be checked again.
  w.hold(false);
  w.heldSpeech[0]!();
  await Promise.all([waiting, optOut]);
  expect(reader.shows("label:Stop reading aloud")).toBe(false);
  expect(reader.shows("label:Preparing audio. Stop")).toBe(false);
  expect(w.providerSpeech).toEqual(["Pending reply"]);

  seedChat(w, "After opt-out");
  await reader.waitFor("text:After opt-out");
  await reader.wait(1600);
  expect(w.providerSpeech).toEqual(["Pending reply"]);
  const id = w.f.state.events.get("chat:alice")!.at(-1)!.id;
  await reader.press(`id:read-aloud:${id}`);
  await reader.waitFor("label:Stop reading aloud");
  expect(w.providerSpeech).toEqual(["Pending reply", "After opt-out"]);
  expect(JSON.parse(voiceCalls(w, "/v1/voice/speech").at(-1)!.body!)).toEqual({ text: "After opt-out" });
});

// A pending fake response can hold up a driver step; poll its mirrored state
// while the wait and the action that invalidates the request are both running.
async function pollDriver(predicate: () => boolean) {
  const deadline = Date.now() + 5_000;
  while (!predicate()) {
    if (Date.now() > deadline) throw Error(`Condition not reached: ${predicate}`);
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}

test("off-screen Chat replies caught up on return are not read", async () => {
  const w = voiceWorld({ auto: true });
  const app = await inChat(w);
  await app.press("id:nav-archive");
  seedChat(w, "While away");
  await app.press("id:nav-chat");
  await app.waitFor("text:While away");
  expect(voiceCalls(w, "/v1/voice/speech")).toHaveLength(0);
  await app.wait(1800);
  seedChat(w, "Now on screen");
  await app.waitUntil(() => voiceCalls(w, "/v1/voice/speech").length === 1);
  expect(JSON.parse(voiceCalls(w, "/v1/voice/speech")[0]!.body!).text).toBe("Now on screen");
});

test("Space speech has the exact room's scope and stops on access loss", async () => {
  const w = voiceWorld({ auto: true });
  const app = await inChat(w);
  await app.press("id:space:acme");
  await app.waitFor("text:hello from bob in acme");
  await app.wait(3200);
  w.f.post("acme/lobby", { kind: "agent", actor: "agent", text: "Room reply" });
  await app.waitFor("label:Stop reading aloud");
  const calls = voiceCalls(w, "/v1/voice/speech");
  expect(calls).toHaveLength(1);
  expect(JSON.parse(calls[0]!.body!)).toEqual({ text: "Room reply", space_id: "acme", automatic_revision: 1 });
  w.f.state.spaces.get("acme")!.members.delete("alice");
  await app.waitFor("id:chat-view");
  expect(app.shows("label:Stop reading aloud")).toBe(false);
  expect(voiceCalls(w, "/v1/voice/speech")).toHaveLength(1);
});

test("MediaRecorder releases every track once on start, runtime and stop failures", async () => {
  for (const failure of ["start", "runtime", "stop", "cancel", "done"]) {
    const stopped = [0, 0];
    let current: FakeRecorder | undefined;
    class FakeRecorder {
      state = "inactive";
      mimeType = "audio/webm";
      ondataavailable: ((e: { data: Blob }) => void) | null = null;
      onstop: (() => void) | null = null;
      onerror: (() => void) | null = null;
      constructor() { current = this; }
      start() { if (failure === "start") throw Error("start"); this.state = "recording"; }
      stop() {
        if (failure === "stop") throw Error("stop");
        this.state = "inactive";
        this.ondataavailable?.({ data: new Blob(["audio"]) });
        this.onstop?.();
      }
    }
    const start = () => browserRecorder({
      MediaRecorder: FakeRecorder,
      navigator: { mediaDevices: { getUserMedia: async () => ({
        getTracks: () => stopped.map((_, i) => ({ stop: () => { stopped[i] = stopped[i]! + 1; } })),
      }) } },
    });
    if (failure === "start") await expect(start()).rejects.toMatchObject({ message: "The microphone couldn't be started." });
    else {
      const rec = await start();
      if (failure === "runtime") {
        let error = "";
        rec.onFailure?.((e) => { error = e.message; });
        current!.onerror?.();
        expect(error).toBe("The recording failed.");
      }
      if (failure === "cancel") rec.cancel();
      if (failure === "done") expect((await rec.stop()).data.size).toBe(5);
      else await expect(rec.stop()).rejects.toMatchObject({ message: failure === "cancel" ? "Recording cancelled." : "The recording failed." });
      rec.cancel();
    }
    expect(stopped).toEqual([1, 1]);
  }
});

test("cancelled browser microphone permission releases tracks without starting capture", async () => {
  const controller = new AbortController();
  let releasePermission!: () => void;
  let released = 0;
  let constructed = false;
  class FakeRecorder {
    state = "inactive";
    mimeType = "audio/webm";
    ondataavailable = null;
    onstop = null;
    onerror = null;
    constructor() { constructed = true; }
    start() {}
    stop() {}
  }
  const recording = browserRecorder({
    MediaRecorder: FakeRecorder,
    navigator: { mediaDevices: { getUserMedia: () => new Promise((resolve) => {
      releasePermission = () => resolve({ getTracks: () => [{ stop: () => { released++; } }] });
    }) } },
  }, controller.signal);
  controller.abort();
  releasePermission();
  await expect(recording).rejects.toMatchObject({ message: "Recording cancelled." });
  expect(released).toBe(1);
  expect(constructed).toBe(false);
});

test("voice cleanup checks its directory and removes only old generated regular MP3 files", async () => {
  const suffix = "01234567-abcd-4ef0-a123-456789abcdef.mp3";
  const stale = `deadbeef-${suffix}`;
  const current = `ace01234-${suffix}`;
  const link = `bbbbbbbb-${suffix}`;
  const names = [stale, current, link, "family.mp3", "deadbeef-incorrect.mp3", "../" + stale, stale + ".bak", stale + "\n"];
  expect(voiceScratchDir("/profile", undefined)).toBe(null);
  expect(voiceScratchDir("/profile", "../redirected")).toBe(null);
  expect(voiceScratchDir("/profile", "a".repeat(64) + "\n")).toBe(null);
  const dir = voiceScratchDir("/profile", "a".repeat(64))!;
  expect(dir).not.toBe(voiceScratchDir("/profile", "b".repeat(64)));
  for (const kind of ["private", "public", "link", "file"]) {
    let visited = false;
    const removed: string[] = [];
    await cleanVoiceFiles(dir, "ace01234", {
      lstat: async (path) => ({
        mode: kind === "public" ? 0o755 : 0o700,
        isDirectory: () => path === dir && kind !== "file",
        isSymbolicLink: () => path === `${dir}/${link}` || path === dir && kind === "link",
        isFile: () => path !== dir,
      }),
      readdir: async () => { visited = true; return names; },
      unlink: async (path) => { removed.push(path); },
    }, "linux");
    expect(visited).toBe(kind === "private");
    expect(removed).toEqual(kind === "private" ? [`${dir}/${stale}`] : []);
  }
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

test("Voice Settings does not show another account's picker names or errors after sign-out", async () => {
  const w = voiceWorld();
  const lookup = w.network[`GET ${BASE}/v1/*`]!;
  let failAlice = false;
  w.network[`GET ${BASE}/v1/*`] = (req) => {
    const url = new URL(req.url);
    if (url.pathname !== "/v1/models/available" || url.search !== "?scope=any") return lookup(req);
    if (header(req as never, "authorization") !== `Bearer ${TOKENS.alice}`) {
      return { status: 503, body: { error: "New account list unavailable" } };
    }
    if (failAlice) return { status: 503, body: { error: "Previous account list error" } };
    return { status: 200, body: { models: [{
      connection_id: "alice-voice", name: "Previous account voice",
      model: "previous-account-model", capability: "transcription", owned: false,
    }] } };
  };
  const app = await inChat(w);
  await voiceSettingsPage(app, "speech-to-text");
  await app.press("id:stt-connection");
  await app.waitFor("id:stt-connection:alice-voice");
  await app.keyboard.press("escape");
  failAlice = true;
  await voiceSettingsPage(app, "text-to-speech");
  await app.waitUntil(() => app.texts().join(" ").includes("Previous account list error"));
  await app.press("id:settings-close");
  await app.press("id:account-menu");
  await app.press("id:disconnect");
  await app.waitFor("id:connect-screen");
  await app.type("id:access-token", TOKENS.bob!);
  await app.press("id:connect");
  await app.waitFor("id:chat-view");
  await voiceSettingsPage(app, "speech-to-text");
  await app.waitUntil(() => app.texts().join(" ").includes("New account list unavailable"));
  expect(app.texts().join(" ")).not.toContain("Previous account list error");
  await app.press("id:stt-connection");
  await app.waitFor("text:Your default");
  expect(app.shows("id:stt-connection:alice-voice")).toBe(false);
});

/** The app as installed: the launcher's bridge records; `refuse` makes it say why it can't. */
function withLauncher(w: ReturnType<typeof voiceWorld>, refuse?: { status: number; code: string; message: string }, holdStart = false) {
  const b = fakeBridge(w.f);
  const mic: { path: string; body: unknown; auth: string | undefined }[] = [];
  const permission: (() => void)[] = [];
  const base = b.network[`POST ${BRIDGE}/v1/*`]!;
  b.network[`POST ${BRIDGE}/v1/*`] = (req: Req) => {
    const path = new URL(req.url).pathname;
    if (!path.startsWith("/v1/mic/")) return base(req as never);
    mic.push({ path, body: req.body ? JSON.parse(req.body) : null, auth: header(req as never, "authorization") });
    if (refuse) return { status: refuse.status, body: { error: { code: refuse.code, message: refuse.message } } };
    if (path === "/v1/mic/start") {
      const answer = { status: 200, body: { recording: "rec-1", max_seconds: 600, rate: 16000 } };
      if (holdStart) return new Promise((resolve) => permission.push(() => resolve(answer)));
      return answer;
    }
    if (path === "/v1/mic/stop") return { status: 200, headers: { "content-type": "audio/wav" }, body: "RIFF$fakeWAVEfmt " };
    return { status: 204, body: "" };
  };
  return { network: { ...w.network, ...b.network } as any, mic, permission };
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
  await app.waitFor("id:dictation-record");
  expect(l.mic).toHaveLength(0);
  await app.press("id:dictation-record");
  await app.waitFor("id:dictation-time");
  await app.press("id:dictation-cancel");
  await app.waitUntil(() => l.mic.some((m) => m.path === "/v1/mic/cancel"));
  expect(l.mic.find((m) => m.path === "/v1/mic/cancel")!.body).toEqual({ recording: "rec-1" });

  await app.press("id:dictate");
  await app.press("id:dictation-record");
  await app.waitFor("id:dictation-done");
  await app.press("id:dictation-done");
  await app.waitUntil(() => app.value("id:composer") === "dictated words");
  expect(l.mic.every((m) => m.auth === `Bearer ${BRIDGE_TOKEN}`)).toBe(true);
  expect(l.mic.find((m) => m.path === "/v1/mic/stop")!.body).toEqual({ recording: "rec-1" });
  const sent = voiceCalls(w, "/v1/voice/transcribe");
  expect(sent).toHaveLength(1);
  expect(sent[0]!.type).toBe("audio/wav");
});

test("leaving the Settings test releases a pending or recording mic without uploading", async () => {
  for (const pending of [true, false]) {
    const w = voiceWorld();
    w.settings.max_recording_seconds = 1;
    const l = withLauncher(w, undefined, pending);
    const app = await signedIn(l.network);
    await voiceSettingsPage(app, "speech-to-text");
    const starting = app.press("id:stt-test");
    if (pending) {
      await pollDriver(() => l.permission.length === 1);
      const leaving = app.press("id:nav-settings:text-to-speech");
      await pollDriver(() => app.shows("id:text-to-speech-settings"));
      l.permission[0]!();
      await Promise.all([starting, leaving]);
    } else {
      await starting;
      await app.waitFor("id:stt-test-stop");
      await app.press("id:settings-close");
    }
    await app.waitUntil(() => l.mic.some((m) => m.path === "/v1/mic/cancel"));
    await app.wait(1250);
    expect(l.mic.some((m) => m.path === "/v1/mic/stop")).toBe(false);
    expect(voiceCalls(w, "/v1/voice/transcribe")).toHaveLength(0);
  }
});

test("leaving the Settings test during transcription drops the result", async () => {
  const w = voiceWorld();
  w.holdTranscription();
  const l = withLauncher(w);
  const app = await signedIn(l.network);
  await voiceSettingsPage(app, "speech-to-text");
  await app.press("id:stt-test");
  await app.waitFor("id:stt-test-stop");
  const transcribing = app.press("id:stt-test-stop");
  await pollDriver(() => w.heldTranscription.length === 1);
  const leaving = app.press("id:settings-close");
  await pollDriver(() => !app.shows("id:speech-to-text-settings"));
  await pollDriver(() => l.mic.some((m) => m.path === "/v1/mic/cancel"));
  w.heldTranscription[0]!();
  await Promise.all([transcribing, leaving]);
  await voiceSettingsPage(app, "speech-to-text");
  expect(app.shows("id:stt-test-result")).toBe(false);
  expect(app.shows("id:stt-test-cancel")).toBe(false);
  expect(app.value("id:composer")).toBe("");
});

test("a refused or missing microphone says so in the composer, and nothing is uploaded", async () => {
  const w = voiceWorld();
  const l = withLauncher(w, { status: 403, code: "mic_denied", message: "Metro isn't allowed to use the microphone. Allow it in your system's privacy settings, then try again." });
  const app = await signedIn(l.network);
  await app.press("id:dictate");
  await app.press("id:dictation-record");
  await app.waitFor("id:dictation-error");
  expect(app.texts().join(" ")).toContain("Metro isn't allowed to use the microphone");
  expect(voiceCalls(w, "/v1/voice/transcribe")).toHaveLength(0);
  await app.press("id:dictation-dismiss");
  await app.waitUntil(() => !app.shows("id:dictation"));
});
