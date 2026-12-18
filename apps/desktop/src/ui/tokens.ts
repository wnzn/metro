// The design vocabulary feature code may use: semantic names only.
//
// Values live in theme/theme.json (light and dark). The class strings below are
// the single place that maps a semantic name to theme tokens; feature
// components never name colors, sizes or classes themselves. Replace this
// file and ./primitives.tsx (or just theme.json) to restyle the whole app.

export type Space = 0 | 1 | 2 | 3 | 4 | 6 | 8 | 12 | 16;

/** Semantic tones. Event kinds, statuses and banners pick one of these. */
export type Tone = "neutral" | "agent" | "runner" | "system" | "success" | "warning" | "danger";

export const gapClass: Record<Space, string> = {
  0: "",
  1: "gap-(--space-1)",
  2: "gap-(--space-2)",
  3: "gap-(--space-3)",
  4: "gap-(--space-4)",
  6: "gap-(--space-6)",
  8: "gap-(--space-8)",
  12: "gap-(--space-12)",
  16: "gap-(--space-16)",
};

export const padClass: Record<Space, string> = {
  0: "",
  1: "p-(--space-1)",
  2: "p-(--space-2)",
  3: "p-(--space-3)",
  4: "p-(--space-4)",
  6: "p-(--space-6)",
  8: "p-(--space-8)",
  12: "p-(--space-12)",
  16: "p-(--space-16)",
};

export const padXClass: Record<Space, string> = {
  0: "",
  1: "px-(--space-1)",
  2: "px-(--space-2)",
  3: "px-(--space-3)",
  4: "px-(--space-4)",
  6: "px-(--space-6)",
  8: "px-(--space-8)",
  12: "px-(--space-12)",
  16: "px-(--space-16)",
};

export const padYClass: Record<Space, string> = {
  0: "",
  1: "py-(--space-1)",
  2: "py-(--space-2)",
  3: "py-(--space-3)",
  4: "py-(--space-4)",
  6: "py-(--space-6)",
  8: "py-(--space-8)",
  12: "py-(--space-12)",
  16: "py-(--space-16)",
};

export const toneSurfaceClass: Record<Tone, string> = {
  neutral: "bg-tone-neutral",
  agent: "bg-tone-agent",
  runner: "bg-tone-runner",
  system: "bg-tone-system",
  success: "bg-tone-success",
  warning: "bg-tone-warning",
  danger: "bg-tone-danger",
};

export const toneTextClass: Record<Tone, string> = {
  neutral: "text-tone-neutral-foreground",
  agent: "text-tone-agent-foreground",
  runner: "text-tone-runner-foreground",
  system: "text-tone-system-foreground",
  success: "text-tone-success-foreground",
  warning: "text-tone-warning-foreground",
  danger: "text-tone-danger-foreground",
};

/** A tone's accent as a solid fill (status dots, rails). */
export const toneSolidClass: Record<Tone, string> = {
  neutral: "bg-muted-foreground",
  agent: "bg-tone-agent-foreground",
  runner: "bg-tone-runner-foreground",
  system: "bg-tone-system-foreground",
  success: "bg-tone-success-foreground",
  warning: "bg-tone-warning-foreground",
  danger: "bg-tone-danger-foreground",
};

/** A tone's quiet outline (where a tone needs an edge; inline banners have none). */
export const toneBorderClass: Record<Tone, string> = {
  neutral: "border-border",
  agent: "border-tone-agent-foreground/25",
  runner: "border-tone-runner-foreground/25",
  system: "border-border",
  success: "border-tone-success-foreground/25",
  warning: "border-tone-warning-foreground/25",
  danger: "border-tone-danger-foreground/25",
};

export const cx = (...parts: (string | false | null | undefined)[]) => parts.filter(Boolean).join(" ");

// ------------------------------------------------------------ shared scales
//
// The class strings every ui module (primitives, chrome, chat, media) shares,
// so controls look and behave alike. Values come from theme/theme.json.

/** Type scale: each size with its line height (`text-*` + `leading-*`). */
export const textClass = {
  xs: "text-(length:--text-xs) leading-(--leading-xs)",
  sm: "text-(length:--text-sm) leading-(--leading-sm)",
  md: "text-(length:--text-md) leading-(--leading-md)",
  lg: "text-(length:--text-lg) leading-(--leading-lg)",
  xl: "text-(length:--text-xl) leading-(--leading-xl)",
  "2xl": "text-(length:--text-2xl) leading-(--leading-2xl)",
} as const;

/** Radii, one family: 4 the smallest marks (a checkbox, a 16-point avatar); 6 chips, badges and compact controls; 8 controls, rows and fields; 12 cards, popovers and the inspector; 16 dialogs. */
export const radiusClass = {
  xs: "rounded-(--radius-xs)",
  chip: "rounded-(--radius-sm)",
  control: "rounded-(--radius-md)",
  card: "rounded-(--radius-lg)",
  popover: "rounded-(--radius-lg)",
  dialog: "rounded-(--radius-xl)",
  pill: "rounded-full",
} as const;

/** Control heights: 32 by default, 28 compact. */
export const controlHeightClass = {
  default: "min-h-(--control-height)",
  compact: "min-h-(--control-height-sm)",
} as const;

/**
 * Motion, one set of fixed values. No bounce or overshoot; only opacity,
 * transform and colour animate, never size or position; the focus ring never
 * animates. Under reduced motion nothing moves (`motion-reduce:`).
 *
 * - `in`: 150 ms ease-out, hover in and colour changes.
 * - `out`: 120 ms, hover out and a popover closing.
 * - `press`: 90 ms, a button's press (scale .985, never a translate).
 * - `panel`: 200 ms, a popover or the inspector opening (fade + 0.98 → 1).
 * - `slide`: 240 ms in-out, a segmented or tab indicator travelling.
 */
