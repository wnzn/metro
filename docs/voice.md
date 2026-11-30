# Voice: dictation and Read aloud

> In the source, not released. This describes Metro 0.7.1 source; it isn't
> part of Metro 0.7.0 or any earlier release. Voice needs a Metro server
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
  OpenAI, your operator's server, or, for a connection someone shared with
  you, that person's endpoint. The owner of a shared connection may also pay
  for what you use.

## Set it up

1. In **Settings → Model connections**, add a connection:
   - **Speech to text**: *OpenAI speech to text* (your OpenAI API key; the
     model starts as `whisper-1`) or *Speech to text on an approved
     endpoint* (an OpenAI-compatible `POST /audio/transcriptions` server,
     such as a self-hosted Whisper server, that your operator approved).
   - **Text to speech**: *OpenAI text to speech* (your OpenAI API key; the
     model starts as `gpt-4o-mini-tts`) or *Text to speech on an approved
     endpoint* (an OpenAI-compatible `POST /audio/speech` server).

   Your first connection of each kind becomes your default for it.
2. In **Settings → Voice**:
   - **Speech to text**: choose the connection (your default, or one you
     can use) and press **Record a test** to see what comes back. Nothing
     is sent to a conversation.
   - **Text to speech**: choose the connection and a **voice** (empty uses
     `alloy`; OpenAI offers alloy, ash, ballad, coral, echo, fable, nova,
     onyx, sage, shimmer and verse, and other endpoints list their own),
     then **Play a sample**.

An approved endpoint may use plain HTTP; it must be exactly one of the URLs
the operator listed in `METRO_PROVIDER_ALLOWED_BASE_URLS`
([settings.md](settings.md#operator-settings)). There are no voice
connections on your device.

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
