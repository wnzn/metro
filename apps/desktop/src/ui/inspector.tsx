// The inspector's primitives: a panel that floats over a conversation,
// docked to its right edge (the transcript keeps its width free while it is
// open, when there is room), the compact strip it minimizes to, its tabs, bars of token counts and rows for links,
// searches and workspace files. Feature code passes semantic props only;
// every class and color decision is here or in theme/theme.json.

import { announce, Clipboard, cleanup, effect, Image, Scroll, signal, Text, token, View, WebView, windowSize } from "nsh";
import type { ImageAsset, JSX, ScrollRef, ViewRef, WebViewDownload, WebViewNavigation, WebViewRef } from "nsh";
import { Button, Menu, MenuItem } from "nsh/base";
import backIcon from "./icons/inspector/back.svg";
import externalIcon from "./icons/inspector/external.svg";
import folderIcon from "./icons/inspector/folder.svg";
import forwardIcon from "./icons/inspector/forward.svg";
import globeIcon from "./icons/inspector/globe.svg";
import minimizeIcon from "./icons/inspector/minimize.svg";
import expandIcon from "./icons/inspector/expand.svg";
import restoreIcon from "./icons/inspector/restore.svg";
import refreshIcon from "./icons/inspector/refresh.svg";
import slidersIcon from "./icons/inspector/sliders.svg";
import fileIcon from "./icons/file.svg";
import searchIcon from "./icons/search.svg";
import closeIcon from "./icons/close.svg";
import chevronRightIcon from "./icons/chevron-right.svg";
import moreIcon from "./icons/more.svg";
import plusIcon from "./icons/plus.svg";
import agentIcon from "./icons/agent.svg";
import copyIcon from "./icons/copy.svg";
import { Action, Badge } from "./primitives";
import { cx, focusRingClass, popoverClass, popoverItemClass, popoverLabelClass, popoverMotion, textClass, toneSolidClass, tooltipClass, transitionClass } from "./tokens";
import type { Tone } from "./tokens";

type Testable = { testID?: string; accessibilityLabel?: string };

// ---------------------------------------------------------------- glyphs

const GLYPHS = {
  back: backIcon, forward: forwardIcon, refresh: refreshIcon, external: externalIcon, globe: globeIcon,
  folder: folderIcon, file: fileIcon, search: searchIcon, settings: slidersIcon, minimize: minimizeIcon,
  close: closeIcon, open: chevronRightIcon, expand: expandIcon, restore: restoreIcon, more: moreIcon, plus: plusIcon, agent: agentIcon, copy: copyIcon,
} as const satisfies Record<string, ImageAsset>;
export type InspectorGlyph = keyof typeof GLYPHS;

function Glyph(props: { name: InspectorGlyph; muted?: boolean; size?: 14 | 16 }) {
  const size = () => props.size ?? 16;
  return (
    <Image src={GLYPHS[props.name]} fadeDuration={0} accessibilityElementsHidden
      style={{ width: size(), height: size(), tintColor: token(props.muted === false ? "foreground" : "muted-foreground") }} />
  );
}

// ---------------------------------------------------------------- layers

/** Narrower than this, the conversation stops making room for the panel and the panel floats over it. */
const MIN_READING_WIDTH = 360;
/** Points of the conversation that always show beside the widest floating inspector (the panel's inset included). */
export const INSPECTOR_REMAINDER = 120;

/** The width of the mounted InspectorHost's conversation column (points); null until laid out or while none is mounted. */
export const inspectorHostWidth = signal<number | null>(null);
let hostOwner: object | null = null;

/**
 * The conversation area the inspector floats over: its children fill it,
 * and `footer` (the composer) goes below it; `aside` (a thread pane) sits
 * beside both. The `layer` (the inspector or its strip) comes last, so the
 * keyboard reaches it after the conversation, the composer and the aside's
 * own composer, yet it is drawn over the conversation only, never over the
 * footer or the aside. `reserve` (points, the open panel's width and its
 * margin) is kept free at the conversation's right so no line runs under
 * the panel, as long as at least 360 stay for reading; narrower, the panel
 * covers the conversation's right edge. `coversConversation` hides the
 * transcript, including its focus targets, under a full-width panel.
 */
export function InspectorHost(props: {
  children?: JSX.Element; footer?: JSX.Element; layer?: JSX.Element; aside?: JSX.Element; reserve?: number;
  coversConversation?: boolean; testID?: string;
}) {
  const area = signal<number | null>(null);
  const width = signal<number | null>(null);
  // One host shows at a time; a host going away after the next one mounted leaves that one's width.
  const me = {};
  effect(() => { const w = width(); hostOwner = me; inspectorHostWidth.set(w); });
  cleanup(() => { if (hostOwner === me) { hostOwner = null; inspectorHostWidth.set(null); } });
  const reserve = () => {
    const r = props.reserve ?? 0;
    const w = width();
    return r > 0 && w !== null && w - r >= MIN_READING_WIDTH ? r : 0;
  };
  return (
    <View class="relative flex-1 min-h-0 min-w-0 flex-row">
      <View class="flex-1 min-h-0 min-w-0 flex-col" onLayout={e => width.set(e.bounds.size.width)}>
        <View class={cx("relative flex-1 min-h-0 min-w-0 flex-col", props.coversConversation && "invisible")}
          accessibilityElementsHidden={props.coversConversation} testID={props.testID} style={{ paddingRight: reserve() }}
          onLayout={e => area.set(e.bounds.size.height)}>
          {props.children}
        </View>
        {props.footer}
      </View>
      {props.aside}
      <View class="absolute top-0 left-0 z-20"
        style={{ pointerEvents: "box-none", ...(area() === null ? { bottom: 0 } : { height: area()! }), ...(width() === null ? { right: 0 } : { width: width()! }) }}>
        {props.layer}
      </View>
    </View>
  );
}

