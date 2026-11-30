# Metro 0.7.1 (in the source, not released)

- `windows-tests` uses debug builds for pull requests and other non-release
  CI runs; official releases still run the same tests in release mode
  without a cache.
- **Voice** ([voice.md](voice.md)): two new connection capabilities,
  `transcription` (speech to text, OpenAI-compatible
  `/v1/audio/transcriptions`, Whisper-style models) and `speech` (text to
  speech, `/v1/audio/speech`), from OpenAI or an operator-approved endpoint
  (plain HTTP allowed when the operator lists it). Settings has a **Voice**
  group: Speech to text and Text to speech, each with its connection, model
  and a Test; Text to speech adds the voice and an opt-in to read new agent
  replies aloud. Messages get **Read aloud**. Composers in Chat, Spaces and
  direct messages get a mic button that records, transcribes and puts the
  text in the draft; it never sends. Recording works in the web app; the
  desktop app can't record yet (NSH 0.6.1 has no microphone API) and says
  so. Metro keeps no audio; whoever runs the endpoint hears the recording or
  receives the text.
- The web app's content security policy allows `media-src 'self' blob:`, so
  audio Metro fetched (Read aloud, Library previews) plays in the browser.
