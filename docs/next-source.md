# Metro 0.6.6 (in the source, not released)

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
- Desktop: an inspector floats over the Chat and Space conversations
  (docked right, it doesn't narrow the conversation), replacing the Chat's
  Agent runs panel. Tabs: Context (what fills the model's context, against
  the compaction budget, with Compact now), Tools (the runner's MCP servers
  and skills; the Space owner turns them on or off), Web (searches, pages
  agents read and links in messages, opened on request in a private web
  view or your browser), Files (the Space runner's workspace, read only),
  Usage (tokens for this conversation, today and this month; Space totals
  for the owner) and Runs. It starts minimized to a strip showing context
  used, active runs, tokens today and whether the runner or web computer is
  online; a checklist chooses the tabs and strip facts on each device.
  `mod+shift+b` opens and minimizes it, Escape minimizes it.
