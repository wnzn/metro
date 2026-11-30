# Metro 0.7.1 (in the source, not released)

- **Archive** (desktop and web app): archive Space threads, your Chat
  threads, Spaces and Pages for yourself only. Thread rows show
  **Archive** (and **Delete** for Chat threads and, for the Space owner,
  Space threads) on hover or focus;
  Spaces and Pages use their existing menus. The **Archive** page next to
  **Scheduled tasks** lists what you archived, with **Open** and
  **Unarchive**. A new message or reply in an archived thread brings it
  back; leaving a Space or deleting the item drops the entry. API:
  `GET /v1/archive`, `PUT|DELETE /v1/archive/{kind}/{id}`, and an
  `archived` flag in lists. A 0.7.0 database gains the table on first
  start. See [Archive](spaces.md#archive).
- **Delete Space threads.** The Space owner can permanently delete an
  agent-made or reply thread (not a top-level room) after a confirmation,
  from its sidebar row or **Thread options**, or with
  `DELETE /v1/spaces/{sid}/rooms/{rid}`. The thread's own messages,
  reactions, attachment links, search entries, summaries, usage, pending
  work, archive entries, read positions and mutes go in one transaction,
  and its runs stop. The parent room keeps its messages, the anchor and
  completions the thread already posted there included.
  See [Deleting a thread](spaces.md#deleting-a-thread).
- **Unread counts and notifications.** The navigation shows unread counts
  on Spaces, rooms, threads, Chat threads and DMs, accented when someone
  named or replied to you. Mute a Space, room, thread or conversation from
  its ⋯ menu. **Settings → Notifications** turns on or off Metro's own
  sound, system notifications (browser notifications in the web app,
  allowed only from that page), mentions-only for Spaces, and each kind.
  Your own messages, muted conversations and anything you can't read never
  notify. See [Unread and notifications](messages.md#unread-and-notifications).
- **Agents can search.** Space agents get `space_search`, on by default:
  it searches that Space's files and messages as the person who asked,
  with that person's own search indexes, and returns excerpts with
  locators. Existing agents gain it once at startup; owners can turn it
  off in Space settings → Agents → Tools. Metro in Chat's
  `spaces_search` also finds files in your personal library and the
  Spaces it may use. See
  [Documents & media](library.md#agents-search-as-the-person-who-asked).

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
  text in the draft; it never sends. The web app records with the browser;
  the desktop app's launcher records the microphone itself (cpal), since NSH
  0.6.1 has no microphone API, and macOS asks for permission once. Metro
  keeps no audio; whoever runs the endpoint hears the recording or
  receives the text.
- The web app's content security policy allows `media-src 'self' blob:`, so
  audio Metro fetched (Read aloud, Library previews) plays in the browser.
- **Decisions:** the typed decision model is called **Decisions**
  everywhere people see it (the app, `/admin`, server messages and the
  docs). The API path `/v1/systemone`, the `system_one` capability and
  provider ids are unchanged.
- **Tag items with #** in Space rooms and threads and in your Chat: files,
  Pages, rooms and threads, and in Chat also Spaces. Tags are checked on
  send, show as chips that open the item with access checked again, and
  tagged images preview inline. Agents can tag items too; Metro checks
  their links before storing the reply
  ([messages.md](messages.md#tag-items-with-)).
- **Fuller default Chat and Page prompts:** concise guidance on answering,
  when to use tools, asking a short question when a request is ambiguous
  and saying when unsure ([settings.md](settings.md#agent-prompts-org-admins)).
- **Agent browser.** Agents can use a private browser tab in the Metro
  desktop app of the person who asked: `browser_open`, `browser_snapshot`
  (title, address, visible text, headings, links, form fields and buttons
  with element refs), `browser_click`, `browser_type`, `browser_console`,
  `browser_back` and `browser_forward`. It's opt-in: a Space owner adds
  **Use the browser** to an agent's tools, and personal Chat needs your own
  opt-in. You choose Off, Ask me (the default: once per run, and again for
  each loopback, LAN or other private address) or Allow, with an override
  per Space, in Settings → Web search → Agent browser. Not on the web app,
  and not when your desktop app is closed; the agent is told why. See
  [Web search and privacy](web-search.md#the-agent-browser).
- **Web tab browser.** The inspector's Web tab is now a small browser: up
  to four private tabs, an address bar, Back, Forward and Reload. The
  agent's tab shows live, says which agent uses it, and **Take over**
  pauses the agent until you release it. Plain http opens only on a
  private address (a dev server on your computer or network).
