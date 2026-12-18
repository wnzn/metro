# Settings: model connections, appearance and org admins

**Settings** opens over the app. The pages are grouped as follows.

| Group | Pages |
| --- | --- |
| **You** | [Profile](spaces.md#profiles), Model Connections, [Model Choices](system-one.md#use-case-routing), [Personal Chat](#your-chats-runner-and-tools), [Agent Browser](web-search.md#the-agent-browser), [Notifications](messages.md#unread-and-notifications), [Runners](runners.md) |
| **Voice** | [Speech to Text, Text to Speech](voice.md) |
| **This Computer** (**This Browser** on the web) | [Web Search](web-search.md), [Appearance](#appearance) |
| **Metro** | [Monitoring](spaces.md#monitoring-events), [About & Updates](updates.md) (**About** on the web) |

**Since Metro 0.7.6:** **Model Choices** has one **Save** and
**Revert** footer for routing, conversation summaries and the media model,
and leaving the page or closing Settings with unsaved changes asks
**Discard Unsaved Changes?** (**Keep Editing** or **Discard Changes**). In
**Space Settings**, closing the window (**Esc**, the backdrop or the close
button) or switching pages with unsaved agent edits asks the same way; an
agent's picture is applied when you save the agent, not when you choose it;
and **Done** on a runner token you haven't copied asks before discarding it
(**Discard Token**).

Open **Settings** from the sidebar. **Model Choices** also holds
**Documents & Media**, where you choose the media model that indexes and
searches your files ([library.md](library.md#in-the-desktop-app)). That
choice was checked in a native Linux GTK run, in dark and light themes, of the source after 0.2.0 (before 0.3.2; not of the release files). Your account is in the sidebar's account row.
Its menu offers **Copy Server URL**, **Copy ID** and **Sign Out**. The
account row was checked in the same native GTK review, and its menu items
are covered by automated tests. Since then (released in 0.4.0; covered by automated tests only), the account card also shows the connection to the
server (*Connecting*, *Reconnecting*, or online), and collapsing the
sidebar leaves an icon rail with the same places: Chat, Library, Scheduled
tasks, one tile per Space, New Space and Settings. In a very narrow window
the sidebar hides completely.

This page also covers the server settings that operators set behind them.

**Since 0.6.0:**

- **Settings → Personal Chat** groups your personal Chat opt-ins
  ([which Spaces Metro may use in Chat](released-0.6.0.md#metro-in-chat),
  [Web Search](web-search.md) and [Agent Browser](web-search.md#the-agent-browser))
  with your personal Chat workspace, runner and tools.
- **Settings → Model Choices → Conversation Summaries** controls
  [automatic compaction](released-0.6.0.md#conversation-summaries) for runs
  you start. **Space Classification** has a
  [new threshold and disclosure](system-one.md#classification-since-060).
- The model list's **Context Size…** lets connection owners set the
  context window used to estimate when to summarize.

## Adding a connection in Settings → Model Connections

In the current source:

- **Your connections** comes first, with each one's capability, whether
  it's your default, whether it's shared, and whether it runs on this
  device or uses a saved key.
- **Add Connection** opens one panel:
  - **Search providers** narrows the list as you type.
  - A segmented capability filter with six choices: **All**, **Chat**,
    **Decisions**, **Embeddings**, **Speech to Text** and **Text to Speech**.
    A capability the server offers no way for is disabled.
  - **Providers:** one list, grouped by vendor. Pressing a vendor's heading
    shows only that vendor; **All Providers** brings the rest back. Under
    each heading is one row for each way to connect it, with a capability
    badge and a line on where it runs and who pays. For example, OpenAI has
    three ways to connect, covering Chat and Embeddings. Vendor marks are
    bundled with the app (monochrome SVGs from `@lobehub/icons-static-svg`,
    MIT) and never fetched over the network.
  - Press a row to choose that way; the form for it follows. Ways on your
    device (your own sign-in or key stays on your computer) are preferred.
    Ways stored on the server use a key encrypted there.

The ways map to the provider ids below: the `device-*` kinds run on your
device, and the others are [server-stored API profiles](#server-stored-api-profiles).
The [screenshot](screenshots/settings-providers.png), retaken on
2026-11-30 from the 0.7.0 source, shows **Settings → Model
connections** with **Add Connection** and one Chat connection to a local
test endpoint, the default.

## Which model a run uses

Model connections are **personal**. Each person can save up to 20, and mark
one as their **default** for each capability. A connection needs a model
before it can be the default.

- Every agent run uses the connections of **the person who started it**.
  That holds in personal Chat, in Space rooms, and in the child threads that
  run delegates to. It never falls back to another member's connection. A
  shared connection is used only when someone picks it
  ([sharing](#sharing-a-connection)).
- **The order** (released in 0.4.0). A run in a
  Space uses the first of these that is set:
  1. the model the sender chose for that turn (the composer's **Model**);
  2. the sender's model for that agent in this Space;
  3. the sender's default model in this Space
     ([per-Space preferences](spaces.md#your-preferences-in-a-space));
  4. the sender's [use-case routing](system-one.md#use-case-routing), if
     they turned it on and haven't turned it off for this Space;
  5. the sender's default chat connection.

  Personal Chat uses 1, 4 and 5. Every choice is one of the sender's own
  usable connections, or one shared with them there, and it's checked again
  when the run starts.
- If the person has no default chat connection, the run uses the operator's
  `METRO_MODEL` environment model, as before. Pickers show it as **Server
  model (operator)**, and only to people with no default chat connection. If
  neither exists, Ask Agent reports that no model is configured.
- If the chosen connection can't be used (a device that's offline, a key
  that can't be decrypted, a revoked device token, a model that's no longer
  enabled), the run **fails with a clear error**. It never quietly switches
  to the next item in the order, to `METRO_MODEL` or to anyone else's
  connection, so the operator's model is never billed for it.
- **Defaults are automatic.** The first connection of a capability that
  gets a model becomes your default for that capability if you don't have
  one yet. Deleting your default makes your oldest remaining connection of
  that capability (with a model) the default. You can change the default at
  any time.
- **When nothing can answer** (no chat connection of your own, none shared
  with you, and no operator model), the desktop's **Model Connections** page
  shows an *Add a model to start chatting* card with the ways this server
  offers.
- **Per-message choice.** In the 0.2.0 release this exists only in personal
  Chat, and only as a connection: a message to the agent in your own Chat
  can name one of your other connections for that one reply
  (`provider_connection_id` on `POST /v1/chat/messages`). It doesn't change
  your saved default.
  - The choice only works on a message addressed to the agent (`@agent` or
    `invoke_agent`). Otherwise it's a `400`.
  - Someone else's connection, or one that doesn't exist, gets `404`, and
    nothing is posted.
  - If the chosen connection can't be used, that reply fails. It doesn't fall
    back to your default or to `METRO_MODEL`.
- **Per-turn model and thinking level, in Chat and Spaces** (since 0.3.2;
  verified in a local test cut,
  [acceptance](acceptance.md#staged-composer-models-and-ask-from-personal-chat-at-28ba4e2-2026-11-23-project-manager-local)).
  A message to the agent, in your Chat or in a Space room, can also carry
  `model_id` and `reasoning_effort` with `provider_connection_id`, on
  `POST /v1/chat/messages` and on room messages. The desktop composer's
  **Model** button sets them for that place.
  - `GET /v1/models/available?space_id=SID` (or without it, for your Chat)
    lists what you may choose there: the enabled models of your own
    connections, and of each connection shared with you, with that Space or
    with the organization (for a device connection, only the models
    approved on the device, and only while it's online). A shared Sign in
    with ChatGPT preset offers only its one model. Each chat connection's
    `chat_models` gives each model's `id`, `display_name` and
    `reasoning_efforts`. `chat_providers` groups the usable chat
    connections by provider for pickers, and `operator_model` is the
    **Server Model (Operator)** when it's what Ask Agent would use for you
    (otherwise `null`).
  - Levels are offered for exact model IDs Metro knows (Sign in with
    ChatGPT, and OpenAI or Anthropic API profiles on their standard
    endpoints), and for the thinking options the owner set on a model of a
    self-hosted endpoint ([model lists](#each-connections-model-list)).
    Anywhere else, the list is empty and a level is refused.
  - `model_id` or `reasoning_effort` without `provider_connection_id` is a
    `400`. A model or level that isn't offered there is refused before
    anything is stored.
  - The choice is checked again when the run starts. If the connection, its
    sharing, the device's approved models or your membership changed, the
    turn fails with an error. It never falls back to another model.
  - Notes, file-only messages and people-only messages never call a model,
    whatever is chosen.
- *Demo* never calls a model.

Connections are private unless their owner [shares](#sharing-a-connection)
one. Your defaults are always your own connections.

## Capabilities

Every connection has one fixed **capability**, set by its provider. You get
**one default per capability**.

| Capability | Provider ids | Used for |
| --- | --- | --- |
| `chat` | The chat adapters above, `custom`, `device-openai-oauth`, `device-claude-code`, `device-openai-compatible` | Agent replies and tool turns |
| `system_one` | `systemone` (TypeSafe's hosted API, `https://api.typesafe.ai/v1`, your own TypeSafe key), `custom-systemone` (the Decisions wire on an operator-approved endpoint, key optional), `device-systemone` (on your own machine through `metro-connector`) | Typed decisions, such as the [search rerank](system-one.md#semantic-search) |
| `embeddings` | `openai-embeddings` (OpenAI's `POST /v1/embeddings`, your own key), `custom-embeddings` (OpenAI-compatible embeddings on an operator-approved endpoint), `device-embeddings` (on your own machine) | [Semantic search](system-one.md#semantic-search) |
| `transcription` | `openai-transcription` (OpenAI's `POST /v1/audio/transcriptions`, your own key, starts with `whisper-1`), `custom-transcription` (OpenAI-compatible speech to text, such as a self-hosted Whisper server, on an operator-approved endpoint, key optional), `device-transcription` (an OpenAI-compatible speech to text endpoint reached from your own computer; since 0.7.2) | [Dictation](voice.md) (since 0.7.1) |
| `speech` | `openai-speech` (OpenAI's `POST /v1/audio/speech`, your own key, starts with `gpt-4o-mini-tts`), `custom-speech` (OpenAI-compatible text to speech on an operator-approved endpoint, key optional), `device-speech` (an OpenAI-compatible text to speech endpoint reached from your own computer; since 0.7.2) | [Read Aloud](voice.md) (since 0.7.1) |

- A connection is never used for a capability it doesn't have. A Decisions
  or embeddings connection never answers a chat turn.
- On a device, the connector runs only the operation that matches the
  connection's kind.
- `custom-*` base URLs must match `METRO_PROVIDER_ALLOWED_BASE_URLS` exactly,
  like `custom`.
- `GET /v1/providers` shows each connection's `capability`.

## Sharing a connection

A connection is **private** until its owner shares it. Only the owner can
view or change the share. Organization admins can't change other people's
connections.

| Visibility | Who can use it |
| --- | --- |
| `personal` (the default) | Only you |
| `spaces` | Members of the Spaces you select (1 to 32, each one a Space you're in), inside those Spaces only, and only while **both you and they** are still members |
| `organization` | Every signed-in user of this server, anywhere, including their personal Chat |

**What a borrower gets.**

- **Use only.** Borrowers never see the base URL, key, sign-in or pairing
  token, and they can't manage, share or delete the connection.
- **Any model the owner left enabled.** A borrower may pick any enabled
  model of the connection's [model list](#each-connections-model-list).
  The owner controls this by disabling models; a model the owner disables
  stops being offered, and a turn already set to it fails.
- **The owner sees and pays.** A borrowed connection runs on the owner's
  endpoint, key or device. The owner can see those requests, and may be
  billed for them. The model list marks these entries `runs_on:
  "owner_connection"` and `billing: "owner"`.
- **Rechecked on every use.** Revoking a share, removing a member or
  deleting the connection stops the next request. On the server and on
  devices, pending and claimed work that's no longer allowed is refused, and
  its results aren't accepted. A connection someone isn't allowed to use
  answers exactly like one that doesn't exist (`404`).

**Sign in with ChatGPT is never shared as an account.** Sharing a
`device-openai-oauth` connection publishes only a **bring-your-own preset**:
the model name, with no credential (`mode: "preset"`,
`runs_on: "your_own_sign_in"`, `billing: "you"`).

- **It runs only on your own Sign in with ChatGPT connection.** If you have
  one, it runs there, preferring one already set to the preset's model, on
  your own device and your own plan. It's never run on the owner's account.
- **It never falls back to an API key.** If you don't have Sign in with
  ChatGPT, the preset fails before any call, even if you have a working
  OpenAI API-key connection. In the model list it shows `ready: false`. The
  error asks you to add Sign in with ChatGPT, or to pick your own OpenAI
  connection yourself if you want to use your API key.
- **Revoking stops it at once.** After the owner revokes the share, the next
  request never reaches your device, and an answer your device was still
  producing is withheld.

| Request | Result |
| --- | --- |
| `GET /v1/providers/{id}/sharing` | Owner only: `{"visibility", "space_ids", "mode": "owner_connection"\|"preset", "capability"}` |
| `PUT /v1/providers/{id}/sharing` `{"visibility": "personal"\|"spaces"\|"organization", "space_ids"?}` | Owner only. This replaces the share. `space_ids` is needed only for `spaces`. Sharing needs a chosen model first (`409`), and a Space you aren't in gets `400`. |
| `GET /v1/models/available` | The models you can use in your personal Chat: your own, plus organization shares |
| `GET /v1/models/available?space_id=SID` | The models you can use in that Space (`404` if you aren't a member) |
| `GET /v1/models/available?scope=any` | For pickers only: everything you could use in any of your Spaces. Each run still checks its own scope. |

Each model entry includes `connection_id`, `name`, `model`, `provider_id`,
`capability`, `visibility`, `owned`, `owner_id`, `execution`, `runs_on`,
`billing`, `is_default`, and `ready` for presets. An entry never includes a
key, base URL or token.

**After a share is revoked or changed**, a request that has already gone to
the provider can't be unsent. Its answer, or its vectors for embeddings,
are withheld instead. This applies to server-stored connections, Decisions
and embeddings included, and to device connections.

**What's been tested.**

- Capabilities, per-capability defaults and sharing pass component tests
  over real HTTP
  ([acceptance.md](acceptance.md#model-capabilities-and-sharing-component-tests-2026-11-22-providers-lane-local)).
- `tests/e2e/intelligence.py` passed with real server and connector
  processes, using shared local and device chat and embeddings connections
  across users, revocation included
  ([acceptance.md](acceptance.md#demonstrated-classification-routing-sharing-and-search-end-to-end-2026-11-22-integrator-local)).

Both used loopback fixtures. No real commercial provider has been tested:
not TypeSafe, not OpenAI embeddings, and not a shared real account.

There are two kinds of connection, and they handle credentials very
differently.

| | Device connection | Server-stored API profile |
| --- | --- | --- |
| Provider ids | `device-openai-oauth`, `device-claude-code`, `device-openai-compatible`, `device-systemone`, `device-embeddings`, `device-embeddinggemma-2`, and, since 0.7.2, `device-transcription` and `device-speech` | The adapters in this server's build, from `GET /v1/provider-catalog` |
| Who calls the model | The on-device integration on **your** computer (in this build, the separate `metro-connector` process) | The Metro server |
| Where the vendor credential lives | Your computer only. Metro never receives it. | The server's database, encrypted with the operator's master key |
| What the server stores | The connection's id and name, the chosen model, and a hash of its device token | The same, plus the encrypted key and the base URL |
| Needs your computer online | Yes | No |

A Space runner is never used for model access. Runners only serve workspace
tools.

## Device connections

With a device connection, inference runs on your own machine (a laptop, or an
always-on personal machine), using your own vendor sign-in or your own API
key. The server relays each request to your machine and the answer back.

> **Status.** Ordinary users only install the desktop app. The packaged
> desktop app includes a device bridge that serves device connections while
> it's open, so there's no separate program or terminal. A packaged smoke of
> that bridge with the bundled server passed. In the packaged app you pair
> with **Connect This Device**, and later open the connection's
> **This Computer…** button.
> Verified in a packaged Linux build against a local test endpoint
> ([acceptance](acceptance.md)): you consent before pairing, you never see
> or enter a device token, only the models you approve are offered, and
> replies kept working after signing out and after a restart. The 0.4.0
> release CI ran native Windows connector sign-in and credential-storage
> fixtures, not a person using the desktop sign-in UI. No real vendor
> account or vendor sign-in (such as Sign in with ChatGPT) is recorded.
> The standalone `metro-connector` CLI remains contributor tooling
> ([development.md](development.md#metro-connector-developer-cli)).
>
> Vendor software stays separate. Metro never installs, updates or signs in
> to tools such as the Claude Code CLI for you.

**What Metro sees.** The server never receives your vendor credential or the
vendor's base URL. In 0.2.0 it doesn't receive your list of approved models
either. Since 0.3.2, a device that's online reports
the model IDs you approved, so the composer's **Model** list can offer
exactly those; the server keeps that list in memory and uses it only while
the device is online. It does see the content of
each request and response it relays: the conversation, tool definitions and
the model's reply. That content isn't end-to-end encrypted, and it's held in
memory only while the job is open. Tool calls in a reply are run by Metro's
agent loop, on the Space's runner as usual, and never on your device.

### Create the connection and its device token

In **Settings → Model Connections**, add a connection with a way to connect
that runs on your device (a `device-*` provider). In the packaged app,
click **Connect This Device**; the app pairs itself and never shows you the
token. Development builds without the launcher instead offer **New device
token**. The token starts with `metro_pc_`. It's shown **once**, masked
unless you click **Show**, and the server keeps only a hash. Only the
connection's owner can create, replace or revoke it. Creating it again
replaces the old one, and revoking it or deleting the connection fails that
connection's pending jobs.

On a connection that's paired but not served from this computer, the
button on its row is **Set Up Here**; once this computer serves it, the
button becomes **This Computer…**. Earlier development
builds showed a **Set up metro-connector** guide instead. The
[screenshot](screenshots/settings-device-onboarding.png), retaken on
2026-11-30 from the source, shows a development build without the launcher right after it
created an on-device connection, *Home GPU*: the device token shown once
and masked, and the steps for `metro-connector` on a headless computer. It
isn't the packaged app's in-app pairing, which never shows the token. The app never
signs in to a vendor CLI for you. **Test
connection** lists models once the device is online. The device asks the
vendor for its model list with your sign-in or key (for Sign in with
ChatGPT, an authenticated `GET /v1/models`) and returns only the models in
both that list and the ones you approved on the device. If the vendor's
list fails, the test fails; if none of your approved models is in it, the
test lists nothing usable. It isn't an inference: no question is sent, so
a reply can still fail (a model or thinking level the plan doesn't
include, for example). Opening the composer's **Model** list makes no
vendor call at all: the server answers from the approved models the
device last reported while online. Don't paste
the token into a command line or a chat, and don't share it, sign-in files
or raw logs when you ask for help.

Over the API, the same steps are `POST /v1/providers` with
`{"name", "provider_id": "device-…"}`, then
`POST /v1/providers/{id}/device-token` `{}` (`201 {"token"}`). A device
connection takes no `base_url` or `api_key`.

**You approve the models.** Metro can only use the model ids approved on
your machine. It can't add a model, change the base URL or choose the
endpoint. A request for an unapproved model is refused on your machine.

### When the device is offline

The server treats a connector that hasn't polled for 45 seconds as offline.
`GET /v1/providers/{id}/device-token` shows `paired`, `online` and
`last_seen_secs`. A run on an offline, busy or unpaired device fails at once
with an error that says so, for example *"your device connector is offline;
start metro-connector on your computer and try again"* (the wording of this
build). A request the device
picks up but doesn't answer within the 300-second job limit fails too.
Nothing is retried on another machine or another person's connection.

### Kind: `device-openai-oauth` (Sign in with ChatGPT)

This kind uses OpenAI's **direct** Sign in with ChatGPT flow for ChatGPT plan
usage by open-source, locally run apps
([overview](https://developers.openai.com/siwc/token-sharing-open-source)).
It doesn't use Codex app-server, never reads `~/.codex`, and never runs a
model CLI.

**Eligibility, read this first.**

- OpenAI describes this capability as a **preview** for open-source apps that
  run locally on the signed-in user's own device.
- Paid or remotely hosted apps should complete OpenAI's
  [interest form](https://openai.com/form/sign-in-with-chatgpt-interest/).
  Nothing in Metro means your deployment is pre-approved.
- Metro doesn't claim that your deployment qualifies, or that Metro is
  published under an open-source license. Decide that yourself against
  OpenAI's terms. A shared Metro server relays the requests, even though the
  sign-in stays on your machine.
- Your plan or workspace policy can still refuse it
  (`subscription_sharing_user_not_eligible`).
- Usage counts against **your ChatGPT plan's own limits**, which OpenAI sets.
  Metro doesn't promise any amount of usage. You can check yours in
  [ChatGPT usage settings](https://chatgpt.com/settings/usage).
- When a limit is hit, the run fails. It never moves to another billing
  path.

**Sign in.** In this build, the connector's setup starts sign-in
([commands](development.md#metro-connector-developer-cli)).

1. The connector prints a one-time `http://127.0.0.1:<port>/auth/start?…`
   link and tries to open your browser. It tries port 1455 first, then any
   free port.
2. The link redirects to OpenAI. You sign in to ChatGPT and approve the
   agent, which is registered as "Metro". You can rename it on first sign-in.
3. OpenAI sends the browser back to the connector's page on `127.0.0.1`. The
   connector waits up to 10 minutes.

The browser must run **on the same machine as the connector**, because the
callback only reaches `127.0.0.1`. Signing in a remote or headless machine
isn't supported.

**What it checks.**

- It uses dynamic client registration (a public client with no secret),
  PKCE (S256), and a fresh `state` and `nonce` on every attempt.
- It verifies the ID token's signature and claims.
- A sign-in that didn't grant plan usage is reported. Nothing is sent to
  inference until a later sign-in grants it.
- If you decline consent, sign-in fails with an error.
- One profile holds one ChatGPT account. Signing in to a different account
  is refused, so add a new connection for it instead.

**Tokens on your machine.** The tokens are kept in the profile's `vendor/`
directory (mode 700, files 600). The access token is refreshed shortly before
it expires, and the rotating refresh token is replaced each time. If the
refresh token is rejected, the tokens are cleared and you're asked to sign in
again. Signing out on the device asks OpenAI to revoke the refresh token and
deletes the local tokens. If OpenAI doesn't confirm the revocation, the
connector says so. Then disconnect Metro in ChatGPT's settings.

**Models and requests.**

- Listing models asks OpenAI for your account's models. Since
  0.4.0, the device also reports the catalog's display names
  (short, printable names only), which the model list shows.
- Requests go to the Responses API with `store: false`, and only a completed
  response counts as success. Tool calls come back to Metro, and the
  connector runs no tools itself.
- Since 0.4.0, a successful (`200`) answer is read
  as an event stream, as a whole JSON Responses object, or, without a
  recognized `content-type`, by checking which of the two it is. Output
  items and message parts it doesn't know are skipped. An answer it still
  can't read fails as `chatgpt_unusable_response`, and the device's own
  failure record adds only the answer's media-type class (`event_stream`,
  `json`, `other` or `missing`).
- When the answer includes a reasoning summary, its text is passed on and
  shown in the run's activity as a `reasoning_summary` event. Encrypted or
  raw reasoning is never passed on, and the request itself is unchanged:
  Metro doesn't ask for a summary.
- Request options that this route doesn't support are **rejected**, never
  silently dropped. These include `temperature`, `top_p`, `max_tokens`,
  `stop`, `seed`, the penalties and `n` > 1.

### Kind: `device-claude-code` (Claude, local CLI)

This kind runs **your own installed Claude Code CLI** (version 2.1.286 or
later, unmodified) with **your own Anthropic Console API key**. Usage is
billed to that Console account at API rates.

Metro doesn't offer Claude.ai, Pro or Max sign-in, and doesn't route requests
through subscription credentials. Anthropic doesn't allow third-party apps to
do that ([Agent SDK overview](https://code.claude.com/docs/en/agent-sdk/overview),
[legal and compliance](https://code.claude.com/docs/en/legal-and-compliance)).
The connector never runs `claude auth login` or `claude setup-token`, never
reads the CLI's saved credentials or your keychain, and refuses
`sk-ant-oat` subscription tokens.

Claude Code is vendor software. Install and update it yourself from
Anthropic; Metro never installs it.

**Set up.** Create a key in the [Claude Console](https://platform.claude.com)
under Settings → API keys. In this build you enter it in the connector's
setup ([commands](development.md#metro-connector-developer-cli)).

- Enter the key at the hidden prompt, or set `METRO_CLAUDE_CODE_KEY_FILE` to
  an owner-only file, or to `-` for stdin.
- The connector finds `claude` on `PATH`, or uses the absolute path in
  `METRO_CLAUDE_CODE_BIN`, and checks its version.
- It checks the key with Anthropic's model list, which runs no model.
- The key is saved as a mode-600 file in the profile's `vendor/` directory.
  `logout` deletes it, and never touches your own `claude` login or
  `~/.claude`.

**How a request runs.**

- Each completion starts the CLI for inference only, with `--bare` and
  `--restricted`.
- There are no built-in tools, MCP servers, skills, hooks, saved sessions or
  permission prompts.
- The CLI runs in an empty working directory, with a private `HOME` and
  config directory, and a cleared environment that holds only this key. The
  conversation goes in on stdin.
- When Metro offers tools, the CLI is asked for structured output: either a
  text reply, or a list of calls to the offered functions. The connector
  checks every name and argument against the offered schemas, then hands the
  calls back to Metro, which runs them. The CLI never executes them.

### Kind: `device-openai-compatible`

Your own OpenAI-compatible endpoint, such as a local inference server or a
gateway. Use it with your own key, or `--no-api-key`. The base URL is set
on your machine only. Since 0.4.0, a thinking level
you set up for one of its models ([model lists](#each-connections-model-list))
is forwarded unchanged as `reasoning_effort` or `reasoning: {"effort"}`
(1–32 characters of `a-z`, `0-9`, `_`, `-`). Sign in with ChatGPT accepts
only its own level names and refuses the nested form, and the other kinds
refuse both.

### Kinds: `device-transcription` and `device-speech` (voice on this computer)

> **Since Metro 0.7.2.** Only local automated checks of device voice are
> recorded ([acceptance.md](acceptance.md#source-only-voice-on-this-computer-2026-11-30-local-voice-lane-local)).

Speech to text (`transcription` capability) and text to speech (`speech`
capability) on an OpenAI-compatible endpoint that your computer reaches,
such as a local Whisper or text-to-speech server at
`http://localhost:8000/v1`. In the desktop app this is **On this
computer** ([voice.md](voice.md#on-this-computer)).

- **Same URL rules as `device-openai-compatible`:** `https://` to any host,
  or plain `http://` only to this computer (`localhost`, `127.0.0.0/8`,
  `::1`); no user info, query or fragment, and no redirects. The URL is
  set on your computer and never sent to the server, so
  `METRO_PROVIDER_ALLOWED_BASE_URLS` doesn't apply.
- **The key is optional** and kept on your computer, sent only to that
  endpoint.
- **Models:** add the endpoint's model ids by hand; if it answers
  `GET /models`, **Refresh Models** lists them. A failed listing is shown
  as an error; it never stands in for the models you approved.
- **Sizes:** the relay takes a recording up to the server's own voice
  limit (20 MiB) and an MP3 answer up to 8 MiB. Only these two operations
  get the larger sizes; other device jobs keep their limits.
- Each kind runs only its own operation: `device-transcription` sends a
  recording to `POST /audio/transcriptions`, `device-speech` sends text to
  `POST /audio/speech`.
- **The server relays.** Requests from `POST /v1/voice/transcribe` and
  `POST /v1/voice/speech` go through the Metro server to your computer, and
  the answer comes back the same way. The server holds the job's audio or
  text in memory only while it's open, and doesn't store, log or index it.
- **No fallback.** If your computer is offline, the request fails with an
  error that says so. It's never sent to another connection, the server
  or `METRO_MODEL`.
- **Pairing needs the desktop app.** The web app shows *Available in the
  desktop app* instead of pairing.
- Sharing works as for other device connections: borrowers' recordings and
  text pass through your computer and your endpoint, and you can see them.

### What has been tested

Only local fixtures have been tested, never a real vendor account.

- The full device path passed end to end with real binaries:
  `metro-server`, `metro-connector`, and a loopback OpenAI-compatible
  vendor. That covered pairing, online status, a Chat turn with a tool
  round trip, model listing, token rotation, another user's device being
  refused, and the vendor key never reaching Metro's database or logs. See
  [acceptance.md](acceptance.md).
- The OpenAI flow passed 15 tests against fake OIDC, token, model and
  streaming endpoints. Those included a two-tool round trip in the request
  shape that Metro's Rig agent sends, which the Sign in with ChatGPT
  translation accepts.
- The Claude adapter passed 14 tests against a stub CLI and a stub Anthropic
  API.
- The connector passed nine checks against loopback Metro fixtures.

No live ChatGPT sign-in, real Claude Code run or paid inference has been
recorded. Nobody has checked with real accounts how the account email and
`sub` stored in the OpenAI profile, or a real Console key, are handled.
Treat these kinds as unverified with real accounts until
[acceptance.md](acceptance.md) says otherwise.

## Server-stored API profiles

These are optional. The server calls the provider, using an API key you
enter once.

- The providers you can pick are the adapters compiled into this server's
  Rig build that Metro can drive with an API key and its agent tools, as
  listed by `GET /v1/provider-catalog`:
  - the OpenAI family, the Anthropic Messages variants, and native
    `gcp.gemini`;
  - `custom` (OpenAI-compatible Chat Completions);
  - adapters for local or private endpoints, such as Ollama, llama.cpp and
    Azure OpenAI. These appear only when the operator has set
    `METRO_PROVIDER_ALLOWED_BASE_URLS`;
  - the three `device-*` kinds.

  The response also lists `allowed_base_urls`. The catalog is built from
  compiled tables only. Reading it never contacts a vendor or a device, and
  Metro lists nothing it can't run. Being listed doesn't mean an adapter has
  been tested against that vendor with a real account.
- Keys are **write-only**. The API never returns them, only `has_key`, and
  they're never logged. At rest they're encrypted (XChaCha20-Poly1305) and
  bound to the owner and the connection, so a key copied to another row or
  another user won't decrypt.
- A base URL is either the provider's own public HTTPS endpoint, or an exact
  entry of the operator's `METRO_PROVIDER_ALLOWED_BASE_URLS`. Requests never
  follow redirects. That's how a self-hosted OpenAI-compatible endpoint is
  allowed.
- On supported server-stored connections, the owner can
  [test and change the endpoint](released-0.5.0.md#settings). The test
  sends any configured API key to the approved candidate before saving.
- `POST /v1/providers/{id}/models` asks that connection's provider (or your
  connector, for a device connection) for its current models. The list comes
  back sorted, without duplicates, and capped at 1000 ids. For a chat
  connection, the answer is also merged into its
  [model list](#each-connections-model-list). If listing isn't available or
  fails, add the model id yourself.

| Request | Result |
| --- | --- |
| `GET /v1/provider-catalog` | What this server can connect to |
| `GET /v1/providers` | Your connections: `id`, `name`, `provider_id`, `base_url`, `model`, `is_default`, `has_key`, `execution`, `custom_thinking` and `models` (the model list) |
| `POST /v1/providers` `{"name", "provider_id", "base_url"?, "api_key"?, "model"?, "is_default"?, "fetch_models"?, "models"?}` | `201` with the connection. `fetch_models: true` lists the provider's chat models right after saving and adds them all, enabled; a failed listing doesn't fail the create and is reported in `models_error`. `models` adds model ids by hand: `[{"model_id", "display_name"?, "thinking"?}]`. With a model, and no default yet, it becomes your default. |
| `PATCH` / `DELETE /v1/providers/{id}` | Change or delete your connection |
| `POST /v1/providers/{id}/models` | List the provider's models: server-side for API profiles, through your connector for device connections. For chat connections it also returns `added`, `unavailable` and the updated `connection`. |
| `POST` / `GET` / `DELETE /v1/providers/{id}/device-token` | Device connections only: create or replace, show pairing and online state, revoke |

Only the owner can see or manage a connection. Other people's ids get `404`.
A share lets someone else *use* it ([sharing](#sharing-a-connection)), but
never see or manage it.

## Each connection's model list

(Released in 0.4.0.) Each chat connection keeps its
own list of the models that may be picked on it. The connection's `model`
is its default model and is always one of its enabled models.

- **Listed models are opt-out.** When the owner fetches a provider's list
  (on create with `fetch_models`, or later with **Refresh Models**), every
  listed model is added **enabled**, up to 1,000. The owner turns off the
  ones they don't want offered.
- **Refresh** adds newly listed models, enabled, and marks models that are
  no longer listed **unavailable**. It never deletes the owner's entries or
  the names they gave.
- **Names.** A model shows the owner's own name, else the provider's
  catalog name (for Sign in with ChatGPT, the names the device reports),
  else its id.
- **Manual models.** The owner can add any model id by hand, which is the
  way for custom and self-hosted endpoints whose provider has no listing.
  A model can be removed (a listed one comes back, enabled, on the next
  refresh, so turn it off instead). The default model can't be removed or
  disabled until another one is the default.
- **Thinking options for self-hosted endpoints.** On `custom`,
  `device-openai-compatible` and the registered OpenAI-format gateways other
  than OpenAI itself, each model can carry its own thinking options: up to 8
  effort values (1–32 characters of `a-z`, `0-9`, `_`, `-`) and the
  **wire** they're sent with: `none` (nothing is sent),
  `reasoning_effort` (Chat Completions' top-level `"reasoning_effort"`) or
  `reasoning` (`"reasoning": {"effort": …}`). The connection's
  `custom_thinking` says whether it takes them. Other providers use Metro's
  documented lists and refuse thinking options.
- For a device connection, the device's approved models are its listing:
  each one is offered unless the owner disabled it here.
- Only the owner manages the list. A share grants use of the enabled
  models, never management.

| Request | Result |
| --- | --- |
| `GET /v1/providers/{id}/model-list` | `{"connection_id", "default_model", "custom_thinking", "models": [{"model_id", "display_name", "custom_name", "listed_name", "enabled", "available", "source": "listed"\|"manual", "position", "is_default", "thinking", "reasoning_efforts"}]}` |
| `POST /v1/providers/{id}/model-list` `{"model_id", "display_name"?, "thinking"?, "enabled"?, "default"?}` | Add a model by hand |
| `PATCH /v1/providers/{id}/model-list` `{"model_id", "display_name"?, "enabled"?, "thinking"?, "position"?, "default"?}` | Rename (`null` or `""` goes back to the catalog name), enable or disable, set or clear (`null`) thinking options, reorder, or make it the default model |
| `DELETE /v1/providers/{id}/model-list?model_id=ID` | Remove a model (not the default model) |
| `POST /v1/providers/{id}/model-list/refresh` | The same as `POST /v1/providers/{id}/models` |

**Since 0.6.0,** `GET /v1/providers/{id}/model-list`
includes `context_tokens` on each model (an integer from 1,024 to
10,000,000, or `null` for unknown). Connection owners can set it when
adding (`POST`) or editing (`PATCH`) a model in this list. Send `null`
on `PATCH` to clear it; omitting it keeps the saved value. Provider
listings don't fill it and `POST /v1/providers` doesn't set it.
Metro uses 32,000 tokens when the value is unknown.

In the desktop app, **Model Connections** groups your connections by
capability (Chat, Decisions, Embeddings) in compact rows. A connection's
details page has its **Models** (switches, names, **Make Default**,
**Refresh Models**, **Add Model** with thinking levels and wire for
self-hosted endpoints), and its device, key, sharing and delete controls.
The composer and **Model Choices** use one searchable model picker, grouped
by provider, that shows each model's name with its id, whose connection it
is, and the **Server Model (Operator)** when it applies.

## Operator settings

| Variable | Meaning |
| --- | --- |
| `METRO_PROVIDER_MASTER_KEY` | Base64 (standard, padded) of exactly 32 random bytes. It encrypts stored API keys. |
| `METRO_PROVIDER_KEY_FILE` | The same value, read from a file. Set only one of the two. The server warns if the file is readable by others, or if it sits beside the database. |
| `METRO_PROVIDER_ALLOWED_BASE_URLS` | JSON array of the exact custom base URLs people may use, for example `'["https://llm.internal.example/v1"]'` |
| `METRO_ORG_ADMINS` | JSON array of stable user ids, see [below](#organization-admins) |
| `METRO_MODEL`, `METRO_MODEL_BASE_URL`, `METRO_MODEL_API_KEY` | The model for people with no default chat connection, shown to them as **Server Model (Operator)**. It's never used after someone's own connection fails. |

**Without a master key**, nobody can save an API key (`409`), and keyless and
device connections still work. **If the master key changes or is lost**, saved
keys can't be decrypted. Runs on those connections fail with *"cannot be
decrypted with this server's master key; enter the key again"*, and each
owner has to re-enter their key. Back the key up separately from the database
volume, so that a copy of the data doesn't carry its own key.

Create a key file without printing it:

```sh
mkdir -p "$HOME/.config/metro" && chmod 700 "$HOME/.config/metro"
( umask 077; openssl rand -base64 32 > "$HOME/.config/metro/provider-master.key" )
```

With Compose, use the override that mounts it as a secret. The file must be
readable by the server's UID 10001, for example after `chown 10001` and
`chmod 400`.

```sh
METRO_PROVIDER_MASTER_KEY_HOST_FILE="$HOME/.config/metro/provider-master.key" \
  docker compose -f compose.yaml -f compose.provider-key-file.yaml up -d server
```

Existing databases upgrade in place. People start with no connections, so
their runs keep using `METRO_MODEL` until they choose a default.

## Agent commands and background tasks

**Since Metro 0.7.4.** In a Space room or thread (including a
reply pane), open **Agent Commands** beside the model picker. The control
appears when a runner is assigned and the server reports a policy
revision. It shows the effective mode for foreground shell commands and
background task starts, on desktop and web:

- **Deny all:** new commands are refused.
- **Ask Every Time** (default): each command needs approval.
- **Decisions checks:** Decisions checks each command; anything flagged
  or unclear needs approval. Organization runners can't use this mode.
- **Allow all:** commands run without asking. A built-in runner serving
  anything other than exactly one Space still uses **Ask Every Time**.
  Since Metro 0.7.5, an attached Chat also counts toward
  that limit.

Members can see the mode. Only the Space owner for a dedicated runner,
the personal runner's owner for a personal runner, or an organization
admin for an organization runner can change it here, and only while a
member of the Space. The change applies to the whole Space and appears as
activity in the conversation where it was made. If the assignment or
policy changed in the meantime, Metro reloads the current policy rather
than overwriting it. **Use runner default** clears a registered runner's
mode override without changing its approver. The default policy and
approver stay in runner Settings; Settings saves don't post a
conversation row. A mode change neither decides waiting approvals nor
stops running work.

The Space owner can turn **Background Tasks** on or off for each agent
under **Space Settings → Agents**. The switch is on for new agents; a
one-time upgrade enables it on readable saved lists that already allow
shell. A supporting runner is still required. In the inspector, use
**Tasks** or enable its task count in the strip checklist.

Organization admins can set two independent retention values in
`/admin` or `/v1/admin/settings`: `ended_tasks_visible_hours` (default
24 hours, range 1–168) controls how long ended tasks are listed;
`ended_tasks_kept_days` (default 7 days, range 1–90) controls when the
server sweeps their records and stored tails. Deletion can remove a task
before its listing window ends. These settings don't guarantee that the
runner will still hold the full output. The sweep doesn't erase the
conversation's task-ending activity row or the bounded output excerpt
stored in that row.

## Your Chat's runner and tools

**Since Metro 0.7.5.** **Settings → Personal Chat** sets up the
runner and folder and chooses which tools the agent can use. The same
settings are in the [API](spaces.md#a-runner-for-your-chat).

**Runner and folder.** Attach your own personal runner or an organization
runner. To attach the built-in runner, press **Attach This Computer's
Runner**. Nothing attaches a runner for you. Your main Chat and every Chat
thread share this assignment. The **Folder** row shows the default folder
or the path you chose. Use **Change Folder…** to pick an existing folder,
or **Use Default** when a choice is set. Choosing or clearing a folder
moves no files. Either action, or replacing or detaching the runner, ends
the Chat's background tasks and fails jobs in flight.

**Tools.** One switch each, all on at the start:

| Switch | Id | Agent tools |
| --- | --- | --- |
| **List Files** | `workspace.list` | List a folder |
| **Read Files** | `workspace.read` | Read a text file |
| **Write Files** | `workspace.write` | Create or replace a file, without asking |
| **Run Commands** | `workspace.shell` | Foreground shell commands |
| **Use MCP Servers** | `workspace.mcp` | List and call MCP servers |
| **Read Skills** | `skill.read` | Read skill files |
| **Background Tasks** | `workspace.tasks` | Start, list, read and stop background commands |

> **Background Tasks also runs shell commands.** With **Run Commands** off
> and **Background Tasks** on, the agent can still start commands in the
> background if the runner's policy allows it. Turn off both to prevent
> new agent commands. This doesn't stop a task already running.

Each MCP server and skill the runner reports has its own switch too
(`/v1/chat/runner/capabilities`). A switch never adds something the runner
doesn't offer. Switches are kept when you detach the runner.

**Project instructions and skills** (in the source, not released). The
folder your Chat works in can hold an `AGENTS.md` (or `CLAUDE.md`) and
project skills in `.agents/skills/`; see [Project instructions and
skills](spaces.md#project-instructions-and-skills). Both are on at the
start: your main Chat and its threads get the instructions in every
turn, and the skills join the skill list and [skill
commands](messages.md#skill-commands). You can turn off the instructions
and each project skill for your Chat. Anyone who can write to that folder,
including Metro itself when its tool switches let it write there or run
commands, can change what later turns are told.
Project skills reach `skill_read` only while **Read Skills** is on;
invoking one yourself as a command doesn't need it.

The switches are in the **Project Instructions and Skills** group of
Settings → Personal Chat: **Project Instructions** (which file was found,
its size and whether it's cut) and a row per project skill. The group also
says why the folder can't be read right now and lists skipped entries.

**Skill commands in Chat.** Type `/<name>` or `/skill <name>` at the start
of a message to run an enabled skill; see [Skill
commands](messages.md#skill-commands).

**Why a tool can be missing.** Metro checks at the start of each run and
again at each call. `GET /v1/chat/runner/tools` gives the reason:

- no runner, a stale folder, a runner that must be updated
  (`folders_v1`), or one that hasn't connected yet;
- the runner's shell mode is **Off** (takes commands and background
  tasks away);
- the runner doesn't support background tasks;
- an organization runner without the Docker sandbox (the [organization-runner rule](runner.md#chat-on-an-organization-runner)). Without
  Docker, its operator can allow commands and background tasks with
  `chat_unsandboxed_shell`, but not MCP.

**Approvals.** Chat uses the runner's default mode; there's no separate mode
for your Chat. You're the only one who can approve. An approval expires
after 10 minutes, and stopping the turn or changing the runner or folder
cancels it. **Allow All** on the built-in runner works only while it has
exactly one attachment, and your Chat counts as one.

**Network in the Docker sandbox.** Foreground commands have no network.
**Background tasks do:** they use the Docker daemon's default network and
can send anything in the folder to any place they can reach, including the
runner's machine and its local network. Without the sandbox, both run as the
runner's user, with that user's files and network.

## Organization admins

A server has one organization. `METRO_ORG_ADMINS` lists its admins by
**stable user id**: the dev username, or the OIDC `sub`, never a display
name. Duplicates are ignored. Org admins create and manage organization
runners ([runners.md](runners.md)). Admin rights alone give no access to
anyone's Spaces, Chats, DMs, Pages or connections. With local accounts,
admins also manage the accounts, and an admin who reissues an account's
token can sign in as that person. `GET /v1/me` returns `is_org_admin`.

## Agent prompts (org admins)

Since 0.7.0, an org admin can replace Metro's behaviour
text for each kind of run in the **Agent Prompts** card at `/admin`: Space
rooms and threads, personal Chat, and Page conversations. **Show Default**
shows Metro's own text and **Start From the Default** copies it into the field
to edit. **Reset to Default** removes the saved custom text and asks
first. Since Metro 0.7.5, it's shown only while the saved prompt
differs from Metro's default. Each
prompt is at most 16,384 characters, and runs that start after a save use
it. Metro's safety rules (who spoke, untrusted data, credentials) always
come first and can't be edited, and each Space agent's instructions still
follow the prompt.

The panel uses `GET` and `PATCH /v1/admin/settings`: `prompts` holds the
custom texts (`room`, `chat`, `page`; empty means the default),
`prompt_defaults` Metro's texts. `PATCH {"prompts": {"room": "..."}}`
sets one; `null` or empty text resets it.

Since 0.7.1, Metro's default Chat and Page texts
are fuller. Chat's (under 900 characters) says to lead with the answer, use
Markdown when it helps, answer directly unless an offered tool is needed,
ask one short question when a request is ambiguous, and say when it's
unsure. A custom text still replaces it whole.

![/admin in the dark theme: the Agent prompts card with Space rooms and threads, Personal Chat and Page conversations, each using Metro's default, and the room default shown](screenshots/admin-prompts.png)

## Appearance

**Settings → Appearance → Color Scheme** offers **Dark** (the default),
**Light** and **System**, which follows the operating system. A change applies
at once, without a restart, and is remembered on that device
([screenshot](screenshots/settings-appearance.png)). The setting
isn't secret and never leaves the device.

**Themes** (since Metro 0.7.5; see [themes.md](themes.md)):
**Settings → Appearance → Theme** lists Metro's built-in theme and JSON themes
saved on this computer (or in this browser on the web app). **Import JSON…**
takes pasted text or a file, **Save Example Theme** writes the full built-in
theme for you to edit, and each saved theme can be used, edited with a live
preview, duplicated or deleted. Themes aren't saved to your account, and
Dark, Light and System still apply inside the theme you use.

**Agent activity starts collapsed.**

- Each agent turn shows in the transcript as **one** collapsed group, not as
  a row per tool.
  - While the turn runs, the group reads *Metro is thinking…*, with a step
    count ([screenshot](screenshots/agent-thinking.png)). Once the turn ends,
    it reads *Metro’s activity*.
  - One click opens every step in order: each tool call with its arguments
    and result, for example *Tool · List workspace · complete*, and any
    thinking or progress summary that the model provider shared
    ([screenshot](screenshots/agent-activity-expanded.png)).
  - A failed, cancelled or interrupted turn, or a failed tool, keeps a badge
    that you can see while the group is collapsed.
  - Groups are built only from the public activity metadata on events.
    Metro shows no chain of
    thought of its own. A step counts as thinking only when the server or
    provider labels it that way.
  - A routed turn's group can show its route, for example *Routed:
    Incident review*, and which use case's model answered. It never shows
    connection ids, prompts or credentials
    ([screenshot](screenshots/route-attribution.png)).
  - Since 0.4.0, the group is named
    after the Space agent working the turn, can show how that agent was
    chosen (for example *Picked by classifier: Coder*; since 0.6.1,
    that label and *detected by Decisions* are no longer
    shown), and shows the
    provider's reasoning summaries (`reasoning_summary` events) as
    plain text. Collapsed, the group is one summary line (for example
    *thought 12s · 2 tools*); while live it names the current step and
    offers **Stop** when the run can still be stopped. Opened, it's a
    timeline: the route, each tool call with its short arguments and its
    output in a bounded, copyable code view, the reasoning summaries, and
    any failure as one sentence with the technical text under **Details**.
- Demo never calls a model. Its call and listing show as one collapsed
  *Runner Activity* group.
- People's messages, the agent's replies, errors and reactions always stay
  visible, including messages posted while a turn is running.

**Changing the look.** The design lives in one semantic layer, not in each
screen:

- `apps/desktop/theme/theme.json` holds the tokens: a `dark` and a `light`
  palette (`background`, `foreground`, `primary`, `muted`, `border`,
  `sidebar-*` and so on, plus the status tones `tone-agent`, `tone-runner`,
  `tone-success`, `tone-warning`, `tone-danger`, `tone-system` and
  `tone-neutral`), and the shared spacing, type sizes, radii and widths.
  Edit a token once, and every screen follows, in both schemes.
- `apps/desktop/src/ui/` holds the primitives that screens compose. Feature
  components pass only semantic props, such as `tone="agent"` or
  `variant="primary"`, never colors. Replacing `src/ui/` behind the same props
  re-skins the whole app.

So a redesign is mostly token edits in one file, plus changes to the
primitives if the shapes change. Screens don't need to be touched one by one.

Contributors: see [apps/desktop/README.md](../apps/desktop/README.md) for
building the app.