/**
 * The open inspector: a raised panel docked to the right of the host, inset
 * from its edges, above the transcript. `handle` (a ResizeHandle) sits on
 * its inner edge.
 */
export function InspectorFloat(props: Testable & { width: number | "fill"; handle?: JSX.Element; children?: JSX.Element }) {
  return (
    <View class={cx("absolute top-(--space-2) bottom-(--space-2) right-(--space-2) flex-row z-20",
      props.width === "fill" && "left-(--space-2)")}>
      {props.handle}
      <View
        class="min-h-0 flex-col overflow-hidden rounded-(--radius-lg) border border-border bg-popover shadow-lg"
        style={props.width === "fill" ? { flex: 1 } : { width: props.width }}
        role="region"
        testID={props.testID}
        accessibilityLabel={props.accessibilityLabel}
      >
        {props.children}
      </View>
    </View>
  );
}

/** The top room the minimized strip takes: its --space-2 inset, its 28-point pill and --space-2 below it. */
export const INSPECTOR_STRIP_CLEARANCE = 8 + 28 + 8;
/** The conversation's reading column (theme `content-width`). */
const CONTENT_WIDTH = 720;
/** The strip's width until it has been laid out. */
const STRIP_WIDTH_GUESS = 280;

/** The minimized strip's width (points) while one is mounted, else null (the open panel shows instead). */
export const inspectorStripWidth = signal<number | null>(null);
let stripOwner: object | null = null;

/**
 * Whether content anchored at the host's top needs room under the strip: a
 * strip shows and the host is narrower than the reading column plus the
 * strip, so the strip may sit over that content.
 */
export function stripClearanceNeeded(hostWidth: number | null, stripWidth: number | null): boolean {
  if (stripWidth === null || hostWidth === null) return false;
  return hostWidth < CONTENT_WIDTH + (stripWidth > 0 ? stripWidth : STRIP_WIDTH_GUESS);
}

/**
 * Room under the minimized strip for content anchored at the conversation's
 * top (an empty Chat's onboarding, a thread's anchor). Renders only while the
 * strip shows on a host too narrow to keep it clear; bottom-anchored
 * transcripts need none.
 */
export function StripClearance(props: { testID?: string }) {
  return (
    <If when={stripClearanceNeeded(inspectorHostWidth(), inspectorStripWidth())}>
      <View class="shrink-0" style={{ height: INSPECTOR_STRIP_CLEARANCE }} accessibilityElementsHidden testID={props.testID ?? "strip-clearance"} />
    </If>
  );
}

/** The minimized inspector: one small pill at the host's top right; pressing it opens the inspector. */
export function InspectorStrip(props: Testable & { onPress: () => void; tooltip?: string; children?: JSX.Element }) {
  const me = {};
  stripOwner = me;
  inspectorStripWidth.set(0); // shown, not yet laid out
  cleanup(() => { if (stripOwner === me) { stripOwner = null; inspectorStripWidth.set(null); } });
  return (
    // As wide as its facts, never wider than the host: on a narrow window the last facts shorten.
    <View class="absolute top-(--space-2) left-(--space-3) right-(--space-3) z-20 flex-row justify-end" style={{ pointerEvents: "box-none" }}>
      <View
        onLayout={e => { if (stripOwner === me) inspectorStripWidth.set(e.bounds.size.width); }}
        role="button"
        focusable
        class={cx("flex-row items-center gap-(--space-2) min-w-0 max-w-full overflow-hidden min-h-[28px] rounded-full border border-border bg-popover px-(--space-3) shadow-lg hover:bg-muted", transitionClass, focusRingClass)}
        onPress={props.onPress}
        testID={props.testID}
        accessibilityLabel={props.accessibilityLabel}
        tooltip={props.tooltip ? <Text class={tooltipClass}>{props.tooltip}</Text> : undefined}
      >
        {props.children}
      </View>
    </View>
  );
}

/** One fact on the strip: short text, an optional status dot and attention mark; `separated` puts a quiet · before it. */
export function StripFact(props: { text: string; dot?: Tone; attention?: boolean; separated?: boolean; testID?: string }) {
  return (
    <View class="flex-row items-center gap-(--space-1) min-w-0 shrink" testID={props.testID}>
      <If when={props.separated}>
        <Text class={cx(textClass.xs, "pr-(--space-1) text-muted-foreground")} accessibilityElementsHidden>·</Text>
      </If>
      <If when={props.dot}>{tone => <View class={cx("size-2 rounded-full", toneSolidClass[tone()])} accessibilityElementsHidden />}</If>
      <Text class={cx(textClass.xs, "min-w-0 shrink tabular-nums text-foreground")} style={{ numberOfLines: 1 }}>{props.text}</Text>
      <If when={props.attention}>
        <View class="size-[7px] rounded-full bg-primary" accessibilityElementsHidden testID={props.testID ? `${props.testID}-attention` : undefined} />
      </If>
    </View>
  );
}

// ---------------------------------------------------------------- header and tabs

export function InspectorHeader(props: { children?: JSX.Element }) {
  return <View class="flex-row items-center gap-(--space-1) shrink-0 min-h-[44px] pl-(--space-2) pr-(--space-1) border-b border-border">{props.children}</View>;
}

