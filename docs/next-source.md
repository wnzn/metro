# In the source, not released

[Metro 0.7.2](released-0.7.2.md) is the current release.

## Agent browser

When asked, an enabled agent can browse public HTTPS in the requester's
foreground desktop Web tab without a saved site. **Ask every time** is
the default and asks once per exact origin per run. **Allow always** is a
new explicit option that skips those prompts for public HTTPS only.
Configured private development origins still need per-run approval.
See [The agent browser](web-search.md#the-agent-browser).
