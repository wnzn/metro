# Web search and privacy

> **Released in Metro 0.5.0.** Use matching desktop and server releases.

**Settings → Web search** shows whether your computer is ready, lets you
turn web search off, and lets you enable, reorder, test, or add keys to
providers. The switch and provider choices are local, not shared from the
server. The switch is on by default with a notice; **Got it** acknowledges
that notice, not a requirement to authorize each search.

For each permitted search or fetch, the Metro server picks the run
starter's most recently seen online web device on that server. That's
not necessarily the computer where you clicked Send or opened Settings.
The selected device uses its local provider order, switches, and keys
for your account. The model connection doesn't determine which web
device is chosen.

- **In a Space:** The Space owner enables `web_search` and `web_fetch`
  separately for each agent in its tool allowlist. Both are off by default
  there in Metro 0.6.5. *Since 0.7.0,* both are on by
  default for new agents, and a one-time upgrade turns them on for every
  existing agent; the owner can still turn them off. While they're off,
  the agent is told so and where the owner can turn them on.
- **In Personal Chat:** **Allow web search in personal Chat** is a
  separate account preference on that server, **off by default**. It
  permits both search and fetch. Turning it on doesn't change the switch
  on this computer or any Space permissions. Clients can read or set it
  at `/v1/web-search/prefs` with `GET` or `PUT` (`{"personal_chat":true}`
  or `{"personal_chat":false}`).
