// The composer's agent-command control: a compact chip showing the Space's
// effective command mode, and the menu that changes it (allow all, ask every
// time, Decisions checks, deny all). Presentation only: the feature passes
// the words, the current choice and what each item may do, and gets the
// pressed value back. Every class lives here.

import { signal, Text, View } from "nsh";
import { Button, Menu, MenuItem, MenuSeparator } from "nsh/base";
import { Icon } from "./chrome";
import { cx, focusRingClass, popoverClass, popoverItemClass, popoverMotion, textClass, toneSolidClass, tooltipClass, transitionClass } from "./tokens";
import type { Tone } from "./tokens";

/** One choice in the menu. `value` comes back in `onSelect`; "" may stand for "use the runner default". */
export type PolicyOption = {
  value: string;
  label: string;
  detail?: string;
  /** The choice that applies now (marked, announced as checked). */
  checked?: boolean;
  /** Why it can't be picked ("Organization runners can't use Decisions checks."), shown under the detail. */
  disabledReason?: string;
  disabled?: boolean;
  /** Draws a separator after this item. */
  separated?: boolean;
};

/**
 * The closed chip and its menu. `value` is the effective mode's short label
 * ("Ask every time"). `tone` "warning" marks a mode that runs unattended;
 * `downgraded` adds a small warning dot (the effective mode differs from the
 * chosen one) and appends `downgradedLabel` ("works as Ask every time") to the
 * chip's spoken label, so the state isn't color or dot only. `readOnly` keeps the menu openable but disables every item
 * (the current one stays marked) and shows `readOnlyNote`. `busy` while a
 * save is out: the chip stays enabled (focus is kept) but ignores presses
 * that would open the menu, and the items are disabled. `error` shows inline
 * in the menu. The menu stays open after a pick (`closeOnSelect` is off) so an
 * error is seen; the feature closes it on success with `open={false}` (it
 * owns its open state otherwise, `onOpenChange` reports every change).
 * Keyboard: the chip is a focus stop; Return, Space or Down open the menu,
 * arrows move, Return or Space pick, Escape closes and returns focus (NSH's
 * Menu). Item testIDs are `${testID}:${value}`; footer actions
 * `${testID}:footer`.
 */
