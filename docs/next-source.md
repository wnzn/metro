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

- `windows-tests` uses debug builds for pull requests and other non-release
  CI runs; official releases still run the same tests in release mode
  without a cache.
