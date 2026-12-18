// App chrome primitives: icons, the modal frame, brand marks, the provider
// picker and the search box. Like ./primitives, feature code passes only
// semantic props; every class and color decision lives here or in
// theme/theme.json.
//
// Icons are Lucide glyphs (./icons, ISC, ./icons/LICENSE-lucide.txt),
// monochrome templates tinted with theme tokens, so they follow light and
// dark. Provider marks are bundled monochrome SVGs from
// @lobehub/icons-static-svg 1.105.0 (MIT; ./icons/LICENSE-brand-marks.txt),
// tinted with the theme's foreground, shown only beside the provider's own
// name; any other provider gets a lettermark. Nothing is fetched at runtime.

import { Image, Overlay, Scroll, Text, View, cleanup, colorScheme, effect, keymap, reduceMotion, signal, token, untracked, windowSize } from "nsh";
import type { ImageAsset, InputRef, JSX, ViewRef } from "nsh";
import { Button, ContextMenu, Dialog, Input, Menu, MenuItem, MenuSeparator, Select } from "nsh/base";
import type { ActionsMenuItem } from "./primitives";
import agentIcon from "./icons/agent.svg";
import appearanceIcon from "./icons/appearance.svg";
import archiveIcon from "./icons/archive.svg";
import archiveRestoreIcon from "./icons/archive-restore.svg";
import bellIcon from "./icons/bell.svg";
import bellOffIcon from "./icons/bell-off.svg";
import chatIcon from "./icons/chat.svg";
import fileIcon from "./icons/file.svg";
import globeIcon from "./icons/inspector/globe.svg";
import libraryIcon from "./icons/library.svg";
import metroIcon from "./icons/metro.svg";
import metroHorizontal from "./icons/metro-horizontal.svg";
import panelLeftIcon from "./icons/panel-left.svg";
import panelRightIcon from "./icons/panel-right.svg";
import moreIcon from "./icons/more.svg";
import sendIcon from "./icons/send.svg";
import checkIcon from "./icons/check.svg";
import chevronDownIcon from "./icons/chevron-down.svg";
import chevronRightIcon from "./icons/chevron-right.svg";
import clockIcon from "./icons/clock.svg";
import closeIcon from "./icons/close.svg";
import copyIcon from "./icons/copy.svg";
import pencilIcon from "./icons/pencil.svg";
import deviceIcon from "./icons/device.svg";
import hashIcon from "./icons/hash.svg";
import logoutIcon from "./icons/logout.svg";
import micIcon from "./icons/mic.svg";
import personIcon from "./icons/person.svg";
import plusIcon from "./icons/plus.svg";
import providersIcon from "./icons/providers.svg";
import routingIcon from "./icons/routing.svg";
import runnerIcon from "./icons/runner.svg";
import searchIcon from "./icons/search.svg";
import serverIcon from "./icons/server.svg";
import settingsIcon from "./icons/settings.svg";
import threadIcon from "./icons/thread.svg";
import trashIcon from "./icons/trash.svg";
import volumeIcon from "./icons/volume.svg";
import brandOpenai from "./icons/brand-openai.svg";
import brandAnthropic from "./icons/brand-anthropic.svg";
import brandGemini from "./icons/brand-gemini.svg";
import brandEmbeddinggemma from "./icons/brand-embeddinggemma.svg";
import brandAzureOpenai from "./icons/brand-azure-openai.svg";
import brandDeepseek from "./icons/brand-deepseek.svg";
import brandGroq from "./icons/brand-groq.svg";
import brandTogether from "./icons/brand-together.svg";
import brandHuggingface from "./icons/brand-huggingface.svg";
import brandMistral from "./icons/brand-mistral.svg";
import brandOpenrouter from "./icons/brand-openrouter.svg";
import brandVenice from "./icons/brand-venice.svg";
import brandZai from "./icons/brand-zai.svg";
import brandMinimax from "./icons/brand-minimax.svg";
import brandMoonshot from "./icons/brand-moonshot.svg";
import brandXiaomimimo from "./icons/brand-xiaomimimo.svg";
import brandCohere from "./icons/brand-cohere.svg";
import brandOllama from "./icons/brand-ollama.svg";
import brandOpencode from "./icons/brand-opencode.svg";
import brandXai from "./icons/brand-xai.svg";
import brandSystemone from "./icons/brand-systemone.svg";
import { colorBrandLogo } from "./brandColor";
import {
  controlEdgeClass,
  controlHeightClass,
  cx,
  disabledClass,
  focusRingClass,
  popoverClass,
  popoverDangerLabelClass,
  popoverItemClass,
  popoverLabelClass,
  popoverMotion,
  selectSearchClass,
  spaceTileFor,
  textClass,
  toneSolidClass,
  toneSurfaceClass,
  toneTextClass,
  tooltipClass,
  transitionClass,
} from "./tokens";
import type { Tone } from "./tokens";
import { settingsPanel } from "./panels";
import { ResizeHandle } from "./resize";
import { iconChoice } from "./iconChoices";

type Testable = { testID?: string; accessibilityLabel?: string };

// ---------------------------------------------------------------- icons

// The one map of the app's icon names. Any feature may use any name here;
// a glyph only one screen draws can stay a local import beside it.
const ICONS = {
  agent: agentIcon,
  appearance: appearanceIcon,
  archive: archiveIcon,
  "archive-restore": archiveRestoreIcon,
  bell: bellIcon,
  "bell-off": bellOffIcon,
  chat: chatIcon,
  check: checkIcon,
  "chevron-down": chevronDownIcon,
  "chevron-left": chevronRightIcon,
  "chevron-up": chevronDownIcon,
  "chevron-right": chevronRightIcon,
  clock: clockIcon,
  close: closeIcon,
  copy: copyIcon,
  pencil: pencilIcon,
  device: deviceIcon,
  file: fileIcon,
  globe: globeIcon,
  hash: hashIcon,
  library: libraryIcon,
  logout: logoutIcon,
  metro: metroIcon,
  mic: micIcon,
  more: moreIcon,
  "panel-left": panelLeftIcon,
  "panel-right": panelRightIcon,
  person: personIcon,
  plus: plusIcon,
  providers: providersIcon,
  routing: routingIcon,
  runner: runnerIcon,
  search: searchIcon,
  send: sendIcon,
  server: serverIcon,
  settings: settingsIcon,
  thread: threadIcon,
  trash: trashIcon,
  volume: volumeIcon,
} as const;

export type IconName = keyof typeof ICONS;
export type IconColor = "default" | "muted" | "sidebar" | "sidebar-active" | "sidebar-indicator" | "accent" | "danger" | "on-primary";

const ICON_TOKEN = {
  default: "foreground",
  muted: "muted-foreground",
  sidebar: "sidebar-foreground",
  "sidebar-active": "sidebar-accent-foreground",
  "sidebar-indicator": "sidebar-indicator",
  accent: "accent-foreground",
  danger: "destructive",
  "on-primary": "primary-foreground",
} as const;

/** A decorative icon: screen readers skip it; say what it means in the control's label. */
export function Icon(props: { name: IconName; color?: IconColor; size?: 12 | 14 | 16 | 20; testID?: string; tile?: boolean }) {
  const size = () => props.size ?? 16;
  return (
    <Image
      testID={props.testID}
      src={ICONS[props.name]}
      fadeDuration={0}
      style={{
        width: size(),
        height: size(),
        tintColor: token(props.tile ? "space-tile-foreground" : ICON_TOKEN[props.color ?? "muted"]),
        transform: props.name === "chevron-up" || props.name === "chevron-left" ? [{ rotate: "180deg" }] : undefined,
      }}
      accessibilityElementsHidden
    />
  );
}

