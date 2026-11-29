// The inspector's primitives: a panel that floats over a conversation,
// docked to its right edge (it never narrows the transcript), the compact
// strip it minimizes to, its tabs, bars of token counts and rows for links,
// searches and workspace files. Feature code passes semantic props only;
// every class and color decision is here or in theme/theme.json.

import { Image, Scroll, signal, Text, token, View, WebView } from "nsh";
import type { ImageAsset, JSX, ViewRef, WebViewDownload, WebViewNavigation, WebViewRef } from "nsh";
import { Button } from "nsh/base";
import backIcon from "./icons/inspector/back.svg";
import externalIcon from "./icons/inspector/external.svg";
import folderIcon from "./icons/inspector/folder.svg";
import forwardIcon from "./icons/inspector/forward.svg";
import globeIcon from "./icons/inspector/globe.svg";
import minimizeIcon from "./icons/inspector/minimize.svg";
import refreshIcon from "./icons/inspector/refresh.svg";
import slidersIcon from "./icons/inspector/sliders.svg";
import fileIcon from "./icons/file.svg";
import searchIcon from "./icons/search.svg";
import closeIcon from "./icons/close.svg";
import chevronRightIcon from "./icons/chevron-right.svg";
import { cx, focusRingClass, textClass, toneSolidClass, tooltipClass, transitionClass } from "./tokens";
import type { Tone } from "./tokens";

type Testable = { testID?: string; accessibilityLabel?: string };

// ---------------------------------------------------------------- glyphs

