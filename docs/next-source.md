# Metro 0.7.1 (in the source, not released)

- `windows-tests` uses debug builds for pull requests and other non-release
  CI runs; official releases still run the same tests in release mode
  without a cache.
- **Decisions:** the typed decision model is called **Decisions**
  everywhere people see it (the app, `/admin`, server messages and the
  docs). The API path `/v1/systemone`, the `system_one` capability and
  provider ids are unchanged.
- **Tag items with #** in Space rooms and threads and in your Chat: files,
  Pages, rooms and threads, and in Chat also Spaces. Tags are checked on
  send, show as chips that open the item with access checked again, and
  tagged images preview inline. Agents can tag items too; Metro checks
  their links before storing the reply
  ([messages.md](messages.md#tag-items-with-)).
- **Fuller default Chat and Page prompts:** concise guidance on answering,
  when to use tools, asking a short question when a request is ambiguous
  and saying when unsure ([settings.md](settings.md#agent-prompts-org-admins)).