/** Render stored icons, including the short text allowed by older Page editors. */
export function IconMark(props: { value?: string | null; fallback?: IconName; initial?: string; color?: IconColor; size?: 14 | 16 | 20; tile?: boolean }) {
  const named = () => iconChoice(props.value)?.glyph;
  const text = () => props.value && !props.value.startsWith("metro:") ? props.value : props.initial;
  return <If when={named()} else={
    <If when={text()} else={<If when={props.fallback}>{name => <Icon name={name()} size={props.size} color={props.color} />}</If>}>
      <Text accessibilityElementsHidden class={cx(
        props.tile && "font-semibold text-space-tile-foreground",
        props.size === 14 ? textClass.xs : props.size === 20 ? textClass.md : textClass.sm,
      )} style={{ numberOfLines: 1, ...(!props.tile && { color: token(ICON_TOKEN[props.color ?? "default"]) }) }}>{text()}</Text>
    </If>
  }>
    {name => <Icon name={name()} size={props.size} color={props.color ?? "default"} tile={props.tile} />}
  </If>;
}

const focusRing = focusRingClass;

/** A square button with only an icon. `accessibilityLabel` is required: it is all a screen reader hears. */
export function IconButton(props: { icon: IconName; accessibilityLabel: string; onPress: () => void; testID?: string; disabled?: boolean; tooltip?: string; viewRef?: (node: ViewRef) => void }) {
  return (
    <Button
      ref={props.viewRef}
      class={cx("items-center justify-center size-[32px] rounded-(--radius-md) hover:bg-muted active:bg-muted", transitionClass, disabledClass, focusRing)}
      onPress={props.onPress}
      disabled={props.disabled}
      accessibilityLabel={props.accessibilityLabel}
      testID={props.testID}
      tooltip={props.tooltip ? <Text class={tooltipClass}>{props.tooltip}</Text> : undefined}
    >
      <Icon name={props.icon} color="muted" />
    </Button>
  );
}

/** Kept outside the panel it controls: one target to collapse and restore,
 * including when navigating with a keyboard or a screen reader. Icon only:
 * what it does (and `status`, such as "1 active") is its tooltip and
 * accessible name; `attention` adds a small dot on the icon. */
export function PanelToggle(props: {
  side: "left" | "right"; expanded: boolean; name: string; status?: string; attention?: boolean;
  shortcut?: "B" | "Shift+B"; testID: string; onPress: () => void;
}) {
  const label = () => `${props.expanded ? "Hide" : "Show"} ${props.name}${props.status ? `, ${props.status}` : ""}`;
  const shortcut = () => props.shortcut ? ` (${keymap.label("mod+" + props.shortcut.toLowerCase())})` : "";
  return (
    <View role="button" focusable class={cx("relative shrink-0 size-[32px] items-center justify-center rounded-(--radius-md) hover:bg-muted", transitionClass, focusRing)}
      testID={props.testID} accessibilityLabel={label()} accessibilityState={{ expanded: props.expanded }}
      tooltip={<Text class={tooltipClass}>{label() + shortcut()}</Text>} onPress={props.onPress}>
      <Icon name={props.side === "left" ? "panel-left" : "panel-right"} color={props.expanded ? "default" : "muted"} size={20} />
      <If when={props.attention}>
        <View class="absolute right-[6px] top-[6px] size-[7px] rounded-full bg-primary border border-background" accessibilityElementsHidden testID={`${props.testID}-attention`} />
      </If>
    </View>
  );
}

// ---------------------------------------------------------------- rail

/** The first letter or digit in the Space's name is its default mark. */
export function spaceInitial(name: string): string {
  const ch = [...name.trim()].find(c => /[\p{L}\p{N}]/u.test(c));
  return (ch ?? "#").toLocaleUpperCase();
}

/** A Space's rounded letter tile; its color comes from `seed` (the Space's id), the same every time. */
export function SpaceTile(props: { initial: string; seed: string; size?: "sm" | "md"; mark?: string | null }) {
  const md = () => props.size === "md";
  return (
    <View class={cx("items-center justify-center", md() ? "size-[28px] rounded-(--radius-md)" : "size-[20px] rounded-(--radius-sm)", spaceTileFor(props.seed))} accessibilityElementsHidden>
      <IconMark value={props.mark} initial={props.initial} tile size={md() ? 16 : 14} />
    </View>
  );
}


/**
 * One place in a collapsed panel's icon rail: an icon, a letter tile (a
 * Space's initial) or any small picture (`content`, an avatar). Its name is
 * the tooltip and all a screen reader hears; `selected` takes the accent.
 */
export function RailButton(props: {
  label: string;
  selected?: boolean;
  onPress: () => void;
  icon?: IconName;
  /** A letter tile instead of an icon (a Space), its color fixed by `seed`. */
  initial?: string;
  mark?: string | null;
  seed?: string;
  /** Any small picture instead (an avatar). */
  content?: JSX.Element;
  testID?: string;
  /** A quiet attention dot; give its meaning in words ("Update available"). */
  dot?: string;
  dotTestID?: string;
  /** Its own actions on a secondary click (a Space's settings); the tooltip says so. */
  menu?: readonly ActionsMenuItem[];
}) {
  const tooltip = () => [props.label, props.dot, props.menu?.length ? "right-click for more" : undefined].filter(Boolean).join(" · ");
  const button = (
    <Button
      class={cx(
        "relative items-center justify-center size-[40px] shrink-0 rounded-(--radius-md)",
        transitionClass,
        focusRing,
        props.selected ? "bg-sidebar-accent" : "hover:bg-sidebar-hover active:bg-sidebar-hover",
      )}
      selected={props.selected}
      onPress={props.onPress}
      testID={props.testID}
      accessibilityLabel={props.dot ? `${props.label}, ${props.dot}` : props.label}
      tooltip={<Text class={tooltipClass}>{tooltip()}</Text>}
    >
      {/* The selected place: an accent bar at the rail's edge, as in the open sidebar. */}
      <If when={props.selected}>
        <View class="absolute left-[-8px] top-[10px] bottom-[10px] w-[2px] rounded-full bg-sidebar-indicator" accessibilityElementsHidden />
      </If>
      <If
        when={props.content}
        else={
          <If
            when={props.initial}
            else={<Icon name={props.icon ?? "more"} color={props.selected ? "sidebar-active" : "muted"} size={20} />}
          >
            {(letter) => <SpaceTile initial={letter()} seed={props.seed ?? letter()} mark={props.mark} size="md" />}
          </If>
        }
      >
        {props.content}
      </If>
      <If when={props.dot}>
        <View class="absolute right-[5px] top-[5px] size-[7px] rounded-full bg-sidebar-indicator border border-sidebar" accessibilityElementsHidden
          testID={props.dotTestID ?? (props.testID ? `${props.testID}:dot` : undefined)} />
      </If>
    </Button>
  );
  return (
    <If when={props.menu?.length ? props.menu : null} else={button}>
      {(items) => (
        <ContextMenu popupClass={cx(popoverClass, "min-w-[180px]")} popupStartingClass={popoverMotion.starting} popupEndingClass={popoverMotion.ending} trigger={button}>
          <Each of={[...items()]} key={(item) => item.id}>
            {(item) => (
              <>
              <If when={item().destructive && items()[0]?.id !== item().id}><MenuSeparator class="my-[4px] h-px bg-border" /></If>
              <MenuItem class={popoverItemClass} disabled={item().disabled} onSelect={() => item().onPress()} testID={item().id}>
                <Text class={cx(textClass.sm, item().destructive ? popoverDangerLabelClass : popoverLabelClass)}>{item().label}</Text>
              </MenuItem>
              </>
            )}
          </Each>
        </ContextMenu>
      )}
    </If>
  );
}

/** Separates groups in a collapsed icon rail without adding a focus stop. */
export function RailDivider() {
  return <View class="w-[24px] h-px shrink-0 my-(--space-1) bg-sidebar-border" accessibilityElementsHidden />;
}

// ---------------------------------------------------------------- brand

