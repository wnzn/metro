# In the source, not released

[Metro 0.7.5](released-0.7.5.md) is the current published release.
The changes below are in the source after that release and are not part of it.

## People and agents read by name

Wherever a person reads who someone is, the app shows their display name and
keeps the stable id for identity only. When a name isn't available (for
example, the server doesn't show that person's profile to you) it says
"someone" or "an agent", never the stable id:

- A model shared with you says "Shared by *name*, who can see these
  requests", in Settings, the model pickers and the composer's model list.
  The same goes for a Documents & media model, and for "Uploaded by *name*"
  on a library file.
- Search and the quick results under the search box show a message's author
  by display name. `POST /v1/search` and `POST /v1/search/quick` hits carry an
  optional `actor_id` (a person's stable id; omitted for agents and the
  server) so the app can look the name up.
- A thread's result mirrored into its parent room reads as that agent's
  reply, with the agent's name, instead of "agent" with a raw "thread" badge.
- Reaction chips say who reacted by name ("reacted by you, Bob Tan and
  Coder"), Runs say "Started by *name*" and the owner's Usage list names each
  member.