export type InspectorTabItem<T extends string> = { value: T; label: string; testID?: string; attention?: boolean };

/** The ⋯ trigger's width (and the gap before it) that a row needing it keeps free. */
const MORE_WIDTH = 30;
const TAB_GAP = 2;
const ROW_PADDING = 4;

/**
 * Which tabs fit in `width` points: the first ones in order, and the
 * selected one always (it takes the place of the last that fit, never moving
 * ahead of tabs before it); the rest go to the ⋯ menu, in order. While a
 * tab's width or the row's isn't known yet, every tab is shown.
 */
export function fitTabs<T extends string>(
  values: readonly T[], widths: Readonly<Partial<Record<T, number>>>, width: number | null, selected: T | null,
): { shown: T[]; hidden: T[] } {
  const all = { shown: [...values], hidden: [] as T[] };
  if (width === null || values.some(v => widths[v] === undefined)) return all;
  const w = (v: T) => widths[v]!;
  const total = values.reduce((n, v) => n + w(v), 0) + TAB_GAP * Math.max(0, values.length - 1) + ROW_PADDING;
  if (total <= width) return all;
  const budget = width - ROW_PADDING - MORE_WIDTH - TAB_GAP;
  const keep: T[] = [];
  let used = 0;
  for (const v of values) {
    const next = used + (keep.length ? TAB_GAP : 0) + w(v);
    if (next > budget) break;
    keep.push(v);
    used = next;
  }
  if (selected !== null && values.includes(selected) && !keep.includes(selected)) {
    const cost = (list: T[]) => list.reduce((n, v) => n + w(v), 0) + TAB_GAP * Math.max(0, list.length - 1);
    while (keep.length && cost([...keep, selected]) > budget) keep.pop();
    keep.push(selected);
  }
  if (!keep.length && values.length) keep.push(values[0]);
  const shown = values.filter(v => keep.includes(v));
  return { shown, hidden: values.filter(v => !keep.includes(v)) };
}

/**
 * The inspector's tabs: a segmented row (the chosen one a raised thumb).
 * When the panel is too narrow for all of them, the ones that fit stay in
 * the row, in the checklist's order, the chosen one always among them, and a
 * ⋯ "More tabs" menu at the row's end holds the rest (keyboard as NSH's
 * Menu). Each tab is measured once, at its own width, while every tab shows.
 */
export function InspectorTabs<T extends string>(props: {
  tabs: readonly InspectorTabItem<T>[]; value: T | null; onChange: (value: T) => void; accessibilityLabel: string; testID?: string;
}) {
  const rowWidth = signal<number | null>(null);
  const widths = signal<Partial<Record<T, number>>>({});
  const measure = (v: T, w: number) => {
    if (w > 0 && widths()[v] !== w) widths.set({ ...widths(), [v]: w });
  };
  const fit = () => fitTabs(props.tabs.map(t => t.value), widths(), rowWidth(), props.value);
  const shown = () => { const keep = fit().shown; return props.tabs.filter(t => keep.includes(t.value)); };
  const hidden = () => { const rest = fit().hidden; return props.tabs.filter(t => rest.includes(t.value)); };
  return (
    <View class="flex-1 min-w-0 flex-row overflow-hidden" onLayout={e => rowWidth.set(e.bounds.size.width)}>
      <View class="flex-row items-center gap-[2px] rounded-(--radius-md) bg-muted p-[2px]" role="tablist" accessibilityLabel={props.accessibilityLabel} testID={props.testID}>
        <Each of={shown()} key={t => t.value}>
          {tab => {
            const selected = () => props.value === tab().value;
            return (
              <View
                role="tab"
                focusable
                accessibilityState={{ selected: selected() }}
                accessibilityLabel={tab().attention ? `${tab().label}, needs attention` : tab().label}
                testID={tab().testID}
                onPress={() => props.onChange(tab().value)}
                onLayout={e => measure(tab().value, e.bounds.size.width)}
                class={cx("relative shrink-0 flex-row items-center min-h-[26px] rounded-(--radius-sm) px-(--space-2)",
                  selected() ? "bg-segment-selected shadow-sm" : "hover:bg-secondary-hover", transitionClass, focusRingClass)}
              >
                <Text class={cx(textClass.sm, "font-medium", selected() ? "text-foreground" : "text-muted-foreground")} style={{ numberOfLines: 1 }}>{tab().label}</Text>
                <If when={tab().attention}>
                  <View class="absolute right-[2px] top-[4px] size-[6px] rounded-full bg-primary" accessibilityElementsHidden />
                </If>
              </View>
            );
          }}
        </Each>
        <If when={hidden().length > 0}>
          <Menu
            placement="bottom"
            align="end"
            offset={4}
            popupClass={cx(popoverClass, "min-w-[160px]")}
            popupStartingClass={popoverMotion.starting}
            popupEndingClass={popoverMotion.ending}
            trigger={
              <Button
                class={cx("relative shrink-0 items-center justify-center min-h-[26px] w-[28px] rounded-(--radius-sm) hover:bg-secondary-hover aria-expanded:bg-secondary-hover", transitionClass, focusRingClass)}
                accessibilityLabel={hidden().some(t => t.attention) ? "More tabs, one needs attention" : "More tabs"}
                tooltip={<Text class={tooltipClass}>More Tabs</Text>}
                testID={props.testID ? `${props.testID}-more` : undefined}
              >
                <Glyph name="more" />
                <If when={hidden().some(t => t.attention)}>
                  <View class="absolute right-[2px] top-[4px] size-[6px] rounded-full bg-primary" accessibilityElementsHidden />
                </If>
              </Button>
            }
          >
            <Each of={hidden()} key={t => t.value}>
              {tab => (
                <MenuItem class={popoverItemClass} onSelect={() => props.onChange(tab().value)}
                  testID={props.testID ? `${props.testID}-more:${tab().value}` : undefined}
                  accessibilityLabel={tab().attention ? `${tab().label}, needs attention` : tab().label}>
                  <View class="flex-row items-center gap-(--space-2)">
                    <Text class={cx(textClass.sm, "flex-1", popoverLabelClass)}>{tab().label}</Text>
                    <If when={tab().attention}>
                      <View class="size-[6px] rounded-full bg-primary" accessibilityElementsHidden />
                    </If>
                  </View>
                </MenuItem>
              )}
            </Each>
          </Menu>
        </If>
      </View>
    </View>
  );
}

