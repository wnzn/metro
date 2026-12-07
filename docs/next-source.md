# In the source, not released

[Metro 0.7.5](released-0.7.5.md) is the current published release.
The changes below are in the source after that release and are not part of it.

## People and agents read by name

Wherever a person reads who someone is, the app shows their display name and
keeps the stable id for identity.

- Disclosures that say who can see your requests or files never get vaguer:
  "Shared by Bob Tan (bob), who can see these requests" in Settings, the
  model pickers and the composer's model list, and the same for a
  Documents & media model. With no display name available to you, they show
  the stable id alone (for example "Shared by bob").
- "Uploaded by *name*" on a library file, reaction chips ("reacted by you,
  Bob Tan and Coder"), "Started by *name*" in Runs and the owner's Usage
  list use the display name, and say "someone", "Someone" or "an agent" when
  none is available. In personal Chat the agent reads as Metro.
- Search and the quick results under the search box show a message's author
  by display name (the name stored with the event when no profile is
  shown to you). `POST /v1/search` and `POST /v1/search/quick` hits carry an
  optional `actor_id` (a person's stable id; omitted for agents and the
  server) so the app can look the name up.
- A thread's result mirrored into its parent room reads as that agent's
  reply, with the agent's name, instead of "agent" with a raw "thread" badge.
