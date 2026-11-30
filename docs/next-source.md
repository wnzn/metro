# Metro 0.7.1 (in the source, not released)

- **Agents can search.** Space agents get `space_search`, on by default:
  it searches that Space's files and messages as the person who asked,
  with that person's own search indexes, and returns excerpts with
  locators. Existing agents gain it once at startup; owners can turn it
  off in Space settings → Agents → Tools. Metro in Chat's
  `spaces_search` also finds files in your personal library and the
  Spaces it may use. See
  [Documents & media](library.md#agents-search-as-the-person-who-asked).

- `windows-tests` uses debug builds for pull requests and other non-release
  CI runs; official releases still run the same tests in release mode
  without a cache.
