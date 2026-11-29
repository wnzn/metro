# Metro 0.7.0 (in the source, not released)

These changes are in the source after the published
[Metro 0.6.5](released-0.6.5.md). No release contains them yet, and the
release files and images named in these docs are 0.6.5's.

- Space agents get `web_search` and `web_fetch` by default, and a one-time
  upgrade adds both to every existing agent's tool list. Owners can turn
  them off. A run whose initiator's web computer is offline at the start
  gets no web tools and says so. See [Web search](web-search.md).
- Org admins can edit the behaviour prompt for Space rooms, personal Chat
  and Page conversations in `/admin`, with Reset to default. Metro's
  safety rules stay first and locked. See
  [Agent prompts](settings.md#agent-prompts-org-admins).
- Agent prompts are rebuilt: one identity per kind of run, each rule stated
  once, only offered tools mentioned, shorter tool descriptions. The whole
  prompt and the tool schemas count towards automatic compaction.
- `GET /v1/spaces/{sid}/rooms/{rid}/context` and `GET /v1/chat/context`
  estimate how full a conversation's model context is, by part.
- Runners: a config file with several named MCP servers and a skills folder
  (Agent Skills format), reported to the server by name; the Space owner
  turns each one on or off per Space; agents name the MCP server and read
  skills with `skill_read` (`skill.read` in the allowlist). `skill.read` is
  a default tool, and a one-time upgrade adds it to every saved agent list
  that has `workspace.read`. See [runner.md](runner.md#mcp-servers-and-skills-in-the-source-not-released).
- **Web app.** The server image serves the desktop app's web build at `/`
  (the admin panel stays at `/admin`), from the same origin, under a strict
  Content-Security-Policy. Sign in with the same access token as the
  desktop app. It's kept in that browser tab until you sign out or close
  the tab, or in that browser until you sign out if you turn on "Remember
  on this browser". A page on plain HTTP to a host that isn't loopback or
  Tailscale says "Not secure". Features that need your computer (device
  connections, web search devices, the built-in runner, local tools, Use
  locally, updates, saving to Downloads) are hidden there or say
  "Available in the desktop app". Servers built without `METRO_WEB_DIR`
  keep redirecting `/` to `/admin`. See
  [deploy.md](deploy.md#the-web-app-in-the-source-not-released).
- **CI.** Only `rust`, `containers`, the Linux release builds and the Mac
  build use the self-hosted runners. `desktop`, `packaging` and the short
  release jobs run on GitHub's machines. The native Windows tests run beside
  the Windows build, and the in-app update tests run only when their inputs
  change. A release builds while CI runs, and nothing is tagged, signed or
  published until both have passed. A `containers-arm64` job builds and
  smoke-tests the `linux/arm64` server and runner images on GitHub's arm64
  runner, and a release needs it to pass. Changes made only of Markdown under
  `packaging/` or `.github/` run no jobs. See
  [deploy.md](deploy.md#ci-and-publishing).
- Desktop: an inspector floats over the Chat and Space conversations
  (docked right, it doesn't narrow the conversation), replacing the Chat's
  Agent runs panel. Tabs: Context (what fills the model's context, against
  the compaction budget, with Compact now), Tools (the runner's MCP servers
  and skills; the Space owner turns them on or off), Web (searches, pages
  agents read and links in messages, opened on request in a private web
  view, or in your browser on the web app and where there's no web view),
  Files (the Space runner's workspace, read only),
  Usage (tokens for this conversation, today and this month; Space totals
  for the owner) and Runs. It starts minimized to a strip showing context
  used, active runs, tokens today and whether the runner or web computer is
  online; a checklist chooses the tabs and strip facts on each device.
  `mod+shift+b` opens and minimizes it. Escape closes one thing at a time:
  the checklist, then an open thread pane, then the inspector. The
  keyboard reaches the strip after the conversation and its message box.
  Reason codes from the runner show as sentences, and a runner config
  file that can't be used is explained in Tools (its detail to the owner).
  - Reads: an open tab refreshes on a timer. The minimized strip reads
    once per conversation, then context after new messages (at most every
    10 s) and after a run ends, usage after a run ends, and the runner or
    web computer when you come back to the app. Nothing refreshes while
    Metro isn't the focused app.
  - The web view stays on https pages: it stops any other navigation (a
    link, a redirect) as soon as it's reported and goes back. That happens
    after the navigation starts, so its first request may already have gone
    out. A page's downloads aren't meant to reach your Downloads folder:
    NSH stages the file in Metro's data folder (its documented behaviour,
    not yet checked natively on each platform). The file is still
    downloaded in full, then deleted when it finishes, fails or is
    cancelled; anything left over is removed the next time Metro starts.
    Don't open private or credential-bearing links there.
  - If you had the Chat's Agent runs panel open in 0.6, the inspector opens
    once on Runs in the Chat; otherwise it starts minimized.
  - Icons come from a searchable pick list: a Page's icon (with edit
    rights), and, set by the Space owner only, the icons of the Space and
    its rooms and threads. Icons from the list's own symbols are stored as
    `metro:<name>`; a 0.6.5 desktop shows that text instead of the icon.
    See [Spaces](spaces.md#spaces-and-members) and
    [Pages](pages.md#icons-in-the-source-not-released).
  - The built-in runner gets **MCP servers and skills** in **Settings →
    Runners**: MCP runs only while it's attached to exactly one Space. See
    [install.md](install.md#the-desktops-own-runner).
  - Details: [the inspector](../apps/desktop/README.md#the-inspector-in-the-source-not-released),
    [Files](spaces.md#files-in-the-source-not-released),
    [Usage](spaces.md#usage-in-the-source-not-released) and
    [Context](spaces.md#context-in-the-source-not-released).
- **Desktop redesign.** One look across the desktop and web app, in dark
  and light. What moved or changed:
  - Rare actions sit in a ⋯ menu on their row: a runner's **Rotate
    token…** and **Delete runner…** (Settings → Runners), a member's
    **Remove…** (Space settings → Members, now a table) and an agent's
    **Delete…** (Space settings → Agents). Each still confirms first.
  - Pages: **Recently deleted** is a choice beside **Pages** at the top of
    the list, and shows the deleted pages in place of the live ones.
  - Usage in the inspector is one table. Inspector tabs that don't fit the
    panel go under **⋯ More tabs**; the open tab stays in the row.
  - The room header's runner status says **Runner online** or **Runner
    offline**, as the inspector's strip does.
  - A new Space's first agent is Cyan instead of Indigo, and the colours of
    agents added later continue from there. Existing agents keep theirs.
  - The plain-HTTP question's **Connect anyway** is drawn as the risky
    choice, beside Cancel.
  - The web app follows the browser's light or dark preference until you
    choose one. Under 720 points wide its navigation is a drawer, and from
    720 to 1023 an icon rail. Settings → About links the web app's
    third-party notices, which the server serves at `/licenses/NOTICES.txt`.

## New and changed APIs

- `GET /v1/usage?time_zone=&scope=&space_id=&room_id=&thread_id=`: your
  token totals for today, this month and, with a filter, one conversation
  (only destinations you can still read). Manual `/compact` counts too.
- `GET /v1/spaces/{sid}/usage` (Space owner): the Space's totals and its
  breakdown by member. Runs in `GET /v1/runs` and `GET /v1/runs/{id}` carry `usage` for the owner
  and the run's initiator. Manual `/compact` usage lists as `compact:<id>`.
- `GET /v1/runs?space_id=&room_id=`: only one Space's runs, or one room's
  (`room_id` needs `space_id`); membership is checked as before.
- `GET /v1/spaces/{sid}/files?path=` and `GET /v1/spaces/{sid}/files/content?path=`
  (members): read-only listing and text preview from the Space's runner,
  with `truncated` when the runner or Metro cut the result.
- `GET /v1/spaces/{sid}/capabilities` (members) and `PATCH` (owner): the
  runner's MCP servers (with a fixed `reason` code when one fails) and
  skills, `config_error`, and each one's on/off state for the Space.
  `POST /v1/runner/capabilities` is the runner's report.
- `PATCH /v1/spaces/{sid}` and `PATCH /v1/spaces/{sid}/rooms/{rid}` (owner)
  and Page updates take `icon`; `null` or blank text clears it.
- `GET /v1/spaces/{sid}/rooms/{rid}/context` and `GET /v1/chat/context`:
  see above.
- `GET`/`PATCH /v1/admin/settings` (org admins) add `prompts`,
  `prompt_defaults` and `prompt_max_chars`.