/** A single tinted silhouette and wordmark, with one accessible name. */
export function MetroMark(props: { size?: "sm" | "lg"; symbolOnly?: boolean }) {
  // Whole, even heights, as the header's 36-point controls have: centred in
  // the same band they round to the same rows (no half-pixel drift). The
  // symbol alone is 16 high in the 56-wide icon rail (size "sm"), else 24.
  const height = () => props.symbolOnly ? (props.size === "sm" ? 16 : 24) : props.size === "lg" ? 34 : 24;
  const width = () => height() * (props.symbolOnly ? 200 : 498) / 96;
  return (
    <Image
      src={props.symbolOnly ? metroIcon : metroHorizontal}
      fadeDuration={0}
      accessibilityLabel="Metro"
      style={{ width: width(), height: height(), tintColor: token("foreground") }}
      testID="metro-mark"
    />
  );
}

// ---------------------------------------------------------------- account menu

/** One account action: `ActionsMenuItem`'s shape (./primitives), plus an icon. */
export type AccountMenuItem = {
  /** Its testID. */
  id: string;
  label: string;
  onPress: () => void;
  icon?: IconName;
  /** Ends something (Sign out): the danger colour, last, after a line. */
  destructive?: boolean;
  disabled?: boolean;
  /** A heading shown above the first item of each group (Workspaces); headings aren't items. */
  group?: string;
  /** One of a set of places, the one the user is in now: a check, and screen readers say "checked". */
  checked?: boolean;
  /** A quiet second line (an address). */
  detail?: string;
};

/**
 * Who is signed in, where: a picture, a name and one quiet line (the
 * server), pressed to open a menu of account actions. The trigger carries
 * `testID`; each item its own `id`. `note` is a short line above the items
 * (the user's ID), not an action.
 */
export function AccountMenu(props: {
  testID?: string;
  accessibilityLabel: string;
  avatar: JSX.Element;
  name: string;
  detail: string;
  detailIcon?: IconName;
  /**
   * The connection to the server, beside `detail`: a dot in `tone`, `text`
   * after it only when there is something to say (Reconnecting), and the
   * whole status (`label`) as its tooltip.
   */
  status?: { tone: Tone; label: string; text?: string; testID?: string };
  /** Only the avatar, for an icon rail; the name and server are its tooltip. */
  compact?: boolean;
  note?: string;
  items: readonly AccountMenuItem[];
}) {
  const plain = () => props.items.filter((i) => !i.destructive);
  const ending = () => props.items.filter((i) => i.destructive);
  const still = () => reduceMotion();
  const dot = (s: { tone: Tone; label: string; testID?: string }, extra?: string) => (
    <View class={cx("size-2 shrink-0 rounded-full", toneSolidClass[s.tone], extra)} testID={s.testID} accessibilityLabel={s.label} />
  );
  return (
    <Menu
      placement="top"
      align="start"
      offset={6}
      popupClass={cx(popoverClass, "min-w-[232px]")}
      popupStartingClass={still() ? undefined : popoverMotion.starting}
      popupEndingClass={still() ? undefined : popoverMotion.ending}
      backdropClass="bg-scrim/40"
      trigger={
        <If
          when={props.compact}
          else={
            <View
              class={cx(
                // The card step on the sidebar, with no shadow: a row, not an island.
                "flex-row items-center gap-(--space-2) rounded-(--radius-lg) border border-sidebar-border/70 bg-sidebar-card px-(--space-3) py-[9px] hover:bg-sidebar-hover active:bg-sidebar-hover",
                transitionClass,
                focusRing,
              )}
              focusable
              testID={props.testID}
              accessibilityLabel={props.accessibilityLabel}
            >
              {props.avatar}
              <View class="flex-1 min-w-0 flex-col">
                <Text class={cx(textClass.sm, "font-semibold text-sidebar-foreground")} style={{ numberOfLines: 1 }}>
                  {props.name}
                </Text>
                <View class="flex-row items-center gap-[4px] min-w-0">
                  <If when={props.detailIcon}>{(name) => <Icon name={name()} color="muted" size={12} />}</If>
                  <Text class={cx("shrink min-w-0", textClass.xs, "text-muted-foreground")} style={{ numberOfLines: 1 }}>
                    {props.detail}
                  </Text>
                  <If when={props.status}>
                    {(s) => (
                      <View class="flex-row items-center gap-[4px] shrink-0" tooltip={<Text class={tooltipClass}>{s().label}</Text>}>
                        {dot(s())}
                        <If when={s().text}>
                          {(t) => <Text class={cx(textClass.xs, toneTextClass[s().tone])} style={{ numberOfLines: 1 }}>{t()}</Text>}
                        </If>
                      </View>
                    )}
                  </If>
                  <View class="flex-1" />
                </View>
              </View>
              <Icon name="more" color="muted" />
            </View>
          }
        >
          <View
            class={cx("relative items-center justify-center size-[40px] rounded-(--radius-md) hover:bg-sidebar-hover active:bg-sidebar-hover", transitionClass, focusRing)}
            focusable
            testID={props.testID}
            accessibilityLabel={props.accessibilityLabel}
            tooltip={<Text class={tooltipClass}>{[props.name, props.detail, props.status?.label].filter(Boolean).join(" · ")}</Text>}
          >
            {props.avatar}
            <If when={props.status}>{(s) => dot(s(), "absolute right-[5px] bottom-[5px] border border-sidebar")}</If>
          </View>
        </If>
      }
    >
      <If when={props.note}>
        <Text class={cx("px-(--space-2) pt-[4px] pb-[6px] font-mono text-muted-foreground", textClass.xs)} style={{ numberOfLines: 1 }}>
          {props.note}
        </Text>
      </If>
      <Each of={plain()} key={(i) => i.id}>
        {(item, index) => (
          <>
            <If when={item().group && item().group !== plain()[index() - 1]?.group ? item().group : null}>
              {(g) => (
                <>
                  <If when={index() > 0}>
                    <MenuSeparator class="my-[4px] h-px bg-border" />
                  </If>
                  <Text class={cx("px-(--space-2) pt-[4px] pb-[2px] font-semibold text-muted-foreground", textClass.xs)} role="header">
                    {g()}
                  </Text>
                </>
              )}
            </If>
            <If when={index() > 0 && !item().group && plain()[index() - 1]?.group}>
              <MenuSeparator class="my-[4px] h-px bg-border" />
            </If>
            <AccountEntry item={item()} />
          </>
        )}
      </Each>
      <If when={plain().length > 0 && ending().length > 0}>
        <MenuSeparator class="my-[4px] h-px bg-border" />
      </If>
      <Each of={ending()} key={(i) => i.id}>
        {(item) => <AccountEntry item={item()} />}
      </Each>
    </Menu>
  );
}

function AccountEntry(props: { item: AccountMenuItem }) {
  const checkable = () => props.item.checked !== undefined;
  return (
    <MenuItem
      class={cx("flex-row items-center gap-(--space-2)", popoverItemClass)}
      testID={props.item.id}
      disabled={props.item.disabled}
      checked={checkable() ? !!props.item.checked : undefined}
      role={checkable() ? "menuitemradio" : undefined}
      accessibilityLabel={props.item.detail ? `${props.item.label}, ${props.item.detail}` : props.item.label}
      onSelect={() => props.item.onPress()}
    >
      <If when={props.item.icon}>{(name) => <Icon name={name()} color={props.item.destructive ? "danger" : "muted"} />}</If>
      <View class="flex-1 min-w-0 flex-col">
        <Text class={cx(textClass.sm, props.item.checked && "font-semibold", props.item.destructive ? popoverDangerLabelClass : popoverLabelClass)} style={{ numberOfLines: 1 }}>
          {props.item.label}
        </Text>
        <If when={props.item.detail}>
          <Text class={cx(textClass.xs, "text-muted-foreground")} style={{ numberOfLines: 1 }}>
            {props.item.detail}
          </Text>
        </If>
      </View>
      <If when={props.item.checked}>
        <Icon name="check" color="accent" size={14} />
      </If>
    </MenuItem>
  );
}