/** A small square button with one of the inspector's glyphs. */
export function InspectorButton(props: Testable & {
  glyph: InspectorGlyph; accessibilityLabel: string; onPress: () => void; disabled?: boolean; tooltip?: string; viewRef?: (node: ViewRef) => void;
  /** It opens a popup that is open now (said by screen readers). */
  expanded?: boolean;
}) {
  return (
    <View
      ref={props.viewRef}
      role="button"
      focusable={!props.disabled}
      disabled={props.disabled}
      class={cx("items-center justify-center size-[28px] rounded-(--radius-sm) hover:bg-muted active:bg-muted disabled:opacity-40", transitionClass, focusRingClass)}
      onPress={() => { if (!props.disabled) props.onPress(); }}
      accessibilityLabel={props.accessibilityLabel}
      accessibilityState={{ disabled: !!props.disabled, ...(props.expanded !== undefined ? { expanded: props.expanded } : {}) }}
      testID={props.testID}
      tooltip={<Text class={tooltipClass}>{props.tooltip ?? props.accessibilityLabel}</Text>}
    >
      <Glyph name={props.glyph} />
    </View>
  );
}

// ---------------------------------------------------------------- content

/** Longest run of an origin drawn without a place to wrap (points are tight in a narrow card). */
const ORIGIN_CHUNK = 14;

/**
 * An origin split into pieces a line may wrap between: after `://`, `.`,
 * `:`, `-` and `/`, and inside any longer run. Joined, they are the origin,
 * character for character.
 */
export function originChunks(origin: string): string[] {
  const out: string[] = [];
  for (const part of origin.match(/[^.:/-]*(?::\/\/|[.:/-])?/g) ?? []) {
    for (let i = 0; i < part.length; i += ORIGIN_CHUNK) out.push(part.slice(i, i + ORIGIN_CHUNK));
  }
  return out;
}

/**
 * An exact web origin, always whole: it wraps onto as many lines as it
 * needs, never cut short, and a Copy button puts the exact text on the
 * clipboard (copying the wrapped pieces could pick up line breaks). For a
 * site a person is asked to trust, in an approval or a list of sites.
 */
export function ExactOrigin(props: Testable & { origin: string; copy?: boolean }) {
  return (
    <View class="flex-row items-start gap-(--space-1) min-w-0">
      <View class="flex-1 min-w-0 flex-row flex-wrap" testID={props.testID} accessibilityLabel={props.accessibilityLabel ?? props.origin}>
        <Each of={originChunks(props.origin)}>
          {c => <Text class={cx(textClass.sm, "font-mono text-foreground")}>{c()}</Text>}
        </Each>
      </View>
      <If when={props.copy !== false}>
        <InspectorButton glyph="copy" accessibilityLabel={`Copy ${props.origin}`} tooltip="Copy the Exact Address"
          testID={props.testID ? `${props.testID}-copy` : undefined}
          onPress={() => {
            void Clipboard.writeText(props.origin).then(() => announce("Copied."), () => announce("Couldn't copy."));
          }} />
      </If>
    </View>
  );
}

/**
 * Requests pinned above a tab's own content (the browser's approvals): never
 * more than about half a tall panel, scrolling inside when there are more.
 */
export function InspectorPinned(props: { children?: JSX.Element; testID?: string }) {
  return (
    <Scroll class="shrink-0 border-b border-border" style={{ maxHeight: Math.max(160, Math.round(windowSize().height * 0.4)) }} testID={props.testID}>
      <View class="flex-col gap-(--space-2) px-(--space-3) py-(--space-2)">{props.children}</View>
    </Scroll>
  );
}

/** The scrolling body of a tab. */
export function InspectorBody(props: { children?: JSX.Element; testID?: string }) {
  return (
    <Scroll class="flex-1 min-h-0" testID={props.testID}>
      <View class="flex-col gap-(--space-4) px-(--space-3) py-(--space-3)">{props.children}</View>
    </Scroll>
  );
}

/** A titled group inside a tab, with an optional trailing control. */
export function InspectorSection(props: Testable & { title: string; trailing?: JSX.Element; children?: JSX.Element }) {
  return (
    <View class="flex-col gap-(--space-2)" testID={props.testID} accessibilityLabel={props.accessibilityLabel}>
      <View class="flex-row items-center gap-(--space-2) min-h-[24px]">
        <Text class={cx(textClass.sm, "flex-1 font-semibold text-foreground")} role="header">{props.title}</Text>
        {props.trailing}
      </View>
      {props.children}
    </View>
  );
}

