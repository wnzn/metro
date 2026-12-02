// The Files tab's primitives: the list and detail layout (side by side on a
// wide tab, one at a time on a narrow one), file rows with their type icons,
// the sort bar, and the code view (NSH's Editor with the language taken
// from the file's name). Feature code passes semantic props only; every
// class and color decision is here, in ./fileTypes and in theme/theme.json.

import { effect, Image, signal, Text, View } from "nsh";
import type { JSX } from "nsh";
import { Button, Editor } from "nsh/base";
import type { EditorRef } from "nsh/base";
import { folderIcon, workspaceFileIcon } from "./fileTypes";
import fileIcon from "./icons/filetype/file.svg";
import { Action, Badge, Field, Label, Row } from "./primitives";
import { cx, focusRingClass, textClass, transitionClass } from "./tokens";

type Testable = { testID?: string; accessibilityLabel?: string };

// ---------------------------------------------------------------- layout

/** A Files tab at least this wide (points) shows the list and the file side by side. */
export const SPLIT_MIN_WIDTH = 560;
const LIST_WIDTH = 260;

/**
 * The list and the open file. Wide enough, both show side by side (the
 * list keeps a fixed width, the file takes the rest); narrower, only one
 * does: the file once one is open (`detailOpen`), else the list. `onSplit`
 * says which of the two the tab is in, so the file can offer Back.
 */
export function FilesLayout(props: Testable & {
  list: JSX.Element; detail: JSX.Element; detailOpen: boolean; onSplit?: (split: boolean) => void;
}) {
  const width = signal<number | null>(null);
  const split = () => (width() ?? 0) >= SPLIT_MIN_WIDTH;
  effect(() => props.onSplit?.(split()));
  return (
    <View class="relative flex-1 min-h-0 min-w-0 flex-row" testID={props.testID} accessibilityLabel={props.accessibilityLabel}
      onLayout={e => width.set(e.bounds.size.width)}>
      <If when={split() || !props.detailOpen}>
        <View class={cx("min-h-0 flex-col", split() ? "shrink-0 border-r border-border" : "flex-1 min-w-0")}
          style={split() ? { width: LIST_WIDTH } : undefined} testID="files-list-pane">
          {props.list}
        </View>
      </If>
      <If when={split() || props.detailOpen}>
        <View class="flex-1 min-h-0 min-w-0 flex-col" testID="files-detail-pane">{props.detail}</View>
      </If>
    </View>
  );
}

// ---------------------------------------------------------------- list

export type FileRowKind = "dir" | "file" | "link" | "other";

/** One entry of a folder: its type icon, its name, and a quiet line of size and date. */
export function FileRow(props: Testable & {
  kind: FileRowKind; name: string; detail?: string; selected?: boolean; unsaved?: boolean; onPress?: () => void;
}) {
  const icon = () => props.kind === "dir" ? folderIcon : props.kind === "file" ? workspaceFileIcon(props.name) : fileIcon;
  const body = (
    <>
      <Image src={icon()} fadeDuration={0} accessibilityElementsHidden style={{ width: 18, height: 18, marginTop: 1 }} />
      <View class="flex-1 min-w-0 flex-col">
        <View class="flex-row items-center gap-(--space-1) min-w-0">
          <Text class={cx(textClass.sm, "min-w-0 shrink", props.kind === "file" || props.kind === "dir" ? "text-foreground" : "text-muted-foreground")}
            style={{ numberOfLines: 1 }}>{props.kind === "dir" ? `${props.name}/` : props.name}</Text>
          <If when={props.unsaved}><View class="size-[7px] shrink-0 rounded-full bg-primary" accessibilityElementsHidden /></If>
        </View>
        <If when={props.detail}>
          <Text class={cx(textClass.xs, "text-muted-foreground")} style={{ numberOfLines: 1 }}>{props.detail}</Text>
        </If>
      </View>
    </>
  );
  return (
    <If when={props.onPress} else={
      <View class="flex-row items-start gap-(--space-2) px-(--space-2) py-(--space-1) min-h-[36px]" testID={props.testID} accessibilityLabel={props.accessibilityLabel}>{body}</View>
    }>
      <Button
        class={cx("flex-row items-start gap-(--space-2) rounded-(--radius-md) px-(--space-2) py-(--space-1) min-h-[36px] hover:bg-muted active:bg-muted",
          props.selected && "bg-muted", transitionClass, focusRingClass)}
        onPress={() => props.onPress?.()} testID={props.testID}
        accessibilityLabel={`${props.accessibilityLabel ?? props.name}${props.selected ? ", open" : ""}`}>
        {body}
      </Button>
    </If>
  );
}

