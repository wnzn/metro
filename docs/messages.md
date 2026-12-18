# Messages

Markdown, Reply, Forward, the directory and DMs are in the published
[Metro 0.6.0](released-0.6.0.md), and **Delete** in [Metro 0.6.1](released-0.6.1.md).
**Chat threads** and writing **while an agent replies** are in
[Metro 0.6.2](released-0.6.2.md).

## Markdown

The desktop renders messages from people and agents in Chat, Space rooms
and threads, and DMs as Markdown. The composer is still plain text: use
`**bold**`, lists, inline code or fenced code blocks. Copy keeps the
original Markdown. The renderer doesn't execute HTML or load remote
images; it shows image alt text instead. Only HTTPS links without
credentials are clickable. Verified Space mentions still show as chips
in formatted text, and as literal text inside code.

**Read the whole agent reply** (since Metro 0.7.5).
The desktop and web app show replies in full, with no fold and no **Show all**: in
Space rooms and threads, in the personal Chat and its threads, as a thread's
result in its parent room, and in a Page's answer blocks and message feeds.
Thinking summaries and tool activity stay collapsed by default; open them
to read them. Long replies are drawn as several stacked views, cut at
block boundaries (blank lines outside a code fence, a long fence's own
lines, a long table's rows with the header repeated, or a long list's
items) rather than drawn in a single large view. A part that
rich rendering can't take (nesting beyond 12 levels, or more than 12,000
Markdown nodes in one part) is shown as plain text, not dropped. A
person's long message still folds, with a six-line preview and an expand
control. **Copy** on a message keeps the whole text. [Read Aloud](voice.md#read-aloud)
speaks at most 4,096 characters; this is not a display limit.

Metro stores and mirrors the reply whole: the thread result in the parent
room carries the thread's whole reply, and `max_event_text` no longer
applies to replies (it still bounds tool call and result events). If the
provider reports that the final reply reached its output limit or was
stopped by a content filter, Metro keeps what arrived and adds a visible
incomplete notice. A reply that was already cut by an earlier version
can't be restored. Tool results returned to the model keep their own
limits. The [terminal client](terminal.md#what-it-does-and-doesnt) lets
you scroll through individual agent replies and mirrored thread results
in full; its other transcript entries retain their display limit.

**Code highlighting** (since Metro 0.7.5): a fenced code block
is colored by the language on its opening line (` ```rust `, `ts`, `json`,
`bash`, `python`, …), in the Dark and the Light appearance, and shows a copy
button over its top right corner; **Copy** on the block copies only that code.
Only the language's first word is used, lower-cased (the rest of the
line is ignored), and a block with no language, an unknown one or a
name with odd characters shows as plain code. The colors are Native Shell's
built-in code palette, not a [theme](themes.md) key. Pages show their
Markdown code blocks the same way. Code in the middle of a line (`like this`)
stays plain monospace.

## Tag items with #

Since Metro 0.7.1, type `#` in a Space room or thread,
or in your Chat (main or a thread), or press the **#** button, and pick an
item to tag:

- **In a Space:** that Space's rooms and threads, Pages and library files.
- **In your Chat:** your own Pages and library files, and the Spaces
  [Metro in Chat](settings.md) may use (switch on, notice shown, not
  excluded), with their rooms, Pages and files.
- **DMs:** nothing can be tagged.

See the [item picker](screenshots/tag-picker.png) and a
[tagged image in a Space conversation](screenshots/tagged-image.png).

A pick writes `#Name` into the message and shows it above the box under
**Tagged**; press a chip there to remove the tag. Typed `#text` you didn't
pick stays plain text. Send checks every tag again: if you can no longer
tag an item there, or it was renamed, nothing is sent, your draft stays,
and you tag it again. A tag is never moved to another item.

In the conversation a tag is a chip. Pressing it opens the item (a Space,
room, Page or the file in the Library) with your access checked again; a
reader who can't open it sees its name only. A tagged or attached PNG or
JPEG up to 4 MiB can show a preview under the message, loaded through the
Library with your own access. Press a preview to open the full image.
Metro keeps up to 16 previews loaded or loading at once; even an eligible
image can show **Preview unavailable** when that limit is reached.
While the app is active, Metro rechecks displayed previews every 15 seconds.
An image deleted elsewhere may remain visible until the next check.
Remote images in Markdown stay blocked.

Agents see a message's tags as each item's name, kind and id, as data,
and can tag items in replies as `[name](metro:<kind>/<id>)`. Before the
reply is stored Metro checks each link against the access of the person
who started the run and the conversation's scope; a link that doesn't
pass becomes plain text. Tagging a Space in your Chat counts as naming it
for Metro in Chat, like writing its name.

## Reply

In a top-level Space room, **Reply** opens a thread anchored to that
message. The same message always opens the same thread. Use the reply
count under the message to return to it. On wide windows the thread pane
sits beside the room and the room's own composer stays usable alongside
it, each keeping its own draft; on narrow windows where the thread covers
the room, the thread offers **Close thread to post in #room**. In a
thread, **Reply** quotes a message there without creating another thread.
Anchored reply threads inherit membership and the runner from the Space
and don't post results back to the parent room. They are separate from
agent-created threads.

A text reply to an agent's message explicitly asks that agent even if
classification is off. Remove the **Replying to** recipient chip to keep
the quote without automatically asking the agent. Other explicit mentions
still apply; mentioning the same agent doesn't start it twice. A generic
`@agent` mention can resolve separately by the usual rules. Older replies
without agent attribution use the default agent.

If the original agent was deleted, no agent is asked in its place just
because you replied. The rest of your message still counts: agents you
named still run, and a separate generic request (`@agent`, **Ask Agent**
without an agent, or a [skill command](#skill-commands)) goes to the
default agent, or to the agent your [classification](system-one.md#classification-since-060)
picks if you turned it on there and the Space has more than one agent.
Only you get a notice, saying which happened:

- *The agent you replied to is no longer in this Space, so no agent was
  asked to reply.*
- *The agent you replied to is no longer in this Space, so it wasn't
  asked to reply.* (You named other agents; they run.)
- *The agent you replied to is no longer in this Space, so the default
  agent was asked to reply instead.*
- *The agent you replied to is no longer in this Space, so Metro's agent
  selection chose an agent to reply instead.*

In a DM, Reply quotes a message inline. In your personal Chat, **Reply**
opens a Chat thread (below).

## Chat threads

**Since 0.6.2.** Your personal Chat can have
threads: separate conversations with Metro, listed under **Chat** in the
navigation while the Chat is open. Use **New Thread** and give it a title,
or choose **Reply** on a message or reply in the main Chat to open the
thread for that message; the same message always opens the same thread,
and the reply count under it leads back. Threads are one level deep.

Each thread is its own conversation: Metro sees only that thread's
messages (and, in a reply thread, the message it replies to), with its
own summaries, `/compact`, **Stop** and [Queue / Steer](#while-an-agent-replies)
line: a reply running in one thread never holds up another thread or the
main Chat. Metro in Chat and web tools work
as in the main Chat. Scheduled prompts still post to the main Chat.

Since Metro 0.7.5, when you attach a supporting runner, your
main Chat and all its threads share that runner and the Chat's own default
folder, or the folder you choose instead. See
[A runner for your Chat](spaces.md#a-runner-for-your-chat).

Only you see your threads; there is no admin bypass. Use the thread's
**⋯** menu to **Rename** it, or to **Delete** it after a confirmation.
Since 0.7.1, the menu also has **Archive**. The menu works with
a keyboard or touch; a fine pointer also shows the row's quick actions.
Deleting a thread is permanent: its messages, replies, reactions,
attachment links (the Library files stay), search index entries and
summaries are removed, so no later run sends them to a model, and a
reply Metro is still writing there stops. Since Metro 0.7.5,
deleting the thread also removes its background task records and pending
wakes. The runner stops those tasks when it next reports to the server.
Deleting a main-Chat message
that has a thread leaves a **Message deleted** line while the thread
exists.

## Forward

Choose **Forward** on a person's message or an agent reply. Pick another
Space room or search for a person, preview the message, and optionally
add a comment. You're sending a copy under your own name. The copy
shows the original message's stored author label; it links back only when
forwarded within the same Space. Check the destination before sending:
recipients can read the copied text even if they can't read the original.

Forward copies the text, not its mentions, attachments, reactions or
replies. Metro shows how many files were omitted. The comment goes first
as a separate message. Neither message asks an agent or runs classification.
The server rechecks source and destination access together.

The Forward dialog is a small window sized to its content; a long preview
scrolls inside it, so Forward and Cancel stay in view. It starts on the Space
the message is in (or, for a DM, the Space you're viewing or your only
Space), so you pick just the room. Reply threads are listed as the parent
room plus the start of the message they answer, such as
`Workshop › "Release notes plan"`; only the first 20 reply threads get that
excerpt, the rest read `Workshop › Reply thread`. When the copy is sent,
screen readers announce **Forwarded to …** and the same text stays visible
under the header with **Open** (go to the destination, which rechecks your
access) and **Dismiss**. It disappears after about 10 seconds unless keyboard
focus is on it.

## Delete

**Since 0.6.1.** Choose **Delete** in a
message's toolbar and confirm. Deleting is permanent, and there's no
Trash. You can delete:

- your own messages anywhere you can post;
- any message or agent reply in a Space you own;
- anything in your personal Chat, including Metro's replies;
- in a DM, only your own messages.

There is no admin bypass. Deleting removes the message for everyone, with
its reactions, attachment links (the Library file stays), everyone's
search index entries for it and any conversation summary that covers
it, so no later run sends it to a model. A message that anchors a reply
thread, even an empty one, leaves a **Message deleted** line so the thread
keeps its place; the deleted message is no longer part of that thread's
agent history. Runs it already started keep going; a run that hadn't
started yet (for example while Decisions was still deciding) never
starts. Deleting never starts or stops agent work. A run's task preview
copies the start of its message, so once the message is deleted the run
lists (**Agent runs**, `/v1/runs`, Pages and Metro in Chat) show the run
with its status but without that text. Copies already
forwarded, and anything already sent to a model, aren't affected.

## Clear a Chat

**Since Metro 0.7.5.** Type `/clear` at the start of a draft in
your personal Chat and Metro asks first: **Delete all messages in this
Chat?** (or **…in this thread?** inside a Chat thread). Choosing **Delete
messages** permanently deletes the whole history of that one conversation;
**Cancel** changes nothing, and the draft stays as you typed it. `/clear`
works in the main Chat and in Chat threads only. It isn't offered in Space
rooms, Space threads or DMs, and it never counts as a message.

- Clearing the main Chat leaves your Chat threads' own messages alone.
  Clearing a thread leaves the main Chat and every other thread alone
  (a reply thread's anchor is a main-Chat message, so it stays there).
- It removes every message, reply, tool and activity line, reaction,
  summary (also of `/compact`) and attachment link of that conversation,
  everyone's search index entries for it, its token usage rows and any
  waiting turn decisions, in one step. Library files stay. The next
  answer doesn't know any of it, and search finds nothing from it.
- It also deletes that conversation's background task records and pending
  wakes in the same step. A later task end can't add an activity row or
  start a turn there. The runner stops the tasks when it next reports to
  the server.
- A main-Chat message or reply that anchors a Chat reply thread stays as a
  **Message deleted** line while the thread exists, as when you delete
  that message yourself; a summary in that thread that covered the anchor
  goes too.
- There is no Trash and no admin bypass. It's refused (**Wait for the
  current reply to finish.**) while a reply is running or queued in that
  conversation; stop it first.
- Copies already forwarded, and anything already sent to a model, aren't
  affected.

## Skill commands

**In the source, not released** (planned for Metro 0.7.7). Each enabled
skill can be run as a command: a runner's
[skill](runner.md#mcp-servers-and-skills) or a [project
skill](spaces.md#project-instructions-and-skills) from the conversation's
runner folder. Skill commands work in your personal Chat (main and
threads) and in Space rooms and threads, never in DMs or Pages.

- **`/<name> [input]`** runs the skill named `<name>`, for example
  `/review the login flow`. The rest of the message is the skill's input.
- **`/skill <name> [input]`** always works, including for a skill whose
  name is one of Metro's own commands (`/compact`, `/clear`, `/skill`).
- **`/skill project:<name> [input]`** runs the project skill when a
  runner skill has the same name: plain `/<name>` and `/skill <name>`
  pick the runner skill.

**In the app.** Type `/` at the start of a draft to see **Commands and
Skills**: Metro's own commands first, then `/skill <name> [input]`, then
each skill by its slash name, then the skills only `/skill` reaches (for
example `/skill project:review`). Each skill row shows its description
and a **Runner** or **Project** tag. Pick one with the arrow keys and
Tab, or keep typing. The app reads the list when you start a `/` draft,
once per Chat or Space, and keeps it for 30 seconds; it never slows your
typing. While the list is still loading, an unknown `/name` waits for it
before it's sent or treated as a command.

- A skill draft sends like any message, with **Send** (or **Ask Agent**
  in a Space). Above the box a line says what it will do, such as *Runs
  the project folder's review skill with the rest of your message.*,
  followed by the skill's description.
- If the skill was turned off or removed after the list was read, the
  app says *The review skill isn't available here now. It may have been
  turned off or removed. Nothing was sent; your draft was kept.*, and
  reads the list again.
- **Save Note** can't run a skill. To save text that starts with `/` as
  a note, begin it with `//`; the first slash is dropped.
- `/skill` with no name, with a name that isn't a skill name, or with a
  skill that isn't turned on there shows a hint under the box instead of
  sending. So does a `/name` the list doesn't have: it's treated as an
  unknown command.
- The sent message shows a **Project Skill: review** or **Runner Skill:
  review** badge next to its author.

What happens:

- **Who answers.** In your Chat, Metro answers as for any message. In a
  Space, a skill command is a request to an agent: the agent the message
  names or replies to, otherwise the generic agent, as with
  [`@agent`](spaces.md#messages-and-addressing). It's never treated as
  people-only or unaddressed conversation. If the agent you replied to was
  deleted, the generic agent answers, and [the notice](#reply) says so.
- **Checked when you send.** The skill must be enabled there right then
  (the runner has it, the owner hasn't turned it off and, for a project
  skill, the runner can read the folder). Otherwise nothing is sent and
  your draft stays (`409` `skill_unavailable`). **Save Note** can't invoke
  a skill.
- **What's stored.** Your message exactly as you typed it, plus the
  skill's name and where it's from. The skill's text isn't stored.
- **What the agent gets.** For that turn only, the skill's `SKILL.md`
  (read from the runner then, within 10 seconds and the usual size limit
  for tool output) in a delimited block, with a note that you invoked it
  and that the rest of your message is its input. Later turns see only the
  skill's name. This works even if the agent can't read skills itself, and
  it never gives the agent extra tools.
- **If the skill can't be read then**, the run fails before any model is
  called, with an error in the conversation such as *The project skill
  /review couldn't be loaded: …*, with the reason. The agent never answers
  without the skill you asked for.
- [Queue and steer](#while-an-agent-replies) work as for any other
  message, except that a message whose skill can't be read isn't steered
  into the running reply; it starts its own run, which fails as above.

## While an agent replies

**Since 0.6.2.** You can keep writing while an
agent replies.

**Personal Chat.** **Send** stays next to **Stop**. While Metro replies,
the composer shows a small **Queue / Steer** choice. It's kept on this
device and starts as Queue. The main Chat and each
[Chat thread](#chat-threads) have their own queue: a reply running in one
never holds up messages in another, and Steer only goes into the reply
running in the same thread.

- **Queue:** the message waits, then gets the next reply once the current
  one ends. Queued messages run one at a time in the order you sent them,
  also after a server restart. A queued message shows **Queued**;
  **Cancel** takes it out of the queue (the message stays and never gets a
  reply). Deleting it does the same. **Stop** ends only the running
  reply; queued messages still run.
- **Steer:** the message goes into the running reply. While it waits for
  the model's next step, it shows **Adding to Metro's reply…**. Metro adds
  it to what the model sees at its next step (for example after a tool
  call) and the message shows **Steered**. If the reply ends before that,
  the message gets its own reply instead, after any queued ones, and notes
  **Arrived after the reply finished; answered separately**.

**Space rooms and threads.** Your message is posted to everyone at once,
as always. While a Space run is working, its activity row shows **Stop**
(any Stop error appears inline on that row). If a run fails or is stopped,
its initiator also gets **Retry** beside the activity row in the feed (as
well as in the inspector's **Runs** tab), starting a fresh run with fresh
routing. If a message asks an agent that is already working on your own
message in the same room or thread, it steers that run instead of
starting a second one, and shows **Steered**. The running run's model
answers it. A message from someone else, for another agent, or with a
model chosen for that turn starts its own run as usual, and a message
only to people never reaches a run. Before adding your message, Metro
checks again that it still exists and that you can still read the room;
a deleted message never reaches the model. If the run ends first, the
message starts its own run as usual. If Metro restarts while a message
waits to steer a run, that run is interrupted and the message may go
unanswered; send it again.

Since 0.6.3, a request for [shell approval](runner.md#approvals) appears
as run activity in the room or thread, not as a reply. The
[0.6.4 agent tool migration](released-0.6.4.md) doesn't change when
shell commands require approval.

## Task endings in the transcript

**In Spaces, since Metro 0.7.4.** A [background task's](spaces.md#background-tasks)
origin room or thread shows an activity row when Metro records its end
(`task_ended`), with the outcome, exit code or signal when known, and
who stopped it when applicable. **Show Task** opens its card in the
verified conversation's inspector while the record is still listed.

For an ordinary completion, Metro delivers the notice to the run that
started the task, in the original conversation, if that run can receive
it at its next model call. If the run is no longer available or ends
before receiving the notice, Metro starts the original agent there as
the person who started the task. Pending ends for the same person,
agent and origin can be delivered together; the new run's activity
says it was woken by a task.

If the starter has left the Space, the agent was deleted or a wake can't
start (for example, its model route is refused), the origin gets a visible
notice instead. A removed origin gets neither an end row nor a wake.
There is no separate wake if the start tool already returned the end or
an agent explicitly stopped the task. If the Stop tool returns before
the end is known, Metro can deliver the later notice only while the
stopping run is still live, even if it's in another room or thread in the
same Space. A cross-conversation delivery leaves a receipt beside the
task end in the origin. The receipt stores the opaque stopping run ID,
the agent badge and the task end event ID, but not the receiving
conversation's name, messages or output. If the stopping run has ended,
Metro records the task end without starting another run.
A task started by a wake can in turn wake the agent;
there is no wake-chain limit. The activity rows and receipts aren't
messages, transcript history sent to models, unread items or search
results. The receiving run gets the task notice separately, with bounded
output treated as untrusted data.

**In Chat, since Metro 0.7.5.** Only you see the task end,
in the main Chat or thread where it started. When an end wakes the agent,
it queues a **new turn** in that conversation, never a notice into a turn
already running. Several pending ends in the same conversation can share
one turn. There is no new turn if the start tool already returned the end
or the agent explicitly stopped the task.

Metro removes the wake when it records that the turn started, when the
turn can't start and says why, or when you stop that turn before it starts.
On restart it retries pending wakes, but drops those older than an hour
with a note. [Clearing the conversation](#clear-a-chat) or deleting a Chat
thread deletes its pending wakes and task records. See
[Background tasks in Chat](spaces.md#background-tasks-in-chat).

## Direct messages and the directory

Use **Direct messages → New message** to find someone who has signed in to
the same Metro server at least once. You don't need to share a Space.
The directory shows stable IDs, display names and avatars; names aren't
used as recipient IDs. People who have never signed in and server actors
aren't listed. Email isn't exposed as a separate field, but if your sign-in
provider uses your email as your display name, that name is visible.
Your bio is visible to people who share a Space or a DM with you.

Only the two participants can read a DM through Metro; there is no admin
bypass. DMs support text, quotes, reactions and forwarding, but have no
agents, attachments or structured mentions. They are not included in
search, the Library or Metro in Chat.

**Hide Conversation** hides the current history for you only. A new
message brings back the conversation, not the history you hid. Once both
people have hidden all its messages, the conversation and history are
purged. Hiding doesn't block a person from contacting you.

## Unread and notifications

Metro keeps your own read position in each conversation: Space rooms and
threads, your Chat and its threads, and DMs. The navigation shows how many
messages and agent replies you haven't seen (up to 99+) on each Space,
room, thread, Chat thread and DM. A Space's or room's count is accented when someone
named you, replied to your message, or an agent answered a run you started.
Your own messages never count. Opening a conversation marks it read while
Metro is in front. In a Space, only messages from after you joined count;
after upgrading from 0.7.0, earlier history counts as read.

**Mute** a Space, room, thread, Chat thread or DM from its ⋯ menu. A muted
conversation shows no count and never plays a sound or shows a
notification; muting a Space mutes all its rooms and threads.

**Settings → Notifications** is saved to your account:

- **Sound**: Metro's short chime when a new message arrives in a
  conversation you aren't looking at.
- **System notifications** (in the web app, **Browser notifications**):
  while Metro (or its tab) isn't in front. Each shows who wrote, where, and
  the start of the message (at most 140 characters), and opens the
  conversation when you press it. The web app asks the browser for
  permission only when you press **Allow Notifications**; the desktop app
  shows the same button while your system hasn't decided.
- **In Spaces**: all messages, or only mentions and replies. Direct
  messages and Chat replies always count.
- **Spaces**, **Direct Messages**, **Chat Replies**: turn each kind off.
  Unread counts stay.

See [Notifications settings](screenshots/settings-notifications.png).

Notifications include only what you can read now: the server rechecks your
Space membership, DM participation and Chat ownership on every read.
Leaving or being removed from a Space, deleting a Space, a Space thread
or a Chat thread, and a purged DM remove your read positions and mutes
there. On macOS, the
ad hoc signed app may be unable to show system notifications; Settings
says so.

## Messaging API

All routes take a signed-in person's bearer token. Missing or out-of-scope
conversations and messages generally return `404`.

### Tagged items

- `GET /v1/refs?q=&space_id=` lists up to 12 items the caller may tag in
  that Space's rooms (members only, else `404`), or without `space_id` in
  their personal Chat: `{"items": [{"kind", "id", "name", "space_id"?,
  "space_name"?, "mime_type"?}]}`. Kinds are `space` (Chat only), `room`
  (id `<space_id>/<room_id>`), `page` and `file`. `q` matches names
  literally.
- `POST .../messages` (Space) and `POST /v1/chat/messages` take `refs`:
  up to 16 `{"kind", "id", "start", "end"}`, each a UTF-8 byte range of the
  submitted text holding exactly `#` and the item's current name as a
  standalone token. A malformed ref is `400`; one out of scope, not
  readable now or renamed is `409`, and nothing is stored. Stored message
  events return `refs` over the stored (trimmed) text.

### Reply threads

- `POST /v1/spaces/{sid}/rooms/{rid}/events/{eid}/thread` with `{}` returns
  a `Room`: `201` if created, `200` if it already exists. `rid` must be a
  top-level room, and `eid` a `message`, `agent` or `thread` event there.
  Nested or unsupported anchors and exhausted capacity return `409`.
  The default limit is 5,000 reply threads per Space, separate from room
  and agent-thread limits.
- Reply thread rooms have `anchor_event_id` and `parent_room_id`. On the
  anchor in the parent room's event feed, `replies` gives `room_id`,
  `count`, `last_at` when available, and up to three `participant_ids`.
- `POST /v1/spaces/{sid}/rooms/{rid}/messages` additionally accepts
  `reply_to` (a same-thread event ID or its anchor) and `reply_to_agent`
  (defaults to `true`). Invalid targets or `reply_to` in a top-level room
  give `400`. Events expose `reply_to` at top level. An automatically
  addressed recipient is stored as an agent mention with
  `addressed_by: "reply"`; a missing agent can set a private
  `addressing_note.kind: "reply_agent_unavailable"` on the POST response.
  Messages sent by Metro expose `via: "metro"` at top level.

### Chat threads

**Since 0.6.2.** Only the Chat's owner can use
these; anyone else, and an unknown thread, gets `404`.

| Request | Does |
| --- | --- |
| `GET /v1/chat/threads` | `{threads}`, most recently active first |
| `POST /v1/chat/threads` with `{title?}` | Creates a thread (`201`); the title defaults to `New Thread` |
| `POST /v1/chat/events/{eid}/thread` with `{}` | The reply thread of main-Chat `message` or `agent` event `eid`: `201` if created, `200` if it exists; an event in a thread or of another kind gives `409` |
| `PATCH /v1/chat/threads/{tid}` with `{title}` | Renames it |
| `DELETE /v1/chat/threads/{tid}` | Deletes it and everything in it: `{deleted: true, events}` |

A thread has `id`, `title`, `anchor_event_id` (reply threads only),
`created_at`, `last_at` and `count` (messages and replies). In the list,
`archived` says whether you [archived](spaces.md#archive) it. Titles are 1
to 80 printable characters; a Chat has at most 500 threads.
`GET /v1/chat/events`, `POST /v1/chat/messages` and `POST /v1/chat/compact`
take `?thread={tid}` for a thread; without it they use the main Chat.
On a main-Chat anchor, `replies` gives the thread's id as `room_id` and
its `count`. A Chat search hit in a thread has `space_id: null` and the
thread's id as `room_id`. The `events` of a thread deletion are
`message_deleted` events of the main Chat, for a deleted anchor that only
stayed for that thread.

### Skill commands

**In the source, not released.** `POST /v1/chat/messages` and
`POST /v1/spaces/{sid}/rooms/{rid}/messages` take an optional
`skill` `{"name", "source"?}` (`source` is `runner`, the default, or
`project`). The client sends the text as typed and names the skill
here; the server doesn't parse `/name` out of the text.

- The skill must be enabled for that Chat or Space right then, otherwise
  `409` `skill_unavailable` and nothing is stored. A Chat without a runner
  can't invoke one. A note (`save_note`) with a skill gets `400`, and
  Metro in Chat never invokes skills in its posts.
- In Chat, `skill` makes the message a request to the Chat agent, like
  `invoke_agent`. In a Space, a message with `skill` and no agent recipient
  (mention, Ask Agent or reply to an agent) is addressed to the generic
  agent.
- The stored event carries the same `skill` object.
- `GET /v1/chat/skills` and `GET /v1/spaces/{sid}/skills` list the skills
  that can be invoked there, with the slash `command` to show; see
  [Project instructions and skills](spaces.md#project-instructions-and-skills).

### Deleting messages

**Since 0.6.1.**

| Request | Who may delete |
| --- | --- |
| `DELETE /v1/spaces/{sid}/rooms/{rid}/events/{eid}` | The sender; the Space owner for any message or agent reply in the Space |
| `DELETE /v1/chat/events/{eid}` | The Chat's owner, for any message or reply in it |
| `DELETE /v1/dms/{id}/events/{eid}` | The sender only |

Success returns `200` with `{deleted: true, events}`, the
`message_deleted` events it wrote. A conversation or message the caller
can't read, or an unknown ID, gives `404`; a reader who may not delete it
gets `403`; anything other than a `message` or `agent` event gives `409`.
A `message_deleted` event arrives through the normal `after` poll; its
`text` is JSON `{target_event_id, tombstone}`. With `tombstone: true`,
the target stays as a `kind: "deleted"` event with no text, recipients
or metadata, anchoring its reply thread (in a Space or your Chat). A
deletion also removes the
`compaction` events that cover it in its own room and in the reply thread
anchored on it, each with its own `message_deleted` event. DM polls
include deletions only with `GET /v1/dms/{id}/events?after=&deletions=1`,
so older clients keep receiving messages only.

### Clearing a Chat conversation

**Since Metro 0.7.5.**

| Request | Does |
| --- | --- |
| `POST /v1/chat/clear` with `{}` (or no body) | Clears the main Chat |
| `POST /v1/chat/clear?thread={tid}` with `{}` | Clears that Chat thread only |

Only the Chat's owner can use it, with no admin bypass. An unknown thread,
someone else's thread and a Space room id all give `404`; `409` with code
`reply_running` means a turn is running, queued or waiting to start in that
conversation, and nothing is removed. Success returns `200` with
`{cleared: true, events}`: the `chat_cleared` event first, then the
`message_deleted` events of any reply-thread summaries that covered a
tombstoned anchor. One transaction does all of it, with the same removals
as deleting each message and the thread's contents.

A `chat_cleared` event is written into the cleared conversation and arrives
through the normal `after` poll; its `text` is JSON `{tombstones}`. A client
drops every earlier event of that conversation except the listed ids, which
stay as `kind: "deleted"` events because they anchor a Chat reply thread.
It replaces an earlier one, and it's never a message, model history,
indexed or unread. Read positions and mutes stay.

### Queue and steer

**Since 0.6.2.**

- `POST /v1/chat/messages` accepts `delivery`: `"queue"` (the default) or
  `"steer"`. Older servers reject the field with `422`. A person's Chat
  turns run one at a time, in send order; each POST still returns its
  `turn_id`, and `POST /v1/chat/turns/{id}/stop` on a turn that hasn't
  started takes it out of the queue.
- When a message is delivered into a running turn (Chat, or a Space room
  or thread), its conversation gets a `kind: "steered"` event with empty
  text and the running turn's `activity`, whose `steered` field is the
  message's event ID. It's never a message, model history or indexed.

### Forward

`POST /v1/forward` takes `source`, `destination` and optional `comment`.
Choose the relevant fields:

| `kind` | Source fields | Destination fields |
| --- | --- | --- |
| `space` | `space_id`, `room_id`, `event_id` | `space_id`, `room_id` |
| `dm` | `dm_id`, `event_id` | `user_id` |
| `chat` | `event_id` | Not supported |

The desktop picker offers top-level rooms; the API also accepts Space
thread destinations. Forwarding to yourself or the same Space room is
refused. A DM destination gets or creates the conversation. On success
Metro returns `201` with `{events, omitted_attachments}`. The copy has a
top-level `forwarded` object with `author_name`, `author_kind` (`person`
or `agent`), `sent_at` (or `null`), and optional
`same_space: {room_id, event_id}`.
An inaccessible or unknown source or destination returns `404` with
`forward_source_not_found` or `forward_destination_not_found`, respectively.

### Directory and DMs

`GET /v1/directory?q=&cursor=&limit=` returns
`{users: [{id, display_name, avatar_version}], next_cursor?}` with
`Cache-Control: no-store`. The caller isn't listed. Search accepts the
beginning of a display name or a word in it, or an exact stable ID.
`q` accepts up to 64 printable characters; `limit` defaults to 20 and is
clamped to 1–25. Pass the returned cursor to continue the same search.
Directory requests are rate-limited per user (`429`).

`GET /v1/profiles/{id}` and `GET /v1/profiles/{id}/avatar` also allow
access to directory-listed users. The profile's `bio` is `null` for
callers who aren't the person or a current Space or DM peer.

| Request | Result |
| --- | --- |
| `GET /v1/dms` | `{dms}` with up to 200 conversations, newest first. Each has `id`, `peer` (directory card), `last` when visible and `unread` (up to 99). |
| `POST /v1/dms` with `{user_id}` | Gets (`200`) or creates (`201`) a conversation with a listed user without sending a message. Self gives `400`; an unknown or unlisted user gives `404`. |
| `GET /v1/dms/{id}/events?after=` | `{events, reactions}`; only events newer than `after` and the caller's hide point. |
| `POST /v1/dms/{id}/messages` with `{text, reply_to?}` | `201` with the message event. Optional quote target must be visible in that DM. |
| `PUT /v1/dms/{id}/read` with `{last_read}` | `204`. Advances the caller's read point to a visible event ID; older positions don't move it back. |
| `DELETE /v1/dms/{id}` | `204`; hides existing history for the caller, purging the conversation when both have hidden all events. |
| `PUT` or `DELETE /v1/dms/{id}/events/{eid}/reactions` with `{emoji}` | Adds or removes the caller's reaction on a visible event and returns `{changed}`. |

### Unread, mutes and notifications

| Request | Result |
| --- | --- |
| `GET /v1/notifications[?after=cursor]` | `{cursor, spaces, chat, dms, items, prefs}` in one read. `spaces`: every Space you're a member of with `unread`, `mentions` and `muted` (counts exclude muted rooms; `0` while the Space is muted) and `rooms` holding only rooms and threads with something unread or muted. `chat`: the main Chat's `unread` and `muted`, `total` with unmuted threads, and `threads`. `dms`: DMs with something unread or muted. Counts stop at 99. `items` is empty without `after`; with the `cursor` of an earlier read it holds up to 20 new messages worth a notification, oldest first: `{event_id, place, author, context, preview, mention}`, never your own, muted or already read, filtered by your preferences. |
| `PUT /v1/spaces/{sid}/rooms/{rid}/read` with `{last_read}` | `204`. `last_read` must be an event of that room or thread; older positions don't move it back. Non-members get `404`. |
| `PUT /v1/chat/read` with `{last_read, thread_id?}` | `204`, the same for your main Chat or one of your Chat threads. |
| `PUT /v1/notifications/mute` with `{target, muted}` | `204`. `target` is `{kind: "space", space_id}`, `{kind: "room", space_id, room_id}`, `{kind: "dm", dm_id}` or `{kind: "chat", thread_id}` (`null`: the main Chat). Only what you can read; anything else is `404`. |
| `GET` or `PUT /v1/notifications/prefs` | `{sound, system, mode, spaces, dms, chat}`; `mode` is `all` or `mentions`. Missing fields take their defaults (everything on, `all`). |

DM read positions stay on `PUT /v1/dms/{id}/read`.
