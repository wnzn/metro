# Metro 0.7.1 (in the source, not released)

- **Archive** (desktop and web app): archive Space threads, your Chat
  threads, Spaces and Pages for yourself only. Thread rows show
  **Archive** (and **Delete** for Chat threads and, for the Space owner,
  Space threads) on hover or focus with a fine pointer;
  Archive and Delete are also in the thread's **⋯** menu.
  Spaces and Pages use their existing menus. The **Archive** page next to
  **Scheduled tasks** lists what you archived, with **Open** and
  **Unarchive**. A new message or reply in an archived thread brings it
  back; leaving a Space or deleting the item drops the entry. API:
  `GET /v1/archive`, `PUT|DELETE /v1/archive/{kind}/{id}`, and an
  `archived` flag in lists. A 0.7.0 database gains the table on first
  start. On Linux, opening Archive loads the list even when the window
  is visible but not yet reported as active. See [Archive](spaces.md#archive).
- **Delete Space threads.** The Space owner can permanently delete an
  agent-made or reply thread (not a top-level room) after a confirmation,
  from its sidebar row or **Thread options**, or with
  `DELETE /v1/spaces/{sid}/rooms/{rid}`. The thread's own messages,
  reactions, attachment links, search entries, summaries, usage, pending
  work, archive entries, read positions and mutes go in one transaction,
  and its runs stop. The parent room keeps its own messages and
  completions the thread already posted there.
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
   locators. Before dispatching message embeddings to a server endpoint
   or handing the batch to a device, Metro rechecks access and the live
   messages. If the batch is stale, it reloads once without skipping
   messages that still need indexing.
   Existing agents gain it once at startup; owners can turn it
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
  text in the draft; it never sends a message. Transcribing (including at
  the recording limit) uploads the audio to Metro and the speech-to-text
  endpoint. Recording needs a server with voice support and a configured
  speech-to-text connection. Web dictation needs browser microphone APIs
  in a secure context (normally HTTPS or localhost);
  the desktop app's launcher records the microphone itself (cpal), since NSH
  0.6.1 has no microphone API. Permission behavior depends on the system or
  browser. The Metro server does not store the audio; whoever runs the
  endpoint receives the recording or text. Desktop playback can use a
  temporary private MP3 that may remain after a crash. Leaving the Settings
  test cancels dictation. Turning off automatic reading blocks new automatic
  provider calls and pending playback on other clients; manual Read aloud
  still works.
- The web app's content security policy allows `media-src 'self' blob:`, so
  the browser is permitted to load audio for Read aloud and Library
  previews. Playback has not been verified in a real browser.
- **Decisions:** the typed decision model is called **Decisions**
  everywhere people see it (the app, `/admin`, server messages and the
  docs). The API path `/v1/systemone`, the `system_one` capability and
  provider ids are unchanged.
- **Tag items with #** in Space rooms and threads and in your Chat: files,
  Pages, rooms and threads, and in Chat also Spaces. Tags are checked on
  send, show as chips that open the item with access checked again, and
   eligible tagged images can preview inline, subject to the preview limit.
   Agents can tag items too; Metro checks
  their links before storing the reply
  ([messages.md](messages.md#tag-items-with-)).
- **Fuller default Chat and Page prompts:** concise guidance on answering,
  when to use tools, asking a short question when a request is ambiguous
  and saying when unsure ([settings.md](settings.md#agent-prompts-org-admins)).
- **Agent reactions:** when the tool is offered, the prompt encourages
  an appropriate reaction with or without a written reply. Reactions
  still don't start agent work or mark it complete.
- **Agent browser testing.** For ordinary UI and functional testing on
  development sites you explicitly authorize, in your own Metro desktop
  app. A Space owner enables **Test in the browser** for the agent, or
  you opt in for personal Chat. Every configured development origin needs
  your approval for that run, and the agent's tab must stay in the
  foreground. It's not available in the web app or an unconfigured desktop.
  See [Web search and privacy](web-search.md#the-agent-browser).
- **Web tab browser.** The inspector's Web tab is now a small browser: up
  to four private tabs, an address bar, Back, Forward and Reload. Your
  pages stay open while you minimize the inspector or switch conversations. The
  agent's tab says which agent uses it, and **Take over**
  pauses the agent until you release it. Plain http opens only on a
  private address (a dev server on your computer or network).
  After hide/show, a Linux GTK/Xvfb fixture could retain the old
  page image while the document changed. Physical Linux sessions and a
  live agent driving the native browser were not tested. Stop the run if
  the displayed page doesn't match navigation; don't rely on that frame.
  On narrow Linux windows the inspector opens over the transcript and
  leaves the composer available. Covered replies aren't read aloud or
  acknowledged as read. Unstyled pages stay readable in Metro's dark
  theme; pages with their own theme keep it.

## Screenshots

- [Archive in the web app](screenshots/archive.png): archived threads,
  Spaces and Pages, with **Open** and **Unarchive**.
- [Item picker](screenshots/tag-picker.png) and
  [inline image preview](screenshots/tagged-image.png): tag an item with
  **#** in the composer.
- [Notifications settings](screenshots/settings-notifications.png):
  choose how Metro notifies you and which messages trigger a notification.
- [Voice settings: Text to speech](screenshots/settings-text-to-speech.png):
  choose a connection and a voice.