export function ComposerPolicyTrigger(props: {
  /** The effective mode's label, drawn in the chip. */
  value: string;
  tone?: Extract<Tone, "neutral" | "warning">;
  downgraded?: boolean;
  /** Spoken with the chip when `downgraded`: "works as Ask every time". */
  downgradedLabel?: string;
  /** Controlled open state; leave out and the component keeps its own. */
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  /** Spoken name of the chip: "Agent commands: Ask every time. Change for this Space". */
  accessibilityLabel: string;
  /** Hover text: "Agent commands on this Space's runner". */
  tooltip?: string;
  title: string;
  subtitle?: string;
  options: readonly PolicyOption[];
  onSelect: (value: string) => void;
  readOnly?: boolean;
  readOnlyNote?: string;
  /** A downgrade explanation, under the list. */
  note?: string;
  error?: string | null;
  busy?: boolean;
  busyLabel?: string;
  /** Caption lines at the foot ("Approver: Space owner"), the first optionally a link. */
  footer?: readonly string[];
  footerAction?: { label: string; onPress: () => void };
  disabled?: boolean;
  testID?: string;
}) {
  const id = (part: string) => props.testID ? `${props.testID}:${part}` : undefined;
  const warn = () => props.tone === "warning";
  const own = signal(false);
  const isOpen = () => props.open ?? own();
  const spoken = () => {
    const base = props.busy ? props.busyLabel ?? props.accessibilityLabel : props.accessibilityLabel;
    return props.downgraded ? `${base}, ${props.downgradedLabel ?? "reduced from the chosen mode"}` : base;
  };
  return (
    <Menu
      open={isOpen()}
      onOpenChange={(e) => {
        if (e.open && (props.busy || props.disabled)) return;
        own.set(e.open);
        props.onOpenChange?.(e.open);
      }}
      placement="top"
      align="start"
      offset={6}
      popupClass={cx(popoverClass, "min-w-[260px] max-w-[360px]")}
      popupStartingClass={popoverMotion.starting}
      popupEndingClass={popoverMotion.ending}
      trigger={
        <Button
          class={cx(
            "group flex-row min-w-0 max-w-[220px] h-[28px] items-center gap-(--space-1) rounded-(--radius-sm) px-(--space-2) hover:bg-muted aria-expanded:bg-muted disabled:opacity-50",
            focusRingClass, transitionClass,
          )}
          disabled={props.disabled}
          testID={props.testID}
          accessibilityLabel={spoken()}
          tooltip={<Text class={tooltipClass}>{props.tooltip ?? "Agent commands"}</Text>}
        >
          <Icon name="server" size={14} color="muted" />
          <Text class={cx("shrink text-(length:--text-xs)", warn() ? "text-tone-warning-foreground" : "text-foreground")} style={{ numberOfLines: 1 }}
            testID={id("value")}>{props.busy ? props.busyLabel ?? props.value : props.value}</Text>
          <If when={props.downgraded}>
            <View class={cx("size-[6px] shrink-0 rounded-full", toneSolidClass.warning)} testID={id("downgraded")} accessibilityElementsHidden />
          </If>
          <Icon name="chevron-down" size={14} color="muted" />
        </Button>
      }
    >
      <View class="flex-col px-(--space-2) pt-[3px] pb-[5px]">
        <Text class={cx(textClass.sm, "font-semibold text-popover-foreground")} role="header">{props.title}</Text>
        <If when={props.subtitle}>
          <Text class={cx(textClass.xs, "text-muted-foreground")}>{props.subtitle}</Text>
        </If>
      </View>
      <Each of={[...props.options]} key={o => o.value}>
        {o => (
          <>
            <MenuItem
              class={cx(popoverItemClass, "flex-row items-start gap-(--space-2)")}
              closeOnSelect={false}
              role="menuitemradio"
              checked={!!o().checked}
              disabled={props.readOnly || props.busy || o().disabled || !!o().disabledReason}
              onSelect={() => props.onSelect(o().value)}
              testID={id(o().value)}
              accessibilityLabel={[o().label, o().detail, o().disabledReason].filter(Boolean).join(". ")}
            >
              <View class="flex-1 min-w-0 flex-col gap-px">
                <Text class={cx(textClass.sm, "font-medium text-popover-foreground")}>{o().label}</Text>
                <If when={o().detail}>
                  <Text class={cx(textClass.xs, "text-muted-foreground")}>{o().detail}</Text>
                </If>
                <If when={o().disabledReason}>
                  <Text class={cx(textClass.xs, "text-tone-warning-foreground")}>{o().disabledReason}</Text>
                </If>
              </View>
              <View class={cx("size-[16px] items-center justify-center", o().checked ? "opacity-100" : "opacity-0")}>
                <Icon name="check" size={14} color="accent" />
              </View>
            </MenuItem>
            <If when={o().separated}>
              <MenuSeparator class="my-[4px] h-px bg-border" />
            </If>
          </>
        )}
      </Each>
      <If when={props.error}>
        {(e) => <Text class={cx(textClass.xs, "px-(--space-2) py-[4px] text-destructive")} role="alert" testID={id("error")}>{e()}</Text>}
      </If>
      <If when={props.note}>
        {(n) => <Text class={cx(textClass.xs, "px-(--space-2) py-[4px] text-tone-warning-foreground")} testID={id("note")}>{n()}</Text>}
      </If>
      <If when={props.readOnly && props.readOnlyNote}>
        {(n) => <Text class={cx(textClass.xs, "px-(--space-2) py-[4px] text-muted-foreground")} testID={id("read-only")}>{n()}</Text>}
      </If>
      <If when={props.footer?.length || props.footerAction}>
        <MenuSeparator class="my-[4px] h-px bg-border" />
        <View class="flex-col gap-px px-(--space-2) py-[2px]">
          <If when={props.footerAction}>
            {(a) => (
              <MenuItem class={cx("self-start rounded-(--radius-sm) hover:bg-muted focus:bg-accent", focusRingClass)} onSelect={a().onPress} testID={id("footer")}>
                <Text class={cx(textClass.xs, "text-link")}>{a().label}</Text>
              </MenuItem>
            )}
          </If>
          <Each of={[...(props.footer ?? [])]} key={(l) => l}>
            {l => <Text class={cx(textClass.xs, "text-muted-foreground")}>{l()}</Text>}
          </Each>
        </View>
      </If>
    </Menu>
  );
}