/**
 * A saved server on the connect screen: its name, its address, and a quiet
 * note (signed in this session). Pressing it chooses it.
 */
export function SavedServerChoice(props: Testable & { name: string; address: string; note?: string; selected: boolean; onPress: () => void }) {
  return (
    <Button
      class={cx(
        "flex-row items-center gap-(--space-3) rounded-(--radius-sm) border px-(--space-3) py-[8px] hover:bg-muted",
        transitionClass,
        focusRing,
        props.selected ? "border-ring bg-accent" : "border-border bg-card",
      )}
      selected={props.selected}
      onPress={props.onPress}
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel ?? `${props.name}, ${props.address}${props.note ? `, ${props.note}` : ""}`}
    >
      <Icon name="server" color="muted" />
      <View class="flex-1 min-w-0 flex-col">
        <Text class={cx(textClass.sm, "font-semibold text-foreground")} style={{ numberOfLines: 1 }}>
          {props.name}
        </Text>
        <Text class={cx(textClass.xs, "font-mono text-muted-foreground")} style={{ numberOfLines: 1 }}>
          {props.address}
        </Text>
      </View>
      <If when={props.note}>
        <Text class={cx(textClass.xs, "text-tone-success-foreground")}>{props.note}</Text>
      </If>
    </Button>
  );
}

// ---------------------------------------------------------------- responsive

/** The window is narrow: panels stack, side navigation turns into tabs. */
export const compactWidth = () => windowSize().width < 900;

/** The scrim under a modal layer: darker in dark (55%) than in light (35%), where the canvas is already bright. */
export const scrimClass = () => (colorScheme() === "light" ? "bg-scrim/35" : "bg-scrim/55");

// ---------------------------------------------------------------- top bar

/** The main pane's header row is this wide (points); 0 before its first layout. */
const barWidth = signal(0);
export const topBarWidth = () => barWidth();

/** A collapsed search box is open across the whole header row. */
const searchOpen = signal(false);
/** The header's search shows as one icon until pressed (the header row is narrow). */
const searchCollapsed = signal(false);

/**
 * The main pane's one header row (48 high, divided from the content by the
 * hairline): `leading` (the navigation toggle), an optional `title` (a
 * room's breadcrumb, a Chat thread's name), the `search` box, and
 * `trailing` actions. The title gives way before the actions, so they (the
 * inspector toggle among them) never leave the row. Narrower than
 * `collapseSearchBelow`, the search box turns into one icon button (the
 * first thing to collapse); pressed, or with mod+k, it opens across the
 * whole row until Escape or its Close. Alone (no title, no actions) the box
 * stays on the pane's centreline, at most 560 wide.
 */
export function AppTopBar(props: Testable & {
  leading: JSX.Element; title?: JSX.Element; trailing?: JSX.Element; search: JSX.Element; collapseSearchBelow: number;
}) {
  const leadingWidth = signal(0);
  const split = () => !!(props.title || props.trailing);
  const collapsed = () => barWidth() > 0 && barWidth() < props.collapseSearchBelow;
  effect(() => {
    const c = collapsed();
    untracked(() => {
      searchCollapsed.set(c);
      if (!c) searchOpen.set(false);
    });
  });
  cleanup(() => { searchCollapsed.set(false); searchOpen.set(false); });
  // The collapsed search, open: it takes the whole row.
  const over = () => collapsed() && searchOpen();
  return (
    <View
      class="flex-row items-center shrink-0 h-(--header-height) gap-(--space-2) px-(--space-3) border-b border-border bg-background"
      testID={props.testID}
      onLayout={(e) => barWidth.set(Math.round(e.bounds.size.width))}
    >
      <View class={cx("shrink-0 flex-row items-center", over() && "hidden")} onLayout={(e) => leadingWidth.set(e.bounds.size.width)}
        accessibilityElementsHidden={over()}>
        {props.leading}
      </View>
      <If when={props.title}>
        <View class={cx("flex-row items-center overflow-hidden", collapsed() ? "flex-1 min-w-0" : "shrink min-w-[96px] max-w-[45%]", over() && "hidden")}
          accessibilityElementsHidden={over()}>
          {props.title}
        </View>
      </If>
      {/* One tree whatever the width, so the box keeps its focus as the place changes. */}
      <View class={cx("flex-row items-center", collapsed() && !over() ? "shrink-0" : "flex-1 min-w-0 justify-center", split() && !collapsed() && "px-(--space-2)")}>
        <View class={cx("flex-row items-center", collapsed() && !over() ? "" : "flex-1 min-w-0 max-w-[560px]")}>{props.search}</View>
      </View>
      <If when={collapsed() && !over() && !props.title}><View class="flex-1" /></If>
      <View class={cx("shrink-0 flex-row items-center gap-(--space-1)", over() && "hidden")} accessibilityElementsHidden={over() || !split()}
        style={split() || collapsed() ? undefined : { width: leadingWidth() }}>
        {props.trailing}
      </View>
    </View>
  );
}

/** Tight header: quiet facts leave the row and labelled buttons keep only their icons (main pane narrower than 800). */
export const headerTight = () => barWidth() > 0 && barWidth() < 800;
/** Very tight header (a phone): the breadcrumb keeps only the place itself. */
export const headerMinimal = () => barWidth() > 0 && barWidth() < 560;

/**
 * A place's title in the header row: `parent` (a Space: its `lead` tile
 * and name, muted) › the place itself (`icon`, `title`, a heading). Both
 * shrink on one line: the parent keeps at least 72 points and takes at most
 * 40% of the row, the place the rest, so neither turns into a bare "…".
 * `tight` (a tight header) keeps only the parent's tile, its name in the
 * tile's tooltip and accessible label; `minimal` leaves the parent out.
 * `after` sits at the end (a thread's link back to its parent room).
 */
export function PlaceTitle(props: Testable & {
  lead?: JSX.Element; parent?: string; parentTooltip?: string;
  icon?: JSX.Element; title: string; titleTestID?: string; titleTooltip?: string;
  after?: JSX.Element; minimal?: boolean; tight?: boolean;
}) {
  const tip = (t?: string) => (t ? <Text class={tooltipClass}>{t}</Text> : undefined);
  // Tight with a tile: the tile alone stands for the parent. Without a tile, the name stays.
  const tileOnly = () => !!props.tight && !!props.lead;
  return (
    <View class="flex-1 min-w-0 flex-row items-center gap-(--space-2)" testID={props.testID}>
      <If when={!props.minimal && props.parent !== undefined}>
        <If when={props.lead}>
          <View class="shrink-0" testID={props.testID ? `${props.testID}:parent-tile` : undefined}
            accessibilityLabel={tileOnly() ? props.parent : undefined}
            tooltip={tileOnly() ? tip(props.parentTooltip ? `${props.parent} · ${props.parentTooltip}` : props.parent) : undefined}>
            {props.lead}
          </View>
        </If>
        <If when={!tileOnly()}>
          <Text class={cx(textClass.md, "min-w-[72px] max-w-[40%] text-muted-foreground")} style={{ numberOfLines: 1, flexShrink: 1 }}
            tooltip={tip(props.parentTooltip)} testID={props.testID ? `${props.testID}:parent` : undefined}>
            {props.parent}
          </Text>
        </If>
        <Text class={cx(textClass.md, "shrink-0 text-muted-foreground")} accessibilityElementsHidden>›</Text>
      </If>
      <If when={props.icon}><View class="shrink-0">{props.icon}</View></If>
      <Text class={cx(textClass.md, "min-w-[48px] font-semibold text-foreground")} style={{ numberOfLines: 1, flexShrink: 1 }}
        role="header" testID={props.titleTestID} tooltip={tip(props.titleTooltip)}>
        {props.title}
      </Text>
      {props.after}
    </View>
  );
}

