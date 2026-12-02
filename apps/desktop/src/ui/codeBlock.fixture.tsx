// A test-only entry (codeBlock.test.tsx opens it): a message and a Page's
// Markdown, each holding rust, ts, json, bash, python and unknown-language code
// blocks, to see the fence language reach NSH and the copy button work.

import { mount } from "nsh";
import { pageRichText } from "./pageMarkdown";
import { Column, Label, MessageBody } from "./index";
import { PageMarkdown } from "./pageBlocks";
import { FENCES } from "./codeBlockSamples";

const markdown = (prefix: string) => `${prefix}\n\n` + FENCES.map(([lang, code]) => "```" + lang + "\n" + code + "\n```").join("\n\n") + "\n\nand `inline` code";

function Fixture() {
  const page = pageRichText().document([markdown("Page")]);
  return <Column pad={4} gap={4} grow>
    <MessageBody testID="message-code" text={markdown("Message")} />
    <Label>Page below</Label>
    <PageMarkdown document={page!} />
  </Column>;
}

mount(Fixture);
