# In the source, not released

[Metro 0.7.2](released-0.7.2.md) is the current release.

## Agent browser

An enabled agent can browse public HTTPS in the foreground desktop app
without a saved site. **Ask every time** is the default and asks once per
exact site per run. **Allow always** lets the agent open any public HTTPS
site without asking, including sites a page links to. What the agent types
or opens can send conversation content to those sites. Its first page
opens the inspector's Web tab. Even scheduled prompts can browse without
asking in this mode while the app is in the foreground. Private sites
still ask. There is no fixed per-run site count, and grants end with the
run. If policy can't be verified, automatic browsing pauses without closing
tabs; recognized credential fields can't be clicked or typed into.
See [The agent browser](web-search.md#the-agent-browser).