const GLYPHS = {
  back: backIcon, forward: forwardIcon, refresh: refreshIcon, external: externalIcon, globe: globeIcon,
  folder: folderIcon, file: fileIcon, search: searchIcon, settings: slidersIcon, minimize: minimizeIcon,
  close: closeIcon, open: chevronRightIcon,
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

/**
 * The conversation area the inspector floats over: its children fill it,
 * and `footer` (the composer) goes below it. The `layer` (the inspector or
 * its strip) comes last, so the keyboard reaches it after the conversation
 * and the composer, yet it is drawn over the conversation only, never over
 * the footer.
 */
export function InspectorHost(props: { children?: JSX.Element; footer?: JSX.Element; layer?: JSX.Element; testID?: string }) {
  const area = signal<number | null>(null);
  return (
    <View class="relative flex-1 min-h-0 min-w-0 flex-col">
      <View class="relative flex-1 min-h-0 min-w-0 flex-col" testID={props.testID} onLayout={e => area.set(e.bounds.size.height)}>
        {props.children}
      </View>
      {props.footer}
      <View class="absolute top-0 left-0 right-0 z-20"
        style={area() === null ? { bottom: 0, pointerEvents: "box-none" } : { height: area()!, pointerEvents: "box-none" }}>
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
export function InspectorFloat(props: Testable & { width: number; handle?: JSX.Element; children?: JSX.Element }) {
  return (
    <View class="absolute top-(--space-2) bottom-(--space-2) right-(--space-2) flex-row z-20">
      {props.handle}
      <View
        class="min-h-0 flex-col overflow-hidden rounded-(--radius-lg) border border-border bg-popover shadow-lg"
        style={{ width: props.width }}
        role="region"
        testID={props.testID}
        accessibilityLabel={props.accessibilityLabel}
      >
        {props.children}
      </View>
    </View>
  );
}

/** The minimized inspector: one small pill at the host's top right; pressing it opens the inspector. */
export function InspectorStrip(props: Testable & { onPress: () => void; tooltip?: string; children?: JSX.Element }) {
  return (
    <View class="absolute top-(--space-2) right-(--space-3) z-20">
      <View
        role="button"
        focusable
        class={cx("flex-row items-center gap-(--space-2) min-h-[28px] rounded-full border border-border bg-popover px-(--space-3) shadow-lg hover:bg-muted", transitionClass, focusRingClass)}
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

/** One fact on the strip: short text, an optional status dot and attention mark. */
export function StripFact(props: { text: string; dot?: Tone; attention?: boolean; testID?: string }) {
  return (
    <View class="flex-row items-center gap-(--space-1)" testID={props.testID}>
      <If when={props.dot}>{tone => <View class={cx("size-2 rounded-full", toneSolidClass[tone()])} accessibilityElementsHidden />}</If>
      <Text class={cx(textClass.xs, "tabular-nums text-foreground")} style={{ numberOfLines: 1 }}>{props.text}</Text>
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

/** The inspector's tabs: one row that scrolls sideways when the panel is narrow. */
export function InspectorTabs<T extends string>(props: {
  tabs: readonly InspectorTabItem<T>[]; value: T | null; onChange: (value: T) => void; accessibilityLabel: string; testID?: string;
}) {
  return (
    <Scroll horizontal class="flex-1 min-w-0">
      <View class="flex-row items-center gap-[2px]" role="tablist" accessibilityLabel={props.accessibilityLabel} testID={props.testID}>
        <Each of={props.tabs} key={t => t.value}>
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
                class={cx("relative flex-row items-center min-h-[28px] rounded-(--radius-sm) px-[7px]",
                  selected() ? "bg-muted" : "hover:bg-muted/60", transitionClass, focusRingClass)}
              >
                <Text class={cx(textClass.xs, "font-medium", selected() ? "text-foreground" : "text-muted-foreground")}>{tab().label}</Text>
                <If when={tab().attention}>
                  <View class="absolute right-[2px] top-[4px] size-[6px] rounded-full bg-primary" accessibilityElementsHidden />
                </If>
              </View>
            );
          }}
        </Each>
      </View>
    </Scroll>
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
        <Text class={cx(textClass.xs, "flex-1 font-semibold uppercase tracking-wide text-muted-foreground")} role="header">{props.title}</Text>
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
        <Text class={cx(textClass.xs, "text-center text-muted-foreground")}>{props.text}</Text>
      </If>
      {props.children}
    </View>
  );
}

/** The eight colors a bar's series take, in order. */
const SERIES = [
  "bg-space-tile-1", "bg-space-tile-2", "bg-space-tile-3", "bg-space-tile-4",
  "bg-space-tile-5", "bg-space-tile-6", "bg-primary", "bg-muted-foreground",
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
        <View class={cx("mt-[4px] size-[8px] shrink-0 rounded-[2px]", series(props.series ?? 0))} accessibilityElementsHidden />
      </If>
      <View class="flex-1 min-w-0 flex-col">
        <Text class={cx(textClass.xs, props.strong ? "font-semibold text-foreground" : "text-foreground")} style={{ numberOfLines: 1 }}>{props.label}</Text>
        <If when={props.hint}>
          <Text class={cx(textClass.xs, "text-muted-foreground")}>{props.hint}</Text>
        </If>
      </View>
      <Text class={cx(textClass.xs, "shrink-0 tabular-nums", props.strong ? "font-semibold text-foreground" : "text-muted-foreground")}>{props.value}</Text>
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
      <View class="pt-[1px]"><Glyph name={props.glyph} size={14} /></View>
      <View class="flex-1 min-w-0 flex-col">
        <Text class={cx(props.mono ? "font-mono" : "", textClass.xs, "text-foreground")} style={{ numberOfLines: props.lines ?? 1 }}>{props.title}</Text>
        <If when={props.detail}>
          <Text class={cx(textClass.xs, "text-muted-foreground")} style={{ numberOfLines: 2 }}>{props.detail}</Text>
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
          class={cx("flex-1 min-w-0 flex-row items-start gap-(--space-2) rounded-(--radius-sm) px-(--space-2) py-(--space-1) hover:bg-muted active:bg-muted", transitionClass, focusRingClass)}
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
            <If when={p().i > 0}><Text class={cx(textClass.xs, "text-muted-foreground")} accessibilityElementsHidden>/</Text></If>
            <If when={p().onPress} else={<Text class={cx(textClass.xs, "font-semibold text-foreground")}>{p().label}</Text>}>
              <Button class={cx("rounded-(--radius-sm) px-[2px] hover:bg-muted", focusRingClass)} onPress={() => p().onPress?.()} testID={p().testID}
                accessibilityLabel={`Open ${p().label}`}>
                <Text class={cx(textClass.xs, "text-accent-foreground")}>{p().label}</Text>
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
 * feature does with its navigations and downloads is its own: this only
 * passes them on.
 */
export function BrowserFrame(props: Testable & {
  src: string; viewRef?: (node: WebViewRef) => void; onNavigation?: (e: WebViewNavigation) => void;
  onDownload?: (e: WebViewDownload) => void; onError?: (e: { message: string; code?: string }) => void;
}) {
  return (
    <WebView
      class="flex-1 min-h-0 bg-background"
      src={props.src}
      incognito
      ref={props.viewRef}
      onNavigationStateChange={props.onNavigation}
      onLoad={props.onNavigation}
      onLoadStart={props.onNavigation}
      onDownload={props.onDownload}
      onError={props.onError}
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel}
    />
  );
}
