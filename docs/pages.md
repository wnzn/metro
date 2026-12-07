# Pages and Daily briefs

> Use matching desktop and server releases. See
> [what changed in Metro 0.5.1](released-0.5.1.md).

**Pages** in the sidebar holds personal dashboards and dashboards for
Spaces you belong to. **New Page** can start from a template or a prompt.
For an existing page, use **Edit with Prompt** for the whole page or
**Select a Block** to focus the change. A generated draft can be previewed
and compared with its base. It changes nothing until you select
**Publish Page** or **Apply Changes**. Changes outside a selected block
require additional confirmation, and a stale draft cannot overwrite a
newer version.

Pages use **Page TSX**: the server validates a restricted set of
components, data sources and actions, and Metro renders the result with
native components. It doesn't execute JavaScript from a page or give
the page arbitrary network, filesystem or token access. Editors can
edit the source and check it before saving. **Page History** lets you
review retained versions; restoring one creates a new version.

## Icons

A Page's icon is chosen from a searchable pick list in the Page's
settings instead of typed. Setting it needs edit rights on the Page. The
same list sets the icons of Spaces, rooms and threads, which only the
Space owner changes ([Spaces](spaces.md#spaces-and-members)). Icons from
the list's own symbols are stored as `metro:<name>`; a 0.6.5 desktop shows
that text instead of the icon. Icons are still at most 16 printable
characters through the API, and `null` clears one.

![The Change room icon dialog with the pick list open: a search field, No icon, and the Work and Documents groups](screenshots/icon-picker.png)

## Deleting Pages and Spaces

People who can manage an individual Page can restore it from
**Recently Deleted** within 30 days, subject to the live Page limit.
Deleting the entire Space is different: it permanently removes the
Space's published Pages, their version history, any Pages already in
**Recently Deleted**, and Space Page drafts. There is no Trash or
restore path after [deleting the Space](spaces.md#spaces-and-members).
Personal Pages aren't deleted with the Space.

*Since 0.7.1,* you can [archive](spaces.md#archive)
a Page you can see, which hides it from your own lists only;
`GET /v1/pages` says `archived` for you. Deleting a Page drops it from
everyone's archive, so a restored Page comes back unarchived.

## Who can see, edit, and run things

- A **personal page** is visible only to its owner, with no org-admin
  bypass. Its agent button runs as the owner and posts the result only
  to the page, never into Personal Chat or a Space room. It has no web
  tools, even if Personal Chat web search is on. Personal pages cannot
  run schedules from buttons.
- A **Space page** is visible only to current members of that Space. The
  creator (while a member) and the Space owner can manage and edit it.
  **Members Can Edit** grants members editing rights, not the right to
  delete the page or change that switch.
- Data is resolved as the viewer with current access, not as the page's
  author. Space pages cannot read other Spaces or personal Chat; personal
  pages can use the owner's own data and data from Spaces they can
  already read. Draft previews never execute actions.
- Actions run as the person clicking. A Space page can ask a named
  agent in one of its own top-level rooms or run one of the clicker's
  own scheduled prompts for such a room.
- If you didn't author the action and haven't confirmed that page
  version, Metro asks for confirmation. **Approve Version and Run**
  grants consent for the whole page version but runs only the clicked
  action. The confirmation shows that action's prompt, destination and
  model scope, plus up to four other available agent or schedule button
  labels and a count of any more. Review the page too: approval covers
  its agent and schedule buttons, not just the ones listed. Other buttons
  still need a click, but won't ask for approval again on that version.
  Approval doesn't carry over to a new version.
- Each click still checks the current page version, the clicker's
  access, and the action's destination. Running a schedule still
  requires the clicker to own it and pass the scheduled prompt's checks.
  The desktop submits the displayed prompt revision on schedule clicks; Metro
  requires the reviewed revision when confirming a schedule and checks
  any supplied revision even if the page version was already approved.

## Daily briefs

The **Daily brief** template collects an agent answer in a page block.
**Write today's brief** requests one now. The personal template shows
only the answer from its own page button. A Space brief follows the latest
answer from its selected room and agent, including replies from scheduled
prompts there. It is not limited to outputs of one particular scheduled
prompt.
An answer block explicitly linked to a Page button is different: it
shows runs started from that button, not later scheduled room replies.

Since Metro 0.7.5, answer blocks and agent replies in
message feeds show the whole reply without an expand step. This doesn't
change how many items a feed loads or who can see them. If the provider
reports stopping a reply early, the incomplete notice shows with the
reply. See [Messages](messages.md#markdown).

For a matching Space brief, choose **Schedule Brief…**, then
**Open Prompt Form** (**Open task form** in 0.7.5 and earlier) to open
a prefilled scheduled prompt. This works only with a top-level room and the Space's default agent. Choose the
schedule and time zone and save the prompt yourself in
[Scheduled Prompts](schedules.md#in-the-desktop-app);
opening the form schedules nothing. The scheduled prompt runs as its
creator.
The schedule asks the Space's default agent at run time; a **Run agent**
button asks the agent named in that button as the clicker. See
[web-search permissions](web-search.md) for what each run can use.
The page's regular data refresh reads the latest data while the page is
visible; it doesn't start agent runs.

## Drafts from a Space agent

A Space owner can enable `pages_list`, `page_read` and `page_propose` on
an individual agent; they're off by default. These tools use the
initiator's current permissions, access only that Space, and return
only Page data safe to use in its room. A proposal to create or edit
a page produces a **Page Draft** card in the conversation. Other members
can see the card, not the private draft. Only the initiator can review the
preview and diff or apply it, and they must still have the necessary
rights when they apply. Drafts don't change the live page on their own.

## Live limits in the organization admin panel

An org admin can change **Page limits** on the server at `/admin`. The
panel uses the same token-authenticated `GET /v1/admin/settings` and
`PATCH /v1/admin/settings` API available to other operator clients. Use a
human bearer token whose stable ID is in `METRO_ORG_ADMINS`. Missing or
invalid authentication gets `401`; an authenticated non-admin gets `403`.

| Field | Default and range | Effect |
| --- | --- | --- |
| `pages_per_space` | 50 (1–500) | Live pages per Space, and separately per personal owner. Checked when creating or undeleting a page, including applying a new-page draft. |
| `versions_per_page` | 200 (2–1,000) | Keep version 1 plus the newest N versions; applied when a new version is written. |

*Since 0.7.0,* the same settings also hold the editable
**Agent prompts**, see [Settings](settings.md#agent-prompts-org-admins).

GET and successful PATCH return both effective values. For example, a
PATCH body `{"versions_per_page":100}` changes just history retention.
Omit fields to leave them unchanged; nulls, unknown fields and values
outside the integer ranges are rejected. Saving takes effect without a
restart, but doesn't itself delete pages or prune history. If a new page
cap is below the current count, existing pages remain; creation and
undelete are blocked until there is room.

The limits API doesn't give admins access to users' pages. It is separate
from the admin panel's [local-account API](deploy.md#4-create-peoples-accounts).
