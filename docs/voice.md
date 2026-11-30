# Voice: dictation and Read aloud

> Voice is available since Metro 0.7.1. It needs a Metro server
> that supports it; updating the desktop app alone isn't enough.

Metro can turn what you say into text in a message box (**dictation**) and
read messages aloud (**Read aloud**). Both use model connections, like
chat: your own, or one someone shared with you.

## Who hears what

- **Dictation** sends your recording to the speech to text connection's
  endpoint. Only the text comes back, to you.
- **Read aloud** sends the message's text to the text to speech
  connection's endpoint. The audio comes back to you.
- The Metro server does not store, log or index the recording, speech
  request text or generated audio. This does not change how Metro stores
  the original message or a dictated draft you later send.
- Whoever runs the endpoint hears the recording or receives the text:
  OpenAI, your operator's server, the endpoint on your own computer, or,
  for a connection someone shared with you, that person's endpoint or
  computer. The owner of a shared connection can see your requests and may
  also pay for what you use.
- Every voice request goes through the Metro server, whichever option you
  use, including **On this computer**: the server passes the recording or
  text to your computer and the answer back. It holds that job in memory
  only while it's open, and doesn't store it.

## Choose where voice runs

Each kind of connection (speech to text, text to speech) can be added in
one of three ways. They follow the same rules as every other
[model connection](settings.md#which-model-a-run-uses): personal unless you
share them, checked again on every use, and never replaced by another
connection when the one you chose can't be used.

| Option | Where the endpoint runs | URL rule | Key |
| --- | --- | --- | --- |
| **OpenAI** | OpenAI's API, called by the Metro server | OpenAI's own endpoint | Your OpenAI API key, stored encrypted on the server |
| **Custom endpoint** | An OpenAI-compatible server, called by the Metro server | Exactly one of the URLs your operator approved; plain HTTP is allowed if the operator listed it | Optional, stored encrypted on the server |
| **On this computer** (in the source, not released) | An OpenAI-compatible server your computer can reach, called by the Metro desktop app on your computer | `https://`, or plain `http://` only to this computer (`localhost`, `127.0.0.1`, `::1`) | Optional, stored only on your computer |

### OpenAI

*OpenAI speech to text* uses OpenAI's `POST /v1/audio/transcriptions`;
its model starts as `whisper-1`. *OpenAI text to speech* uses
`POST /v1/audio/speech`; its model starts as `gpt-4o-mini-tts`. Both use
your own OpenAI API key, which the server stores encrypted and never shows
again.

### Custom endpoint

*Speech to text on an approved endpoint* and *Text to speech on an approved
endpoint* use an OpenAI-compatible `POST /audio/transcriptions` or
`POST /audio/speech` server, such as a self-hosted Whisper server. The
Metro server calls it, so the base URL must be exactly one of the URLs the
operator listed in `METRO_PROVIDER_ALLOWED_BASE_URLS`
([settings.md](settings.md#operator-settings)). Plain HTTP is allowed when
the operator listed it that way. The key is optional.

**If your operator hasn't approved any URL**, or not the one you need, you
can't use this option. Ask the operator to add the exact base URL (for
example `http://whisper.internal:8000/v1`) to
`METRO_PROVIDER_ALLOWED_BASE_URLS` and restart the server. If the server
runs on your own computer and you just want to use a local speech server,
**On this computer** needs no operator change.

### On this computer

> **In the source, not released.** This option is in Metro's source after
> 0.7.1 and isn't in any published release yet. See
> [In the source, not released](next-source.md).

The `device-transcription` (speech to text) and `device-speech` (text to
speech) connections run on your own computer, like the other
[device connections](settings.md#device-connections). The Metro desktop
app on your computer calls your OpenAI-compatible endpoint, for example a
local Whisper or text-to-speech server at `http://localhost:8000/v1`:

- **The URL follows the same rules as an on-device chat endpoint**
  ([`device-openai-compatible`](settings.md#kind-device-openai-compatible)):
  `https://` to any host, or plain `http://` only to this computer
  (`localhost`, `127.0.0.1` and the rest of `127.0.0.0/8`, `::1`). Plain
  HTTP to another machine, a LAN address or a Tailscale host is refused;
  use HTTPS for those. No user name or password in the URL, no query or
  fragment, and redirects aren't followed. The operator's allowlist
  doesn't apply, because the server never calls this URL.
- **The URL is set on your computer only.** The server never receives it.
- **The key is optional** and stays on your computer, sent only to that
  endpoint. Choose **This endpoint needs no key** for a local server that
  takes none.
- **Models are yours to add.** Add the model ids your server serves by
  hand. If the endpoint answers `GET /models`, **Refresh models** can list
  them instead; if it doesn't, adding them by hand is enough, and
  **Refresh models** shows the endpoint's error rather than pretending the
  list worked.
- Speech to text sends the recording to `POST {base URL}/audio/transcriptions`;
  text to speech sends the text to `POST {base URL}/audio/speech` and
  expects MP3 back.
- **Sizes:** a recording may be as large as for the other options (20 MiB,
  a WAV at most 10 minutes). The MP3 your endpoint returns may be at most
  8 MiB; a larger answer fails with an error. These larger sizes apply only
  to voice jobs; every other device job keeps its own limits.
- **Your computer must be online.** The connection works only while the
  Metro desktop app is open and signed in on that computer. If it's offline,
  dictation or Read aloud fails with an error that says so. Nothing falls
  back to OpenAI, a custom endpoint, the server or another person's
  connection.
- **The server still relays.** The recording or text goes from your app to
  the Metro server, then to your computer, and the answer comes back the
  same way. The server holds it in memory only while that job is open and
  doesn't store, log or index it.
- **Sharing** works as for other device connections. If you share one,
  the requests of the people you share it with go through your computer and
  your endpoint, and you can see them.

**Set it up in the desktop app:**

1. In **Settings → Voice → Speech to text** (or **Text to speech**), press
   **Set up…** next to **On this computer**, or in **Settings → Model
   connections** add a speech to text or text to speech connection and
   choose **On this computer**.
2. Press **Connect this device**, read what pairing means, enter the
   **Endpoint URL** (such as `http://localhost:8000/v1`) and agree. The
   app pairs itself; you never see a device token.
3. Save the endpoint's key on this computer, or choose **This endpoint
   needs no key**.
4. Add the model your server uses, or press **Refresh models** if it lists
   them.
5. Test it in **Settings → Voice** with **Record a test** or **Play a
   sample**, below.

**The web app can't pair this computer.** Setting up **On this computer**
needs the desktop app; the web app shows *Available in the desktop app*
instead. Once a desktop app has paired it, the connection is relayed by the
server like any other device connection, so it answers only while that
desktop app is open and online.

## Set it up

1. In **Settings → Model connections**, add a speech to text or text to
   speech connection with one of the [options above](#choose-where-voice-runs).
   Your first connection of each kind becomes your default for it.
2. In **Settings → Voice**:
   - **Speech to text**: choose the connection (your default, or one you
     can use) and press **Record a test** to see what comes back. Nothing
     is sent to a conversation.
   - **Text to speech**: choose the connection and a **voice** (empty uses
     `alloy`; OpenAI offers alloy, ash, ballad, coral, echo, fable, nova,
     onyx, sage, shimmer and verse, and other endpoints list their own),
     then **Play a sample**.

See [Text to speech settings](screenshots/settings-text-to-speech.png).

## Dictation

The mic button sits in the message box of your Chat, Space rooms and direct
messages.

1. Press the mic, review the notice, then press **Start recording**.
   Your browser or operating system may ask for microphone access,
   depending on its permissions. ALSA on Linux has no general consent prompt.
2. Speak. The box shows the time. **Transcribe** (or the mic again) uploads
   the recording to Metro and the speech-to-text endpoint. At the time
   limit (five minutes by default), Metro stops and uploads automatically.
3. The text goes at the end of your draft. Check it, edit it, and send it
   yourself: dictation never sends the message.

**Cancel** before upload discards the recording. Cancel after upload can
prevent text from being inserted, but cannot take back audio already sent.
Switching conversations ends dictation without inserting text. In a Space,
a connection shared with that Space works for its rooms. Closing the
Settings test also cancels it, including while permission or a transcript
is pending.

The [web app](deploy.md) needs a browser with microphone recording APIs in
a secure context (normally HTTPS or localhost). The web app can still run
over ordinary remote HTTP, but dictation won't be available there. The
desktop app records with its own helper (the launcher that starts it), on
your system's default microphone, as 16 kHz mono audio held in memory until
upload; it writes nothing to disk. If the microphone is refused or missing,
the message box says so:

- **Windows:** Settings → Privacy & security → Microphone, and allow desktop
  apps to use it.
- **macOS:** System Settings → Privacy & Security → Microphone, then turn on
  Metro if it appears there. Permission prompts and real capture have not
  been verified on macOS.
- **Linux:** recording goes through ALSA's default device (PipeWire and
  PulseAudio provide one); choose the input in your sound settings.

A development copy of the app run without its launcher shows no mic button.

## Read aloud

Hover a message and press **Read aloud** (the speaker). Press it again, or
another message's, to stop. Long messages are read up to 4,096 characters;
code blocks and link addresses are skipped.

**Read agent replies aloud** (Settings → Voice → Text to speech, off by
default) reads new agent replies in the conversation you're viewing,
while Metro is in use. Leaving the conversation, opening Settings, losing
access or making Metro inactive cancels automatic speech in that window.
Turning the option off stops it in that window and prevents new automatic
provider calls and pending playback on other signed-in clients; it doesn't
remotely stop audio that already started playing. Manual **Read aloud**
still works. Replies already there when you return are history and are not
read. Cancelling cannot recall text already sent to the speech endpoint.

If the desktop player in the primary Metro window needs a local file,
Metro writes the generated MP3 to a private folder and removes it when
playback stops. A crash can leave a copy until the primary window starts
again and can safely clean the folder.

## API

| Request | What it does |
| --- | --- |
| `GET /v1/voice/settings` | Your choices: `transcription` and `speech` (`connection_id`, null for your default, and the `effective` connection), `voice`, `read_replies_aloud`, `automatic_revision` and the limits |
| `PUT /v1/voice/settings` | Change `transcription_connection_id`, `speech_connection_id` (null: your default), `voice` (null: the default) or `read_replies_aloud`. A connection must be one you can use, of that capability |
| `POST /v1/voice/transcribe[?space_id=SID]` | The body is one recording (`Content-Type` WebM, Ogg, WAV, MP3, M4A or FLAC; at most 20 MiB; a WAV at most 10 minutes). Answers `{"text"}` |
| `POST /v1/voice/speech` | `{"text", "space_id"?, "automatic_revision"?}`, at most 4,096 characters. Answers MP3 (`audio/mpeg`, `Cache-Control: no-store`). Only automatic requests include the current `automatic_revision`; if the opt-in is off or the revision is stale, the server refuses with `403` (`voice_automatic_stale`) |

Without a usable connection both answer `409` with code `voice_not_set_up`.
`space_id` must name a Space you're a member of (else `404`).

## What has been tested

- Server: the capabilities, per-capability defaults, the operator allowlist
  (plain HTTP), sharing with a Space (and losing it on leaving), the
  transcribe and speech endpoints and their bounds, and that no audio or
  text stays in the database, against a loopback fake of OpenAI's audio API
  (`crates/server/tests/voice.rs`); a 0.7.0 database gaining the new
  capabilities with its rows, shares and model lists intact
  (`crates/server/src/providers/tests.rs`).
- Desktop app, headless with a stand-in microphone: dictation into the
  draft without sending, Cancel, the not-set-up notice, Read aloud and its
  stop, the opt-in reading only new replies, and Settings
  (`apps/desktop/src/features/voice/Voice.test.tsx`).
- The launcher's recording routes (`/v1/mic/start`, `stop`, `cancel`
  behind the bridge token, origin and host checks), conversion to 16 kHz
  mono WAV, the 10-minute cut, and the refused, missing, silent and failed
  microphone answers, with a stand-in capture
  (`crates/connector/src/desktop/mic.rs`); the desktop app recording through
  a fake launcher, and a refused microphone shown in the composer.
- Not yet verified: recording from a real microphone on Windows, macOS or
  Linux (the Linux build reported "No microphone was found" on a headless
  machine, as it should), recording in a real browser, playback on each
  desktop platform, and real OpenAI or self-hosted Whisper endpoints.
- **On this computer** (in the source, not released): verified locally
  with automated tests only ([acceptance.md](acceptance.md#source-only-voice-on-this-computer-2026-11-30-local-voice-lane-local)):
  the relay's per-operation bounds and its access checks when the device
  claims a job and when it answers, and a real `metro-server` with a real
  `metro-connector` against a loopback stand-in of an OpenAI-compatible
  audio server (a WAV over 4 MiB in, an MP3 over 2 MiB as base64 out, a
  key and no key, an endpoint without `GET /models`, an offline device,
  Space sharing and leaving). Not verified: a real Whisper or
  text-to-speech server, pairing in a packaged desktop app, and real
  recording or playback.