/** A quiet status in the header row: a dot in `tone` and short words; `text` in full is its tooltip. */
export function HeaderStatus(props: Testable & { tone: Tone; text: string; tooltip?: string }) {
  return (
    <View class="shrink-0 flex-row items-center gap-(--space-1) px-(--space-2)" testID={props.testID}
      accessibilityLabel={props.accessibilityLabel ?? props.text}
      tooltip={props.tooltip ? <Text class={tooltipClass}>{props.tooltip}</Text> : undefined}>
      <View class={cx("size-2 rounded-full", toneSolidClass[props.tone])} accessibilityElementsHidden />
      <Text class={cx(textClass.sm, "text-muted-foreground")} style={{ numberOfLines: 1 }}>{props.text}</Text>
    </View>
  );
}

/**
 * The header's Members button: up to three overlapping pictures and the
 * count (`count`; while it isn't known, the word "Members"), or just the
 * people icon when `compact`. Its accessible name says the count.
 */
export function MembersButton(props: Testable & {
  pictures?: readonly JSX.Element[]; count?: number | null; compact?: boolean; onPress: () => void; tooltip?: string;
}) {
  const known = () => typeof props.count === "number";
  const label = () => props.accessibilityLabel ?? (known() ? `Members, ${props.count} ${props.count === 1 ? "person" : "people"}` : "Members");
  return (
    <Button
      class={cx("shrink-0 flex-row items-center gap-(--space-2) h-[32px] rounded-(--radius-md) hover:bg-muted active:bg-muted",
        props.compact ? "w-[32px] justify-center" : "px-(--space-2)", transitionClass, focusRing)}
      onPress={props.onPress}
      testID={props.testID}
      accessibilityLabel={label()}
      tooltip={<Text class={tooltipClass}>{props.tooltip ?? label()}</Text>}
    >
      <If when={!props.compact && known() && props.pictures?.length} else={<Icon name="person" color="muted" size={props.compact ? 20 : 16} />}>
        <View class="flex-row items-center" accessibilityElementsHidden>
          <Each of={[...(props.pictures ?? [])].slice(0, 3).map((p, i) => ({ p, i }))} key={(x) => String(x.i)}>
            {(x) => <View class="rounded-full border-2 border-background" style={x().i > 0 ? { marginLeft: -6 } : undefined}>{x().p}</View>}
          </Each>
        </View>
      </If>
      <If when={!props.compact}>
        <Text class={cx(textClass.sm, "font-medium text-foreground tabular-nums")} style={{ numberOfLines: 1 }}>
          {known() ? String(props.count) : "Members"}
        </Text>
      </If>
    </Button>
  );
}

// ---------------------------------------------------------------- modal

/** How many `Modal`s are open: the app's shortcuts leave the page under one alone. */
const openModals = signal(0);
/** A `Modal` is open over the app. */
export const modalOpen = () => openModals() > 0;

/**
 * A large modal over the app, in its own native layer: it takes the keyboard
 * focus and gives it back as it closes. Escape and the backdrop normally
 * dismiss it; a guarded modal lets the caller decide. A compact window
 * gets a narrower margin. With reduced motion it appears without a fade.
 */
export function Modal(props: Testable & {
  open: boolean; title: string; onClose: () => void; children?: JSX.Element; size?: "large" | "compact" | "form" | "full-height";
  /** Report a dismissal attempt without closing natively, e.g. to review unsaved edits. */
  guardDismiss?: boolean;
}) {
  effect(() => {
    if (!props.open) return;
    openModals.set(untracked(openModals) + 1);
    return () => openModals.set(untracked(openModals) - 1);
  });
  const size = () => {
    const w = windowSize();
    const margin = compactWidth() ? 16 : 48;
    // A compact modal (a short form, a question) is as tall as its content.
    if (props.size === "compact") return { width: Math.max(300, Math.min(460, w.width - margin)), maxHeight: w.height - margin };
    if (props.size === "full-height") return { width: Math.max(320, w.width - 16), height: w.height - 16 };
    if (props.size === "form") return { width: Math.max(300, Math.min(960, w.width - (compactWidth() ? margin : 96))), height: Math.min(720, w.height - (compactWidth() ? margin : 96)) };
    return { width: Math.max(320, Math.min(1080, w.width - margin)), height: Math.max(360, Math.min(800, w.height - margin)) };
  };
  return (
    <Dialog
      open={props.open}
      animation={reduceMotion() ? "none" : "fade"}
      accessibilityLabel={props.title}
      testID={props.testID}
      backdropTestID={props.testID ? `${props.testID}-backdrop` : undefined}
      closeOnEscape={props.guardDismiss ? false : undefined}
      closeOnBackdropPress={props.guardDismiss ? false : undefined}
      closeOnSwipe={props.guardDismiss ? false : undefined}
      onCancel={props.guardDismiss ? () => props.onClose() : undefined}
      onOpenChange={(e) => {
        if (!e.open && !props.guardDismiss) props.onClose();
      }}
      backdropClass={scrimClass()}
      class="m-auto flex-col overflow-hidden rounded-(--radius-xl) border border-border bg-background shadow-2xl"
      style={size()}
    >
      {props.children}
    </Dialog>
  );
}

/** The side navigation of a modal (Settings' sections). */
export function ModalNav(props: Testable & { children?: JSX.Element }) {
  return (
    <>
      <View class="shrink-0 min-h-0 flex-col bg-sidebar border-r border-sidebar-border" style={{ width: settingsPanel.width() }}
        testID={props.testID} accessibilityLabel={props.accessibilityLabel} role="tablist">
        <Scroll class="flex-1 min-h-0">
          <View class="flex-col gap-(--space-1) px-(--space-2) py-(--space-3)">{props.children}</View>
        </Scroll>
      </View>
      {/* One width for every modal's sections (Settings, Space settings). */}
      <ResizeHandle panel={settingsPanel} edge="end" name="sections" testID={props.testID ? `${props.testID}-resize` : undefined} />
    </>
  );
}

/** Heading before a group of modal tabs. Compact tabs stay in one wrapping row without headings. */
export function ModalNavSection(props: Testable & { label: string; compact?: boolean; divided?: boolean }) {
  return (
    <If when={!(props.compact ?? compactWidth())}>
      <View class={cx("shrink-0 flex-col mx-(--space-1) px-(--space-2) pt-(--space-1)", props.divided && "border-t border-sidebar-border mt-(--space-1)")}>
        <Text class={cx(textClass.sm, "font-medium text-muted-foreground")} role="header"
          testID={props.testID} accessibilityLabel={props.accessibilityLabel ?? props.label} style={{ numberOfLines: 1 }}>
          {props.label}
        </Text>
      </View>
    </If>
  );
}

/** One section of a modal's navigation: a tab, side by side or (compact) in a row. */
export function ModalTab(props: Testable & { label: string; icon: IconName; selected: boolean; onPress: () => void; compact?: boolean; dot?: string }) {
  const label = () => props.accessibilityLabel ?? props.label;
  return (
    <Button
      class={cx(
        // As the main sidebar's rows (NavItem): a neutral fill with a 2-point blue rail at its start, the same insets.
        "relative flex-row items-center gap-(--space-2) rounded-(--radius-md) px-(--space-3)",
        transitionClass,
        focusRing,
        // 32px rows in the side nav; the compact row of tabs keeps its own height.
        props.compact ? "py-[6px]" : "min-h-[32px] py-[6px]",
        props.selected ? "bg-sidebar-accent" : "hover:bg-sidebar-hover active:bg-sidebar-hover",
      )}
      role="tab"
      selected={props.selected}
      onPress={props.onPress}
      testID={props.testID}
      accessibilityLabel={props.dot ? `${label()}, ${props.dot}` : label()}
    >
      <If when={props.selected && !props.compact}>
        <View class="absolute left-0 top-[7px] bottom-[7px] w-[2px] rounded-full bg-sidebar-indicator" accessibilityElementsHidden />
      </If>
      <Icon name={props.icon} color={props.selected ? "sidebar-active" : "muted"} />
      <Text class={cx("text-(length:--text-sm)", props.dot && "shrink min-w-0", props.selected ? "font-medium text-sidebar-accent-foreground" : "text-sidebar-foreground")} style={{ numberOfLines: 1 }}>
        {props.label}
      </Text>
      <If when={props.dot}>
        <View class="size-[8px] shrink-0 rounded-full bg-sidebar-indicator" accessibilityElementsHidden testID={props.testID ? `${props.testID}:dot` : undefined} />
      </If>
    </Button>
  );
}

