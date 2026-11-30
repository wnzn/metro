# New in Metro 0.7.3 — draft, not released

This change is in the source, not released. [Metro 0.7.2](released-0.7.2.md)
is still the current release.

## Agent browsing without saved sites

Ask an enabled agent to open a public HTTPS page and it can navigate,
read and interact in a tab in your foreground Metro desktop app while
you watch. You no longer need to save the site first. **Browse in Web**
is on by default for Space agents, and the browser is on by default in
Personal Chat. On upgrade, Metro adds the tool once to readable saved
agent lists and turns the Chat switch on once for existing accounts:
older versions couldn't distinguish a saved Off from the old default.
Later choices stick. Your browser policy and Space overrides don't change.
The upgrade adds **Browse in Web** to every existing agent with a readable
tool list, even an empty one; Space owners who want it off should review
their agents' tools in **Space settings → Agents**.
The address field and agent both accept bare hosts like `google.com`.

Choose a default policy in **Settings → Web search → Agent browser**,
with optional per-Space overrides:

- **Off** makes browser tools unavailable.
- **Ask every time** (the default) asks once per exact origin (scheme,
  host and port) per run. Approval does not save the site or carry over
  to another run. **Browser settings…** on the approval opens the policy
  without answering the request.
- **Allow always** lets an enabled agent open any public HTTPS site without
  asking, including sites a page links to. What it types or opens can send
  conversation content to those sites. You must choose this mode explicitly.
  The agent's first page opens the inspector's Web tab. A scheduled prompt
  can also browse without asking while the desktop app is in the foreground.

Private development sites still need an exact configured origin and
approval per run, even under **Allow always**. The saved list on this
computer and each run have no fixed site count; the saved list's storage
size limit still applies, and per-run grants expire at the end of the run.
The legacy environment list keeps its 32-entry limit. If Metro can't
verify browser policy, it asks before opening without closing existing
tabs. A 0.7.2 desktop can't load settings with an **Allow always** default
and still asks per site. Click and type are refused on recognized
credential fields. The WebView is not a network sandbox;
don't use it for sign-ins, security testing or unattended browsing.
See [The agent browser](web-search.md#the-agent-browser).

The [local Linux GTK/WebKitGTK fixture](acceptance.md#source-only-public-https-agent-browser-2026-12-01-local)
opened and interacted with a controlled HTTPS page without saved sites,
both after approval and under **Allow always**. The fixture used a
loopback target in an isolated container, not a live public site or a
physical Linux session. macOS and Windows were not tested for this change.