/** A short centred note: nothing here yet, or why it can't show. */
export function InspectorNote(props: Testable & { title: string; text?: string; tone?: "muted" | "danger"; children?: JSX.Element }) {
  return (
    <View class="flex-col items-center gap-(--space-2) px-(--space-3) py-(--space-6)" testID={props.testID} accessibilityLabel={props.accessibilityLabel}>
      <Text class={cx(textClass.sm, "font-semibold text-center", props.tone === "danger" ? "text-destructive" : "text-foreground")} role="header">{props.title}</Text>
      <If when={props.text}>
        <Text class={cx(textClass.sm, "text-center text-muted-foreground")}>{props.text}</Text>
      </If>
      {props.children}
    </View>
  );
}

/** The nine colors a bar's series take, in order. */
const SERIES = [
  "bg-space-tile-1", "bg-space-tile-2", "bg-space-tile-3", "bg-space-tile-4",
  "bg-space-tile-5", "bg-space-tile-6", "bg-primary", "bg-muted-foreground", "bg-tone-warning-foreground",
] as const;
const series = (i: number) => SERIES[((i % SERIES.length) + SERIES.length) % SERIES.length];

/**
 * A horizontal bar of parts against a whole (`max`): each part a series
 * color, the rest of the track empty. `marker` (0–100) draws a thin line
 * across the track there (the point where compaction starts).
 */
export function SegmentBar(props: Testable & { parts: readonly { value: number; series: number }[]; max: number; marker?: number | null }) {
  const sum = () => props.parts.reduce((n, p) => n + Math.max(0, p.value), 0);
  const scale = () => Math.max(props.max, sum(), 1);
  const rest = () => Math.max(0, scale() - sum());
  return (
    <View class="relative h-[10px] flex-row overflow-hidden rounded-full bg-muted" testID={props.testID}
      accessibilityLabel={props.accessibilityLabel} role="progressbar">
      <Each of={props.parts.map((p, i) => ({ ...p, i })).filter(p => p.value > 0)} key={p => String(p.i)}>
        {p => <View class={cx("h-full", series(p().series))} style={{ flexGrow: p().value, flexShrink: 1, flexBasis: 0 }} />}
      </Each>
      <If when={rest() > 0}>
        <View class="h-full" style={{ flexGrow: rest(), flexShrink: 1, flexBasis: 0 }} />
      </If>
      <If when={props.marker !== undefined && props.marker !== null ? props.marker : null}>
        {m => (
          <View class="absolute top-0 bottom-0 w-[2px] bg-foreground" style={{ left: `${Math.min(100, Math.max(0, m()))}%` }}
            accessibilityElementsHidden testID={props.testID ? `${props.testID}:marker` : undefined} />
        )}
      </If>
    </View>
  );
}

/** A label and a value on one row; `series` adds the bar's color before the label. */
export function MetricRow(props: Testable & { label: string; value: string; series?: number; hint?: string; strong?: boolean }) {
  return (
    <View class="flex-row items-start gap-(--space-2)" testID={props.testID} accessibilityLabel={props.accessibilityLabel ?? `${props.label}: ${props.value}`}>
      <If when={props.series !== undefined}>
        <View class={cx("mt-[6px] size-[8px] shrink-0 rounded-[2px]", series(props.series ?? 0))} accessibilityElementsHidden />
      </If>
      <View class="flex-1 min-w-0 flex-col">
        <Text class={cx(textClass.sm, props.strong ? "font-semibold text-foreground" : "text-foreground")} style={{ numberOfLines: 1 }}>{props.label}</Text>
        <If when={props.hint}>
          <Text class={cx(textClass.sm, "text-muted-foreground")}>{props.hint}</Text>
        </If>
      </View>
      <Text class={cx(textClass.sm, "shrink-0 tabular-nums", props.strong ? "font-semibold text-foreground" : "text-muted-foreground")}>{props.value}</Text>
    </View>
  );
}

/** A status dot in a tone (online, offline, off). */
export function PresenceDot(props: { tone: Tone; testID?: string }) {
  return <View class={cx("size-2 shrink-0 rounded-full", toneSolidClass[props.tone])} testID={props.testID} accessibilityElementsHidden />;
}

/** A pressable row in a list: a folder, a file, a link, a search. */
export function EntryRow(props: Testable & {
  glyph: InspectorGlyph; title: string; detail?: string; onPress?: () => void; trailing?: JSX.Element; mono?: boolean; lines?: number;
}) {
  const body = (
    <>
      <View class="pt-[3px]"><Glyph name={props.glyph} size={14} /></View>
      <View class="flex-1 min-w-0 flex-col">
        <Text class={cx(props.mono ? "font-mono" : "", textClass.sm, "text-foreground")} style={{ numberOfLines: props.lines ?? 1 }}>{props.title}</Text>
        <If when={props.detail}>
          <Text class={cx(textClass.sm, "text-muted-foreground")} style={{ numberOfLines: 2 }}>{props.detail}</Text>
        </If>
      </View>
    </>
  );
  return (
    <View class="flex-row items-center gap-(--space-1)">
      <If when={props.onPress} else={
        <View class="flex-1 min-w-0 flex-row items-start gap-(--space-2) px-(--space-2) py-(--space-1)" testID={props.testID} accessibilityLabel={props.accessibilityLabel}>{body}</View>
      }>
        <Button
          class={cx("flex-1 min-w-0 flex-row items-start gap-(--space-2) rounded-(--radius-md) px-(--space-2) py-(--space-1) hover:bg-muted active:bg-muted", transitionClass, focusRingClass)}
          onPress={() => props.onPress?.()}
          testID={props.testID}
          accessibilityLabel={props.accessibilityLabel ?? props.title}
        >
          {body}
        </Button>
      </If>
      {props.trailing}
    </View>
  );
}

