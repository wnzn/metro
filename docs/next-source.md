# In the source, not released

[Metro 0.7.5](released-0.7.5.md) is the current published release.
The changes below are in the source after it and aren't part of any release.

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

## Members

- **Members:** Space Settings → Members can search people by name and
  shows display names in its notices. An id that has never signed in is
  marked "Not signed in yet" and needs **Add Anyway**
  ([details](spaces.md#spaces-and-members)).

## Forward

- **Forward** ([messages](messages.md#forward)): the dialog is compact, starts
  on the message's Space, lists reply threads by parent room and a short
  excerpt of the message they answer, and confirms with a visible
  "Forwarded to …" notice that has an Open link.

## People and agents read by name

Wherever a person reads who someone is, the app shows their display name and
keeps the stable id for identity.

- Disclosures that say who can see your requests or files never get vaguer:
  "Shared by Bob Tan (bob), who can see these requests" in Settings, the
  model pickers and the composer's model list, and the same for a
  Documents & Media model. With no display name available to you, they show
  the stable id alone (for example "Shared by bob").
- "Uploaded by *name*" on a library file, reaction chips ("reacted by you,
  Bob Tan and Coder"), "Started by *name*" in Runs and the owner's Usage
  list use the display name, and say "someone", "Someone" or "an agent" when
  none is available. In personal Chat the agent reads as Metro.
- Search and the quick results under the search box show a message's author
  by display name (the name stored with the event when no profile is
  shown to you). `POST /v1/search` and `POST /v1/search/quick` hits carry an
  optional `actor_id` (a person's stable id; omitted for agents and the
  server) so the app can look the name up.
- A thread's result mirrored into its parent room reads as that agent's
  reply, with the agent's name, instead of "agent" with a raw "thread" badge.

## Settings and Space Settings

- **Settings** ([settings](settings.md)): **Model Choices** has one **Save**
  and **Revert** footer for routing, conversation summaries and the media
  model, and leaving the page or closing Settings with unsaved changes asks
  **Discard Unsaved Changes?** (**Keep Editing** or **Discard Changes**).
  **Personal Chat** groups personal Chat opt-ins with its workspace, runner
  and tools, and **Agent Browser** has its own page under **You**.
- **Space Settings** ([spaces](spaces.md#spaces-and-members)): closing the
  window (**Esc**, the backdrop or the close button) or switching pages with
  unsaved agent edits asks **Discard Unsaved Changes?**. An agent's picture
  is applied when you save the agent, not when you choose it, and **Done**
  on a runner token you haven't copied asks before discarding it
  (**Discard Token**).

## Title Case everywhere

Every title, label, button, tab, menu item, badge and dialog title in the
desktop and web app is now in Title Case, as Settings and `/admin` already
were (for example **Ask Agent**, **Forward Message**, **New Room**,
**Direct Messages**, **Default Model**). Descriptions, help text, status and
error messages, placeholders and notices stay sentence case. CI checks every
app source file, not only Settings.
