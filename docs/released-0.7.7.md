# Metro 0.7.7 release notes (draft)

**In the source, not released.** [Metro 0.7.6](released-0.7.6.md) is the
current published release. See the
[local verification record](acceptance.md#source-only-metro-077-release-preparation).

## Project instructions and project skills

- **Project instructions.** A Space's or personal Chat's runner folder
  (default or chosen) can hold an `AGENTS.md` at its top, or a `CLAUDE.md`
  when there is no usable `AGENTS.md`. Every Space room and thread run and
  every personal Chat turn in that folder gets it as project instructions
  (at most 32 KiB), after the Space context and before tool guidance. Pages
  and DMs never do. See [Project instructions and
  skills](spaces.md#project-instructions-and-skills).
- **Project skills.** Skills in `.agents/skills/<name>/SKILL.md` inside
  that folder join the runner's own skills: they're listed for
  `skill_read` (with `"source": "project"`) and can be invoked as
  commands.
- **Anyone who can write to the folder can change both**, through Files,
  `workspace.write`, shell commands or background tasks, and later runs
  follow what's there.
- **Switches.** Both are on by default. The Space owner can turn off the
  instructions and each project skill per Space; you can for your own Chat
  in Settings → Personal Chat. The capabilities APIs gain a `project`
  view and the `project_instructions` and `project_skills` changes.
- **Runner.** Runners announce the new `project_v1` feature and answer
  the `project.context` job; `skill.read` takes `source`. Both read the
  folder without following links and report skipped entries only by name
  and a fixed reason. An older or offline runner just means runs go ahead
  without project instructions and skills, with a one-line note to the
  agent. See [Project instructions and
  skills](runner.md#project-instructions-and-skills).

## Skill commands

- Type `/<name> [input]` in your Chat or a Space room or thread to run an
  enabled runner or project skill. `/skill <name>` always works, and
  `/skill project:<name>` picks a project skill when a runner skill shares
  its name. `/compact` and `/clear` keep their meaning.
- In a Space, a skill command is a request to the agent it names or
  replies to, otherwise to the generic agent, like `@agent`.
- The message is stored as typed, with the skill's name; the skill's
  `SKILL.md` goes to the agent for that turn only. A skill that isn't
  available when you send gets `409` `skill_unavailable`, and your draft
  stays. If it can't be read when the run starts, the run fails visibly
  before any model call.
- New routes list the skills a message can invoke:
  `GET /v1/spaces/{sid}/skills` and `GET /v1/chat/skills`. See [Skill
  commands](messages.md#skill-commands).
- **In the app:** a **Commands and Skills** list when you type `/`, with
  **Runner** and **Project** tags; a hint line above the box for a skill
  draft; a **Project Skill: name** or **Runner Skill: name** badge on the
  sent message; the **Project Instructions and Skills** group in Space
  Settings → Runner and Settings → Personal Chat; a **Project** section in
  the inspector's **Tools** tab; and **Project Instructions** in its
  **Context** tab.

## Security fixes

- **Chosen folders and the Docker sandbox.** A chosen folder whose path
  contains a comma, a double quote or a control character, or isn't valid
  UTF-8, is now refused (`folder_unsupported`), when it's chosen and
  before every job. The runner also refuses to start a sandbox container
  for such a path. Before this, such a path could change what the Docker
  sandbox mounted. If you chose such a folder, choose another or rename
  it. See [Chosen folders](runner.md#chosen-folders).
- **Docker socket.** With `METRO_SANDBOX=docker`, a standalone runner
  treats the Docker daemon's socket locations as protected, so a chosen
  folder can't contain the socket.
- **Built-in runner folder swap.** Before each job, the desktop's built-in
  runner checks that the folder it opened is the one the path names, and
  refuses the job if it was swapped in between. Its tests passed on
  Linux; its Windows code hasn't been built or run locally, and native
  Windows remains unverified.
- **Web fetch provenance.** A message Metro in Chat posted for you
  (**Via Metro**) no longer counts as a person's message when a Space
  agent's `web_fetch` checks where a URL came from. See [Which URLs Metro
  can fetch](web-search.md#which-urls-metro-can-fetch).
- **Folder import and schedules.** The built-in runner's one-time folder
  import now rechecks the runner's attachment in the same transaction that
  writes the choice. Creating or updating a scheduled prompt now checks
  your access in the same transaction that saves it.

## Desktop and web app look

- **Load errors** look the same on every page: a danger banner titled
  *Couldn't load …*, a friendly cause instead of raw HTTP text, and
  **Try Again**.
- **One retry vocabulary:** **Try Again** repeats something that failed,
  **Refresh** reloads a healthy list, **Reload** is only Files' conflict
  choice, and **Retry** is only for runs.
- **Narrow windows:** the minimized inspector strip no longer covers the
  top of Chat's empty state or a Chat thread's anchor.
- **Title Case** fixes, including **Save Note** in the composer, and the
  label checker covers more props and tooltips.
- One empty-state and suggestion-chip style for Chat and rooms; the
  message toolbar's **Delete** button matches its neighbours, with a
  44-point touch target.
- Settings places named in text use their current labels with " › ";
  back links use an icon instead of a "‹" character.
- Smaller consistency fixes: tooltip style, corner radii from the theme
  (with a new `radius-xs` theme key), the Library's **Upload** button and
  spacing, the breadcrumb keeping the Space name visible, "needs a newer
  server" notices as banners, icon sizes, inspector strip placeholders,
  Archive error wording, the theme's `scrim` color for the backdrop, and
  straight apostrophes in UI text.

## Development

- CI runs its Linux jobs on GitHub-hosted `ubuntu-24.04` runners.