/** A path of folders, each pressable but the last. */
export function Breadcrumb(props: Testable & { parts: readonly { label: string; onPress?: () => void; testID?: string }[] }) {
  return (
    <View class="flex-row flex-wrap items-center gap-x-(--space-1)" testID={props.testID} accessibilityLabel={props.accessibilityLabel}>
      <Each of={props.parts.map((p, i) => ({ ...p, i }))} key={p => `${p.i}:${p.label}`}>
        {p => (
          <>
            <If when={p().i > 0}><Text class={cx(textClass.sm, "text-muted-foreground")} accessibilityElementsHidden>/</Text></If>
            <If when={p().onPress} else={<Text class={cx(textClass.sm, "font-semibold text-foreground")}>{p().label}</Text>}>
              <Button class={cx("rounded-(--radius-sm) px-[2px] hover:bg-muted", focusRingClass)} onPress={() => p().onPress?.()} testID={p().testID}
                accessibilityLabel={`Open ${p().label}`}>
                <Text class={cx(textClass.sm, "text-link")}>{p().label}</Text>
              </Button>
            </If>
          </>
        )}
      </Each>
    </View>
  );
}

/** A file's text, monospaced and selectable, in a quiet box. */
export function PreviewText(props: Testable & { text: string }) {
  return (
    <View class="rounded-(--radius) border border-border bg-background px-(--space-2) py-(--space-2)" selectable testID={props.testID} accessibilityLabel={props.accessibilityLabel}>
      <Text class={cx(textClass.xs, "font-mono text-foreground")}>{props.text}</Text>
    </View>
  );
}

/**
 * A web page inside the inspector, in a private session of its own
 * (incognito: no cookies or storage kept, apart from the app). What the
 * feature does with its navigations, downloads and page messages is its
 * own: this only passes them on. A hidden frame keeps its page while
 * another tab shows.
 */
export function BrowserFrame(props: Testable & {
  src: string; viewRef?: (node: WebViewRef) => void; onNavigation?: (e: WebViewNavigation) => void;
  onDownload?: (e: WebViewDownload) => void; onError?: (e: { message: string; code?: string }) => void;
  hidden?: boolean; beforeContent?: string; onMessage?: (data: string) => void;
}) {
  return (
    // Use the browser's default light canvas behind transparent documents,
    // not Metro's theme. Author backgrounds still paint on top; the
    // fallback does not inject a script or stylesheet.
    // Keep the hidden tab laid out at the layer's size, clipped to its left.
    // Explicit dimensions let it resize without relying on opposing offsets
    // to size the native view. Never display:none (see FloatingLayer).
    <WebView
      class={cx("min-h-0 bg-white", props.hidden ? "absolute top-0 w-full h-full opacity-0 pointer-events-none" : "flex-1")}
      style={props.hidden ? { left: "-100%" } : undefined}
      src={props.src}
      incognito
      disabled={props.hidden}
      focusable={props.hidden ? false : undefined}
      ref={props.viewRef}
      injectedJavaScriptBeforeContentLoaded={props.beforeContent}
      onMessage={props.onMessage ? e => props.onMessage!(e.data) : undefined}
      onNavigationStateChange={props.onNavigation}
      onLoad={props.onNavigation}
      onLoadStart={props.onNavigation}
      onDownload={props.onDownload}
      onError={props.onError}
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel}
      accessibilityElementsHidden={props.hidden}
    />
  );
}

export type BrowserTabItem = { id: string; title: string; agent: boolean; working: boolean };

/** Where a tab starts in the scrolling strip (tabs are at most this wide, plus their gap). */
const TAB_STRIDE = 162;

/**
 * The browser's tabs, as many as are open: the strip scrolls sideways and
 * follows the selected tab. An agent's tab carries its mark (and a dot while
 * it works); + opens one.
 */