/** A modal's tabs in one wrapping row (compact windows). */
export function ModalTabRow(props: Testable & { children?: JSX.Element }) {
  return (
    <View class="flex-row flex-wrap gap-[2px] bg-background border-b border-border px-(--space-2) py-(--space-2)"
      testID={props.testID} accessibilityLabel={props.accessibilityLabel} role="tablist">
      {props.children}
    </View>
  );
}

// ---------------------------------------------------------------- brand marks

/** Bundled provider marks, by Metro's provider key (see ./icons/LICENSE-brand-marks.txt). */
const BRAND_LOGOS: Record<string, ImageAsset> = {
  "openai": brandOpenai,
  "anthropic": brandAnthropic,
  "gemini": brandGemini,
  "embeddinggemma": brandEmbeddinggemma,
  "azure-openai": brandAzureOpenai,
  "deepseek": brandDeepseek,
  "groq": brandGroq,
  "together": brandTogether,
  "huggingface": brandHuggingface,
  "mistral": brandMistral,
  "openrouter": brandOpenrouter,
  "venice": brandVenice,
  "zai": brandZai,
  "minimax": brandMinimax,
  "moonshot": brandMoonshot,
  "xiaomimimo": brandXiaomimimo,
  "cohere": brandCohere,
  "ollama": brandOllama,
  "opencode": brandOpencode,
  "xai": brandXai,
  "systemone": brandSystemone,
};

/** Whether a bundled mark exists for this provider key. */
export const hasBrandLogo = (key: string) => Object.prototype.hasOwnProperty.call(BRAND_LOGOS, key);

/**
 * How a provider is drawn: its bundled mark (`logo`, a key of the bundled
 * marks) when there is one, else a short lettermark in one of the theme's tones.
 */
export type Mark = { letters: string; tone: Tone; logo?: string };

/** A provider's mark tile. Decorative: the name next to it is what screen readers hear. */
export function BrandMark(props: { mark: Mark; size?: "sm" | "md" }) {
  const logo = () => (props.mark.logo && hasBrandLogo(props.mark.logo) ? props.mark.logo : null);
  const md = () => props.size === "md";
  return (
    <If
      when={logo()}
      else={
        <View
          class={cx("items-center justify-center rounded-(--radius-sm)", md() ? "size-[30px]" : "size-[22px]", toneSurfaceClass[props.mark.tone])}
          accessibilityElementsHidden
          testID={`mark-letters:${props.mark.letters}`}
        >
          <Text class={cx("font-semibold", md() ? "text-(length:--text-sm)" : "text-[10px]", toneTextClass[props.mark.tone])}>{props.mark.letters}</Text>
        </View>
      }
    >
      {(key) => (
        <View
          class={cx("items-center justify-center rounded-(--radius-sm) border border-border bg-background", md() ? "size-[30px]" : "size-[22px]")}
          accessibilityElementsHidden
          testID={`mark-logo:${key()}`}
        >
          <Image
            src={colorBrandLogo(key()) ?? BRAND_LOGOS[key()]}
            fadeDuration={0}
            style={colorBrandLogo(key())
              ? { width: md() ? 18 : 14, height: md() ? 18 : 14 }
              : { width: md() ? 18 : 14, height: md() ? 18 : 14, tintColor: token("foreground") }}
            accessibilityElementsHidden
          />
        </View>
      )}
    </If>
  );
}

export type BrandItem = { value: string; label: string; hint?: string; mark: Mark; disabled?: boolean };

/**
 * A compact drop-down of brands (model providers): each row a lettermark, a
 * name and a short hint. Searchable; the trigger shows the chosen one.
 */
export function BrandPicker(props: {
  accessibilityLabel: string;
  items: readonly BrandItem[];
  value: string | null;
  onChange: (value: string | null) => void;
  placeholder: string;
  testID?: string;
}) {
  const current = () => props.items.find((item) => item.value === props.value) ?? null;
  const byValue = () => new Map(props.items.map((item) => [item.value, item]));
  return (
    <Select
      class={cx(
        "flex-row items-center gap-(--space-2) min-h-[40px] w-full max-w-[420px] rounded-(--radius-sm) border border-input bg-background px-(--space-2) hover:bg-muted",
        focusRing,
      )}
      items={props.items.map((item) => ({ value: item.value, title: item.hint ? `${item.label} — ${item.hint}` : item.label, disabled: item.disabled }))}
      value={props.value}
      onChange={({ value }) => props.onChange(value)}
      placeholder={props.placeholder}
      searchable
      searchPlaceholder="Search providers"
      searchAccessibilityLabel="Search providers"
      searchTestID={props.testID ? `${props.testID}-search` : undefined}
      accessibilityLabel={props.accessibilityLabel}
      popupClass={popoverClass}
      popupStartingClass={reduceMotion() ? undefined : popoverMotion.starting}
      popupEndingClass={reduceMotion() ? undefined : popoverMotion.ending}
      listClass="max-h-[340px]"
      itemClass={popoverItemClass}
      searchClass={selectSearchClass}
      empty={<Text class="px-(--space-2) py-(--space-2) text-(length:--text-sm) text-muted-foreground">No provider matches.</Text>}
      testID={props.testID}
      renderItem={(entry) => {
        const item = byValue().get(entry.value);
        return (
          <View class="flex-row items-center gap-(--space-2)" testID={props.testID ? `${props.testID}:${entry.value}` : undefined}>
            <If when={item}>{(i) => <BrandMark mark={i().mark} />}</If>
            <View class="flex-1 min-w-0 flex-col">
              <Text class={cx(textClass.sm, "font-medium", popoverLabelClass)} style={{ numberOfLines: 1 }}>
                {item?.label ?? entry.title}
              </Text>
              <If when={item?.hint}>
                <Text class="text-(length:--text-xs) text-muted-foreground" style={{ numberOfLines: 1 }}>
                  {item?.hint}
                </Text>
              </If>
            </View>
          </View>
        );
      }}
      trigger={
        <View class="flex-1 flex-row items-center gap-(--space-2)">
          <If when={current()} else={<Icon name="providers" color="muted" />}>
            {(c) => <BrandMark mark={c().mark} />}
          </If>
          <Text class={cx("flex-1 text-(length:--text-sm)", current() ? "font-medium text-foreground" : "text-muted-foreground")} style={{ numberOfLines: 1 }}>
            {current()?.label ?? props.placeholder}
          </Text>
          <Icon name="chevron-down" color="muted" size={14} />
        </View>
      }
    />
  );
}

// ---------------------------------------------------------------- search box

/** The list under the search box: shown while `open`, anchored to the box, as wide as it. */
export type SearchPopup = {
  open: boolean;
  /** Escape, or a press outside the box and the list. */
  onClose: () => void;
  /** Up and Down while the field has the focus and the list is open. */
  onMove: (step: 1 | -1) => void;
  /** What screen readers call the list. */
  accessibilityLabel: string;
  testID?: string;
  children?: JSX.Element;
};

/**
 * The app's search box: a raised pill with a magnifier, the field, an
 * optional trailing control (a mode) and its keyboard shortcut. Return
 * submits. `shortcut` (default `mod+k`, `null` for none) only moves the
 * keyboard focus into the field, as a click does: it changes nothing else,
 * and does nothing while a `Modal` is open over the box. The binding is
 * removed with the box, so signing out and in again never stacks it.
 *
 * `popup` is a list under the box (quick results): anchored to it, as wide
 * as it, never taller than the room below (it scrolls). Its rows never take
 * the keyboard focus, so the caret stays in the field: Up and Down move the
 * highlight (bound only while the list is open and the field focused), Tab
 * leaves as usual.
 */
