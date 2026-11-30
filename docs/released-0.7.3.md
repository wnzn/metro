# New in Metro 0.7.3

[Download Metro 0.7.3](https://github.com/wnzn/metro/releases/tag/v0.7.3)
or see [Install](install.md) and [Deploy](deploy.md). This release builds
on [Metro 0.7.2](released-0.7.2.md). For what CI and local checks
demonstrated, see the [release record](acceptance.md#published-metro-073-2026-11-30-github-release-v073).

## Agent browsing without saved sites

Ask an enabled agent to open a public HTTPS page and it can navigate,
read and interact in a tab in your foreground Metro desktop app while
you watch. You no longer need to save the site first. **Browse in Web**
is on by default for Space agents, and the browser is on by default in
Personal Chat. On upgrade, Metro adds the tool once to readable saved
agent lists and turns the Chat switch on once for existing accounts:
older versions couldn't distinguish a saved Off from the old default.
This includes empty tool lists. Space owners who want it off should review
their agents' tools in **Space settings → Agents**. Later choices stick.
Your browser policy and Space overrides don't change.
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

In [local Linux GTK/WebKitGTK tests](acceptance.md#source-only-google-with-fresh-browser-defaults-local),
a scripted agent opened and read live Google in both a Space and
Personal Chat after approval, with no saved sites. A
[separate test](acceptance.md#source-only-google-in-the-native-web-tab-local)
also confirmed that **Allow always** opened Google without a prompt.
These were source builds in an Xvfb container, not tests of the published
packages or a physical desktop. Agent browsing on macOS and Windows
remains untested.
