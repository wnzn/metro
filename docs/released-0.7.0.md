# New in Metro 0.7.0

> **Draft, not released.** This page is prepared for the 0.7.0
> publication record and describes source that no release contains yet.
> Nothing links to it. Until the release is recorded in
> [acceptance.md](acceptance.md), the current list is
> [In the source, not released](next-source.md), and the latest release is
> [Metro 0.6.5](released-0.6.5.md).
>
> At publication: replace this note with the release line below, fill in
> the acceptance anchor, drop "(in the source, not released)" from the
> linked docs, link this page from README.md and released-0.6.5.md, and
> empty next-source.md.
>
> <!-- These changes are included in the published
> [Metro 0.7.0 release](https://github.com/wnzn/metro/releases/tag/v0.7.0).
> See Acceptance (link the release record's anchor) for the release files and image
> digests, and [New in Metro 0.6.5](released-0.6.5.md) for earlier features. -->

## Agents and prompts

- **Web tools on by default in Spaces.** `web_search` and `web_fetch` are
  in every new agent's tools, and a one-time upgrade adds them to every
  existing agent's saved list. The Space owner can still turn them off;
  the agent is then told so, and where the owner turns them on. If your
  web computer is paired but offline when a run starts, the run gets no
  web tools and the agent says so. Personal Chat keeps its separate
  opt-in, off by default. See [Web search](web-search.md).
- **Editable agent prompts.** Org admins can replace Metro's behaviour
  text for Space rooms and threads, personal Chat and Page conversations
  in the **Agent prompts** card at `/admin`, with **Reset to default**.
  Metro's safety rules always come first and can't be edited, and each
  agent's instructions still follow. See
  [Agent prompts](settings.md#agent-prompts-org-admins).
- **One prompt per kind of run.** Each rule is stated once, only offered
  tools are mentioned, and tool descriptions are shorter. Automatic
  compaction counts the whole prompt and the tool schemas, not only the
  history. A new context breakdown shows what fills it
  ([Context](spaces.md#context-in-the-source-not-released)).

## Runners: MCP servers and skills

- A runner's config file names several MCP servers (JSON argv, never a
  shell) and a skills folder in the Agent Skills layout. `METRO_MCP_ARGV`
  keeps working as the server named `default`.
- Runners report names, statuses with fixed reasons, tool names and skill
  descriptions to the server, never argv, env values or paths.
- The Space owner turns each MCP server and skill on or off for the Space.
  Agents name the server on every MCP call and read enabled skills with
  `skill_read`; `skill.read` is a default tool, and a one-time upgrade
  adds it to every saved agent list that has `workspace.read`.
- Registered runners still run MCP only with `METRO_SANDBOX=docker`. The
  desktop app's built-in runner edits its own config in **Settings →
  Runners** and runs MCP only while attached to exactly one Space.

See [MCP servers and skills](runner.md#mcp-servers-and-skills-in-the-source-not-released)
and [the desktop's own runner](install.md#the-desktops-own-runner).

## Desktop

- **The inspector** floats over the Chat and Space conversations, minimized
  by default to a strip of facts, and replaces the Chat's Agent runs panel.
  Its tabs are Context, Tools, Web, Files, Usage and Runs (those that don't
  fit are under **⋯ More tabs**), and a checklist chooses tabs and facts on
  each device. See
  [the inspector](../apps/desktop/README.md#the-inspector-in-the-source-not-released).
- **Files:** members browse the Space runner's workspace, read only
  ([Files](spaces.md#files-in-the-source-not-released)).
- **Usage:** token counts for your runs, by conversation, day and month,
  and Space totals by member for the owner
  ([Usage](spaces.md#usage-in-the-source-not-released)).
- **Icons** come from a pick list for Pages, and the Space owner sets icons
  for the Space, its rooms and threads
  ([Pages](pages.md#icons-in-the-source-not-released)).
- **Desktop redesign:** one look across the desktop and web app. A runner's
  Rotate token… and Delete runner…, a member's Remove… and an agent's
  Delete… moved into ⋯ menus on their rows. Recently deleted is a choice on
  the Pages list. The room header says whether the runner is online. The
  web app follows the browser's colour scheme by default and links its
  third-party notices from Settings → About.

## Web app

The server image serves the desktop app's web build at `/`, on the same
origin and under a strict Content-Security-Policy; the admin panel stays at
`/admin`. Sign in with the same access token as the desktop app. Features
that need your computer are hidden or say they're available in the desktop
app. See [The web app](deploy.md#the-web-app-in-the-source-not-released).

## CI

Only `rust`, `containers`, the Linux release builds and the Mac build use
the self-hosted runners. Release builds start beside the CI jobs, and
nothing is tagged, signed or published until both pass. The `linux/arm64`
server and runner images are built and smoke-tested on GitHub's arm64
runner before the release, too. See
[Which machines run CI](deploy.md#which-machines-run-ci).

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
- `GET /v1/spaces/{sid}/rooms/{rid}/context` and `GET /v1/chat/context`
  (readers of that conversation): how full its model context is, by part.
- `GET`/`PATCH /v1/admin/settings` (org admins) add `prompts`,
  `prompt_defaults` and `prompt_max_chars`.

## Upgrading

Opening a 0.6.5 database runs the one-time tool-list upgrades above once.
A 0.6.5 desktop app shows icons picked from the new list as `metro:<name>`
text. Use matching desktop and server releases.
