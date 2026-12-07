# Metro desktop

See [New in Metro 0.7.5](../../docs/released-0.7.5.md) for the latest published
features or [In the source, not released](../../docs/next-source.md) for later work.

The Metro desktop client, written in TSX on [Native Shell (NSH)](https://nsh.dev).
NSH renders it with each platform's own views: GTK 4 on Linux, AppKit on macOS,
and Win32 on Windows. No npm or Node is needed to build or run it.

## Install (users)

Download the build for your system from
[Releases](https://github.com/wnzn/metro/releases). The latest is
[Metro 0.7.5](https://github.com/wnzn/metro/releases/tag/v0.7.5)
([what was checked](../../docs/acceptance.md#published-metro-075-2026-12-02-github-release-v075)).
Local checks cited here ran on local builds, not on the release files.
You never need NSH, a
checkout or a terminal to use the app; the build commands further down are
for contributors.

- **Linux x64:** `Metro-<version>-linux-x64.tar.gz`. Extract the whole
  archive and start `Metro` at its top level. Keep `metro-server` and the
  `ui` folder next to it. Needs glibc ≥ 2.39, GTK ≥ 4.14, WebKitGTK 6.0 and
  the GStreamer base plugins ([runtime requirements](#runtime-requirements)).
  Since 0.3.2, the archive also holds an optional
  `install-desktop` script: `./install-desktop --install` (no `sudo`) adds
  Metro and its icon to your applications menu, and `./install-desktop
  --uninstall` removes them without touching your Metro data. Run it again
  if you move the folder. A local test archive of that source passed this
  check; the 0.6.0 Linux archive contains `install-desktop`.
- **Windows x64:** `Metro-<version>-windows-x64.zip`, a portable ZIP. See
  [Windows portable package](#windows-portable-package).
- **Apple silicon:** `Metro-<version>-macos-arm64.tar.gz`, ad hoc signed
  and not notarized. See [macOS installation](../../docs/install.md#desktop-on-macos).

Check each download against the `.sha256` file published beside it, or
against the release's Sigstore-signed `SHA256SUMS`
([check a download](../../docs/install.md#check-a-download)).

Per-user installer scripts for Linux and Windows, which check the
download, add a menu entry and optionally install Linux libraries, are
described in [docs/install.md](../../docs/install.md). The Linux installer
passed in a local test cut on Debian 13 and CachyOS
([acceptance](../../docs/acceptance.md#staged-installers-and-setup-at-57409bb-2026-11-23-project-manager-local)). They're published
with each release since 0.3.2 and listed in its signed `SHA256SUMS`; the scripts themselves
aren't code-signed. Unattended Windows CI exercised the script update path
with fixtures. Since 0.6.5, `install-metro-macos.sh` ships with the
Apple-silicon archive; CI installed it and checked it headlessly, but no
person has tried it on a Mac.

In 0.2.0, the first screen, **Connect to Metro**, offers two choices:

- **On this computer → Use Locally:** a private workspace that the app
  runs on this computer, just for you. It needs no server address or
  token, and its data stays on this computer, separate from any server you
  connect to.
- **Or connect to a server:** the URL and token your admin gave you
  ([README](../../README.md#get-started)).

Since 0.3.2 (checked natively in a Linux test
archive, [acceptance](../../docs/acceptance.md#staged-startup-server-attachments-and-device-sign-in-at-ba07516-2026-11-23-project-manager-local)):

- Metro opens your private workspace **On this computer** at launch by
  default.
- To use a shared server, open the account menu and choose **Add a
  server…**. Saved servers are a name and an address only; a token is never
  stored. **Stay signed in until Metro quits** (off by default) keeps it
  in memory for that run only.
- **Startup server…** in the account menu chooses what opens at launch:
  **On this computer** or one of your saved servers. **Manage saved
  servers…** renames or forgets them.
- Switching checks the target first and never needs a sign-out. If you have
  a message you haven't sent, Metro asks (**Leave your unsent message?**)
  before switching.

### Verified in the 0.2.0 Linux candidate

QA ran the packaged candidate in Debian 13 under Xvfb, as a non-root user,
from a read-only install, with Docker `--network none`
([acceptance](../../docs/acceptance.md)). It isn't a release.

- **Local workspace:** the local button (labelled *Open local workspace* in
  that candidate; **Use Locally** in the final wording) started the bundled server
  with no token or remote service. QA created a Space and posted a message,
  which showed its time. After quitting, the app's listeners and child
  processes had all ended. On reopening, the same room, the message and the
  saved profile and avatar were all still there
  (that QA screenshot isn't kept; [this one](../../docs/screenshots/local-workspace.png)
  shows the local workspace in the current source, against the app's test
  fixtures, with **On this device** in the account row).
- **Settings** opens as a window over the app, with **Profile**,
  **Runners**, **Model providers**, **Model routing** and **Appearance**.
- **Profile:** the display name and a picture chosen through the native
  Linux file picker were saved, and the avatar showed next to the message
  ([screenshot of the current source](../../docs/screenshots/settings-profile.png)). Your
  **User ID** is shown here, not in the sidebar.
- **Sidebar footer:** shows where you're connected and your id. It says
  *On this device* only when the session is positively identified as this
  app's own hosted local workspace. Any other server, including one you
  reach through a manual localhost port forward, shows its actual URL. The final
  0.2.0 source checks for the hosted local workspace itself
  (`onLocalWorkspace()`), and a test covers a manual port forward. A
  UI-validation build cut from older source showed the plain loopback
  address in local mode. The final archive hasn't been re-checked in the
  GUI.
- **Search** is a centered box at the top of the window.
- **Provider picker:** one searchable dropdown grouped by vendor. Each
  vendor shows how many ways it can be connected and its capabilities. For
  example, OpenAI is one row with three ways to connect.
  Each vendor's sign-in and key options are grouped under its name. Vendor
  marks are 21 monochrome SVGs bundled with the app, from
  `@lobehub/icons-static-svg` (MIT). They're tinted with the theme, shown
  only beside the vendor's own name, and never fetched over the network.
  Other providers get a lettermark.
- **In-app device bridge:** a separate packaged smoke of the app's device
  bridge with the bundled server passed.

### Also verified

These were checked in a packaged Linux UI-validation build, with no CLI,
separate runner or real vendor
([acceptance](../../docs/acceptance.md)):

- **Device connection in the app:** **Settings → Model Connections →
  Connect this device** asked for consent before pairing, and no device
  token was ever shown or entered. A test endpoint offered two models, and
  only the approved one was listed by **Test Connection** and used. The
  agent answered through it, and kept answering after signing out and
  after a full restart.
- **Local tools:** turned on separately for two Spaces from **Manage**.
  Each Space's listing showed only its own folder, and no model was called.
  Turning one Space off left the other on.

Checked by tests:

- **Local times:** message times are shown in your local time zone. Tests
  with `Intl` time zones verify the conversion from the server's UTC
  `created_at` ([spaces.md](../../docs/spaces.md#message-times)).

### Local tools on this computer

In the app's own local workspace, a Space's owner can open **Space Settings →
Runner → Advanced: dedicated token and local tools** and turn on local
tools. The agents in that Space can
then list and read files (`workspace.list` and `workspace.read`) in one
private folder on this computer, per Space, while Metro is open.

- They can't change files, run commands or programs, or see anything else
  on your disk. Links out of the folder are refused.
- It's per Space and owner only. It's offered only when the Space has no
  other runner, and it never replaces one. Turning it off revokes only its
  own pairing.
- It's only for this computer's own local workspace, never for a remote
  server, and never for personal Chat or model access.
- For tools on a remote server, use this computer's built-in runner below.
  Checks, MCP and commands need a separately installed runner run by an
  operator ([runners.md](../../docs/runners.md)).

### Three different ways to give a Space tools

They never stand in for each other.

| | Local tools | The app's personal runner | A standalone runner |
| --- | --- | --- | --- |
| What it is | Per-Space pairing in **Use Locally** | A real registered personal runner, run by the app | `metro-runner`, installed separately (binary or image) |
| Server | This app's own local workspace | Any Metro server you're signed in to | Any Metro server, local or remote |
| Who turns it on | The Space owner, under **Space Settings → Runner** | You, with **Set up** in **Settings → Runners** (or the installer's choice, for the local workspace) | Its operator |
| Attached to Spaces | That one Space | Only the Spaces the owner [explicitly chooses](../../docs/released-0.5.0.md#this-computers-runner) | As its owner or the Space owners choose |
| Tools | List and read | List and read; write and shell since 0.6.3 | List and read; check and MCP when configured ([runners.md](../../docs/runners.md)); write and shell since 0.6.3 |
| Runs while | Metro is open | Metro is open and signed in to that server | Its process or container runs |

**The app's personal runner** (`baff3f0`, `e0982d7`, installers at
`fb7cb06`, Settings screen at `57409bb`; checked in the native GTK app on
Debian 13 in the local
[57409bb setup cut](../../docs/acceptance.md#staged-installers-and-setup-at-57409bb-2026-11-23-project-manager-local), with
scripted models; released in 0.3.2, not checked on Windows or macOS).
Installing and recovery are in [docs/install.md](../../docs/install.md#the-desktops-own-runner).

- Since 0.6.2, it's created when you press **Set up** under
  **Settings → Runners → This computer's runner**, for the server and
  account you're signed in to, local or remote. In the app's own local
  workspace the installer's `enable-local-runner` marker also creates it
  without a press (in 0.6.1 and earlier, that marker was the only way).
  It's one personal runner per server and account, listed in **Settings →
  Runners**. Its credential is kept in one private file on this computer.
- Deleting it with **Delete…** under this computer's runner also turns it
  off here; its Space folders stay, and **Set up** creates a new one. (Since
  0.7.0, **Delete runner…** is in the ⋯ menu on its row under **Your
  runners**.)
- Metro **never attaches it** to a Space. Attach it yourself under
  **Manage**, as with any runner.
- It's identified by its runner ID only, never by its display name.
- Later starts reuse it. If it's deleted, revoked or rotated elsewhere,
  Metro doesn't recreate it on its own. If creating it was interrupted (for
  example the app quit before the server answered), it stops in an
  *interrupted* state and nothing is created or rotated automatically.
- Recovery is explicit: **Settings → Runners → This computer's runner →
  Reconnect…** explains the effect first, then rotates the recorded runner's
  token if it's still one of your personal runners, or otherwise creates a
  new, unattached personal runner. (The launcher's local API can also take
  a runner ID you choose; the screen doesn't offer that.)
- Each job must name a Space and uses that Space's folder. By default,
  this is a folder under the app's data folder. The runner refuses checks
  and MCP, uses no Docker, and opens no inbound port. It starts with the
  app once set up, and stops on
  sign-out, on switching server or account, and when Metro quits.
- Since 0.6.3, it also runs `workspace.write` and
  `workspace.shell`:
  - **Folder per Space.** **Change** under this computer's runner picks an
    existing folder for an attached Space; **Use Default** returns to the
    Space's own folder. Links and junctions, roots, the home folder
    itself, anything inside or containing Metro's data folder, and folders
    overlapping another Space's chosen folder are refused. Nothing is
    moved. A chosen folder that stops working shows why on its row and
    fails that Space's jobs visibly; there's no fallback to the default.
  - **Shell mode.** **Settings → Runners → Shell Commands** sets **Deny All**,
    **Ask Every Time** (default), **Decisions Checks** or **Allow All**,
    and who approves, **Runner Owner** (default) or **Any Space Member**,
    with a per-Space override or **Inherit**.
    **Allow All** applies only while the runner is attached to exactly
    one attachment (a Space or a Chat). Members
    see the effective policy, read-only, under **Space Settings → Runner →
    Shell Commands**.
  - **Approval cards.** A command that needs approval shows a card with
    the command in the room's run activity, with **Approve** and **Deny**
    for eligible approvers. It expires after 10 minutes.
  - **Access.** A shell command runs as you, with your access to this
    computer, including other Spaces' folders. There's no sandbox. See
    [install.md](../../docs/install.md#folders-and-shell-commands).
  - On Windows, commands run with `cmd.exe` in a job object; a process
    started just before it joins the job object may survive a stop.
- **Local tools** in **Use Locally** stay list and read only.

### Not verified yet

- **Device connections with a real vendor:** the in-app flow was verified
  only against a local test endpoint ([above](#also-verified)). No real
  vendor account or vendor sign-in has been tested. Vendor software such as
  the Claude Code CLI stays separate, and you install it yourself.
- **Status badges in the GUI:** in an earlier tested build, a **Starting…**
  badge could stay shown until the view was reopened. The final 0.2.0
  source fixes this: badges now move to *Serving from here* or *On* in the
  open view, which automated tests cover. The final archive hasn't been
  re-checked in the GUI.
- **Windows GUI:** earlier local GUI smoke tests ran under Wine on Linux,
  not on native Windows. The 0.2.0 candidate and later test archives
  opened a Metro window and their bundled server answered health checks,
  but the window rendered blank in later Wine checks and Wine reported
  no live window icon. Separately, the 0.4.0 release CI passed unattended
  MSI checks on a native Windows runner. No person has verified the
  desktop GUI or the MSI wizard on native Windows. See the
  [release record](../../docs/acceptance.md#published-metro-040-2026-11-25-github-release-v040).
- **Linux:** native GUI checks ran in Debian 13 under Xvfb, with scripted
  local model endpoints only. Other distributions, such as Arch or CachyOS,
  have no recorded GUI run; see
  [troubleshooting](#troubleshooting) for their runtime packages.
- App-wide consistency of icons and type: icons appear in the sidebar and
  Settings, but no app-wide check was recorded.
- **Local tools:** `workspace.read` hasn't been exercised in the app, and
  neither have arbitrary paths. In the UI-validation build, QA also saw
  the general runner token controls and *Runner attached* under the local
  tools card.
- Documents & Media: the native file picker was verified only for the
  profile picture. Library uploads, and audio and video playback and
  seeking, haven't been verified. In a headless GTK run of the source
  after 0.2.0, the audio player loaded a file's real duration (0:10) but
  showed no playback progress.

## What it does

- **Connect:** open the local workspace, or enter a server URL (default
  `http://127.0.0.1:8787`) and a bearer token. Plain `http://` is accepted only for loopback (`localhost`,
  `127.0.0.0/8`, `::1`). Remote servers need `https://`, so a token never
  crosses a network in clear text. Redirects are refused.
- **Chat:** your personal thread with the agent, outside every Space. Only
  you see it. Its agent can't see your Spaces. It can acknowledge with a
  reaction, and web tools require a separate [opt-in](../../docs/web-search.md).
  Next to it, the Chat shows active and recent
  **agent runs** in your Spaces (in 0.6.5 and earlier; since 0.7.0 the
  [inspector](#the-inspector) replaces this panel)
  (in a side panel at 1100 points and wider,
  or in a dialog when narrower; the icon-only panel button at the end of the
  Chat's header, or <kbd>Ctrl</kbd>/<kbd>⌘</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd>,
  shows and hides it, and a dot on it means a run is active), with three actions:
  Open (go to the room or thread), Follow up, and Stop. **New task** there
  sends a task right away, once, to the agent of a Space and room or thread
  that you pick explicitly. The recipient is spelled out before **Send to
  agent** ("To: agent in Acme › #lobby"). Follow up opens the same form, and
  Close folds it while keeping your draft. This is separate from
  **Scheduled Prompts › New Prompt**, which creates a schedule.
- **Asking in Chat:** **Send** or **Return** asks the agent directly, even
  with only attachments. **Save Note** doesn't start a run, including
  when the text mentions `@agent`. Attached files go to your Library,
  not to the model. See [Personal Chat](../../docs/released-0.5.0.md#personal-chat).
- **Model for agent turns** (released in 0.3.2): the **Model**
  button in the composer picks the model, and where supported the
  **Thinking level**, for agent turns you start in that place: your Chat,
  or a Space. **Default** keeps your normal routing or default connection.
  - The list holds only chat models you may use there: all models of your
    own connections (for a device connection, only the ones you approved,
    and only while it's online), plus the one saved model of each
    connection shared with you, with that Space or with the organization.
  - Thinking levels show only for models Metro knows exactly: Sign in with
    ChatGPT, and OpenAI or Anthropic API keys on their standard endpoints.
    **Provider default** sends no level.
  - The choice applies only to messages to the agent. Notes and people-only
    Space messages don't start a run.
  - The server checks the choice when you send and again when the run
    starts. If it's no longer allowed or available, that turn fails with an
    error; it never falls back to another model.
  - With no chat models at all, the picker offers **Model connections** to
    set one up. **Fetch models from …** asks your own server-stored
    connection for its list.
  - Since `93d7968` (checked in the native GTK app on Debian 13 in the
    local 57409bb setup cut; released in 0.3.2), the searchable list is grouped by provider, under its name and
    bundled mark (OpenAI, Anthropic and Gemini first, custom endpoints
    last). Each row shows the model, the connection's name and the levels
    the server advertised for it. Thinking levels are inline choices, and
    the closed button shows the model and its level, including **Provider
    default**. Which models are offered, and the checks on them, are
    unchanged.
- **Spaces:** a Space has its own rooms (starting with its `lobby`), members,
  and optional paired runner. A new account has no Spaces. It sees how to
  create one. Your user ID, to give an owner, is under **Settings →
  Profile**. There is no shared lobby.
- **Rooms and threads:** threads that an agent delegated
  (`parent_room_id`) appear under their parent room. A thread links back to
  its parent.
- **Drafts are per place:** each room, thread and the personal Chat keeps
  its own unsent text and mention chips while you move between them in a
  session. Switching workspaces asks first if any place still has one.
- **Mentions:** type `@` or press **@** to mention `@agent`, one of the
  Space's named agents by its `@handle`, or a Space member by their stable
  user ID. Released in 0.4.0 (covered by automated tests), the list shows each agent with its picture (or its initial
  on its colour) and each person with theirs. `@agent` is the generic agent:
  the Space's default agent, or your classifier's pick if you turned
  classification on in that Space. A named agent is sent by its id. Keys
  while the list is open and the caret is in the message box: <kbd>↑</kbd>
  and <kbd>↓</kbd> move (wrapping), <kbd>Tab</kbd> or <kbd>Return</kbd>
  inserts the highlighted one without sending, and <kbd>Esc</kbd> closes the
  list. Picked mentions show as chips. A chip goes away when its text is
  deleted, and all chips are cleared when you change room or Space.
  Mentioning a person never starts agent work. Only an agent mention or
  **Ask Agent** does. Messages show their audience and recipients, and
  `@you` is highlighted.
- **Ask Agent in a Space with several agents** (released in 0.4.0;
  covered by automated tests): **Ask Agent** gets a small
  chevron that chooses which agent it asks. The Space's default agent is
  preselected and the button names the chosen one (**Ask Coder**). **Let the
  classifier choose** is offered only when you have a Decisions connection
  you can use there and turned classification on in that Space's
  preferences; then no agent is named and your classifier picks. A Space
  with one agent shows no chooser.
- **Reactions:** 👍 👀 ✅ 🙏 ❤️ 🎉 on human and agent messages, in rooms,
  threads and the Chat. Your own reaction is highlighted. The agent's
  acknowledgement is labelled "agent", and screen readers hear who reacted.
  Reactions are folded from `reaction` events and are never shown as
  transcript lines.
- **Test Runner** (every member, in **Space Settings → Runner**):
  lists the workspace on this Space's runner; no model is used. It runs the
  deterministic `workspace.list` and posts the listing in the room you have
  open in that Space. It is offered only while the Space has a runner
  attached or paired. Attached or paired means jobs go to that runner. It
  does not mean the runner is online. The call and its listing show as one
  collapsed **Runner activity** group, and since no model is called it never
  says "thinking".
- **Agent activity:** each agent turn shows as **one** collapsed group, not a
  row per tool. Released in 0.4.0 (covered by automated
  tests), a Space turn shows its agent's name and picture (or
  initial), and its reply in the transcript does too, instead of the generic
  agent mark. The collapsed line also says how the agent was chosen when
  that adds something, such as **Picked by classifier: Coder**; the opened
  timeline repeats it first, then the route, the reasoning summaries the
  provider returned (`reasoning_summary` events) and each tool call with its
  output. The turn is identified by the event's `activity` metadata
  (`id`, `name`, `source`, and a lifecycle `phase` on `kind: "activity"`
  events). While the turn runs, the group reads **`<name> is thinking…`**
  (`Metro` when the server sends no name), even before its first tool. Once
  it ends, it reads **`<name>’s activity`**. A failed, cancelled or interrupted
  turn, or a failed tool, carries a badge that stays visible while collapsed.
  One press (or Space/Return) opens every step in order: the calls with their
  arguments, the results, and any summaries the model provider shared. Very
  long tool output still folds. Metro shows no chain of thought of its own. The
  group stays where its first event appeared, and later steps join it
  without moving other messages or closing it on the next poll. In the
  0.7.5 release, agent replies stay in the transcript in full
  without folding; people's long messages retain their fold.
  See [Messages](../../docs/messages.md#markdown). Older events without
  metadata each stay a separate collapsed
  group, because which run they belong to is unknown.
- **Which model answered:** a turn's `started` marker carries the route the
  server recorded (`activity.route`). When it's worth saying (a use case, a
  model chosen for that message, a start by Decisions or a scheduled
  prompt), the collapsed group shows one compact badge, such as **Routed:
  Incident review · 91%** (or **Routed: chosen model**). Opening the group
  adds one line: where the model came from, its provider and model ID, and
  the server's short reason. The raw probability (`p 0.91`) is never
  shown. Connection IDs are
  never shown, and the route is not counted as a step. A turn that answered
  with no steps keeps a row only when it has such a badge. A message that
  Decisions judged to be for the agent is labelled **agent · detected by
  Decisions**, never as an `@agent` its sender typed. The app never sends
  `addressed_by`; only the server sets it.
- **Search** (the box at the top of the window; <kbd>Ctrl</kbd>/<kbd>⌘</kbd>+<kbd>K</kbd>
  focuses it): **Return** runs the full search. The
  Search page has two modes, **Conversations** (messages you can read) and
  **Documents & Media** (your indexed files), and no second query field.
  A result opens your Chat, or the room or thread it came from, if you're
  still a member. Results show no raw scores.
  **Quick results:** about 220 ms after you stop typing, the app sends a
  literal lookup to your Metro server only (`POST /v1/search/quick`). It
  doesn't index, embed, rerank or call a model.
  - Up to 8 suggestions show in a scrollable list: messages, with a
    snippet, and file names with their extensions.
  - Suggestions come only from what you can read now: your personal Chat
    and library, and your current Spaces, threads included. On Search and
    Library they follow that page's mode and scope.
  - Choosing a suggestion opens it, with access checked again.
  - **More results**, always last, opens full Search with the query and
    runs it. **Return** with nothing chosen runs the full search.
  - A query over 200 characters gets no quick lookup, but Return still
    works.
  - See [system-one.md](../../docs/system-one.md#quick-results-as-you-type).
- **Library** (sidebar): your personal library and the files of Spaces
  you're in. **Upload**, then **Open** on each row. The row's **More** menu
  holds **Index** (or **Index again**), and **Delete…** for the uploader or
  the Space owner, which asks first. On this page, the top search box searches
  documents and media. The media model is chosen in **Settings › Model
  Choices › Documents & Media**. See [docs/library.md](../../docs/library.md).
- **Scheduled Prompts** (sidebar; **Scheduled tasks** in 0.7.5 and
  earlier): **New Prompt** creates a schedule. Each card has **Edit**
  (the **Edit Prompt** form), and **History**, **Pause**/**Resume** and
  **Delete…** (confirmed with **Delete Prompt**) in its **More** menu.
  See [docs/schedules.md](../../docs/schedules.md).
- **Account row** (sidebar footer): your picture, name and host, with the
  connection's status as a dot (and words only while reconnecting or
  connecting). Its menu offers **Copy server URL**, **Copy ID** and **Sign
  out**.
- **Icon rail:** the sidebar's toggle (<kbd>Ctrl</kbd>/<kbd>⌘</kbd>+<kbd>B</kbd>)
  collapses it to a rail of icons: Chat, Library, Scheduled Prompts, each Space
  as its initial tile, Settings and your picture. Each name is the icon's
  tooltip and accessible name.
- **Resizable panels** (released in 0.4.0; covered by automated tests): drag the thin handle on the inner edge of the sidebar
  (200–400 points), of Chat's agent runs (260–520) or of the Settings and
  Space Settings sections (180–320, one width for both). Double-click the
  handle to restore the default width (headless tests can't double-click,
  so that part is unchecked). The handle is also a keyboard stop:
  <kbd>←</kbd>/<kbd>→</kbd> move the edge by 16 points (with
  <kbd>Shift</kbd>, 64), <kbd>Home</kbd>/<kbd>End</kbd> go to the narrowest
  and widest, and <kbd>Return</kbd> restores the default. Dragging the
  sidebar well below its narrowest width collapses it to the icon rail. Each
  width is remembered on this device, like the collapsed state.
- **Space Settings:** every member opens a Space's settings from the cog
  in the room's header, from the **⋯** that shows when hovering the Space in
  the sidebar (**Space Settings**, **Agents**, **Your preferences**), or with
  a secondary click on its tile in the icon rail. **General** renames and
  describes the Space and deletes it (owner, with its exact name typed), or
  leaves it (other members). **Agents**: everyone reads each agent's name,
  handle, description, instructions and tools; only the owner adds, edits,
  deletes, sets the picture and makes one the default. **Your preferences**
  are only yours: classification of your own unaddressed messages there,
  model routing on or off there, and your default model in the Space and per
  agent, each with its thinking level when the model offers levels.
  **Members** shows the roster, and **Runner** shows the assignment and
  **Test Runner**. Only the owner manages members and the assignment.
  See [Space Settings](../../docs/released-0.5.0.md#space-settings).

Chat, Search, Library and Scheduled Prompts are your own pages, outside every
Space, and work with or without any Space. The entries above describe the
source after 0.2.0, released in 0.3.2. Quick results were
checked natively at `95a3d2b` ([acceptance](../../docs/acceptance.md#staged-quick-search-as-you-type-2026-11-23-project-manager-local)). Before they
were added, native runs checked the full search's Return behaviour with its
scope and type filters, folded zero-similarity results, the Library
page, the media model in Settings, scheduled-task cards with the History
menu, the routing badge's percentage, the account row, and Chat's **New
task** form were checked in a native Linux GTK run, in dark and light themes,
of the source after 0.2.0 (before 0.3.2). Below 1100 points, Chat's runs open
in an **Agent runs** dialog from a **Runs** button. At 860 points, a native
recheck of source `13c80b4` showed that **Escape** and **Close** each
returned the typed draft unchanged. At 1200 the runs stay inline. The
composer hint stays clear of **Ask Agent** and **Send**. In a room at 720
points it wraps to two lines and ends with an ellipsis, and its accessible
label keeps the full wording. The account menu's items and the Ctrl/⌘+K shortcut are covered
by automated tests. Windows and macOS weren't checked.
- **Manage** opens **Space Settings → Members**. To change assignments,
  use the [guarded Runner page](../../docs/released-0.5.0.md#guarded-runner-changes);
  only the Space owner can attach or detach a runner or manage a
  dedicated token.
- **Settings** (sidebar, available with or without any Space):
  - **Profile:** edit your display name, bio and picture, and copy your
    stable User ID.
  - **Runners:** add a named runner, either personal or (for org admins)
    organization-wide. Its token is shown once, masked until you press Show,
    next to copyable steps for the prebuilt runner of this app's version:
    either download `Metro-runner-<version>-linux-x64.tar.gz` from Metro
    Releases, check its `.sha256` and start its `run-runner` with the token in
    a mode-600 file, or run `ghcr.io/wnzn/metro-runner:v<version>` with
    `docker run --env-file ./runner.env` and a named volume at `/workspace`.
    Each Space gets `spaces/<space id>/`. Metro never asks you to build the
    runner. Since 0.6.2, these steps are on tabs
    for both this token and a Space's dedicated token: **Linux**, **Docker
    run** and **Docker Compose** (a `compose.yaml` that reads the same
    `runner.env` and uses a named workspace volume); **Cloud** is shown as
    coming soon and can't be chosen.
    No command or template contains the token. Rotate and delete are offered
    only to whoever manages the runner (its owner, or org admins). Both are
    confirmed first, with the Spaces you can see that use the runner.
  - **Model Connections:** the providers come from the server's
    `/v1/provider-catalog`, grouped by vendor in a searchable dropdown.
    **On this device** connections run inside the packaged app: **Connect
    this device** pairs it without showing a token, and **Manage
    connection** follows once paired. Metro has no vendor key field for
    them. The connection shows as paired, online or offline, and you can
    unpair it with a confirmation. (A copy of the app run without its
    launcher, such as a development build, has no device helper and instead
    shows `metro-connector` commands for a connector an operator already
    installed on a headless computer.) **Server-stored API profiles**
    take an API key that is sent once and never read back. Custom endpoints
    must match one of the operator's approved URLs exactly. **Save and fetch
    models** lists models, or you enter a model ID by hand when the endpoint
    can't list them. You can also make a connection your default and replace
    or delete it.
    Each connection serves one **capability**, fixed by its provider: **Chat**
    (answers), **Decisions** (typed decisions) or **Embeddings** (search).
    The list filters by capability, each connection shows its capability,
    and each capability has its own default: making a Decisions connection
    the default never changes your chat default. A provider that can't list
    its models needs a model ID before it's saved, and a custom-endpoint
    provider with no approved endpoint can't be saved at all.
    **Sharing…** (owner only) sets who else may use a connection: **Only me**
    (the default), **Selected Spaces** (only Spaces you're in, and only while
    both you and they are members) or the **Organization**. Saving **Only
    me** revokes it. The panel says what sharing means: others can send
    requests through it and use your credits, plan or device, you can see
    what they send and may pay for it, and they never see its base URL, key,
    sign-in or device token. A connection needs a model before it can be
    shared. In a connection's details, each model of its list shows its
    display name as text with its ID beneath; the pencil (or a press on the
    name) renames it in place, <kbd>Return</kbd> saves and <kbd>Esc</kbd>
    cancels. A Sign in with ChatGPT connection shares only a bring-your-own
    preset: each person signs in with their own account.
  - **Model Choices** holds **Documents & Media**: **Index and Search with**
    picks your media model (only media-capable connections), and
    **Where Your Files Go** says what Index and search send, and to whom.
    Use-case routing is off by default and only applies
    to your own runs. Pick a **Decisions** connection, an **embeddings model** for
    search, and a **fallback answer model**. Each picker offers only models of
    its capability that you own or that are shared with you, grouped by whose
    they are; one with no model, or a preset you can't run yet, can't be
    picked. **Use-case routing** has editable named use cases (name,
    description, answering chat model, up to 16) and a minimum confidence.
    Addressing classification is a separate opt-in in each Space's
    **Your preferences**. **Where your text goes** says, from what is chosen,
    which endpoint receives which text, whose it is, and what is never sent.
    The page saves the whole draft at once; leaving it drops unsaved edits.
  - **Monitoring:** choose one source: **This computer** when the helper
    is available, **My Chat**, one Space you own, or **Organization**
    if you're an org admin. Events from different sources aren't combined.
  - **Appearance:** Dark (the default), Light or System.
  - Every token or key shown once is wiped from memory when you press Done,
    change page, Space or room, or disconnect. None of them is stored.

### The inspector

Since 0.7.0, an **inspector** floats over the Chat and Space
conversations, docked on the right, without narrowing the conversation. It
replaces the Chat's **Agent runs** panel described above. It describes
the conversation the message box writes to, and reads nothing for it until
that conversation has loaded.

- **Minimized** (the default), it's a strip of facts: context used, active
  runs, tokens today, and whether the Space's runner or your web computer
  is online. The header's toggle or <kbd>Ctrl</kbd>/<kbd>⌘</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd>
  opens and minimizes it. The keyboard reaches the strip after the
  conversation and its message box.
- **Tabs:**
  - **Context:** what fills the model's context (Metro's rules, the base
    prompt, the agent, Space context, tools, summary, history), against
    the compaction budget, with **Compact now** (`/compact` without a
    focus; your draft is untouched). See [Context](../../docs/spaces.md#context).
  - **Tools:** the Space runner's MCP servers and skills, with their
    status. The Space owner turns each on or off for the Space; members
    read. A runner config file that can't be used is explained here, with
    its detail for the owner. See
    [MCP servers and skills](../../docs/runner.md#mcp-servers-and-skills).
  - **Web:** searches and pages agents read and https links in the
    conversation's messages. Nothing loads until you press one. Pages open
    in a private web view that stays on HTTPS or HTTP for recognized private
    addresses: other navigation is
    stopped as soon as it's reported and goes back (its first request may
    already have gone out). A page's downloads are staged in Metro's data
    folder and deleted when they finish, never saved to Downloads. In the
    web app, and where no web view is available, links open in a browser
    tab. Don't open private or credential-bearing links there. Agents
    use it under [The agent browser](../../docs/web-search.md#the-agent-browser);
    **Settings → Web Search → Agent Browser** shows this desktop's readiness
    and saved sites. Public HTTPS browsing without a saved site and
    **Allow Always** for public HTTPS are available since 0.7.3. Since
    0.7.5: **Local and Private Sites** (on by
    default, per Space override), agents using one of your open tabs, and no
    limit on tabs (the strip scrolls). In 0.7.1,
    Linux with stock NSH 0.6.1 can't run agent actions (no `evaluate`);
    0.7.2 uses a message bridge instead on every platform, verified by a
    handshake; a scripted agent drove a real page with it on Linux
    GTK/WebKitGTK under Xvfb (macOS and Windows unchecked). A web view that
    fails the handshake shows *This
    computer’s browser can’t run agent actions yet.* there. Your own
    tabs work either way.
  - **Files:** browse the runner's workspace, open editable text files and
    save changes. Since 0.7.5 the same tab is available in a Chat with an
    eligible runner, in its default or chosen folder.
    See [Files](../../docs/spaces.md#files).
  - **Tasks:** see background task status and output and stop tasks.
    Since 0.7.5 Chat also supports tasks with an eligible runner.
  - **Usage:** your tokens for this conversation, today and this month,
    and for the Space owner the Space's totals by member. See
    [Usage](../../docs/spaces.md#usage).
  - **Runs:** this conversation's runs and others in the Space; in the
    Chat, your runs across Spaces with Open, Follow up, Stop and Retry,
    and **New task**, which works as described above.
- **Width and Expand** (since 0.7.2). Drag the
  inspector's edge to make it wider than 600 points. While the window
  still leaves the conversation enough reading width, the conversation
  stays clear of the inspector; once it can't, the inspector floats over
  the conversation instead of squeezing it. On a wide window the **Web**
  tab (and **Files** since 0.7.5) has **Expand** to fill the transcript area and
  **Restore** brings the conversation back; this device remembers which. Open tabs and their pages are kept, and the message
  box stays available. While covered, the transcript is treated like the
  covered transcript on a narrow Linux window: it doesn't mark messages
  read or read replies aloud, its messages can still notify you, and
  uncovering it doesn't replay replies that arrived meanwhile. See
  [New in Metro 0.7.2](../../docs/released-0.7.2.md#agent-browser-and-a-larger-inspector).
- **More tabs.** When the panel is too narrow for every tab, the ones that
  fit stay in the row, in the checklist's order, and the rest are under
  **⋯ More tabs** at the row's end. The open tab always stays in the row.
  The menu works with the keyboard like any other.
- **Checklist.** A checklist chooses which tabs and strip facts this device
  shows. The last tab a place shows can't be hidden.
- **Escape** closes one thing at a time: the checklist, then an open thread
  pane, then the inspector.
- **Reads.** An open tab refreshes on a timer. The strip reads once per
  conversation, then context after new messages (at most every 10 s) and
  after a run ends, usage after a run ends, and the runner or web computer
  when you come back to the app. A room reads its active-run count when it
  opens, after new events (at most every 5 s) and when you come back; the
  full runs list is polled only while **Runs** is open. Nothing refreshes
  while Metro isn't the focused app.
- If the Chat's Agent runs panel was open in 0.6, the inspector opens once
  on **Runs** in the Chat.
- On a phone-width window the strip uses shorter words ("No runs",
  "12k tokens"); its spoken label keeps the whole wording.

| | |
| --- | --- |
| ![The minimized inspector over #lobby in the light theme: one strip with context used, active runs, tokens today and Runner online](../../docs/screenshots/inspector-strip.png) | ![The Context tab: the share of the input budget used, a bar of its parts with the auto-compact marker, the parts listed with their token counts, 2 skills · 1 MCP server in use, and Compaction](../../docs/screenshots/inspector-context.png) |
| Minimized: the strip | Context |
| ![The Tools tab: the dedicated Space runner online, the MCP server notes (not started yet) and the skills release-notes and rust-review, each with an on/off switch](../../docs/screenshots/inspector-tools.png) | ![The Files tab: the Space runner's workspace with docs/, src/, Cargo.toml and README.md, read only](../../docs/screenshots/inspector-files.png) |
| Tools | Files |
| ![The Usage tab in the light theme: one table of tokens, input, output and model calls for this conversation, today, this month and the Space, then the latest runs here and the Space's totals by member](../../docs/screenshots/inspector-usage.png) | ![The Runs tab in the light theme: two completed runs in this conversation, each with Open; Runs sits in the tab row and Usage moved under ⋯](../../docs/screenshots/inspector-runs.png) |
| Usage | Runs |
| ![The ⋯ More tabs menu open under the tab row, holding Runs](../../docs/screenshots/inspector-more-tabs.png) | ![Personal Chat with the inspector open on Runs: two completed runs in Acme › #lobby, each with Open and Follow up, and New task](../../docs/screenshots/chat-runs.png) |
| More tabs | Runs in the Chat |

These were taken from the source with a local scripted model, the real
server and a real dedicated runner on loopback.

## Runtime requirements

- **Linux x64:** glibc ≥ 2.39 (for example Ubuntu 24.04, Debian 13 or a
  current Arch-based system), GTK ≥ 4.14, **WebKitGTK 6.0** and the
  GStreamer base plugins, plus ALSA (`libasound.so.2`) for microphone
  capture. See [Linux runtime libraries](../../docs/install.md#desktop-on-linux-install-metro-linuxsh)
  for distribution-specific packages.
- **Windows x64:** 64-bit Windows 10 1809 or later, or Windows 11 (see
  [below](#windows-portable-package)). Native CI checks were unattended;
  the GUI hasn't been verified by a person on native Windows.
- **macOS:** Apple silicon only; CI verified the install and bundled
  server headlessly. A GUI launch has not been verified.

Building, testing and capturing screenshots of the app from source are for
contributors only, in
[docs/development.md](../../docs/development.md#the-desktop-app).

## Troubleshooting

- **Linux: Metro doesn't open, or exits at once.** Usually a runtime
  library is missing, most often WebKitGTK 6.0. Install the packages for
  your distribution listed under
  [runtime requirements](#runtime-requirements), then start `Metro` again
  from the extracted folder. `install-metro-linux.sh check-deps` names
  what's missing, and `--install-deps` (opt-in) runs that fixed package
  command through `sudo` ([install.md](../../docs/install.md#desktop-on-linux-install-metro-linuxsh)).
- **Test Connection lists models, but the agent doesn't answer.** For a
  connection **On This Computer**, **Test Connection** goes through the
  Metro server to this computer, which asks the vendor for its model list
  with your sign-in or key. For Sign in with ChatGPT that's an
  authenticated `GET /v1/models`. Metro then shows only the models that are
  in **both** the vendor's list and the ones you approved on this computer.
  - If the vendor's list fails (sign-in expired, network, vendor error),
    the test fails.
  - If none of your approved models is in the vendor's list, the test
    succeeds but lists nothing usable. Approve a model the vendor offers.
  - A model in the result proves the sign-in can list models and the device
    is online. It isn't an inference: no question is sent. A reply is a
    separate request that can still fail, for example if the plan doesn't
    include that model or thinking level. Read the error shown in the
    conversation, check what's chosen under **Model**, and sign in again
    under **Manage connection** if asked.
- **A model is missing from the composer's Model list.** Opening **Model**
  in the composer makes no vendor call. It asks the Metro server, which
  answers from what it already knows: for a device connection, the models
  you approved on that computer, as the device reported them while online
  (not checked against the vendor; use **Test Connection** for that). So
  approve the model under **Approved models → Change…** and keep Metro open
  so the device is online. A shared connection offers the models its
  owner left enabled and available. For your own server-stored connection, **Fetch
  models from …** in the picker asks the vendor for a fresh list.
- **A runner is attached, but tools never run.** *Attached* only means the
  Space's jobs go to that runner, not that it's online. A runner connects
  out to the Metro server and needs no inbound port, so it must be able to
  reach the server's address. Inside a container, `127.0.0.1` is the
  container itself: set `METRO_SERVER_URL` to the server's `https://`
  address, or to its Compose service name on the same Docker network
  ([runners.md](../../docs/runners.md#3-choose-a-server-url-the-container-can-reach)).
  Local tools in **Use Locally** need no runner.
- **Metro's own errors on this computer** (released in 0.3.2:
  `322dc9b`, with Sign in with ChatGPT details from `9144e1c` and
  `38749f3`; covered by automated tests. In the local 57409bb setup cut its
  view opened natively on Debian 13, but no failure was injected into it;
  no real-account run). The packaged app keeps a
  short private list of its own failures on this computer: the launcher or
  window failing to start (including exit status 127, usually a missing
  library), the bundled local server stopping, and the device connection
  going offline, being refused or failing to list models.
  - For a failed Sign in with ChatGPT call, an entry also records, in a
    fixed form: whether it was the model list or a chat turn; where it
    stopped (the sign-in on this computer, the HTTP answer, the response
    stream, the network, or translating the request); the numeric HTTP
    status; and OpenAI's error code and parameter only when they're on a
    fixed list of documented values, otherwise `unrecognized`. Response
    bodies, vendor messages, request IDs and headers are never kept.
  - Those details stay on this computer. The Metro server only gets the
    fixed, coarser error text, such as asking you to sign in again on the
    device.
  - Released in 0.4.0 (covered by
    automated tests; no real-account run), a successful ChatGPT answer Metro still can't read
    is recorded as `chatgpt_unusable_response`, with only the class of its
    media type (`event_stream`, `json`, `other` or `missing`), never the
    body. Try again; if it keeps failing, update Metro.
  - At most 100 entries, never message text, paths, addresses or tokens.
    The file is `monitoring/events.json` in the app's data folder
    (`~/.config/metro-desktop` on Linux, `%LOCALAPPDATA%\Metro\Desktop` on
    Windows). The app reads it through the launcher's local service, which
    refuses requests without the app's own credential.
  - Since `5f4463e` (checked in the native GTK app on Debian 13 in the
    local 57409bb setup cut, except an injected device-local failure;
    released in 0.3.2), **Settings → Monitoring** shows one source at a time, never combined:
    **This computer** (this list), **Your account on this server** (your
    personal Chat's events, only you), **Spaces you own** (one Space), and
    **Organization** for org admins. A server or helper too old to support
    a source shows it as unsupported, with no fallback.
- **Asking for help.** Describe what you did and the exact message Metro
  showed. Never send anyone your tokens, keys, sign-in files, `.env` files,
  databases or raw logs, and don't post screenshots that show a token.

## Windows portable package

The release file is `Metro-0.7.5-windows-x64.zip`, a portable build with
no installer.
Release ZIPs ship without an Authenticode signature for now
([install.md](../../docs/install.md#desktop-on-windows)). No native Windows
GUI check by a person is recorded. Earlier
[portable GUI smoke tests](../../docs/acceptance.md#verified-windows-x64-portable-package-built-on-linux-2026-11-22-packaging-local)
ran under Wine on Linux; the release's native CI MSI checks are separate.

1. Check the ZIP against its `.sha256` file, for example with
   `Get-FileHash Metro-<version>-windows-x64.zip -Algorithm SHA256` in PowerShell.
2. Extract the **whole** ZIP. Don't run the app from inside the archive.
3. Run `Metro\Metro.exe`. Keep the `nsh` folder next to it, because it holds
   the app bundle.

It needs 64-bit Windows 10 1809 or later, or Windows 11. If Windows reports
that `VCRUNTIME140.dll` or `VCRUNTIME140_1.dll` is missing, install the
[Microsoft Visual C++ v14 Redistributable (x64)](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist).
Windows N editions may also need the Media Feature Pack.

The package holds no credentials and no server. Point it at your Metro
server, and use HTTPS when the server is remote.

## Layout (contributors)

```text
App.tsx                 entry: the connect screen or the signed-in shell
nsh.json                app id, NSH version, window, theme
theme/theme.json        design tokens (light and dark): colors, tones, spacing, type, radius
src/ui/                 the replaceable styled layer: tokens.ts maps semantic names to
                        theme classes, primitives.tsx holds the components features compose
src/api/                HTTP contract (client.ts) and the server-URL guard (serverUrl.ts)
src/store.ts            session, sync loop, caches, actions: no UI
src/settings.ts         Settings state: runners, Space runner, provider catalog and connections,
                        the one-time token reveal; hooks into store.ts's session lifecycle
src/routing.ts          Model routing draft and its rules, the models you may pick, and
                        connection sharing; same session and race rules as settings.ts
src/features/           screens: ConnectScreen, Shell, Sidebar, SpaceView, ChatView,
                        ManageSpace, Conversation (transcript and composer), eventKinds,
                        activity/ (one collapsed group per agent turn), SettingsView, RunnersSettings,
                        ProvidersSettings, RoutingSettings, AppearanceSettings, SearchView,
                        ScheduledTasksView, TokenReveal (one-time token panel),
                        setupTemplates (non-secret Docker and metro-connector steps)
test/fakeServer.ts      in-memory server double for the tests and the dev mock
App.test.tsx, src/**/*.test.ts   headless tests
dev/                    mock server and screenshot tooling
```

**Restyling.** Feature components pass only semantic props (`variant`,
`tone`, `gap`) and never name a color, size or class. Change
`theme/theme.json` to re-theme the app, or replace `src/ui/` behind the same
exports to swap the component set.

## Sync and state

- **Polling:** one loop per connection. It polls the active room, or the
  Chat, every 1.5 s with `?after=<cursor>`. It refreshes the Space and room
  lists every 10 s, and runs every 3 s while the Chat is open. Sending,
  reacting, or switching polls immediately.
- **Scoped caches:** events, cursors, reactions, members and in-flight
  requests are keyed by Space + room. Every lobby is called `lobby`, so the
  Space is always part of the key. Each request checks on return that its
  session is current and its Space hasn't been purged since, using a
  per-Space epoch. A late answer never lands in another Space or after access
  is lost.
- **Deduplication:** events at or below a room's cursor are dropped, so
  overlapping or repeated responses never duplicate rows.
- **Errors and retries:**
  - 401 ends the session and the connect screen says why.
  - 403 or 404 on a Space reloads the Space list. A Space you lost is
    purged, and you go to the Chat, never silently to another Space.
  - Network errors, timeouts, 5xx and 429 back off from 1 s up to 30 s,
    with a "Retry now" banner. The transcript stays on screen.
- **Secrets:** the access token is held in memory only. It never reaches
  storage, logs or the UI. Only the server URL and the last Space are
  remembered.

## Stable test IDs

These IDs are used by the tests and screenshot steps; keep them stable:

- **Connect:** `server-url`, `access-token`, `connect`, `connect-error`,
  `connect-screen`
- **Shell:** `workspace`, `sidebar`, `nav-chat`, `nav-search`,
  `nav-schedules`, `space:<sid>`,
  `room:<rid>`, `room-list`, `new-space-toggle`, `new-space-name`,
  `create-space`, `new-room-toggle`, `new-room-name`, `create-room`, `my-id`,
  `copy-id`, `disconnect`, `connection-state`, `server-origin`
- **Room:** `space-view`, `room-title`, `open-parent`, `runner-state`,
  `run-demo`, `manage-space`, `transcript`, `event:<id>`, `composer`, `send`,
  `ask-agent`, `ask-agent-choose`, `ask-agent-choose:<agent id|classifier>`,
  `mention`, `mention-picker`, `pick:agent`, `pick-agent:<agent id>`,
  `pick:<user>`, `mention-chips`, `mention-chip:agent`,
  `mention-chip:agent:<agent id>`, `mention-chip:<user>`,
  `recipient:<event>:<agent|agent:<agent id>|user>`, `space-settings-open`, `reactions:<id>`, `react:<id>`,
  `palette:<id>`, `pick-reaction:<id>:<emoji>`, `reaction:<id>:<emoji>`,
  `notice`, `action-error`, `connection-banner`, `retry-now`
- **Space Settings:** `space-menu:<sid>`, `space-settings:<sid>`,
  `space-agents:<sid>`, `space-prefs:<sid>`, `rail-space-settings:<sid>`,
  `space-settings`, `space-settings-close`, `space-default-thinking`,
  `agent-thinking:<agent id>`
- **Chat:** `chat-view`, `chat-onboarding`, `chat-onboarding:<way>`, `onboarding`, `onboarding-id`,
  `onboarding-space-name`, `onboarding-create-space`, `runs-aside`,
  `runs-list`, `runs-error`, `run:<id>`, `run-open:<id>`, `run-follow:<id>`,
  `run-stop:<id>`, `dispatch`, `dispatch-space:<sid>`,
  `dispatch-room:<rid>`, `dispatch-text`, `dispatch-recipient`,
  `dispatch-send`, `dispatch-error`, `dispatch-notice`
- **Activity:** per group, where `<key>` is `<source>:<activity id>` (for
  example `agent:run_…`, `demo:demo_…`) or `event:<event id>` for an older
  uncorrelated event: `activity:<key>`, `activity-toggle:<key>`,
  `activity-title:<key>` (no steps yet), `activity-outcome:<key>`,
  `activity-details:<key>`, `activity-route-badge:<key>`,
  `activity-route:<key>` (opened), `activity-pick:<key>`,
  `activity-pick-text:<key>` (opened), and `activity-step:<event id>` for each step
- **Manage:** `manage-space`, `close-manage`, `members-card`,
  `members-list`, `member:<user>`, `remove-member:<user>`, `add-member-id`,
  `add-member`, `add-member-unsigned`, `add-member-confirm`,
  `add-member-cancel`, `runner-card`, `runner-paired`, `attached-runner`,
  `detach-runner`, `confirm-detach`, `dedicated-runner`,
  `issue-runner-token`, `revoke-runner-token`, `confirm-revoke`,
  `attach-runner-list`, `attachable:<runner>`, `attach-runner:<runner>`,
  `open-runner-settings`, `manage-error`, `manage-notice`
- **One-time token panel** (Settings and Manage): `token-reveal`,
  `token-reveal-title`, `runner-token-value` (masked until shown),
  `reveal-toggle`, `copy-runner-token`, `hide-runner-token` (Done),
  `setup-build`, `setup-envfile`, `setup-env`, `setup-docker` (each with
  `-copy`), `connector-step-<n>`, `reveal-test-connection`
- **Settings:** `nav-settings`,
  `nav-settings:<runners|providers|routing|appearance>`, `settings`,
  `runners-settings`, `providers-settings`, `routing-settings`,
  `appearance-settings`
- **Runners:** `add-runner-group`, `runner-name`,
  `runner-visibility:<personal|organization>`, `add-runner`, `runner-list`,
  `runner:<id>`, `rotate-runner:<id>`, `delete-runner:<id>`,
  `runner-confirm:<id>`, `confirm-rotate-runner`, `confirm-delete-runner`,
  `cancel-runner-action`, `runners-error`, `runners-notice`
- **Model providers:** `provider-search`, `device-providers`,
  `server-providers`, `provider:<provider id>`, `device-form`,
  `server-form`, `provider-name`, `provider-url:<url>`,
  `provider-base-url`, `provider-key`, `provider-model`, `provider-save`,
  `provider-save-fetch`, `provider-create-device`, `provider-form-error`,
  `connection-list`, `connection:<id>`, `connection-default:<id>`,
  `connection-make-default:<id>`, `connection-models:<id>`,
  `connection-token:<id>`, `connection-unpair:<id>`,
  `connection-confirm-unpair:<id>`, `connection-confirm-unpair-now:<id>`,
  `device-status:<id>`, `device-status-text:<id>`,
  `connection-replace-key:<id>`, `connection-key-input:<id>`,
  `connection-key-save:<id>`, `model:<id>:<model>`,
  `connection-model-list:<id>`, `connection-model-input:<id>`,
  `connection-model-save:<id>`, `listing-ok:<id>`, `listing-error:<id>`,
  `connection-delete:<id>`, `connection-confirm-delete:<id>`,
  `connection-confirm-delete-now:<id>`, `catalog-error`, `providers-error`,
  `providers-notice`, `provider-capability` (and
  `provider-capability:<all|chat|system_one|embeddings>`),
  `connection-capability:<id>`, `connection-shared:<id>`
- **Sharing:** `connection-sharing:<id>`, `sharing:<id>`,
  `sharing-visibility:<id>` (and `:<personal|spaces|organization>`),
  `sharing-spaces:<id>`, `sharing-space:<id>:<sid>`, `sharing-warning:<id>`,
  `sharing-preset:<id>`, `sharing-needs-model:<id>`, `sharing-save:<id>`,
  `sharing-error:<id>`, `sharing-notice:<id>`
- **Model routing:** `routing-classifier`, `routing-embedding`,
  `routing-default-chat` (each with `-missing`), `routing-enabled`,
  `routing-infer`, `routing-min-route`, `routing-min-directed`,
  `routing-add-case`, `case:<n>`, `case-label:<n>`, `case-description:<n>`,
  `case-model:<n>`, `case-remove:<n>`, `case-missing:<n>`,
  `routing-dataflow`, `dataflow-<routing|addressing|search|never>`,
  `routing-save`, `routing-revert`, `routing-error`, `routing-notice`,
  `routing-unsupported`, `available-error`,
  `routing-no-<classifier|chat|embedding>`
- **Quick results:** `quick-results`, `quick-more`, `quick-asset:<id>`,
  `quick-message:<space id|chat>:<room id|chat>:<event id>`
- **Search:** `top-search`, `search-view`, `search-surface`, `search-form`,
  `search-scope`, `search-results`, `search-less-relevant`, `search-result:…`, `search-open:…`,
  `search-summary`, `search-ranking`, `search-ranking-explain`,
  `search-partial`, `search-notice`, `search-empty`, `search-hidden`,
  `search-error`, `search-open-error`, `search-open-providers`,
  `search-index-progress`, `search-index-more`, `search-index-notice`,
  `search-index-error`
- **Scheduled Prompts:** `schedules-view`, `schedule-list`, `schedule-new`,
  `schedules-reload`, `schedules-error`, `schedules-notice`, `schedule-form`,
  `schedule-name`, `schedule-prompt`, `schedule-destination` (and
  `schedule-destination:…`), `schedule-room`, `schedule-rooms-state`,
  `schedule-recipient`, `schedule-when`, `schedule-once-date`,
  `schedule-once-time`, `schedule-once-zone`, `schedule-once-preview`,
  `schedule-repeat`, `schedule-repeat-time`, `schedule-weekday`,
  `schedule-cron`, `schedule-cron-preview`, `schedule-zone`,
  `schedule-timezone`, `schedule-enabled`,
  `schedule-save`, `schedule-cancel`, `schedule-form-error`, and per task
  (`…:<id>`): `schedule:`, `schedule-summary:`, `schedule-state:`,
  `schedule-next:`, `schedule-exact:`, `schedule-last:`, `schedule-edit:`,
  `schedule-more:` (its items `schedule-history:`, `schedule-pause:`, `schedule-resume:`,
  `schedule-delete:`), `schedule-busy:`, `schedule-run:`, `schedule-confirm:`,
  `schedule-confirm-delete:`, `schedule-cancel-delete`, `schedule-legend:`,
  `schedule-history-refresh:`, `schedule-runs:`, `schedule-runs-empty:`,
  `schedule-runs-error:`

## Limits

- Polling, not push. New events appear within about 1.5 s.
- Each room keeps the last 2,000 events in memory. Older history isn't
  paged back yet.
- Mentions use user IDs as written. Messages show the author's display name,
  as the server recorded it when the message was written.
- The WebKitGTK 6.0 requirement on Linux comes from NSH's host, not from
  Metro.
