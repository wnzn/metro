# Metro 0.7.1 (in the source, not released)

- `windows-tests` uses debug builds for pull requests and other non-release
  CI runs; official releases still run the same tests in release mode
  without a cache.
- **Agent browser.** Agents can use a private browser tab in the Metro
  desktop app of the person who asked: `browser_open`, `browser_snapshot`
  (title, address, visible text, headings, links, form fields and buttons
  with element refs), `browser_click`, `browser_type`, `browser_console`,
  `browser_back` and `browser_forward`. It's opt-in: a Space owner adds
  **Use the browser** to an agent's tools, and personal Chat needs your own
  opt-in. You choose Off, Ask me (the default: once per run, and again for
  each loopback, LAN or other private address) or Allow, with an override
  per Space, in Settings → Web search → Agent browser. Not on the web app,
  and not when your desktop app is closed; the agent is told why. See
  [Web search and privacy](web-search.md#the-agent-browser).
- **Web tab browser.** The inspector's Web tab is now a small browser: up
  to four private tabs, an address bar, Back, Forward and Reload. The
  agent's tab shows live, says which agent uses it, and **Take over**
  pauses the agent until you release it. Plain http opens only on a
  private address (a dev server on your computer or network).
