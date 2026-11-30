# Voice: dictation and Read aloud

> In the source, not released. This describes Metro 0.7.1 source; it isn't
> part of Metro 0.6.5 or any published release.

Metro can turn what you say into text in a message box (**dictation**) and
read messages aloud (**Read aloud**). Both use model connections, like
chat: your own, or one someone shared with you.

## Who hears what

- **Dictation** sends your recording to the speech to text connection's
  endpoint. Only the text comes back, to you.
- **Read aloud** sends the message's text to the text to speech
  connection's endpoint. The audio comes back to you.
- Metro doesn't keep either. The recording, the text being read and the
  audio pass through the server's memory for that one request and are never
  stored, logged, indexed or shown to anyone else.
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

## Dictation

The mic button sits in the message box of your Chat, Space rooms and direct
messages.

1. Press the mic. The first time, your browser (web app) or your system
   (desktop app; on a Mac, "Metro would like to access the microphone")
   asks for the microphone.
2. Speak. The box shows the time; a recording stops by itself after five
   minutes.
3. Press **Done** (or the mic again). The text goes at the end of your
   draft. Check it, edit it, and send it yourself: dictation never sends.

**Cancel** drops the recording. Switching to another conversation also
ends it, and nothing is inserted anywhere. In a Space, a connection shared
with that Space works for its rooms.

The [web app](deploy.md) records with your browser. The desktop app records
with its own helper (the launcher that starts it), on your system's default
microphone, as 16 kHz mono audio held in memory until you press Done; it
writes nothing to disk. If the microphone is refused or missing, the message
box says so:

- **Windows:** Settings → Privacy & security → Microphone, and allow desktop
  apps to use it.
- **macOS:** System Settings → Privacy & Security → Microphone, then turn on
  Metro. A refused Mac app records only silence; Metro tells you instead of
  sending it.
- **Linux:** recording goes through ALSA's default device (PipeWire and
  PulseAudio provide one); choose the input in your sound settings.

A development copy of the app run without its launcher shows no mic button.

## Read aloud

Hover a message and press **Read aloud** (the speaker). Press it again, or
another message's, to stop. Long messages are read up to 4,096 characters;
code blocks and link addresses are skipped.

**Read agent replies aloud** (Settings → Voice → Text to speech, off by
default) reads each new agent reply in the conversation you're viewing,
while Metro is in use. Messages that were already there when you opened the
conversation are never read by themselves, and leaving the app stops a
reply it started reading.

## API

| Request | What it does |
| --- | --- |
| `GET /v1/voice/settings` | Your choices: `transcription` and `speech` (`connection_id`, null for your default, and the `effective` connection), `voice`, `read_replies_aloud` and the limits |
| `PUT /v1/voice/settings` | Change `transcription_connection_id`, `speech_connection_id` (null: your default), `voice` (null: the default) or `read_replies_aloud`. A connection must be one you can use, of that capability |
| `POST /v1/voice/transcribe[?space_id=SID]` | The body is one recording (`Content-Type` WebM, Ogg, WAV, MP3, M4A or FLAC; at most 20 MiB; a WAV at most 10 minutes). Answers `{"text"}` |
| `POST /v1/voice/speech` | `{"text", "space_id"?}`, at most 4,096 characters. Answers MP3 (`audio/mpeg`, `Cache-Control: no-store`) |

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
