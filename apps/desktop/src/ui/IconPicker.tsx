import { Scroll, Text, View, effect, keymap, signal } from "nsh";
import type { InputRef, ViewRef } from "nsh";
import { Input } from "nsh/base";
import { AnchoredPopover } from "./chatControls";
import { Icon, IconMark } from "./chrome";
import { iconChoice, searchIcons } from "./iconChoices";
import { cx, controlEdgeClass, disabledClass, focusRingClass, textClass, tooltipClass } from "./tokens";

const NONE = "";
const columns = 6;

/** A controlled icon picker. Selection closes the popover; the caller owns saving. */
export function IconPicker(props: {
  value?: string | null; onChange: (value: string | null) => void; accessibilityLabel: string;
  testID: string; disabled?: boolean;
}) {
  const open = signal(false);
  let trigger: ViewRef | undefined;
  const display = () => iconChoice(props.value)?.label ?? (props.value ? "Custom Icon" : "No Icon");
  function close() {
    open.set(false);
    queueMicrotask(() => trigger?.focus());
  }
  effect(() => { if (props.disabled) open.set(false); });
  return <>
    <View ref={node => { trigger = node; }} role="button" focusable={!props.disabled}
      class={cx("self-start flex-row items-center gap-(--space-2) rounded-(--radius-md) border px-(--space-3) min-h-[36px] hover:bg-muted", controlEdgeClass, disabledClass, focusRingClass)}
      testID={props.testID} accessibilityLabel={`${props.accessibilityLabel}: ${display()}`}
      accessibilityState={{ expanded: open(), hasPopup: true }} disabled={props.disabled}
      onPress={() => { if (open()) close(); else open.set(true); }}>
      <IconMark value={props.value} />
      <Text class={cx(textClass.sm, "text-foreground")}>{display()}</Text>
      <Icon name="chevron-down" size={14} />
    </View>
    <If when={open()}>
      <AnchoredPopover anchor={trigger} placement="bottom" align="start" onClose={close} bounded
        accessibilityLabel={props.accessibilityLabel} testID={`${props.testID}-popover`}>
        <Choices id={props.testID} current={props.value ?? null} close={close} select={value => {
          close();
          if (value !== (props.value ?? null)) props.onChange(value);
        }} />
      </AnchoredPopover>
    </If>
  </>;
}

function Choices(props: { id: string; current: string | null; close: () => void; select: (value: string | null) => void }) {
  const query = signal("");
  const focused = signal<string | null>(null);
  const searching = signal(false);
  const groups = () => searchIcons(query());
  const refs = new Map<string, ViewRef>();
  let input: InputRef | undefined;
  const rows = () => [[NONE], ...groups().flatMap(g =>
    Array.from({ length: Math.ceil(g.choices.length / columns) }, (_, i) =>
      g.choices.slice(i * columns, (i + 1) * columns).map(c => c.value)))];
  const focus = (value: string | undefined) => {
    if (value === undefined) { input?.focus(); return; }
    const ref = refs.get(value);
    ref?.reveal({ vertical: "nearest", animated: false });
    ref?.focus();
  };
  const first = () => query().trim() ? groups()[0]?.choices[0]?.value : NONE;
  effect(() => {
    const current = focused();
    const keys = { when: "always", forFocus: true } as const;
    if (searching()) return keymap.bind({
      down: () => { if (first() !== undefined) focus(first()); },
      escape: props.close,
    }, keys);
    if (current === null) return;
    const move = (dx: number, dy: number) => {
      const grid = rows();
      const y = grid.findIndex(row => row.includes(current));
      if (y < 0) return;
      const x = grid[y].indexOf(current);
      if (dy) {
        if (y + dy < 0) focus(undefined);
        else if (grid[y + dy]) focus(grid[y + dy][Math.min(x, grid[y + dy].length - 1)]);
      } else {
        const items = grid.flat();
        const next = items[items.indexOf(current) + dx];
        if (next !== undefined) focus(next);
      }
    };
    return keymap.bind({
      up: () => move(0, -1), down: () => move(0, 1),
      left: () => move(-1, 0), right: () => move(1, 0), escape: props.close,
    }, keys);
  });
  const choice = (value: string, label: string) => (
    <View ref={node => { refs.set(value, node); }} role="button" focusable
      class={cx("shrink-0 items-center justify-center rounded-(--radius-sm) hover:bg-muted", value ? "size-[36px]" : "self-start min-h-[32px] px-(--space-2)",
        focusRingClass, (props.current ?? NONE) === value && "bg-accent")}
      testID={`${props.id}-pick:${value || "none"}`} accessibilityLabel={label}
      accessibilityState={{ selected: (props.current ?? NONE) === value }}
      tooltip={value ? <Text class={tooltipClass}>{label}</Text> : undefined}
      onFocus={() => focused.set(value)} onBlur={() => { if (focused() === value) focused.set(null); }}
      onPress={() => props.select(value || null)}>
      {value ? <IconMark value={value} size={20} /> : <Text class={cx(textClass.sm, "text-popover-foreground")}>{label}</Text>}
    </View>
  );
  // Shrinks to the popover's bounded height, so the icons scroll inside it.
  return <View class="w-[244px] max-w-full min-h-0 shrink flex-col gap-[4px]">
    <Input ref={node => { input = node; }} autoFocus submitBehavior="submit" value={query()}
      onChange={({ value }) => query.set(value)}
      onFocus={() => searching.set(true)} onBlur={() => searching.set(false)}
      onSubmit={() => { const value = first(); if (value) props.select(value); }}
      testID={`${props.id}-search`} accessibilityLabel="Search icons" placeholder="Search icons"
      class={cx("h-[36px] rounded-(--radius-sm) border bg-background px-(--space-2) text-foreground", controlEdgeClass, focusRingClass)} />
    {choice(NONE, "No Icon")}
    <Scroll class="min-h-0 shrink">
      <If when={!groups().length}><Text class={cx(textClass.sm, "px-(--space-2) text-muted-foreground")}>No matching icons</Text></If>
      <Each of={groups()} key={g => g.label}>{g =>
        <View class="gap-[2px]">
          <Text class={cx(textClass.xs, "px-(--space-2) text-muted-foreground")}>{g().label}</Text>
          <View class="flex-row flex-wrap gap-[4px]">
            <Each of={g().choices} key={c => c.value}>{c => choice(c().value, c().label)}</Each>
          </View>
        </View>
      }</Each>
    </Scroll>
  </View>;
}
