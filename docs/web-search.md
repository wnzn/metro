# Web search and privacy

> **Released in Metro 0.5.0.** Use matching desktop and server releases.

**Settings → Web Search** shows whether your computer is ready, lets you
turn web search off, and lets you enable, reorder, test, or add keys to
providers. The switch and provider choices are local, not shared from the
server. The switch is on by default with a notice; **Got It** acknowledges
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
- **In Personal Chat:** **Allow Web Search in Personal Chat** (in
  **Settings → Personal Chat**) is a separate account preference on that
  server, **off by default**. It permits both search and fetch. Turning it
  on doesn't change the switch on this computer or any Space permissions.
  Clients can read or set it at `/v1/web-search/prefs` with `GET` or `PUT`
  (`{"personal_chat":true}` or `{"personal_chat":false}`).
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
A key goes only to its own provider. **Remove Key** returns a provider
that supports keyless use to that mode. An empty key field doesn't save
a change. If a provider rejects a saved key, Metro doesn't retry it
without the key. Replace or remove the key, or use **Try Again Now** to
clear the recorded pause or rejection.

Metro tries the next eligible provider on a limit, exhausted credits,
rejected key, or outage, within the request's time limit. It records
rate-limit and outage pauses per provider and mode rather than guessing
quotas. Run activity shows the attempts and which provider answered.
**Test Provider** contacts only the selected provider in its current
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
qualify on their own. *In the source, not released:* a message Metro in
Chat posted for you (marked **Via Metro**) doesn't count as a person's
message for this check, whether it's in the history or steered into the
run. The server and device reject embedded usernames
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

*Introduced in Metro 0.7.1; public browsing since 0.7.3. Local and private
sites, using open tabs and unlimited tabs are available since 0.7.5.*

When you ask an agent to open a public
HTTPS page (for example, “Open `https://www.google.com` in Metro’s Web
tab”), it can navigate, read and interact in a private tab in **your
Metro desktop app** while you watch. You don't need to save the site
first. It never runs on the server, a runner, the web app or another
person's computer. Don't use it for sign-ins, security testing,
exploitation or unattended browsing.

**Who allows it.** **Browse in Web** is on by default
for Space agents. The Space owner can turn it off in **Space Settings →
Agents**. **Allow the Browser in Personal Chat** is also on by default;
you can turn it off in **Settings → Personal Chat**. Neither
switch overrides the requester's browser policy. On upgrade, Metro adds
**Browse in Web** once to readable saved tool lists and turns on the Chat
switch once for existing accounts: older versions couldn't distinguish a
saved Off from the old default. Changes you make after upgrading stick.
The upgrade does not change your browser policy or Space overrides.
The upgrade adds **Browse in Web** to every existing agent with a readable
tool list, even an empty one; Space owners who want it off should review
their agents' tools in **Space Settings → Agents**.

**Your policy.** Choose a default and, optionally, a different policy
for each Space:

- **Off:** No browser tools in that Chat or Space.
- **Ask Every Time** (default): The agent asks once per site (exact scheme,
  host and port) per run in Web. **Allow for This Run** does not save the
  site or cover a different origin or a later run. A stored legacy
  `allow` choice still asks. **Browser Settings…** opens **Settings →
  Agent Browser** without approving the request.
- **Allow Always:** An enabled agent can open any public HTTPS site
  without asking, including sites a page links to. While **Local and
  Private Sites** is on, it also covers sites on this computer and
  network (below), and the agent can act in any tab you have open,
  including ones you are signed in to (see **Open tabs**). Pages can try
  to steer the agent, and what it types or opens can send parts of your
  conversation to those sites, for example in a form or a URL. Choose
  **Ask Every Time** if you want to review each site and each tab. A
  scheduled prompt can also browse public sites without asking while
  your desktop app is in the foreground. Switching back to **Ask Every
  Time** does not turn earlier automatic grants into approvals. If Metro
  can't read your browser policy, it pauses automatic actions and asks
  before opening instead. It doesn't close tabs on a failed read. An
  action already sent to a page can't be undone.