- **Scheduled prompts and Pages:** A scheduled prompt uses its creator's
  web devices and the permissions of its destination: Personal Chat's
  opt-in or the Space's current default agent's allowlist. A Space Page
  button that asks a named agent starts a room run as the clicker, with
  that agent's permissions and the clicker's web devices. A button that
  runs a saved schedule follows the schedule's rules. A personal Page's
  agent run has no web tools, even if the owner opted in for Personal
  Chat. See [Daily briefs](pages.md#daily-briefs) for which replies a page
  can display.

If no device is paired, the agent is told web tools aren't available.
*Since 0.7.0,* if devices are paired but none is online
when the run starts, the run gets no web tools and the agent is told the
computer is offline. The server learns that a device is online only when
it connects, so right after the server restarts, every device counts as
offline until it connects again. A scheduled prompt
due at that moment runs without web tools. If there is a paired device but none is online when
a tool is called, the tool fails visibly in activity. Metro never sends the job to a
different account, a runner, or a server-side web provider. A run,
including a scheduled prompt, can still answer without fresh web data
if its model connection is usable. This does not make an offline model
connection usable.

## Providers and keys

This is the default try order. The modes below describe what the adapters
send; they are not a guarantee of live vendor access, free quotas, or plan
limits.

| Provider | Without a key | With a saved key |
| --- | --- | --- |
| Tavily | REST, `X-Tavily-Access-Mode: keyless` | `Authorization: Bearer`, no keyless header |
| Exa | Hosted MCP, direct IPv4 without a proxy | `X-API-Key` |
| Parallel | Hosted MCP, no key | `Authorization: Bearer` |
| Firecrawl | REST, no `Authorization` header | `Authorization: Bearer` |
| TinyFish | Skipped; an account key is required for search and fetch | `X-API-Key` |

Keys belong to the signed-in account on this computer. They're stored
in a permission-restricted file on Unix and sealed for the current OS
user on Windows. They are never shown again or sent to the Metro server.
A key goes only to its own provider. **Remove key** returns a provider
that supports keyless use to that mode. An empty key field doesn't save
a change. If a provider rejects a saved key, Metro doesn't retry it
without the key. Replace or remove the key, or use **Try again now** to
clear the recorded pause or rejection.

Metro tries the next eligible provider on a limit, exhausted credits,
rejected key, or outage, within the request's time limit. It records
rate-limit and outage pauses per provider and mode rather than guessing
quotas. Run activity shows the attempts and which provider answered.
**Test provider** contacts only the selected provider in its current
mode. If it reaches the search step, it sends the fixed query
“Metro web search test” and can consume credits.

## Who receives queries and results

- **The Metro server** relays the tool request to the selected web device
  and receives a bounded result and provider outcomes back. Search
  arguments can include the query, keywords, and a result limit; fetch
  arguments include page URLs and may include a focus. Web provider keys
  are never uploaded to Metro.
- **Each contacted provider** sees the applicable network and
  authentication information for requests it receives, including the
  connecting IP address and its own saved key if used. It may also
  receive search terms or fetch URLs and any extra fields its adapter
  sends. This applies to providers tried before the one that answers,
  even if they don't return usable results. A provider may reject
  session setup before Metro sends the query or URLs. Skipped providers
  aren't contacted. Using a key can identify or charge your account.
- **The answering model** can receive bounded snippets, fetched page
  text, or text-only results relayed as tool output for the current
  run only. Metro doesn't store that content as tool history or
  replay it in later runs. The model's saved reply can still quote or
  summarize it. Metro doesn't control what web or model providers log
  or retain.

## What Metro keeps in conversation activity

Metro records accepted arguments before dispatch, so a tool call in
activity isn't proof that a provider got them:

- **Accepted searches:** the validated query, any keywords and a
  non-default result limit (the default is five).
- **Accepted fetches:** normalized, deduplicated URLs with fragments
  removed, and any nonempty focus.
- **Results:** a summary, not the snippets or page text.
  It can include the answering provider and mode (keyless or keyed),
  search result counts, titles and URLs, or fetch counts, URLs,
  truncation and per-URL failure reasons.
- **Outcomes:** where available, attempt metadata records provider,
  mode, outcome and any cooldown expiry. A rejected-key attempt may
  say whether the provider was contacted. Failed calls record a
  Metro reason and failure code, not a raw vendor error. Refused
  calls don't copy rejected argument values into activity.

The activity text is subject to the server's event length limit.
Space members who can read the room can see the activity; Personal
Chat activity is private to that account in the app.

The desktop uses [neutral Web Activity
labels](released-0.5.0.md#page-consent-and-web-activity). **Saved key** and
**no key** describe how an attempt was made, not what the provider charges
or which limits apply.

## Which URLs Metro can fetch

Metro checks URL provenance: the normalized HTTP or HTTPS URL must
come from a person's message available to the run or from a structured
search result earlier in that same run. Links in fetched page text don't
qualify on their own. The server and device reject embedded usernames
or passwords, IP literals in ranges Metro blocks (such as private or
loopback addresses), and recognized local hostnames such as `localhost`,
single-label names and names ending in `.local` or `.internal`.

These are checks on the supplied URL, not proof the destination is
public. Metro doesn't resolve the target hostname to check where it
points, and doesn't control how the web provider resolves it or which
redirects the provider follows while fetching it. The device only
contacts supported vendor endpoints and doesn't follow redirects from
those APIs. Don't give the agent private links or URLs containing
credentials, such as signed links or tokens in paths or query strings:
an accepted URL can be stored in activity and sent to a provider.

**About & updates → Privacy** also explains update checks, model
connections and server storage. The server operator has access to the
stored data; a shared model connection's owner can see requests that go
through it and may pay for them. Metro doesn't send analytics or crash
reports; desktop monitoring isn't included in update checks.

## The agent browser

*Since Metro 0.7.1.*

Agents can use a private tab in the **Metro desktop app of the person who
asked** for ordinary UI and functional testing on development sites they
explicitly authorize. It never runs on the server, a runner, the web app
or anyone else's computer. By default the desktop does not accept agent
browser jobs. In Metro 0.7.1, start it with `METRO_BROWSER_DEV_ORIGINS`
set to a JSON array of exact origins (for example `["http://localhost:3000"]`).
Only add test sites you control and supervise the run. This is not for
security testing, exploitation or offensive workflows.

**Metro 0.7.1 on Linux.** 0.7.1 runs agent actions only through the web
view's result-returning script evaluation (`evaluate`). The Linux build's
GTK/WebKitGTK web view on stock NSH 0.6.1 shows pages and takes your own
typing and clicks, but doesn't offer `evaluate`, so 0.7.1 never takes
agent browser jobs there. In a native Linux check of the 0.7.1 source (a
local build in a GTK/WebKitGTK container under Xvfb with a scripted
model, not a physical Linux session; see
[acceptance.md](acceptance.md#source-only-agent-browser-on-linux-gtk-2026-11-30-local)),
agents were not offered the browser tools, with or without a configured
origin. Your own tabs in the Web tab still work.

**In the source, not released (0.7.2):** **Settings → Web search → Agent
browser** shows **Ready** or **Off** for this desktop and lists its
sites: exact origins, https or http on a private address, at most 32.
Agent actions use one transport on every platform, a message bridge:
Metro injects its fixed scripts and the page answers once through the
web view's message channel. It never uses `evaluate`, even where the
web view offers it. The app checks the bridge with a harmless handshake
before it accepts agent work. It runs only Metro's fixed snapshot, click, type
and console scripts (no arbitrary scripts, and no new or trusted input).
Each answer is one-shot, bounded and treated as untrusted page data, and
an action that times out is not retried, because it may already have
happened. Where the handshake fails, the status is **Off** with *This
computer’s browser can’t run agent actions yet.*, whatever sites are
listed. The app still reports itself online, but gets no browser jobs,
and agents are told that your app is online but can't run the agent
browser on that computer. Ready needs a web view that can run agent
actions, at least one site, and **Ask me** as your default or in at
least one Space. In a native Linux check of the source (the same
container setup as above, not a physical Linux session; see
[acceptance.md](acceptance.md)), a scripted agent opened a listed site,
read it, typed into a field, clicked a button and read the console, and
the page itself recorded the typing and the click. macOS and Windows
remain unverified. Against a Metro 0.7.1 server, this app claims jobs the
0.7.1 way (only while it is ready), because that server doesn't accept
the new readiness fields.
Type a site such as `localhost:3000`: without a scheme, a private host
gets `http://` and any other `https://`; a path, query or fragment is
refused rather than dropped. The list stays on this device; it isn't
synced to your other devices, and the server only sees the exact origin
an agent asks to approve. On a desktop whose web view can run agent
actions, one site makes the browser ready; with none (and no environment
origins) it stays off, and agents are told your app is open but has no
sites set up. Origins from
`METRO_BROWSER_DEV_ORIGINS` (at most 32; one invalid entry and none
count) still work and are shown read-only there; change them in the
environment. When an agent asks for an origin that
isn't listed, the approval offers to allow it for that run only or
**Always allow this site**, which adds it to the list and approves it.
Both keep per-run approval: a later run asks again for the same site.
Removing a site doesn't withdraw an approval a running run already has;
emptying the list stops all browser jobs on this computer.
Everything else below is unchanged, including **Ask me** / **Off**, the
per-Space choices and the opt-ins.

- **Who allows it.** A Space owner adds **Test in the browser** to an agent's
  tools (off by default). In personal Chat, turn on **Allow the browser in
  personal Chat** in Settings → Web search → Agent browser (off by
  default).
- **Your policy.** The browser is on your computer, so only you choose,
  in Settings → Web search → Agent browser, with an optional choice per
  Space:
  - **Ask me** (default): each exact development origin asks once per
    run in the Web tab, with the desktop app in the foreground. A legacy
    Allow choice also asks.
  - **Off**: agents get no browser.
- **What it can open.** https pages, or http on a private address (a dev
  server on your computer or network). Metro decides "private" from the
  address alone and doesn't resolve names. Other schemes and addresses
  with a user name or password are refused. Top-level navigations outside
  approved origins are stopped as the web view reports them. The first
  request may already be sent, and page scripts, embedded content and
  other subrequests are not confined to approved origins. The WebView
  is not a network sandbox. After a refused navigation, reopen an
  approved address before continuing the test.
- **Watching and taking over.** The agent's tab is marked and says which
  agent uses it. Agent actions require the tab in the foreground.
  **Take over** pauses the agent: its next actions wait up
  to 20 seconds for **Release**, then fail. Tabs use the platform's
  private WebView sessions, not your regular browser profile. Metro
  doesn't offer to save downloads, but the WebView can still fetch and
  stage a file in Metro's data folder. Metro attempts to remove it when
  the transfer completes, fails or is cancelled, and sweeps leftovers
  at startup. Closing a tab doesn't guarantee that a staged file is gone.
  Native download staging and cleanup haven't been verified.
  Your manual tabs keep their pages across inspector and conversation
  changes. Unstyled pages use a light canvas, even when Metro is dark.
  Metro does not change a page's own theme. If all four slots are in use,
  close a tab before opening another. Metro never replaces a tab to make
  room. Signing out closes all tabs.
- **Supervision limit.** In a Linux GTK/Xvfb fixture of 0.7.1, hiding and
  showing a WebView could leave the displayed page on the old frame even
  after the URL, title and document changed. In the source, hidden tabs
  stay laid out at size instead, and a live agent drove the page in the
  same kind of container (above); physical Linux sessions weren't tested.
  If the displayed page
  stops matching navigation, stop the run. Don't keep testing or rely on
  that frame to supervise the agent.
- **What others see.** People who can read the conversation see the
  addresses the agent opens, the elements it uses (`e12`) and how many
  characters it typed, never the text. Click and type results don't
  include the destination page's address or title. Approvals and their
  outcome appear in the run's activity.
- **What the model sees.** Page text, headings, links, form fields (never
  password values) and buttons, and the current document's console messages, as
  untrusted data. Nothing becomes conversation history.
- **What pages see.** An ordinary private browser on your computer and
  network. Don't let an agent sign in for you: agents never type
  credentials.
- Click and type use fixed DOM actions, not native or trusted input.
  After navigation, reload or Take over, take a fresh snapshot before
  using element refs again. A requested form submission checks the same
  document and target and won't submit directly to another origin or
  frame. Page handlers can still send their own requests. Take over
  stops new actions; it can't undo work already dispatched to the page.
  Sites that require trusted input may not work. There is no arbitrary
  code execution tool or screenshot capture.
