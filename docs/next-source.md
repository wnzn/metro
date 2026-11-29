# Metro 0.6.6 (in the source, not released)

- **Web app.** The server image serves the desktop app's web build at `/`
  (the admin panel stays at `/admin`), from the same origin, under a strict
  Content-Security-Policy. Sign in with the same access token as the
  desktop app. It's kept in that browser tab until you sign out or close
  the tab, or in that browser until you sign out if you turn on "Remember
  on this browser". A page on plain HTTP to a host that isn't loopback or
  Tailscale says "Not secure". Features that need your computer (device
  connections, web search devices, the built-in runner, local tools, Use
  locally, updates, saving to Downloads) are hidden there or say
  "Available in the desktop app". Servers built without `METRO_WEB_DIR`
  keep redirecting `/` to `/admin`.
