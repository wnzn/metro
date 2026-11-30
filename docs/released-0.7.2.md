# New in Metro 0.7.2

[Download Metro 0.7.2](https://github.com/wnzn/metro/releases/tag/v0.7.2)
or see [Install](install.md) and [Deploy](deploy.md). This release builds
on [Metro 0.7.1](released-0.7.1.md). For what CI and local fixtures
demonstrated, see the [release record](acceptance.md#published-metro-072-2026-11-30-github-release-v072).

## Sidebar menus

Use the **⋯** menu to find the same actions in the same order on Spaces,
rooms, threads, DMs and Pages. Items only show actions you can take.
Page rows in Pages and the sidebar both offer **Archive** and, when you
have permission, **Rename…**, **Change icon…** and **Delete…**.

Archiving a [room](spaces.md#archive) hides it only from your lists; a
new message or agent reply brings it back. Space owners can also rename
rooms or [delete them](spaces.md#deleting-a-room) and their threads
permanently. A Space must keep at least one room. On upgrade from 0.7.1,
existing Archive entries and dates are kept.

## Pages

The Pages list and open Pages now share the same width and responsive
side margins, aligned with Library, Archive and Scheduled tasks. When
you choose to edit a block, its pencil appears on hover or keyboard
focus and stays visible on touch. The selected block stays highlighted
while you write the edit prompt.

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
  setup explains when none is approved and only allows saving an approved
  URL. See [Voice](voice.md#custom-endpoint).

## Agent browser and a larger inspector

- **Agent browser sites in Settings** (desktop app). **Settings → Web
  search → Agent browser** shows whether the agent browser is **Ready**
  or **Off** on this desktop and lists the sites (exact origins) agents
  may ask to open: https, or http on a private address, at most 32. The
  list is kept on this device only and isn't synced to your other
  devices; the server only relays the exact origin an agent asks you to
  approve. Ready needs a web view that can run agent actions, at least
  one site, and **Ask me** as your default or in at least one Space. With
  no sites it stays Off, and agents are told your app is open but has no
  sites set up. Origins from the `METRO_BROWSER_DEV_ORIGINS` environment
  variable still work and are shown read-only. Your default and per-Space
  **Ask me** / **Off** choices, the personal Chat opt-in and the agents'
  **Test in the browser** tool are unchanged. See
  [The agent browser](web-search.md#the-agent-browser).
- **A message bridge instead of `evaluate`.** In 0.7.1 agent actions
  need the web view's `evaluate`, which stock NSH 0.6.1 on Linux
  (GTK/WebKitGTK) doesn't offer, so 0.7.1 never runs agent actions there.
  0.7.2 uses one transport on every platform: it injects Metro's fixed
  scripts and reads one answer per action back through the web view's
  message channel, never using `evaluate`, even where offered. A harmless
  handshake verifies the bridge before the app accepts agent work. Only the fixed
  snapshot, click, type and console scripts run (no arbitrary scripts, no
  new or trusted input); answers are one-shot, bounded and untrusted, and
  a click or type whose answer is lost isn't retried: the agent is told
  it may have happened. In a native Linux check of the source
  (GTK/WebKitGTK in a container under Xvfb, a scripted model, a site
  added in Settings; see the [local gate](acceptance.md#local-metro-072-integrated-gate-2026-12-01)), the agent
  opened, read, typed, clicked, re-read and read the console of a real
  page, and the page recorded the typing and the click. macOS and
  Windows remain unverified. With a 0.7.1 server, the app claims jobs the
  0.7.1 way, only while ready.
- **Tab sizing.** Hidden browser tabs keep the full browser area's size
  rather than collapsing to a strip. Switching tabs or resizing the
  inspector keeps the existing pages loaded.
- **Off where the web view can't run agent actions.** Where the bridge
  handshake fails, the status is **Off** with *This
  computer’s browser can’t run agent actions yet.* even with sites
  listed. The app still reports itself online (`supported: false` on
  each claim, independent of `configured`), gets no browser jobs, and
  agents are told that your app is online but can't run the agent
  browser on that computer, separately from "offline" and "no sites".
  Your own tabs in the Web tab are unaffected.
- **Approving a site that isn't listed.** When an agent asks for an
  origin that isn't on the list, the approval offers **Allow for this
  run**, **Always allow this site** (adds it to this device's list, then
  allows this run) and **Don't allow**. A listed origin offers only
  Allow for this run and Don't allow. Either way every run still asks once per site:
  **Always allow this site** saves the site, not the approval. Approving
  and every agent action still need the desktop app in the foreground.
  The browser isn't network isolation, so use it only on test sites you
  control, for ordinary UI and functional testing, never for security
  testing.
- **A wider inspector.** The inspector can be resized beyond 600 points.
  While the window leaves the conversation enough reading width, the
  conversation stays clear of it; once it can't, the inspector floats
  over the conversation instead of squeezing it. On a wide window the
  **Web** tab has **Expand** and **Restore** (remembered on this
  device): Expand fills the transcript area with the inspector while the
  Web tab shows, and Restore brings the conversation back. Open
  tabs and their pages are kept, and the message box stays available.
  While the transcript is covered it's treated like the covered
  transcript on a narrow window: it doesn't mark messages read or read
  replies aloud, its messages can still notify you, and uncovering it
  doesn't replay what arrived meanwhile. See [The inspector](../apps/desktop/README.md#the-inspector).

## Installing or upgrading

Use the [published installers and archives](install.md) or pin the
[server and runner images](deploy.md#release-files-and-images) by digest.
Windows downloads are unsigned; the Apple-silicon app is ad hoc signed,
not notarized, and updates manually. Check downloads against the
[Sigstore-signed manifest](install.md#check-a-download).
