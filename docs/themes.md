# Themes

*In the source, not released.* JSON themes are in the Metro 0.7.5 source
(not in [Metro 0.7.3](released-0.7.3.md) or the unreleased 0.7.4); nothing here
describes a published release yet.

A theme is a small JSON file that changes the colors, sizes and fonts Metro
shows. You can have as many as you like, switch between them in
**Settings → Appearance → Theme**, and go back to Metro's built-in theme at
any time. **Dark**, **Light** and **System** (**Color Scheme**, just above)
still work inside the theme you pick: each theme has a light and a dark half.

Themes are saved on this computer, or in this browser on the web app. They
aren't saved to your Metro account, never go to a server, and aren't
shared with other people. The built-in theme is the one in
`apps/desktop/theme/theme.json`; a saved theme is laid over it.

## The format

```json
{
  "name": "Orange",
  "version": 1,
  "cssVars": {
    "light": { "primary": "orange", "ring": "orange" },
    "dark": { "primary": "#ff8800", "ring": "#ffb457" }
  }
}
```

| Key | Meaning |
| --- | --- |
| `name` | The theme's name in the list. A non-empty string. Names are unique (ignoring case), and **Metro** is the built-in theme's. |
| `version` | Always `1`. |
| `cssVars` | An object with up to three groups: `theme`, `light` and `dark`. |

- A file lists **only the keys it changes**. Every key you leave out keeps
  Metro's value, so the example above changes nothing but the primary
  and focus-ring colors.
- Values are written as CSS writes them: a color (`#0a58ff`, `#0a58ffcc`,
  `rgb(10 88 255)`, `orange`, `color-mix(…)`), a length (`12px`, `0.75rem`
  or a plain number) or, for `font-sans`, a font family list.
- `theme` applies in both appearances. `light` applies only in the light
  appearance, and `dark` only in the dark one. A color that has to change
  in both (such as `primary`) is set in **both** `light` and `dark`. A
  value that is a color in one appearance can't be something else in the
  other.
- **Only the keys Metro's theme defines are accepted, each in its own
  group.** Any other key is refused with its full name, for example
  `Unknown key "cssVars.light.primry"`. A key that belongs to `light` and
  `dark` isn't accepted under `theme`, and the other way round. Keys are
  Metro's own, so a later version that renames or removes one will refuse a
  theme that still uses it, naming the key.
- Metro checks the values it can: colors in `light` and `dark` are checked by
  Native Shell (NSH), which reads the whole theme and names the value it
  can't read; colors and lengths in `theme` are checked by Metro. A value
  that is the wrong kind (`"radius": "banana"`, `"primary": "not-a-color"`)
  is refused with its key named, and the theme that was showing stays.
  A color or length that is valid but ugly is, of course, accepted.

## Keys

**Save Example Theme** writes every key with its built-in value, so you can
copy a few of them or edit them all. These are the keys, by group (the
meanings are as the name says; a `-foreground` key is the text or icon
color on its partner):

**`theme`** (both appearances)

- `radius`, `radius-sm`, `radius-md`, `radius-lg`, `radius-xl`: corner radii.
- `space-1` to `space-16`: the spacing scale
  (`space-1`, `-2`, `-3`, `-4`, `-6`, `-8`, `-12`, `-16`).
- `app-max-width`, `sidebar-width`, `header-height`, `content-width`,
  `list-width`, `control-height`, `control-height-sm`: layout sizes.
- `text-xs` to `text-4xl` and `text-display`, and the matching
  `leading-xs` to `leading-4xl` and `leading-display`: type sizes and line
  heights.
- `brand-blue`, `brand-navy`, `brand-slate`, `brand-white`,
  `brand-charcoal`, `brand-success`, `brand-warning`, `brand-error`,
  `brand-ai`, `brand-info`: brand colors.
- `agent-avatar-ink-light`, `agent-avatar-ink-dark`, `scrim`: avatar ink
  and the dimming behind dialogs.
- `font-sans`: the font family list. Use a family installed on the
  computer (or one Metro already carries, such as Inter).

