# Metro 0.7.6 release notes

[Metro 0.7.6](https://github.com/wnzn/metro/releases/tag/v0.7.6) was
published on 2026-12-07. See [Install](install.md) for downloads and the
[release record](acceptance.md#published-metro-076-2026-12-07-github-release-v076)
for verification and limits. This release builds on [Metro 0.7.5](released-0.7.5.md).

## Scheduled Prompts naming

The desktop and web app now use the name **Scheduled Prompts**:

- The sidebar entry, rail button and page are **Scheduled Prompts**
  (**Scheduled tasks** in 0.7.5).
- **New Prompt** opens the form, titled **New Prompt** or **Edit Prompt**.
  Deleting asks you to confirm with **Delete Prompt**.
- A Daily brief's **Schedule Brief…** dialog opens the form with
  **Open Prompt Form**. A Page's confirmation for a schedule button shows
  the **Prompt revision**.

The server's new text uses the same wording:

- error messages from `/v1/schedules` (for example *no such scheduled
  prompt* and *scheduled prompt limit reached*);
- the `detail` of new history entries (for example `cancelled`,
  `revoked` and `error`);
- Page action errors and Page validation messages;
- Metro in Chat's schedule tool errors;
- the notice posted to your personal Chat when a scheduled prompt is
  paused because you lost access.

History entries already stored and notices already posted in Chat keep
their old wording.

Chat's **New Task** in the inspector's **Runs** tab is a separate feature
that sends once, right away, and keeps its name. API paths, request and
response shapes (including the `tasks` field and Page actions'
`schedule_revision`), status codes, the database and test IDs are
unchanged. See [Scheduled prompts](schedules.md).

## Add Space members by name

**Space Settings → Members** can search people by name and shows display
names in its notices. An id that has never signed in is marked "Not signed
in yet" and needs **Add Anyway**. See
[Spaces and members](spaces.md#spaces-and-members).

## Compact Forward dialog

The **Forward Message** dialog is compact, starts on the message's Space,
lists reply threads by parent room and a short excerpt of the message they
answer, and confirms with a visible "Forwarded to …" notice that has an
**Open** link. See [Forward](messages.md#forward).

## People and agents read by name

Wherever a person reads who someone is, the app shows their display name
and keeps the stable id for identity:

- Disclosures that say who can see your requests or files never get
  vaguer: "Shared by Bob Tan (bob), who can see these requests" in
  Settings, the model pickers and the composer's model list, and the same
  for a Documents & Media model. With no display name available to you,
  they show the stable id alone (for example "Shared by bob").
- "Uploaded by *name*" on a library file, reaction chips ("reacted by you,
  Bob Tan and Coder"), "Started by *name*" in Runs and the owner's Usage
  list use the display name, and say "someone", "Someone" or "an agent"
  when none is available. In personal Chat the agent reads as Metro.
- Search and the quick results under the search box show a message's
  author by display name (the name stored with the event when no profile
  is shown to you). `POST /v1/search` and `POST /v1/search/quick` hits
  carry an optional `actor_id` (a person's stable id; omitted for agents
  and the server) so the app can look the name up.
- A thread's result mirrored into its parent room reads as that agent's
  reply, with the agent's name, instead of "agent" with a raw "thread"
  badge.

## Settings and Space Settings

- **Settings** ([settings](settings.md)): **Model Choices** has one
  **Save** and **Revert** footer for routing, conversation summaries and
  the media model, and leaving the page or closing Settings with unsaved
  changes asks **Discard Unsaved Changes?** (**Keep Editing** or
  **Discard Changes**). **Personal Chat** groups personal Chat opt-ins
  with its workspace, runner and tools, and **Agent Browser** has its own
  page under **You**.
- **Space Settings** ([spaces](spaces.md#spaces-and-members)): closing the
  window (**Esc**, the backdrop or the close button) or switching pages
  with unsaved agent edits asks **Discard Unsaved Changes?**. An agent's
  picture is applied when you save the agent, not when you choose it, and
  **Done** on a runner token you haven't copied asks before discarding it
  (**Discard Token**).

## Side-by-side composers and header menus

On wide windows, an open reply thread sits beside the room and the room's
own composer stays usable alongside it, each keeping its own draft. On
narrow windows where the thread covers the room, the thread offers
**Close Thread to Post in #room**. Room and thread headers share the same
**⋯** menu for **Mute**, **Archive**, and (for the Space owner)
**Change Icon…** and **Delete…**. See [Messages](messages.md#reply-threads)
and [Spaces](spaces.md#archive).

## Clearer feedback for Steer, runs and actions

- **Chat Steer:** a steered message shows **Adding to Metro's reply…**
  while waiting for the model's next step, **Steered** once delivered, or
  **Arrived after the reply finished; answered separately** if the running
  reply finished first.
- **Room feed runs:** a running Space run's activity row shows **Stop**
  with any error inline on that row. When a run fails or is stopped, its
  initiator sees **Retry** right beside the activity row in the feed (with
  runs refreshed promptly when a run ends), as well as in the inspector's
  **Runs** tab.
- **Inline action feedback:** Mute and Archive errors appear next to the
  triggering control and announce results; Space and room forms show
  inline validation, and the app has a top-level notice area.

## Documentation and Title Case everywhere

Documentation now names only the controls the UI actually has across
Settings, Spaces, runners and Web Search.

Every title, label, button, tab, menu item, badge and dialog title in the
desktop and web app is now in Title Case, as Settings and `/admin` already
were (for example **Ask Agent**, **Forward Message**, **New Room**,
**Direct Messages**, **Default Model**). Descriptions, help text, status
and error messages, placeholders and notices stay sentence case. CI checks
every app source file, not only Settings.