export function SearchBox(
  props: Testable & {
    value: string;
    onChange: (value: string) => void;
    onSubmit: () => void;
    onFocus?: () => void;
    onBlur?: () => void;
    placeholder: string;
    maxLength?: number;
    trailing?: JSX.Element;
    shortcut?: string | null;
    popup?: SearchPopup;
    /** The header's search (AppTopBar): one icon button while the row is narrow; `testID`-open and -close name its buttons. */
    collapsible?: boolean;
  },
) {
  let field: InputRef | undefined;
  /** Focus the field as soon as it mounts (it was just opened from the icon). */
  let focusOnMount = false;
  /** Focus the icon as soon as it mounts again (the opened box was just closed). */
  let focusIconOnMount = false;
  const box = signal<ViewRef | null>(null);
  const width = signal(0);
  const room = signal(360);
  const focused = signal(false);
  const shortcut = props.shortcut === undefined ? "mod+k" : props.shortcut;
  const iconOnly = () => !!props.collapsible && searchCollapsed() && !searchOpen();
  const openCollapsed = () => {
    focusOnMount = true;
    searchOpen.set(true);
  };
  const closeCollapsed = () => {
    props.popup?.onClose();
    // Keyboard and screen-reader users stay where they were: on the search icon.
    focusIconOnMount = true;
    searchOpen.set(false);
  };
  let hint = "";
  if (shortcut) {
    try {
      const unbind = keymap.bind(
        shortcut,
        () => {
          if (modalOpen()) return;
          if (iconOnly()) openCollapsed();
          else field?.focus();
        },
      );
      cleanup(unbind);
      hint = keymap.label(shortcut);
    } catch {
      /* a platform that keeps this keystroke: the box is still a click away */
    }
  }
  effect(() => {
    const popup = props.popup;
    if (!popup?.open || !focused()) return;
    return keymap.bind({ down: () => popup.onMove(1), up: () => popup.onMove(-1) }, { when: "always", repeat: true });
  });
  // Escape in an opened collapsed box (its list closed) folds it back into the icon.
  effect(() => {
    if (!props.collapsible || !searchCollapsed() || !searchOpen() || !focused() || props.popup?.open) return;
    return keymap.bind("escape", closeCollapsed, { when: "always" });
  });
  const opened = () => !!props.collapsible && searchCollapsed() && searchOpen();
  return (
    <If when={!iconOnly()} else={
      <IconButton icon="search" testID={props.testID ? `${props.testID}-open` : undefined}
        accessibilityLabel={props.accessibilityLabel ?? props.placeholder}
        tooltip={hint ? `${props.placeholder} (${hint})` : props.placeholder} onPress={openCollapsed}
        viewRef={node => {
          if (!focusIconOnMount) return;
          focusIconOnMount = false;
          queueMicrotask(() => node.focus());
        }} />
    }>
    <View class="flex-1 min-w-0 flex-row items-center gap-(--space-1)">
    <View
      ref={(node) => box.set(node)}
      onLayout={(e) => width.set(e.bounds.size.width)}
      class={cx(
        "flex-1 flex-row items-center gap-(--space-2) min-w-0 rounded-(--radius-md) border bg-popover pl-(--space-3) pr-[6px] focus-within:border-ring focus-within:bg-background",
        controlEdgeClass,
        controlHeightClass.default,
        transitionClass,
      )}
    >
      <Icon name="search" color="muted" />
      <Input
        ref={(node) => {
          field = node;
          if (focusOnMount) {
            focusOnMount = false;
            queueMicrotask(() => node.focus());
          }
        }}
        class={cx("flex-1 min-w-0 py-[6px] text-foreground placeholder:text-muted-foreground", textClass.sm)}
        value={props.value}
        onChange={({ value }) => props.onChange(value)}
        onSubmit={() => props.onSubmit()}
        onFocus={() => {
          focused.set(true);
          props.onFocus?.();
        }}
        onBlur={() => {
          focused.set(false);
          props.onBlur?.();
        }}
        submitBehavior="submit"
        placeholder={props.placeholder}
        maxLength={props.maxLength}
        testID={props.testID}
        accessibilityLabel={props.accessibilityLabel ?? props.placeholder}
      />
      {props.trailing}
      <If when={hint}>
        <View class="rounded-[5px] border border-border bg-muted px-[6px] py-px" accessibilityElementsHidden testID={props.testID ? `${props.testID}-shortcut` : undefined}>
          <Text class={cx(textClass.xs, "font-medium text-muted-foreground")}>{hint}</Text>
        </View>
      </If>
      <If when={props.popup?.open ? props.popup : null}>
        {(popup) => (
          <Overlay
            anchor={box()}
            placement="bottom"
            align="start"
            offset={8}
            margin={8}
            onPressOutside={() => popup().onClose()}
            onCancel={() => popup().onClose()}
            onPosition={(e) => room.set(e.available.height)}
          >
            <View
              class={searchPanel}
              style={{ width: Math.max(300, width()) }}
              role="listbox"
              testID={popup().testID}
              accessibilityLabel={popup().accessibilityLabel}
            >
              <Scroll style={{ maxHeight: Math.max(140, Math.min(440, room() - 16)) }}>
                <View class="flex-col px-[6px]">{popup().children}</View>
              </Scroll>
            </View>
          </Overlay>
        )}
      </If>
    </View>
    <If when={opened()}>
      <IconButton icon="close" testID={props.testID ? `${props.testID}-close` : undefined} accessibilityLabel="Close search"
        tooltip="Close Search (Escape)" onPress={closeCollapsed} />
    </If>
    </View>
    </If>
  );
}

// Quick results are compact rows, one line of identity each, divided by a
// hairline: a leading column 72 wide (a file's tile, a message's glyph), the
// name in the middle as the strongest text with at most one quiet line under
// it, and on the right a file's source (only when it tells two apart) and its
// extension as a small colour-coded badge. The highlighted row (Up and Down)
// has the accent surface and a primary bar in its leading gutter, in both
// themes. Rows never take the keyboard focus: the field keeps it.
//
// Gutters: the panel's list is inset 6 from its edges and every row, heading,
// status line and footer pads 8 more on the left, so tiles, glyphs, headings
// and the footer's icon all start 14 from the panel's edge. On the right the
// badge column ends 16 from it, clear of the scroll bar. Dividers run the
// list's width, inset 6 on both sides.

/** The panel: no padding of its own on the sides (the list sets the gutters), a little above and below. */
const searchPanel = cx("flex-col rounded-(--radius-lg) border border-border bg-popover py-[6px] shadow-lg", popoverMotion.base);

const resultRow = cx("relative flex-row items-center gap-(--space-3) min-h-[58px] border-b border-border pl-[8px] pr-[10px] py-[7px] hover:bg-muted", transitionClass);

/** In a row's leading gutter: a primary bar while it is highlighted. Takes no room in the row's layout. */
function SelectionBar(props: { selected: boolean }) {
  return (
    <If when={props.selected}>
      <View class="absolute left-[2px] top-[10px] bottom-[10px] w-[3px] rounded-full bg-primary" accessibilityElementsHidden />
    </If>
  );
}

// ---------------------------------------------------------------- extension colours

/**
 * The families a file extension's badge is coloured by: each a soft fill and
 * a high-contrast ink from the theme (`ext-*` in theme/theme.json, light and
 * dark), the same for every file of the family. The two video formats get
 * related tints (MP4 violet, WebM indigo). Anything unknown is neutral.
 */
export type ExtensionTone = "text" | "markdown" | "pdf" | "word" | "image" | "audio" | "video" | "webm" | "neutral";