**Local and Private Sites** (on by default since Metro 0.7.5). With it
on, agents can open `localhost`, loopback and private-range addresses
(`192.168.x.x`, `10.x.x.x`, `172.16–31.x.x`), link-local addresses, names
ending in `.local`, `.lan`, `.internal` or `.home.arpa`, and Tailscale
(`*.ts.net`) hosts, over HTTP or HTTPS, with no saved site and no
environment setting. They follow your policy exactly like public sites:
**Ask Every Time** asks once per site and run, and **Allow Always** opens
them without asking. Turn it on or off for yourself in **Settings → Agent
Browser**, with an override for any Space (only you can change your own).
That reaches routers, admin pages and dev servers on
this computer's network, so turn it off if you don't want agents there.
With it off, an agent's request for such an address is refused and the
reason names **Local and Private Sites**, unless you saved that exact site
(below), which then asks every time as in 0.7.4. Metro recognizes local
hosts from the address or name alone, not DNS (see **Where it can go**).
The upgrade turns it on once for everyone; later choices stick. A
desktop without this change keeps the 0.7.4 rule (a saved site, asked every
time) whatever the setting says.

**Saved sites.** The list stays on this computer. Public sites, and local
sites while **Local and Private Sites** is on, do not need to be on it.
With the setting off, you can still save a site's exact origin (such as
`http://localhost:3000`) or configure it in `METRO_BROWSER_DEV_ORIGINS`,
and the agent can then ask to open it in Web for the run. If you omit
the scheme, Metro chooses HTTP for a recognized private host or HTTPS
otherwise. A path, query or fragment is refused. The optional device
list has a storage size limit, not a fixed number of sites. The legacy
environment list is read-only in Settings and retains its 32-entry,
all-or-nothing validation. Saving a site never approves a run. Removing
a site prevents new approval requests for it on this desktop while the
setting is off; it doesn't revoke approval already granted to a running
run.

**Open tabs** (since Metro 0.7.5). An agent can see which tabs you
have open and use one of them, for example “click the Sign up button on my
open tab”. `browser_tabs` lists each tab's number, who opened it (you, this
run, or another agent's run), whether you're looking at it, its site and,
depending on your policy, its title. It never returns page text. What it
shares:

- **Ask Every Time:** the number, owner, site and whether it's selected.
  A title is shared only for a tab you approved for this run (and for tabs
  of agent runs). The approval card shows you the title.
- **Allow Always:** titles too.
- **Off:** the tools are refused.
- **Local and Private Sites off** (or your settings can't be read): the
  address of a tab you opened at a local or private site is withheld.

The list goes to the model answering the run, so whoever owns a shared
model connection can see it. The conversation's activity records only
how many tabs were listed, and the approval record keeps the kind and the
site, never the tab's title.

`browser_use_tab` takes one tab for the run, and the agent's other browser
actions then work in that tab. Taking a tab follows your policy: **Off**
refuses it, **Ask Every Time** shows one card per tab and run with the
tab's title and site (**Allow for This Run** doesn't remember the tab for
later runs), and **Allow Always** takes it without asking, including a
tab you are signed in to. Approving a tab covers that tab at that site
only: it doesn't let the agent open other pages there, and approving a
site doesn't let the agent take your tab. The tab shows the agent's mark
while it's lent. **Take Over** pauses the agent and **Resume** lets it
carry on; **Release** hands the tab back at once. It also goes back when
the run ends or if you withdraw **Allow Always**. The tab stays open in
every case, and nothing about the lending is stored. The agent still can't
type into password fields, read screenshots or run its own scripts; if
the tab leaves the site you approved, the agent stops there. Metro doesn't
hook a lent page, so `browser_console` isn't available for it. When an
agent opens a page while it has a lent tab, Metro never navigates your tab:
it returns the tab to you and opens a new one.

