# Metro 0.7.5 release notes

[Metro 0.7.5](https://github.com/wnzn/metro/releases/tag/v0.7.5) was
published on 2026-12-02. See [Install](install.md) for downloads and the
[release record](acceptance.md#published-metro-075-2026-12-02-github-release-v075)
for verification and limits. This release builds on [Metro 0.7.4](released-0.7.4.md).

## Browse local sites and use an open tab

In the desktop app, ask an agent to open `localhost:3000` without first
saving the site. **Local and Private Sites** starts on, including on upgrade.
Turn it off in **Settings → Web Search → Agent Browser** or override it
for a Space. **Ask Every Time** still asks before using each site.
**Allow Always** also covers enabled local and private sites, including
routers, admin pages and development servers on this computer's network.

You can ask an agent to use a tab you already opened. **Ask Every Time**
asks separately for each tab and run. **Allow Always** lets the agent use
open tabs without asking, including signed-in ones. Take over, resume or
release the tab from Web; lending it never closes it. The tab strip scrolls
and no longer caps the number of tabs.
See [Agent Browser](web-search.md#the-agent-browser).

## Give Chat a runner

Open **Settings → Chat** and attach a supporting personal or organization
runner. Chat can use its own default folder right away. Your main Chat and
its threads share that folder. To work in a different project, choose
**Change Folder…**. **Use Default** returns to the default folder without
moving files. Supported tools default on once attached: Chat can read and
write files, run commands, use MCP and skills, and start background tasks
whose completion can wake the originating conversation. Only you can
approve Chat commands.
An organization runner requires Docker for Chat commands, background tasks
and MCP; its operator can waive this for commands and tasks, not MCP.
See [Chat runner and tools](settings.md#your-chats-runner-and-tools).

Space owners can choose a folder on every supporting runner, not just the
built-in one. A runner can serve different Spaces from different folders.
Folders can't overlap assignments on the same runner; invalid choices fail
without falling back. See [Chosen folders](runner.md#chosen-folders).

## Browse and edit runner files

The inspector's **Files** tab has a breadcrumb, sortable file list,
file-type icons, and a side-by-side layout where there is room. Open an
editable text file, choose **Edit**, then **Save**. Any current Space
member can save; only you can save files through your Chat. On a supporting
runner, checked saves detect changes since the file was opened and offer
**Reload** or **Overwrite** instead of silently replacing them.
See [Files](spaces.md#files).

## Clear one Chat conversation

Type `/clear` in the main Chat or a Chat thread and confirm. This
permanently deletes that conversation's history, including its search and
usage data. Other conversations and library files stay. A running or
queued turn blocks clearing that conversation. The command isn't
available in Spaces or DMs. See [Clearing Chat history](messages.md#clear-a-chat).

## Read agent replies in full

Metro keeps the whole reply and mirrors a thread's whole result into its
parent room. Replies no longer fold in Space rooms and threads, Chat, or
Pages. Individual agent replies and mirrored thread results are fully
scrollable in the terminal.
Thinking and tool activity stay collapsed by default, and people's long
messages still fold in the app. If the provider reports stopping early
because of an output limit or content filter, Metro shows what arrived
and labels the reply incomplete.

**Read Aloud** still speaks at most 4,096 characters. Replies cut by older
versions can't be recovered. See [Messages](messages.md#markdown).

## Settings, themes and code

Settings uses consistent spacing and Title Case labels. In
**Settings → Appearance → Theme**, keep Metro's built-in theme or import,
edit and preview JSON themes. Themes stay on this computer or in this
browser. The **Color Scheme** still controls Dark, Light or System.
Fenced code in messages and Pages now highlights recognized languages
and has a copy button. See [Themes](themes.md).

The Windows built-in runner preserves standard Windows environment
variables for tools such as npm, without inheriting Metro tokens.

## Easier navigation in the admin panel

`/admin` now uses Metro's desktop colors and follows your system's light
or dark setting. Its **System / Light / Dark** control remembers a choice
in this browser, never the sign-in token.

Section navigation stays in view and marks where you are. Find managed
users by name or ID and see their token status in words. **Reset to
Default** appears only when a saved agent prompt differs from Metro's
default. The refresh also improves keyboard focus, announcements, and
touch targets. See [Open the admin panel](deploy.md#3-open-the-admin-panel).