const EXTENSION_TONES: Record<string, ExtensionTone> = {
  txt: "text",
  text: "text",
  md: "markdown",
  markdown: "markdown",
  pdf: "pdf",
  doc: "word",
  docx: "word",
  png: "image",
  jpg: "image",
  jpeg: "image",
  gif: "image",
  webp: "image",
  wav: "audio",
  mp3: "audio",
  m4a: "audio",
  ogg: "audio",
  flac: "audio",
  mp4: "video",
  m4v: "video",
  mov: "video",
  webm: "webm",
};

/** The colour family of an extension (".JPG" or "jpg"), case-insensitive. */
export function extensionTone(ext: string): ExtensionTone {
  return EXTENSION_TONES[ext.replace(/^\./, "").toLowerCase()] ?? "neutral";
}

const extensionFill: Record<ExtensionTone, string> = {
  text: "bg-ext-text",
  markdown: "bg-ext-markdown",
  pdf: "bg-ext-pdf",
  word: "bg-ext-word",
  image: "bg-ext-image",
  audio: "bg-ext-audio",
  video: "bg-ext-video",
  webm: "bg-ext-webm",
  neutral: "bg-tone-neutral",
};

const extensionInk: Record<ExtensionTone, string> = {
  text: "text-ext-text-foreground",
  markdown: "text-ext-markdown-foreground",
  pdf: "text-ext-pdf-foreground",
  word: "text-ext-word-foreground",
  image: "text-ext-image-foreground",
  audio: "text-ext-audio-foreground",
  video: "text-ext-video-foreground",
  webm: "text-ext-webm-foreground",
  neutral: "text-tone-neutral-foreground",
};

/** A file's extension as a small badge in its family's colours, shown as the file's name has it. Decorative: the row's name says it. */
export function ExtensionBadge(props: { ext: string; testID?: string }) {
  return (
    <View class={cx("shrink-0 rounded-[5px] px-[6px] py-px", extensionFill[extensionTone(props.ext)])} testID={props.testID} accessibilityElementsHidden>
      <Text class={cx(textClass.xs, "font-semibold font-mono", extensionInk[extensionTone(props.ext)])} style={{ numberOfLines: 1 }}>
        {props.ext}
      </Text>
    </View>
  );
}

function RowTitle(props: { text: string; selected: boolean; weight: "semibold" | "normal" }) {
  return (
    <Text
      class={cx(textClass.sm, props.weight === "semibold" ? "font-semibold" : "font-normal", props.selected ? "text-accent-foreground" : "text-popover-foreground")}
      style={{ numberOfLines: 1 }}
    >
      {props.text}
    </Text>
  );
}

/**
 * A quick result for a message: its place's glyph in the leading column, one
 * line of its text, then who and where, quieter.
 */
export function SearchResultRow(
  props: Testable & {
    preview: JSX.Element;
    label: string;
    meta: string;
    selected: boolean;
    onPress: () => void;
  },
) {
  const row = revealWhenSelected(() => props.selected);
  return (
    <View
      ref={row}
      class={cx(resultRow, props.selected && "bg-accent")}
      focusable={false}
      role="option"
      accessibilityState={{ selected: props.selected }}
      onPress={props.onPress}
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel ?? `${props.label}, ${props.meta}`}
    >
      <SelectionBar selected={props.selected} />
      <View class="w-[72px] shrink-0 items-center justify-center" accessibilityElementsHidden>
        {props.preview}
      </View>
      <View class="flex-1 min-w-0 flex-col gap-px">
        <RowTitle text={props.label} selected={props.selected} weight="normal" />
        <Text class={cx(textClass.xs, "text-muted-foreground")} style={{ numberOfLines: 1 }}>
          {props.meta}
        </Text>
      </View>
    </View>
  );
}

/**
 * A quick result for a file: its tile, its name (without the extension) as
 * the strongest text with an optional quiet line under it (the start of its
 * text, its tags, a length), then on the right its source when it is needed
 * to tell two files apart, and its extension as a badge.
 */
export function SearchFileRow(
  props: Testable & {
    tile: JSX.Element;
    title: string;
    detail?: JSX.Element;
    /** The extension with its dot (".jpg"), or empty. */
    badge?: string;
    source?: string;
    selected: boolean;
    onPress: () => void;
  },
) {
  const row = revealWhenSelected(() => props.selected);
  return (
    <View
      ref={row}
      class={cx(resultRow, props.selected && "bg-accent")}
      focusable={false}
      role="option"
      accessibilityState={{ selected: props.selected }}
      onPress={props.onPress}
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel ?? props.title}
    >
      <SelectionBar selected={props.selected} />
      {props.tile}
      <View class="flex-1 min-w-0 flex-col gap-px">
        <RowTitle text={props.title} selected={props.selected} weight="semibold" />
        {props.detail}
      </View>
      <If when={props.source}>
        <Text class={cx("max-w-[112px]", textClass.xs, "text-muted-foreground")} style={{ numberOfLines: 1 }}>
          {props.source}
        </Text>
      </If>
      {/* At least 52 wide so common badges line up at one right edge; a long one (".markdown") widens it, and the title gives way. */}
      <View class="min-w-[52px] shrink-0 items-end">
        <If when={props.badge}>{(ext) => <ExtensionBadge ext={ext()} testID={props.testID ? `${props.testID}:ext` : undefined} />}</If>
      </View>
    </View>
  );
}

/** A heading over a group of results (Files, Messages): not a row, never highlighted. */
export function SearchGroupHeader(props: Testable & { label: string }) {
  return (
    <View class="pl-[8px] pr-[10px] pt-[10px] pb-[4px]" testID={props.testID} role="header">
      <Text class={cx(textClass.xs, "font-semibold text-muted-foreground")}>{props.label}</Text>
    </View>
  );
}

/** A row's ref that scrolls the list just enough to show the row while it is highlighted (Up and Down). */
function revealWhenSelected(selected: () => boolean): (node: ViewRef) => void {
  let node: ViewRef | undefined;
  effect(() => {
    if (!selected()) return;
    // Once laid out (measure waits for this turn's layout); a row not drawn yet has nothing to reveal.
    let live = true;
    void node?.measure().then((m) => {
      if (live && m && m.bounds.size.height > 0) node?.reveal({ vertical: "nearest", animated: !untracked(reduceMotion) });
    });
    return () => {
      live = false;
    };
  });
  return (n) => (node = n);
}

/** A message's or a place's glyph, as a quick result's preview. */
export function SearchResultGlyph(props: { icon: IconName }) {
  return (
    <View class="size-[28px] items-center justify-center rounded-(--radius-sm) bg-muted">
      <Icon name={props.icon} color="muted" size={16} />
    </View>
  );
}

/** A line in place of results: searching, nothing found, a failure, not available. */
export function SearchResultStatus(props: Testable & { text: string; tone?: "muted" | "danger" }) {
  return (
    <View class="pl-[8px] pr-[10px] py-(--space-3) border-b border-border" testID={props.testID} role={props.tone === "danger" ? "alert" : undefined}>
      <Text class={cx(textClass.sm, props.tone === "danger" ? "text-tone-danger-foreground" : "text-muted-foreground")}>{props.text}</Text>
    </View>
  );
}

/** The list's footer, always last: more results in full Search. */
export function SearchMoreRow(props: Testable & { label: string; selected: boolean; onPress: () => void }) {
  const row = revealWhenSelected(() => props.selected);
  return (
    <View
      ref={row}
      class={cx("relative flex-row items-center gap-(--space-2) mt-[6px] rounded-(--radius-sm) pl-[8px] pr-[10px] py-[9px] hover:bg-accent", transitionClass, props.selected ? "bg-accent" : "bg-muted")}
      focusable={false}
      role="option"
      accessibilityState={{ selected: props.selected }}
      onPress={props.onPress}
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel ?? props.label}
    >
      <SelectionBar selected={props.selected} />
      <Icon name="search" color="muted" />
      <Text class={cx("flex-1", textClass.sm, "font-medium", props.selected ? "text-accent-foreground" : "text-popover-foreground")}>{props.label}</Text>
      <Icon name="chevron-right" color="muted" size={14} />
    </View>
  );
}