**Desktop support.** **Ready** doesn't require a saved site. The app
checks that the WebView can answer its message bridge; where it can't,
Settings shows **Off** and explains why. The bridge runs only Metro's
fixed scripts; answers are bounded and untrusted. A click or type that
may already have happened is not retried automatically.

**Earlier versions:** Metro 0.7.2 requires at least one configured
site and asks per run. Its message bridge was tested on GTK/WebKitGTK
under Xvfb, not on a physical Linux session; macOS and Windows remain
unverified. Metro 0.7.1 requires `METRO_BROWSER_DEV_ORIGINS` and can't
automate the stock NSH 0.6.1 Linux WebView; your own tabs still work.
See [the 0.7.2 notes](released-0.7.2.md). Older servers don't offer the
new **Allow always** policy; the newer desktop uses their approval
protocols.
With the default set to **Allow always**, a 0.7.2 desktop can't load
browser settings and still asks before each site. Use an up-to-date
desktop or the web app to change the setting.

- **Where it can go.** Public browsing requires HTTPS; local and private
  sites (above) can use HTTP or HTTPS. A bare public address
  such as `google.com` gets HTTPS, both in the address field and when an
  agent opens it. Local addresses eligible for plain HTTP default to HTTP.
  Metro classifies
  private hosts from their literal IP or recognizable name, not DNS.
  Other schemes and URLs with user info are refused. Top-level
  navigations outside authorized origins are stopped when the WebView
  reports them, but the first request may already have gone out. Scripts,
  embedded content and other subrequests aren't confined to authorized
  origins. The WebView isn't a network sandbox. Don't ask an agent to
  open private links even if their names look public. To visit a new
  origin, the agent must open it explicitly under your policy. Site
  approvals and automatic grants expire when the run ends.
- **Watching and taking over.** The agent's tab is marked and says which
  agent uses it (a tab you lent says so). Under **Allow Always**, the agent's first page opens
  the inspector's Web tab. Agent actions require the tab in the foreground.
  **Take Over** pauses the agent: its next actions wait up
  to 20 seconds for **Release**, then fail. Tabs use the platform's
  private WebView sessions, not your regular browser profile. Metro
  doesn't offer to save downloads, but the WebView can still fetch and
  stage a file in Metro's data folder. Metro attempts to remove it when
  the transfer completes, fails or is cancelled, and sweeps leftovers
  at startup. Closing a tab doesn't guarantee that a staged file is gone.
  Native download staging and cleanup haven't been verified.
  Your manual tabs keep their pages across inspector and conversation
  changes. Unstyled pages use a light canvas, even when Metro is dark.
  Metro does not change a page's own theme. There is no limit on tabs;
  the tab strip scrolls, and tabs stay open until you close them,
  including a finished run's. An agent that opens several sites in one run
  gets a tab for each site (opening a site it already has goes back to
  that tab). Metro never replaces a tab to make room. Signing out
  closes all tabs.
- **Supervision limit.** In a Linux GTK/Xvfb fixture of 0.7.1, hiding and
  showing a WebView could leave the displayed page on the old frame even
  after the URL, title and document changed. Hidden tabs now
  stay laid out at size instead, and a live agent drove the page in the
  same kind of container (above); physical Linux sessions weren't tested.
  If the displayed page stops matching navigation, stop the run.
  Don't keep browsing or rely on
  that frame to supervise the agent.
- **What others see.** People who can read the conversation see the
  addresses the agent opens, the elements it uses (`e12`) and how many
  characters it typed, never the text. Click and type results don't
  include the destination page's address or title. Approvals and their
  outcome appear in the run's activity.
- **What the model sees.** Page text, headings, links, form fields (never
  recognized credential field values) and buttons, and the current
  document's console messages, as untrusted data. Nothing becomes
  conversation history.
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
