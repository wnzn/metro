// The JSON editor of Appearance → Theme (editing a theme, pasting one to
// import): NSH's Editor, set for JSON, line numbers and soft wrap. Feature
// code passes only the text and who it is for.

import { Editor } from "nsh/base";
import { cx } from "./tokens";

export function ThemeEditor(props: {
  value: string;
  onChange: (value: string) => void;
  accessibilityLabel: string;
  testID?: string;
  /** A short paste box, or the full-height editor of a theme being edited. */
  size?: "paste" | "edit";
  placeholder?: string;
  autoFocus?: boolean;
}) {
  return <Editor
    class={cx("rounded-(--radius-md) border border-border bg-background", props.size === "paste" ? "h-[300px]" : "h-[440px]")}
    testID={props.testID} accessibilityLabel={props.accessibilityLabel} language="json" value={props.value}
    placeholder={props.placeholder} autoFocus={props.autoFocus} softWrap scrollBeyondLastLine={false} autoClose={false}
    onChange={e => props.onChange(e.value)} />;
}
