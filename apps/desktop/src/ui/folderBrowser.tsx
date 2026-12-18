// The folder browser's primitives (Change Folder…): a quiet scrolling box of
// directories, each pressable, and an unusable one shown dimmed with why it
// can't be chosen. Feature code passes semantic props only; every class and
// colour decision is here and in theme/theme.json.

import { Image, Scroll, Text, View } from "nsh";
import type { JSX } from "nsh";
import { Button } from "nsh/base";
import { folderIcon } from "./fileTypes";
import { cx, focusRingClass, radiusClass, textClass, transitionClass } from "./tokens";

type Testable = { testID?: string; accessibilityLabel?: string };

/** The box the directories list in: a fixed height, scrolling. */
export function FolderList(props: Testable & { children?: JSX.Element }) {
  return (
    <View class={cx("h-[220px] shrink-0 border border-border bg-background", radiusClass.card)} testID={props.testID} accessibilityLabel={props.accessibilityLabel}>
      <Scroll class="flex-1 min-h-0">
        <View class="flex-col p-(--space-1)">{props.children}</View>
      </Scroll>
    </View>
  );
}

/** One directory. Pressable unless `disabled`, which says why in a quiet line. */
export function FolderEntryRow(props: Testable & { name: string; disabled?: boolean; reason?: string; onPress?: () => void }) {
  const body = (
    <>
      <Image src={folderIcon} fadeDuration={0} accessibilityElementsHidden style={{ width: 16, height: 16, opacity: props.disabled ? 0.45 : 1 }} />
      <View class="flex-1 min-w-0 flex-col">
        <Text class={cx(textClass.sm, "min-w-0 shrink", props.disabled ? "text-muted-foreground" : "text-foreground")} style={{ numberOfLines: 1 }}>{`${props.name}/`}</Text>
        <If when={props.disabled && props.reason}>
          <Text class={cx(textClass.xs, "text-muted-foreground")} style={{ numberOfLines: 2 }}>{props.reason}</Text>
        </If>
      </View>
    </>
  );
  return (
    <If when={!props.disabled} else={
      <View class="flex-row items-center gap-(--space-2) px-(--space-2) py-(--space-1) min-h-[32px]" testID={props.testID}
        accessibilityLabel={`${props.name}, can't be chosen${props.reason ? `: ${props.reason}` : ""}`}>{body}</View>
    }>
      <Button
        class={cx("flex-row items-center gap-(--space-2) rounded-(--radius-md) px-(--space-2) py-(--space-1) min-h-[32px] hover:bg-muted active:bg-muted", transitionClass, focusRingClass)}
        onPress={() => props.onPress?.()} testID={props.testID} accessibilityLabel={`Open folder ${props.name}`}>
        {body}
      </Button>
    </If>
  );
}