export function BrowserTabStrip(props: Testable & {
  tabs: readonly BrowserTabItem[]; active: string | null; onSelect: (id: string) => void; onClose: (id: string) => void;
  onNew: () => void;
}) {
  let scroll: ScrollRef | undefined;
  let offset = 0;
  let viewport = 0;
  // Keep the selected tab in view: a new tab at the end, or one picked from
  // the keyboard, scrolls in; one already visible leaves the strip alone.
  const follow = () => {
    const i = props.tabs.findIndex(t => t.id === props.active);
    void props.tabs.length;
    if (i < 0 || !scroll) return;
    const left = i * TAB_STRIDE, right = left + TAB_STRIDE;
    if (left < offset) scroll.scrollTo({ x: left, animated: false });
    else if (viewport > 0 && right > offset + viewport) scroll.scrollTo({ x: right - viewport, animated: false });
  };
  effect(follow);
  return (
    <View class="flex-row items-center gap-(--space-1) shrink-0 px-(--space-2) py-(--space-1) border-b border-border" role="tablist"
      accessibilityLabel={props.accessibilityLabel} testID={props.testID}>
      <Scroll horizontal class="flex-1 min-w-0" testID={props.testID ? `${props.testID}-scroll` : undefined} ref={n => { scroll = n; }}
        onLayout={e => { viewport = e.bounds.size.width; follow(); }} onScroll={e => { offset = e.offset.x; }}>
        <View class="flex-row items-center gap-[2px]">
          <Each of={[...props.tabs]} key={t => t.id}>
            {t => {
              const selected = () => props.active === t().id;
              return (
                <View class={cx("flex-row items-center min-w-0 w-[160px] shrink-0 rounded-(--radius-sm) pl-(--space-2) pr-[2px] min-h-[26px]",
                  selected() ? "bg-muted" : "hover:bg-muted", transitionClass)}>
                  <View role="tab" focusable accessibilityState={{ selected: selected() }} onPress={() => props.onSelect(t().id)}
                    accessibilityLabel={`${t().agent ? "Agent tab: " : ""}${t().title}${t().working ? ", agent working" : ""}`}
                    testID={`browser-tab:${t().id}`}
                    class={cx("flex-1 min-w-0 flex-row items-center gap-(--space-1) rounded-(--radius-sm)", focusRingClass)}>
                    <If when={t().agent}><Glyph name="agent" size={14} muted={!selected()} /></If>
                    <Text class={cx("min-w-0 shrink", textClass.sm, selected() ? "text-foreground" : "text-muted-foreground")} style={{ numberOfLines: 1 }}>{t().title}</Text>
                    <If when={t().working}><View class="size-[6px] rounded-full bg-primary" accessibilityElementsHidden /></If>
                  </View>
                  <InspectorButton glyph="close" testID={`browser-tab-close:${t().id}`} accessibilityLabel={`Close ${t().title}`} onPress={() => props.onClose(t().id)} />
                </View>
              );
            }}
          </Each>
        </View>
      </Scroll>
      <InspectorButton glyph="plus" testID="browser-tab-new" accessibilityLabel="New Tab" tooltip="New Tab" onPress={props.onNew} />
    </View>
  );
}

export type LayerRect = { x: number; y: number; width: number; height: number };

/**
 * The place in a tab where something drawn elsewhere shows (the browser's
 * pages): it reports its rectangle in the window as it lays out, as the
 * window resizes and every half second while it's on screen (a panel
 * beside it can move it without resizing it), and null once it's gone.
 */
export function LayerSlot(props: Testable & { onRect: (rect: LayerRect | null) => void }) {
  let node: ViewRef | undefined;
  let last = "";
  let live = true;
  let measurement = 0;
  const measure = () => {
    if (!live || !node) return;
    const seq = ++measurement;
    void node?.measure().then(m => {
      if (!live || seq !== measurement) return;
      const rect = m && m.bounds.size.width > 0 && m.bounds.size.height > 0
        ? { x: m.pagePosition.x, y: m.pagePosition.y, width: m.bounds.size.width, height: m.bounds.size.height } : null;
      const key = JSON.stringify(rect);
      if (key !== last) { last = key; props.onRect(rect); }
    }).catch(() => {});
  };
  effect(() => { void windowSize(); measure(); });
  const timer = setInterval(measure, 500);
  cleanup(() => { live = false; clearInterval(timer); props.onRect(null); });
  return <View ref={n => { node = n; measure(); }} class="flex-1 min-h-0 bg-background" onLayout={measure}
    testID={props.testID} accessibilityLabel={props.accessibilityLabel} />;
}

/**
 * A layer over the whole window, placed exactly on `rect`, that keeps its
 * children mounted while hidden (no rect): the browser's web views live
 * here, so their pages survive the Web tab closing or moving.
 */
export function FloatingLayer(props: Testable & { rect: LayerRect | null; children?: JSX.Element }) {
  const r = () => props.rect;
  // Hidden, it stays laid out at its last size, off screen and without
  // input, never display:none: on Linux GTK (WebKitGTK 2.54, NSH 0.6.1) a
  // page whose view was resized while display:none kept its old viewport
  // for good, even after later resizes.
  let last = { width: 1, height: 1 };
  const style = () => {
    const rect = r();
    if (rect) {
      last = { width: rect.width, height: rect.height };
      return { position: "fixed" as const, left: rect.x, top: rect.y, width: rect.width, height: rect.height, zIndex: 20 };
    }
    return { position: "fixed" as const, left: -(last.width + 64), top: 0, width: last.width, height: last.height };
  };
  return (
    <View class={cx("flex-col overflow-hidden bg-background", !r() && "pointer-events-none")} testID={props.testID} accessibilityElementsHidden={!r()}
      style={style()}>
      {props.children}
    </View>
  );
}

// ---------------------------------------------------------------- background tasks

/** One action on a task card. `stop` is destructive; `open` and `run` are plain. */
export type BackgroundTaskCardAction = {
  id: string;
  kind: "stop" | "open" | "run";
  label: string;
  onPress: () => void;
  /** Spoken name, when it needs more than the label ("Stop background task dev server"). */
  accessibilityLabel?: string;
  disabled?: boolean;
  /** The request is out: the label turns to `busyLabel` and the action is off. */
  busy?: boolean;
  busyLabel?: string;
};

/** What a task card shows of the output: the last few lines, the rest on request. */
export type BackgroundTaskCardTail = {
  /** The last lines (6), always shown while the tail is open. */
  text: string;
  /** The whole retained tail, shown by Show more. Absent when `text` is all there is. */
  fullText?: string;
  /** "Output 1.2 MB in total", drawn under the tail. */
  total?: string;
  /** Open at first (running tasks) or folded behind a "Show output" row (ended ones). Default open. */
  folded?: boolean;
};

/**
 * A background task card: its title, status badge, who and when, the command and
 * the tail of its output. Pure presentation: the feature passes the words
 * (every label, the tone of the status, the meta pieces) and gets presses
 * back. The command shows two lines and expands; the tail shows its last
 * lines and expands; a folded tail opens on press. A change of the status
 * label is announced politely, while the card exists.
 */