/** What a list is sorted by, and which way: pressing the active one flips it. */
export function SortBar<T extends string>(props: Testable & {
  options: readonly { value: T; label: string }[]; value: T; descending: boolean; onChange: (value: T) => void;
}) {
  return (
    <View class="flex-row items-center gap-(--space-1)" role="toolbar" testID={props.testID} accessibilityLabel={props.accessibilityLabel ?? "Sort files"}>
      <Each of={props.options} key={o => o.value}>
        {o => {
          const active = () => props.value === o().value;
          return (
            <Button
              class={cx("flex-row items-center gap-[2px] rounded-(--radius-sm) px-(--space-2) min-h-[24px] hover:bg-muted", active() && "bg-muted", transitionClass, focusRingClass)}
              onPress={() => props.onChange(o().value)} testID={props.testID ? `${props.testID}:${o().value}` : undefined}
              accessibilityLabel={`Sort by ${o().label}${active() ? props.descending ? ", descending" : ", ascending" : ""}`}>
              <Text class={cx(textClass.xs, active() ? "font-semibold text-foreground" : "text-muted-foreground")}>
                {active() ? `${o().label} ${props.descending ? "↓" : "↑"}` : o().label}
              </Text>
            </Button>
          );
        }}
      </Each>
    </View>
  );
}

// ---------------------------------------------------------------- the open file

/** A short tag by the file's name: `Unsaved`, `Read only`. */
export function FileTag(props: { tone: "warning" | "neutral" | "success"; label: string; testID?: string }) {
  return <Badge tone={props.tone} label={props.label} testID={props.testID} />;
}

/** What a code view lets the feature do without owning the editor. */
export type CodeViewHandle = { next: () => void; previous: () => void; focus: () => void };

/**
 * A file as code: the language comes from its name, with line numbers,
 * highlighting and, while `readOnly` is off, editing. `find` highlights
 * matches (`onMatches` says how many and which is current); `wrap` wraps
 * long lines instead of scrolling sideways.
 */
export function CodeView(props: Testable & {
  value: string; fileName: string; readOnly: boolean; wrap: boolean;
  find?: { query: string; caseSensitive?: boolean } | null;
  onChange: (value: string) => void;
  onMatches?: (matches: { count: number; current: number | null; error: string | null }) => void;
  handle?: (handle: CodeViewHandle) => void;
  autoFocus?: boolean;
}) {
  const ref = signal<EditorRef | null>(null);
  effect(() => {
    const editor = ref();
    if (editor) props.handle?.({
      next: () => editor.run("findNext"), previous: () => editor.run("findPrevious"), focus: () => editor.focus(),
    });
  });
  return (
    <Editor
      class="flex-1 min-h-[160px] min-w-0 rounded-(--radius-sm) border border-border bg-background"
      ref={r => ref.set(r)}
      testID={props.testID ?? "files-code"} accessibilityLabel={props.accessibilityLabel ?? `${props.fileName}${props.readOnly ? ", read only" : ", editing"}`}
      language={props.fileName} value={props.value} readOnly={props.readOnly} lineNumbers softWrap={props.wrap}
      autoFocus={props.autoFocus} scrollBeyondLastLine={false}
      search={props.find && props.find.query ? { query: props.find.query, caseSensitive: props.find.caseSensitive } : null}
      onSearchChange={e => props.onMatches?.({ count: e.result.count, current: e.result.current ?? null, error: e.result.error ?? null })}
      onChange={e => props.onChange(e.value)}
    />
  );
}

/** Find in the open file: the text, how many matches and which is current, Previous and Next. Return goes to the next match. */
export function FindBar(props: Testable & {
  query: string; onQuery: (query: string) => void; count: number | null; current: number | null; error?: string | null;
  onNext: () => void; onPrevious: () => void; onClose: () => void;
}) {
  const summary = () => props.error ? "Not a valid search"
    : props.count === null || !props.query ? "" : props.count === 0 ? "No matches" : `${(props.current ?? 0) + 1} of ${props.count}`;
  return (
    <Row align="center" gap={1} testID={props.testID} accessibilityLabel={props.accessibilityLabel ?? "Find in this file"}>
      <Field grow autoFocus verbatim testID="files-find-input" accessibilityLabel="Find in this file" placeholder="Find in this file"
        value={props.query} onChange={props.onQuery} onSubmit={props.onNext} keepFocusOnSubmit onCancel={props.onClose} />
      <Label variant="caption" color={props.error ? "danger" : "muted"} tabular testID="files-find-count">{summary()}</Label>
      <Action compact variant="ghost" label="Previous" testID="files-find-previous" onPress={props.onPrevious} disabled={!props.count} />
      <Action compact variant="ghost" label="Next" testID="files-find-next" onPress={props.onNext} disabled={!props.count} />
      <Action compact variant="ghost" label="Close" testID="files-find-close" onPress={props.onClose} />
    </Row>
  );
}
