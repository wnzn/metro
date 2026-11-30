# New in Metro 0.7.3 — draft, not released

This change is in the source, not released. [Metro 0.7.2](released-0.7.2.md)
is still the current release.

## Agent browsing without saved sites

Ask an enabled agent to open a public HTTPS page and it can navigate,
read and interact in a tab in your foreground Metro desktop app while
you watch. You no longer need to save the site first. **Browse in Web**
still needs to be enabled for the Space agent, or the separate browser
opt-in needs to be on in Personal Chat.

Choose a default policy in **Settings → Web search → Agent browser**,
with optional per-Space overrides:

- **Off** makes browser tools unavailable.
- **Ask every time** (the default) asks once per exact origin (scheme,
  host and port) per run. Approval does not save the site or carry over
  to another run.
- **Allow always** skips those prompts for public HTTPS only. You must
  choose it explicitly; an existing setting cannot silently enable it.

Private development sites still need an exact configured origin and
approval per run, even under **Allow always**. The saved list on this
computer no longer has a fixed site count; its storage size limit and
the separate per-run origin limit still apply. The legacy environment
list keeps its 32-entry limit. The WebView is not a network sandbox;
don't use it for sign-ins, security testing or unattended browsing.
See [The agent browser](web-search.md#the-agent-browser).

The [local Linux GTK/WebKitGTK fixture](acceptance.md#source-only-public-https-agent-browser-2026-12-01-local)
opened and interacted with a controlled HTTPS page without saved sites,
both after approval and under **Allow always**. The fixture used a
loopback target in an isolated container, not a live public site or a
physical Linux session. macOS and Windows were not tested for this change.
