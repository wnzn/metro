# New in Metro 0.7.1

Published November 30, 2026. Get the
[Metro 0.7.1 release](https://github.com/wnzn/metro/releases/tag/v0.7.1)
or see [what was verified](acceptance.md#published-metro-071-2026-11-30-github-release-v071).

## Supervised browser testing on desktop

- **Test a development UI with an agent.** The agent uses a private tab
  in the desktop app of the person who started the run, never the server,
  a runner, someone else's app or the web app. This is for ordinary UI and
  functional testing on development sites you control and supervise, not
  security testing. The desktop must be online and explicitly configured
  with exact development origins. A Space owner enables **Test in the
  browser** per agent, or you opt in for personal Chat. Neither is on by
  default.
- **You approve what opens.** Only you can approve each exact configured
  origin for that run on that app. **Ask me** is the default, **Off**
  disables the tools, and a legacy **Allow** setting still asks. Agent
  actions require the tab in the foreground. **Take over** pauses new
  actions; it can't undo ones already dispatched. The browser opens
  HTTPS, or plain HTTP on recognized private addresses.
- **The inspector's Web tab** now has an address bar, back, forward and
  reload, and up to four private tabs. It identifies the agent's tab and
  keeps manual tabs open when you switch conversations. Agents can inspect
  the visible page and console and use fixed click and type actions, but
  there is no trusted input, arbitrary code execution tool or screenshot
  capture. Page content goes to the model as untrusted tool output, not
  conversation history. Metro stops out-of-scope top-level navigations
  when the web view reports them; the first request can already have gone
  out, and page subrequests aren't confined. This isn't a network sandbox.
- **Supervision limit.** In a Linux GTK/Xvfb fixture, after hiding and
  showing a WebView, the displayed page could stay on the old frame even
  though the URL, title and document changed. Physical Linux sessions and
  a live agent driving the native browser were not tested. If the page you
  see doesn't match navigation, stop the run; don't rely on that frame.
- **Narrow Linux windows.** Opening the inspector covers the transcript
  but leaves the composer available. Covered messages aren't marked read
  or spoken automatically; they can still notify. Revealing the
  transcript doesn't replay replies received while it was covered.

See [The agent browser](web-search.md#the-agent-browser).

## Voice

- **Dictate into a draft.** The mic in Chat, Space conversations and DMs
  records after you confirm. Transcribing uploads the recording and puts
  the result in your draft; it never sends the message. The desktop uses
  its launcher to record the default microphone in memory. The web app
  requires browser microphone APIs in a secure context.
- **Read a message aloud**, or opt in to hear new agent replies in the
  conversation you're viewing while Metro is active. Automatic reading is
  off by default. **Settings → Voice** lets you choose and test connections
  and select a voice. Speech to text and text to speech use separate
  server-stored connections, not device connections: OpenAI or an
  OpenAI-compatible endpoint on the operator's exact allowlist, which can
  include plain HTTP.
- **What is kept.** The Metro server does not store, log or index the
  recording, text sent for synthesis or generated audio. The endpoint
  operator receives the recording or text and controls its own retention.
  Playback in the primary desktop window can stage a private MP3; a crash
  can leave it until startup cleanup. Messages you send are still stored
  normally.

See [Voice](voice.md), including [the evidence and its limits](voice.md#what-has-been-tested).
Real microphone capture on Windows, macOS or Linux, real-browser recording
and playback, and playback on each desktop platform are not established by
the recorded checks.

## Messages, search and agents

- **Tag items with `#`.** In a Space room or thread, pick that Space's
  rooms, threads, Pages or library files. In Chat and its threads, pick
  personal Pages and files or Spaces and items covered by Metro in Chat.
  DMs don't support tags. A stale tag refuses the send and keeps your
  draft instead of picking a different item. Opening a chip checks your
  access again. Eligible tagged or attached PNGs and JPEGs can preview
  inline through the authenticated library; remote Markdown images stay
  blocked. Agents can tag items too; invalid links become plain text.
  A Space tagged in Chat counts as named by you for Metro in Chat.
  See [Tagged items](messages.md#tag-items-with-).
- **Agents search within your access.** A Space agent's `space_search`
  finds files and messages in that Space only, using the run initiator's
  indexes. It's on by default and a one-time upgrade adds it to readable
  saved tool lists; owners can turn it off per agent. Metro in Chat's
  `spaces_search` now also finds files in your personal library and granted
  Spaces. Access is checked before searching and again on results. Results
  include excerpts and locators with links the agent can cite; media
  results are references only. Agents don't index files. Incremental
  message indexing rechecks live access and text before sending an
  embedding batch to a provider or handing it to a device.
  See [Agent search](library.md#agents-search-as-the-person-who-asked).
- **Reactions and prompt guidance.** When the reaction tool is offered,
  Metro now tells agents they may react with or without a written reply.
  Reactions still don't start work or signal that it's done. The default
  Chat and Page prompts give clearer guidance on when to use tools, ask
  a short clarifying question or say they're unsure. Org admin prompt
  overrides still apply. See [Agent prompts](settings.md#agent-prompts-org-admins).
- **Decisions** is the new name shown for the typed decision model,
  formerly called System One in Metro. The API path `/v1/systemone`, the
  `system_one` capability, provider IDs and other wire names stay the same.

## Archive and notifications

- **Archive for yourself.** Hide Space threads, Chat threads, Spaces and
  Pages from your lists without changing anyone's access or view. Find
  them under **Archive**, next to **Scheduled tasks**, and open or
  unarchive them there. A new message or agent reply brings an archived
  thread back; it doesn't unarchive its Space. See [Archive](spaces.md#archive).
  Opening Archive loads the list even when a visible window is inactive.
- **Delete a Space thread.** Space owners can permanently delete an
  agent-made or reply thread after confirmation, but not a top-level room.
  The thread's runs stop and links to it lose their targets. Library files
  stay, as do the parent room's own messages and any completions already
  posted there. See [Deleting a thread](spaces.md#deleting-a-thread).
- **Unread counts and notifications.** See your own counts on Spaces,
  rooms, threads, Chat threads and DMs. Mute a conversation or a whole
  Space. **Settings → Notifications** controls Metro's chime, system or
  browser notifications, and which kinds notify. For Spaces you can
  choose all messages or only mentions and replies. The web app asks for
  browser permission only when you press **Allow notifications**. Your
  own messages, muted conversations and conversations you can't read
  don't notify. The ad hoc signed macOS app may be unable to show system
  notifications. See
  [Unread and notifications](messages.md#unread-and-notifications).

## CI

The native Windows test job uses debug builds and a debug cache for
non-release runs. Official releases still run the same automated tests in
release mode without a cache. The test profile doesn't change the Windows
package build or constitute a manual Windows check. See
[Which machines run CI](deploy.md#which-machines-run-ci).

## New and changed APIs

- `GET /v1/archive` and `PUT` or `DELETE /v1/archive/{kind}/{id}` manage
  your archive. Item lists include an `archived` flag.
- `DELETE /v1/spaces/{sid}/rooms/{rid}` permanently deletes a Space thread
  (owner only).
- `GET /v1/notifications` returns unread counts; `?after=cursor` also
  returns new notification items. Preferences and mutes are under
  `/v1/notifications/prefs` and `/v1/notifications/mute`.
- `GET /v1/refs` suggests items you can tag; Space and Chat message sends
  accept `refs` with IDs and validated UTF-8 byte ranges.
- `GET` and `PUT /v1/voice/settings` manage voice preferences.
  `POST /v1/voice/transcribe` returns text; `POST /v1/voice/speech` returns
  MP3 audio.
- `GET` and `PUT /v1/browser/prefs` manage personal browser settings;
  `PUT /v1/browser/spaces/{sid}/policy` sets your override for a Space.

## Upgrading

A 0.7.0 database gains the new voice capabilities and archive storage,
and earlier history counts as read for unread counts. The one-time
`space_search` migration preserves the tools already in readable saved
lists and does not enable the browser. Use matching desktop and server
versions; updating the desktop alone does not add voice support.

## Screenshots

These were captured from 0.7.1 source with fixture data, not from the
published installer.

- [Archive in the web app](screenshots/archive.png): archived threads,
  Spaces and Pages, with **Open** and **Unarchive**.
- [Item picker](screenshots/tag-picker.png) and
  [inline image preview](screenshots/tagged-image.png): tag an item with
  **#** in the composer.
- [Notifications settings](screenshots/settings-notifications.png):
  choose how Metro notifies you and which messages trigger a notification.
- [Voice settings: Text to speech](screenshots/settings-text-to-speech.png):
  choose a connection and a voice.

The [0.7.2 changes](released-0.7.2.md) came in the next release.
