<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="apps/desktop/assets/brand/metro-dark.svg">
    <img src="apps/desktop/assets/brand/metro-blue.svg" alt="Metro" width="340">
  </picture>
</p>

<p align="center">
  A self-hosted place where people and an agent work together.
</p>

<p align="center">
  <a href="#get-started">Install</a> ·
  <a href="#documentation">Docs</a> ·
  <a href="https://github.com/wnzn/metro/releases">Releases</a>
</p>

<p align="center">
  <a href="https://github.com/wnzn/metro/actions/workflows/ci.yml?query=branch%3Amain"><img src="https://github.com/wnzn/metro/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
</p>

![A Space room in the dark theme with Metro's activity expanded: the asker's default chat model answered, the List workspace call and its JSON result, then Metro's reply naming the files](docs/screenshots/agent-activity-expanded.png)

<sub>This screenshot was taken from the Metro 0.7.0 source.</sub>

Metro is a chat app for you or your team, with an agent built in. You run the
server yourself, or let the desktop app run one just for you. Each person
brings their own model, and each Space can give the agent tools over its
own files.

The guide below is for [Metro 0.7.4](docs/released-0.7.4.md), which builds
on [Metro 0.7.3](docs/released-0.7.3.md),
[Metro 0.7.2](docs/released-0.7.2.md), [Metro 0.7.1](docs/released-0.7.1.md),
[Metro 0.7.0](docs/released-0.7.0.md), [Metro 0.6.5](docs/released-0.6.5.md),
[Metro 0.6.4](docs/released-0.6.4.md), [Metro 0.6.3](docs/released-0.6.3.md),
[Metro 0.6.2](docs/released-0.6.2.md),
[Metro 0.6.1](docs/released-0.6.1.md),
[Metro 0.6.0](docs/released-0.6.0.md),
[Metro 0.5.1](docs/released-0.5.1.md)
and the [Metro 0.5.0 features](docs/released-0.5.0.md).
For later changes, see [In the source, not released](docs/next-source.md).

## Features

- **Personal Chat:** Send asks your agent directly; **Save note** keeps a message without starting a run. You can also see your agent runs across Spaces.
- **Spaces:** private groups of rooms. Only members see them, and only the owner adds people, renames or deletes the Space and manages its agents. Any member except the owner can leave.
- **Several agents per Space:** up to 16, each with its own `@handle`, description, instructions and tools, and one default. Every member can read their settings ([details](docs/spaces.md#agents)).
- **Child threads:** a room's agent can hand work to bounded threads that report back.
- **Clear addressing:** `@bob` only notifies Bob. An agent's `@handle` starts that agent; `@agent` or **Ask agent** starts the default agent, or the one your opt-in classifier picks.
- **Your own model:** a device connection keeps your vendor sign-in or key on your computer; a server-stored API profile keeps an encrypted key on the server. Each connection has its own model list. A run uses the model picked for that turn, else yours for that agent or Space, else your routing or default chat connection, and never falls back silently ([details](docs/settings.md#which-model-a-run-uses)).
- **Runners (optional):** give one Space's agent tools over that Space's own directory.
- **Native desktop app** with reactions, profiles, and dark and light themes.

- **[Pages and Daily briefs](docs/pages.md):** personal and Space dashboards, with previews before applying generated edits.
- **[Agent browser](docs/web-search.md#the-agent-browser):** open public HTTPS pages, local and private sites, and (with your approval) your open tabs in your foreground desktop app without saving the site first. Metro asks for approval by default. Local and private sites and open tabs are in the source, not released.
- **[Background tasks](docs/spaces.md#background-tasks):** start long-running commands on a supporting Space runner, then view their status, read recent output or stop them in the inspector.
- **[Built-in help](docs/spaces.md#metros-docs-for-agents):** ask a Space or personal Chat agent how Metro works or which setting you need.

Opt-in extras:

- **Scheduled prompts:** the agent gets your prompt once or on a recurrence, in Chat or a room.
- **Classification (per Space) and use-case routing:** Decisions decides which agent, if any, an unaddressed message is for, and which of your models answers.
- **Semantic search:** embeddings over what you can already read, reranked by Decisions.
- **Documents & media:** files you upload yourself, indexed on request and searchable by content.
- **[Web search and fetch](docs/web-search.md):** agent tools that run on your paired computer, with separate opt-ins.

New in 0.7.1 ([details](docs/released-0.7.1.md)):

- **Archive, unread counts and notifications:** organize your own lists, mute conversations, and choose what notifies you. Space owners can permanently delete Space threads.
- **Voice:** dictate into a draft or read a message aloud using configured speech connections.
- **Item tags and agent search:** link library files, Pages and conversations; agents can search using the asker's indexes and access.
- **Supervised browser testing:** opt in to let an agent test explicitly configured development origins in your desktop app, with your approval. See the [WebView limitation](docs/released-0.7.1.md#supervised-browser-testing-on-desktop).

Also available since 0.7.0:

- **Web tools on by default in Spaces**, and owners can still turn them off per agent.
- **Inspector:** a panel over the conversation with Context, Tools, Web, Files, Usage and Runs, minimized to a strip of facts ([details](apps/desktop/README.md#the-inspector)).
- **Runner MCP servers and skills:** several named MCP servers and an Agent Skills folder per runner, turned on or off per Space ([details](docs/runner.md#mcp-servers-and-skills)).
- **Web app:** the server image serves the same app in a browser at `/` ([details](docs/deploy.md#the-web-app)).
- **Editable agent prompts** for org admins in `/admin`, after Metro's locked safety rules ([details](docs/settings.md#agent-prompts-org-admins)).
- **Usage, Files and icons:** token counts per run, a browser for the Space runner's files, and icons from a pick list for Spaces, rooms, threads and Pages. The [unreleased source](docs/next-source.md) adds editable Files and a runner for Chat.

## Screenshots

| | |
| --- | --- |
| ![Acme #lobby in the dark theme: Bob Tan mentions Alice Moreno, Alice asks @agent what is in the workspace, Metro's answer, and the minimized inspector strip with context used, active runs, tokens today and Runner online](docs/screenshots/room-runner.png) | ![Personal Chat with the inspector open on Runs: two completed runs in Acme › #lobby, each with Open and Follow up, and New task](docs/screenshots/chat-runs.png) |
| People and the agent in a room | Personal Chat and agent runs |
| ![The inspector's Context tab over #lobby: 9% of the input budget, a bar of what fills it (Metro's rules, base prompt, agent, Space and room, tools, messages, this turn) and 2 skills · 1 MCP server in use](docs/screenshots/inspector-context.png) | ![The inspector's Tools tab: the dedicated Space runner online, the MCP server notes and the skills release-notes and rust-review, each with an on/off switch](docs/screenshots/inspector-tools.png) |
| Inspector: context | Inspector: the runner's MCP servers and skills |
| ![The web app at 390 points wide, three phone screens: #lobby with the strip, the navigation drawer, and the inspector as a sheet](docs/screenshots/web-app-phone.png) | ![/admin in the dark theme: the Agent prompts card, with Space rooms and threads using Metro's default and its default text shown](docs/screenshots/admin-prompts.png) |
| The web app on a phone | Agent prompts in /admin |
| ![Settings, Model connections: Add connection and one Chat connection to a local test endpoint, the default](docs/screenshots/settings-providers.png) | ![Scheduled tasks: daily at 09:00 Asia/Manila to Acme #lobby, a weekday nudge in Chat, a one-time task that fired, and a paused Friday retro in Europe/Berlin](docs/screenshots/scheduled-tasks.png) |
| Model connections | Scheduled prompts |
| ![Conversations search for "deploy checklist smoke tests": 7 results marked Reranked by Decisions, with matched words highlighted](docs/screenshots/semantic-search.png) | ![Documents & media search in similarity order, with no Decisions connection chosen: the top hit is shipping-contract.pdf, page 2](docs/screenshots/library-search.png) |
| Semantic search | Documents & media search |

Agent replies and model lists in these screenshots come from a local
scripted model; Decisions and embeddings use local fixtures. The scripts
that take them are in [apps/desktop/dev/screenshots](apps/desktop/dev/screenshots).

For Archive, item tags and inline previews, Notifications and Voice, see the
[0.7.1 screenshots](docs/released-0.7.1.md#screenshots).

## Get started

**Solo.** Install the desktop app and choose **Use locally**. It starts a
bundled Metro server on your computer, just for you, with no URL or token
to set up. Details: [docs/install.md](docs/install.md).

**Team.** An operator runs the `ghcr.io/wnzn/metro-server` image, with
local accounts or OIDC sign-in. Everyone else installs the desktop app and
connects with the server's URL and their own token. Details:
[docs/deploy.md](docs/deploy.md).

Prefer HTTPS or an SSH port forward for remote servers. The desktop asks
before sending a token over ordinary plain HTTP; see
[transport and proxy rules](docs/released-0.5.0.md#http-tailscale-and-proxies).

> **Latest release: [Metro 0.7.4](https://github.com/wnzn/metro/releases/tag/v0.7.4)**
> (2026-12-01). Downloads: `Metro-0.7.4-linux-x64.tar.gz`,
> `Metro-0.7.4-windows-x64.zip`, `Metro-0.7.4-windows-x64.unsigned-preview.msi`,
> `Metro-0.7.4-macos-arm64.tar.gz` and `Metro-runner-0.7.4-linux-x64.tar.gz`
> (each with a `.sha256`), the installer scripts, and `SHA256SUMS` with its
> Sigstore bundle. Images,
> listed by digest in the release's [`IMAGES.txt`](https://github.com/wnzn/metro/releases/download/v0.7.4/IMAGES.txt):
> `ghcr.io/wnzn/metro-server:v0.7.4` and `ghcr.io/wnzn/metro-runner:v0.7.4`
> (`linux/amd64`, `linux/arm64`), and `ghcr.io/wnzn/metro-embeddinggemma2:v0.7.4`
> (`linux/amd64`, no weights). The server image also serves the
> [web app](docs/deploy.md#the-web-app) at `/`. The [Apple-silicon build](docs/install.md#desktop-on-macos)
> is ad hoc signed, not notarized. Windows
> files are **unsigned** (no Authenticode signature), so expect SmartScreen
> warnings and check them against the Sigstore-signed `SHA256SUMS`
> ([docs/install.md](docs/install.md#check-a-download)). The desktop app
> hasn't been tried by a person on native Windows. Real vendor accounts and
> sign-ins remain unverified. See the [release record](docs/acceptance.md#published-metro-074-2026-12-01-github-release-v074).

## Repository layout

| Path | What it is |
| --- | --- |
| [`crates/server`](crates/server) | Server: Rust, Axum, SQLite, Rig model adapters |
| [`crates/auth`](crates/auth) | Local accounts and OIDC sign-in |
| [`crates/connector`](crates/connector) | Device connections, served from a person's own computer |
| [`crates/runner`](crates/runner) | Runner: per-Space tools, optional Docker sandbox |
| [`crates/desktop`](crates/desktop) | Desktop launcher and bundled local server |
| [`crates/model-protocol`](crates/model-protocol) | Model wire types and Decisions client |
| [`crates/tui`](crates/tui) | `metro-tui`, a terminal client |
| [`apps/desktop`](apps/desktop) | Desktop app in TSX on [Native Shell](https://nsh.dev) |
| [`services/`](services) | Reference media embedding service |
| [`packaging/`](packaging) | Release archives, images and installers |
| [`tests/e2e/`](tests/e2e) | End-to-end tests against the real binaries |
| [`docs/`](docs) | User and operator docs |

## Documentation

| Doc | About |
| --- | --- |
| [Install](docs/install.md) | Desktop and runner installers |
| [Deploy](docs/deploy.md) | Running a server for a team |
| [Spaces](docs/spaces.md) | Spaces, Chat, addressing, the API |
| [Auth](docs/auth.md) | Local accounts and OIDC |
| [Settings](docs/settings.md) | Model connections, sharing, appearance |
| [Runners](docs/runners.md) | Dedicated and registered runners |
| [Runner](docs/runner.md) | Runner settings and the Docker sandbox |
| [Schedules](docs/schedules.md) | Scheduled prompts |
| [Decisions](docs/system-one.md) | Classification, routing, semantic search |
| [Library](docs/library.md) | Documents & media |
| [Pages](docs/pages.md) | Personal and Space dashboards, Daily briefs |
| [Web search](docs/web-search.md) | Paired web devices and privacy |
| [Updates](docs/updates.md) | Update checks, installation and recovery |
| [Terminal](docs/terminal.md) | The `metro-tui` client |
| [Desktop app](apps/desktop/README.md) | The app, requirements, troubleshooting |
| [Acceptance](docs/acceptance.md) | What's verified, and how to repeat it |
| [Development](docs/development.md) | Building from source |
| [AGENTS.md](AGENTS.md) | Project rules for contributors |

## Contributing

Building from source, running the tests and taking screenshots are covered
in [docs/development.md](docs/development.md). Read
[AGENTS.md](AGENTS.md) before you change behaviour or docs.
