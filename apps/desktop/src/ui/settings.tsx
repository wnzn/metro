// Settings form primitives: a percentage field, short fact rows, and a
// "Learn More" disclosure for the explanation behind a one-sentence header. Feature
// code passes only semantic props; the styling lives here, like
// ./primitives.tsx.

import { signal, Text, View } from "nsh";
import type { JSX } from "nsh";
import { Input, Progress } from "nsh/base";
import { compactWidth, IconButton } from "./chrome";
import { Column, Disclosure, PageLayout } from "./primitives";
import { controlEdgeClass, controlHeightClass, cx, textClass } from "./tokens";

type Testable = { testID?: string; accessibilityLabel?: string };

const focusRing = "focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-background";

/**
 * A whole-number percentage, 0 to 100, typed beside a "%" sign. `value` and
 * `onChange` are the text as typed (digits only); the caller converts. An
 * `error` shows under it and marks the field invalid for screen readers.
 */
export function PercentField(
  props: Testable & {
    value: string;
    onChange: (value: string) => void;
    accessibilityLabel: string;
    error?: string | null;
    disabled?: boolean;
    placeholder?: string;
  },
) {
  return (
    <View class="flex-col gap-(--space-1)">
      <View class="flex-row items-center gap-(--space-2)">
        <Input
          class={cx(
            "w-[88px] rounded-(--radius-md) border bg-background px-(--space-3) py-[5px] text-foreground placeholder:text-muted-foreground focus:ring-1 disabled:opacity-60",
            textClass.sm,
            controlHeightClass.default,
            props.error ? "border-destructive focus:border-destructive focus:ring-destructive" : cx(controlEdgeClass, "focus:border-ring focus:ring-ring"),
            focusRing,
          )}
          value={props.value}
          onChange={({ value }) => props.onChange(value)}
          placeholder={props.placeholder}
          keyboardType="number-pad"
          maxLength={4}
          disabled={props.disabled}
          accessibilityLabel={`${props.accessibilityLabel}, percent`}
          accessibilityState={{ invalid: !!props.error }}
          accessibilityDescription={props.error ?? undefined}
          testID={props.testID}
        />
        <Text class={cx(textClass.sm, "text-muted-foreground")} accessibilityElementsHidden>
          %
        </Text>
      </View>
      <If when={props.error}>
        {(e) => (
          <Text class={cx(textClass.sm, "text-destructive")} testID={props.testID ? `${props.testID}-error` : undefined}>
            {e()}
          </Text>
        )}
      </If>
    </View>
  );
}

export type Fact = { label: string; value: string };

/**
 * Short facts in label–value rows ("Sends", "To", "When"), each value a
 * sentence or a name. Narrow windows stack the label over its value.
 */
export function FactList(props: Testable & { facts: readonly Fact[] }) {
  return (
    <View class="flex-col gap-(--space-1)" testID={props.testID} accessibilityLabel={props.accessibilityLabel}>
      <Each of={props.facts.map((fact, i) => ({ ...fact, i }))} key={(f) => String(f.i)}>
        {(f) => (
          <View class={cx("gap-x-(--space-3)", compactWidth() ? "flex-col" : "flex-row items-start")}>
            <Text class={cx("w-[96px] shrink-0 font-medium text-muted-foreground", textClass.sm)}>{f().label}</Text>
            <Text class={cx("flex-1 min-w-0 text-card-foreground", textClass.sm)}>{f().value}</Text>
          </View>
        )}
      </Each>
    </View>
  );
}

/**
 * The longer explanation of a page or section, closed under its one-sentence
 * header. Only for background: never put a consent, a cost, an off-by-default
 * or who-sees-what fact only in here. Its toggle's testID is `${testID}:toggle`.
 */
export function LearnMore(props: { testID: string; children?: JSX.Element }) {
  const open = signal(false);
  return (
    <Disclosure testID={props.testID} title="Learn More" open={open()} onToggle={open.set}>
      {props.children}
    </Disclosure>
  );
}

/** Progress with a readable status line. Omit `value` when the total is unknown. */
export function ProgressLine(props: Testable & { label: string; value?: number }) {
  const value = () => props.value !== undefined && Number.isFinite(props.value) ? Math.min(100, Math.max(0, Math.round(props.value))) : undefined;
  return (
    <Progress
      class="min-w-0 flex-col gap-(--space-1)"
      trackClass="h-[6px] overflow-hidden rounded-full bg-muted"
      indicatorClass={cx("h-full rounded-full bg-primary", value() === undefined && "w-0")}
      value={value()}
      indeterminate={value() === undefined}
      accessibilityLabel={props.accessibilityLabel ?? props.label}
      testID={props.testID}
    >
      <Text class={cx(textClass.xs, "tabular-nums text-muted-foreground")} accessibilityElementsHidden>
        {value() === undefined ? props.label : `${props.label} ${value()}%`}
      </Text>
    </Progress>
  );
}

/** Move an item one step at a time. The caller owns its order and list boundaries. */
export function ReorderButtons(props: {
  label: string;
  onMove: (step: -1 | 1) => void;
  canMoveUp: boolean;
  canMoveDown: boolean;
  disabled?: boolean;
  testID?: string;
  upTestID?: string;
  downTestID?: string;
}) {
  return (
    <View class="shrink-0 flex-row items-center gap-(--space-1)" testID={props.testID}>
      <IconButton icon="chevron-up" accessibilityLabel={`Move ${props.label} up`} tooltip="Move up"
        testID={props.upTestID ?? (props.testID ? `${props.testID}:up` : undefined)}
        disabled={props.disabled || !props.canMoveUp} onPress={() => props.onMove(-1)} />
      <IconButton icon="chevron-down" accessibilityLabel={`Move ${props.label} down`} tooltip="Move down"
        testID={props.downTestID ?? (props.testID ? `${props.testID}:down` : undefined)}
        disabled={props.disabled || !props.canMoveDown} onPress={() => props.onMove(1)} />
    </View>
  );
}

/**
 * The one layout every Settings page and Space settings tab uses: the outer
 * gutter (16 compact, 24 wide, shared by the content and the footer), the gap
 * between groups (24), and the content width. Pages pass only a `testID` and a
 * `footer`; they never set `pad`, `inset` or `gap` themselves. Group header
 * spacing, row padding and the stacked (compact) rows live in `SettingsGroup`
 * and `SettingRow`; pages stack a row's control under its label with
 * `stacked={compactWidth()}`.
 */
export const SETTINGS_INSET = { compact: 4, wide: 6 } as const;
export const SETTINGS_GAP = 6;
export function SettingsPageLayout(props: { testID?: string; footer?: JSX.Element; children?: JSX.Element }) {
  return (
    <PageLayout testID={props.testID} inset={compactWidth() ? SETTINGS_INSET.compact : SETTINGS_INSET.wide} gap={SETTINGS_GAP} footer={props.footer}>
      {props.children}
    </PageLayout>
  );
}

/** Groups stacked inside a page's own wrapper (a conditional branch) keep the page's gap between groups. */
export function SettingsStack(props: { children?: JSX.Element }) {
  return <Column gap={SETTINGS_GAP}>{props.children}</Column>;
}