**`light`** and **`dark`** (the same 78 keys in each)

- Surfaces and text: `background`, `foreground`, `card`, `card-foreground`,
  `popover`, `popover-foreground`, `muted`, `muted-foreground`, `border`,
  `input`, `ring`, `control-edge`, `link`.
- Buttons and accents: `primary`, `primary-foreground`, `primary-hover`,
  `secondary`, `secondary-foreground`, `secondary-hover`, `segment-selected`,
  `accent`, `accent-foreground`, `destructive`, `destructive-foreground`,
  `destructive-hover`.
- Sidebar: `sidebar`, `sidebar-foreground`, `sidebar-accent`,
  `sidebar-accent-foreground`, `sidebar-border`, `sidebar-hover`,
  `sidebar-gradient-end`, `sidebar-indicator`, `sidebar-card`,
  `sidebar-guide`.
- Status tones, each with its `-foreground`: `tone-neutral`, `tone-agent`,
  `tone-runner`, `tone-system`, `tone-success`, `tone-warning`,
  `tone-danger`.
- Mentions, each with its `-foreground`: `mention-self`, `mention-person`,
  `mention-agent`.
- File types, each with its `-foreground`: `ext-text`, `ext-markdown`,
  `ext-pdf`, `ext-word`, `ext-image`, `ext-audio`, `ext-video`, `ext-webm`.
- Space tiles: `space-tile-1` to `space-tile-6` and `space-tile-foreground`.

Code in messages and Pages is colored by Native Shell's built-in syntax
palette, which follows Dark and Light. It isn't a theme key, so a theme
doesn't change it.

## Make your own

1. **Settings → Appearance → Theme → Save Example Theme.** The desktop app
   writes `metro-example-theme.json` to your Downloads folder (a second
   save becomes `metro-example-theme (1).json`, and so on; nothing is
   overwritten). The web app can't write files, so there the button is
   **Copy Example Theme** and puts the same JSON on your clipboard.
2. Open the file in an editor, keep the keys you want to change (or all of
   them) and change their values. For an orange app, set `primary` to
   `orange` in both `light` and `dark`.
3. **Import JSON…**: paste the text into the box, or press **Choose File…**
   and pick the file (the desktop app and the web app both offer the picker).
   The **Name** starts as the file's `name` and you can change it; **Orange**
   is a good one.
4. Press **Import**, then **Use** on the new row. The app changes at once and
   the choice is remembered. It's applied at startup the way Dark and Light are,
   as soon as the app's storage answers (the first frame can still be
   Metro's built-in theme).

If the JSON is invalid, has a key Metro doesn't define, or has a value that
can't be read, the dialog says which key and what's wrong, **Import** stays
off, and nothing is saved. If you press **Use** on a saved theme that can't be
shown, the error says so and the current theme stays. If the theme you
last chose can't be applied at startup (for example because a later Metro
renamed a key), Metro shows its built-in theme and says why in
Appearance.

## Edit, duplicate and delete

- **Edit** opens the theme's JSON in an editor (JSON highlighting and line
  numbers). What you type shows in the app as soon as it parses; while
  it doesn't, the last good preview stays and the error names the key.
  **Apply** saves the changes and uses the theme. **Revert** drops
  what you changed and shows the theme you were using; **Close**
  (or leaving Appearance) does the same if you didn't apply.
  Renaming is a change to `name`.
- **Duplicate** saves a copy under a free name (**Orange copy**,
  **Orange copy 2**). Duplicating **Metro** gives a theme with every key,
  which you can then edit in place.
- **Delete** asks first. Deleting the theme in use returns to **Metro**.
- **Metro** can't be edited or deleted.

There is no limit on how many themes you save, other than the browser or
application storage the platform gives the app (NSH documents about 5 MB).
When it's full, saving says so and the theme isn't saved.

## Privacy

A theme holds only colors, sizes and a font name. It is stored in the app's
local storage next to your other preferences, and it isn't sent to the
server, a runner, a model or other people. Anyone who can use this computer
profile or browser profile can read it.
