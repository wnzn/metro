# Metro 0.7.0 (in the source, not released)

- Space agents get `web_search` and `web_fetch` by default, and a one-time
  upgrade adds both to every existing agent's tool list. Owners can turn
  them off. A run whose initiator's web computer is offline at the start
  gets no web tools and says so.
- Org admins can edit the behaviour prompt for Space rooms, personal Chat
  and Page conversations in `/admin`, with Reset to default. Metro's
  safety rules stay first and locked.
- Agent prompts are rebuilt: one identity per kind of run, each rule stated
  once, only offered tools mentioned, shorter tool descriptions. The whole
  prompt and the tool schemas count towards automatic compaction.
- `GET /v1/spaces/{sid}/rooms/{rid}/context` and `GET /v1/chat/context`
  estimate how full a conversation's model context is, by part.
- Runners: a config file with several named MCP servers and a skills folder
  (Agent Skills format), reported to the server by name; the Space owner
  turns each one on or off per Space; agents name the MCP server and read
  skills with `skill_read`. See [runner.md](runner.md#mcp-servers-and-skills-in-the-source-not-released).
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
  keep redirecting `/` to `/admin`.

## New and changed APIs

- `GET /v1/usage?time_zone=&scope=&space_id=&room_id=&thread_id=`: your
  token totals for today, this month and, with a filter, one conversation
  (only destinations you can still read). Manual `/compact` counts too.
- `GET /v1/spaces/{sid}/usage` (Space owner): the Space's totals and its
  breakdown by member. Runs in `GET /v1/runs` and `GET /v1/runs/{id}` carry `usage` for the owner
  and the run's initiator.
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
