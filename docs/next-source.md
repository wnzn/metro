# In the source, not released

[Metro 0.7.5](released-0.7.5.md) is the current published release.
The changes below are in the source after it and aren't part of any release.

## Scheduled Prompts naming

The desktop and web app now use the name **Scheduled Prompts**:

- The sidebar entry, rail button and page are **Scheduled Prompts**
  (**Scheduled tasks** in 0.7.5).
- **New Prompt** opens the form, titled **New Prompt** or **Edit Prompt**.
  Deleting asks you to confirm with **Delete Prompt**.
- A Daily brief's **Schedule brief…** dialog opens the form with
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

Chat's **New task** in the inspector's **Runs** tab is a separate feature
that sends once, right away, and keeps its name. API paths, request and
response shapes (including the `tasks` field and Page actions'
`schedule_revision`), status codes, the database and test IDs are
unchanged. See [Scheduled prompts](schedules.md).

## Members

- **Members:** Space settings → Members can search people by name and
  shows display names in its notices. An id that has never signed in is
  marked "Not signed in yet" and needs **Add Anyway**
  ([details](spaces.md#spaces-and-members)).

## Forward

- **Forward** ([messages](messages.md#forward)): the dialog is compact, starts
  on the message's Space, lists reply threads by parent room and a short
  excerpt of the message they answer, and confirms with a visible
  "Forwarded to …" notice that has an Open link.
