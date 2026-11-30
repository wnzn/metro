# In the source, not released

[Metro 0.7.1](released-0.7.1.md) is the current release. The changes
below are in the source for Metro 0.7.2, not released.

## Sidebar menus

Use the **⋯** menu to find the same actions in the same order on Spaces,
rooms, threads, DMs and Pages. Items only show actions you can take.
Page rows in Pages and the sidebar both offer **Archive** and, when you
have permission, **Rename…**, **Change icon…** and **Delete…**.

Archiving a [room](spaces.md#archive) hides it only from your lists; a
new message or agent reply brings it back. Space owners can also
[delete a room](spaces.md#deleting-a-room) and its threads permanently.
A Space must keep at least one room.

## Voice on this computer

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