export const motion = {
  ease: "ease-[cubic-bezier(.2,.8,.2,1)]",
  in: "duration-150",
  out: "duration-120",
  press: "duration-90",
  panel: "duration-200",
  slide: "duration-240 ease-[cubic-bezier(.65,0,.35,1)]",
} as const;

/**
 * Color changes on hover, press and selection: `motion.in`, none when the
 * user asked for reduced motion (NSH's `motion-reduce:` variant).
 */
export const transitionClass = "transition-colors duration-150 ease-[cubic-bezier(.2,.8,.2,1)] motion-reduce:transition-none";

/**
 * A button's colour change and its press: colour 150 ms and a 0.985 scale
 * while pressed (the scale isn't animated), neither under reduced motion.
 * Only colours transition, never `box-shadow`, so the focus ring never
 * animates (NSH has no transition list that adds transform without it).
 * List rows use `transitionClass` (a background step, never a scale or a lift).
 */
export const pressClass = "transition-colors duration-150 ease-[cubic-bezier(.2,.8,.2,1)] active:scale-[.985] motion-reduce:transition-none motion-reduce:active:scale-100";

/** Tabular figures for numbers that line up (counts, tokens, times). */
export const numericClass = "tabular-nums";

/**
 * A popup's entrance and exit (menus, pickers): `motion.panel`, a fade with
 * a small 0.98 → 1 scale. `transition` animates opacity and transform
 * together. With reduced motion NSH skips the starting and ending looks
 * (nsh-base popup.rs), and `motion-reduce:transition-none` also stops any
 * transition, so the popup simply appears and goes.
 */
export const popoverMotion = {
  base: "transition duration-200 ease-[cubic-bezier(.2,.8,.2,1)] motion-reduce:transition-none",
  starting: "opacity-0 scale-[0.98]",
  ending: "opacity-0 scale-[0.98]",
} as const;

/**
 * The edge of a standalone control the user must find (a text field, a
 * picker, a switch's off track): at least 3:1 against the page, cards and
 * popovers (WCAG 1.4.11). `border` stays the soft separator between rows.
 */
export const controlEdgeClass = "border-control-edge";

/** The keyboard focus ring every interactive element shares: 2 px `ring`, a 2 px offset, never animated. */
export const focusRingClass = "focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-background";

/**
 * Disabled, for controls without a fill of their own (fields, toggles,
 * segmented controls, chips, pickers, icon buttons): dimmed as a whole.
 * Filled and outlined Actions instead turn neutral (see primitives' Action).
 */
export const disabledClass = "disabled:opacity-50";

/**
 * Disabled, for Actions of every variant: the same muted surface and muted
 * text, never a dimmed copy of the variant (pair with disabledTextClass).
 */
export const actionDisabledClass = "disabled:bg-muted disabled:border-transparent";

/** A text inside a `group` control that turns muted while the control is disabled. */
export const disabledTextClass = "group-disabled:text-muted-foreground";

/** A floating surface one step above cards (level 2): menus, pickers. */
export const popoverClass = cx("rounded-(--radius-lg) border border-border bg-popover p-[6px] shadow-lg", popoverMotion.base);

/** One row of a popover list (a menu item, a picker option). Keep disabled text legible. */
export const popoverItemClass =
  "group rounded-(--radius-sm) px-(--space-2) py-[7px] text-(length:--text-sm) leading-(--leading-sm) text-popover-foreground hover:bg-muted focus:bg-accent disabled:text-muted-foreground transition-colors duration-150 ease-[cubic-bezier(.2,.8,.2,1)] motion-reduce:transition-none";

/** Explicit ink for a menu/option label, including when the parent row is disabled. */
export const popoverLabelClass = cx("text-popover-foreground", disabledTextClass);
export const popoverDangerLabelClass = cx("text-destructive", disabledTextClass);

/** Input ink is explicit for both native Select search fields and app-rendered pickers. */
export const pickerInputInkClass = "text-foreground placeholder:text-muted-foreground";
export const selectSearchClass = cx(
  "mb-[4px] rounded-(--radius-sm) border border-input bg-background px-(--space-2) py-(--space-1)",
  textClass.sm,
  pickerInputInkClass,
);

/** A tooltip's bubble (also a popover step). */
export const tooltipClass =
  "rounded-(--radius-sm) bg-popover border border-border px-(--space-2) py-[3px] text-(length:--text-xs) leading-(--leading-xs) text-popover-foreground shadow-md";

/**
 * A Space's tile colors: six tones, none violet (theme `space-tile-N`),
 * each with white initials at 4.5:1 or better in both schemes. Six slots,
 * so every Space keeps its slot; only the colours changed.
 */
export const spaceTileClass = [
  "bg-space-tile-1",
  "bg-space-tile-2",
  "bg-space-tile-3",
  "bg-space-tile-4",
  "bg-space-tile-5",
  "bg-space-tile-6",
] as const;

/** The same tile color for the same seed (a Space's id), always. */
export function spaceTileFor(seed: string): string {
  let h = 2166136261;
  for (let i = 0; i < seed.length; i++) h = Math.imul(h ^ seed.charCodeAt(i), 16777619);
  return spaceTileClass[(h >>> 0) % spaceTileClass.length]!;
}
