# In the source, not released

[Metro 0.7.1](released-0.7.1.md) is the current release. The changes
below are in the source for Metro 0.7.2. They aren't released, and no
0.7.2 publication is recorded in [acceptance.md](acceptance.md).

## Metro 0.7.2 (in the source, not released)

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
  added in Settings; see [acceptance.md](acceptance.md)), the agent
  opened, read, typed, clicked, re-read and read the console of a real
  page, and the page recorded the typing and the click. macOS and
  Windows remain unverified. With a 0.7.1 server, the app claims jobs the
  0.7.1 way, only while ready.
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
