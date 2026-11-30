# Metro 0.7.1 (in the source, not released)

- **Archive** (desktop and web app): archive Space threads, your Chat
  threads, Spaces and Pages for yourself only. Thread rows show
  **Archive** (and, for Chat threads, **Delete**) on hover or focus;
  Spaces and Pages use their existing menus. The **Archive** page next to
  **Scheduled tasks** lists what you archived, with **Open** and
  **Unarchive**. A new message or reply in an archived thread brings it
  back; leaving a Space or deleting the item drops the entry. API:
  `GET /v1/archive`, `PUT|DELETE /v1/archive/{kind}/{id}`, and an
  `archived` flag in lists. A 0.7.0 database gains the table on first
  start. See [Archive](spaces.md#archive).
- **Unread counts and notifications.** The navigation shows unread counts
  on Spaces, rooms, threads, Chat threads and DMs, accented when someone
  named or replied to you. Mute a Space, room, thread or conversation from
  its ⋯ menu. **Settings → Notifications** turns on or off Metro's own
  sound, system notifications (browser notifications in the web app,
  allowed only from that page), mentions-only for Spaces, and each kind.
  Your own messages, muted conversations and anything you can't read never
  notify. See [Unread and notifications](messages.md#unread-and-notifications).
- `windows-tests` uses debug builds for pull requests and other non-release
  CI runs; official releases still run the same tests in release mode
  without a cache.