export function BackgroundTaskCard(props: Testable & {
  title: string;
  command?: string;
  status: { tone: Tone; label: string };
  /** Short facts in reading order, joined with " · " (agent, starter, room, runtime, output size). */
  meta?: readonly string[];
  /** Something drawn before the meta line (an agent avatar). */
  metaLeading?: JSX.Element;
  tail?: BackgroundTaskCardTail;
  actions?: readonly BackgroundTaskCardAction[];
  /** Announce status label changes (politely). The feature sets it only while the tab is visible. Default false. */
  announceChanges?: boolean;
  /** Force the full-command toggle on or off; by default it shows for commands of 40+ characters or with a newline. */
  commandLong?: boolean;
  /** Labels of the card's own disclosures. */
  labels?: { showCommand?: string; hideCommand?: string; showMore?: string; showLess?: string; showOutput?: string; hideOutput?: string };
}) {
  const command = signal(false);
  const more = signal(false);
  const tailOpen = signal<boolean | null>(null);
  const L = () => ({
    showCommand: "Show Full Command", hideCommand: "Hide Full Command", showMore: "Show More", showLess: "Show Less",
    showOutput: "Show Output", hideOutput: "Hide Output", ...props.labels,
  });
  const tailShown = () => tailOpen() ?? !props.tail?.folded;
  const id = (part: string) => props.testID ? `${props.testID}:${part}` : undefined;
  const multiline = () => props.commandLong ?? ((props.command?.includes("\n") ?? false) || (props.command?.length ?? 0) >= 40);

  let previous = props.status.label;
  let first = true;
  effect(() => {
    const label = props.status.label;
    if (first) { first = false; previous = label; return; }
    if (label !== previous) { previous = label; if (props.announceChanges) announce(`${props.title}: ${label}`); }
  });

  return (
    <View
      role="group"
      class="flex-col gap-(--space-2) rounded-(--radius-md) border border-border bg-card px-(--space-3) py-(--space-2)"
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel ?? `${props.title}, ${props.status.label}`}
    >
      <View class="flex-row items-start gap-(--space-2)">
        <Text class={cx(textClass.sm, "flex-1 min-w-0 font-semibold text-foreground")} style={{ numberOfLines: 2 }} testID={id("title")}>{props.title}</Text>
        <Badge tone={props.status.tone} label={props.status.label} testID={id("status")} />
      </View>
      <If when={props.meta?.length || props.metaLeading}>
        <View class="flex-row flex-wrap items-center gap-(--space-1)" testID={id("meta")}>
          {props.metaLeading}
          <Text class={cx(textClass.xs, "shrink min-w-0 text-muted-foreground")}>{(props.meta ?? []).join(" · ")}</Text>
        </View>
      </If>
      <If when={props.command}>
        {(text) => (
          <View class="flex-col gap-(--space-1)">
            <View class="rounded-(--radius-sm) bg-muted px-(--space-2) py-[4px]" selectable testID={id("command")}>
              <Text class={cx(textClass.xs, "font-mono text-foreground")} style={{ numberOfLines: command() || !multiline() ? undefined : 2 }}>{text()}</Text>
            </View>
            <If when={multiline()}>
              <TaskDisclosure label={command() ? L().hideCommand : L().showCommand} expanded={command()} onPress={() => command.set(!command())} testID={id("command-toggle")} />
            </If>
          </View>
        )}
      </If>
      <If when={props.tail}>
        {(tail) => (
          <View class="flex-col gap-(--space-1)">
            <If when={tail().folded}>
              <TaskDisclosure label={tailShown() ? L().hideOutput : L().showOutput} expanded={tailShown()} onPress={() => tailOpen.set(!tailShown())} testID={id("tail-toggle")} />
            </If>
            <If when={tailShown()}>
              <PreviewText text={more() && tail().fullText ? tail().fullText! : tail().text} testID={id("tail")} accessibilityLabel="Output" />
              <View class="flex-row flex-wrap items-center gap-(--space-2)">
                <If when={tail().fullText}>
                  <TaskDisclosure label={more() ? L().showLess : L().showMore} expanded={more()} onPress={() => more.set(!more())} testID={id("tail-more")} />
                </If>
                <If when={tail().total}>
                  <Text class={cx(textClass.xs, "text-muted-foreground")} testID={id("total")}>{tail().total}</Text>
                </If>
              </View>
            </If>
          </View>
        )}
      </If>
      <If when={props.actions?.length}>
        <View class="flex-row flex-wrap items-center justify-end gap-(--space-2)" testID={id("actions")}>
          <Each of={[...(props.actions ?? [])]} key={a => a.id}>
            {a => (
              <Action
                compact
                variant={a().kind === "stop" ? "destructive" : "secondary"}
                label={a().label}
                busy={a().busy}
                busyLabel={a().busyLabel}
                disabled={a().disabled}
                onPress={a().onPress}
                accessibilityLabel={a().busy ? a().busyLabel ?? a().label : a().accessibilityLabel ?? a().label}
                testID={id(`action:${a().id}`)}
              />
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

/** A quiet text button that discloses more (or less): Show more, Show full command. */
function TaskDisclosure(props: { label: string; expanded: boolean; onPress: () => void; testID?: string }) {
  return <Action variant="ghost" compact label={props.label} expanded={props.expanded} onPress={props.onPress} testID={props.testID} />;
}
