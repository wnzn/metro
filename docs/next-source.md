# In the source, not released

[Metro 0.7.1](released-0.7.1.md) is the current release. The changes below
are in Metro's source after 0.7.1 and aren't part of any published release.
Their local verification is recorded in
[acceptance.md](acceptance.md#source-only-voice-on-this-computer-2026-11-30-local-voice-lane-local).

## Planned for Metro 0.7.2: voice on this computer

Dictation and Read aloud can use a speech server on your own computer
([voice.md](voice.md#on-this-computer)):

- Two new device connections: `device-transcription` (speech to text) and
  `device-speech` (text to speech), shown as **On this computer** next to
  **OpenAI** and **Custom endpoint** when you add a voice connection.
- They call an OpenAI-compatible endpoint from the desktop app on your
  computer, such as `http://localhost:8000/v1`. The URL follows the same
  rules as an on-device chat endpoint: `https://`, or plain `http://` only
  to this computer. The operator's allowlist doesn't apply, and the key is
  optional and stays on your computer.
- You add the models by hand, or list them with **Refresh models** if the
  endpoint answers `GET /models`.
- Pairing is in the desktop app only; the web app says *Available in the
  desktop app*.
- Requests are still relayed through the Metro server, which keeps them in
  memory only while the job is open. If your computer is offline, the
  request fails; nothing falls back to another connection.
- **Custom endpoint** still needs an exact URL the operator approved;
  [voice.md](voice.md#custom-endpoint) says what to do when there is none.
