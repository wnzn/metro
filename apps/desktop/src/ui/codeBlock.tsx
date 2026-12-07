// Code blocks in Markdown (messages and Pages): NSH colors a block from its
// fence language with the Editor's built-in palette (dark and light follow the
// appearance), and every block gets a Copy button over its top right corner.
// Both reach every TextView through these props, so messages and Pages match.

import type { TextViewCodeAction } from "nsh/base";
import { Icon } from "./chrome";

const COPY: TextViewCodeAction = { id: "copy", label: "Copy Code" };

export const codeBlockProps = {
  codeBlockActions: [COPY],
  renderCodeBlockAction: () => <Icon name="copy" size={14} />,
};
