import { expect, open, test } from "nsh/test";
import { FENCES } from "./codeBlockSamples";

test("every fenced block in a message and in a Page shows its code, with a copy button that copies just that block", async () => {
  const app = await open("./codeBlock.fixture.tsx", { platform: "linux", width: 760, height: 3200 });
  await app.waitFor("id:message-code");
  for (const [, code] of FENCES) expect(app.texts()).toContain(code);
  // One copy button per block, message and Page: 12.
  expect(app.count("label:Copy Code")).toBe(FENCES.length * 2);
  await app.press("label:Copy Code >> nth=0");
  expect(app.clipboard()).toBe(FENCES[0]![1]);
  await app.press("label:Copy Code >> nth=3");
  expect(app.clipboard()).toBe(FENCES[3]![1]);
  await app.press("label:Copy Code >> nth=7"); // the Page's second block
  expect(app.clipboard()).toBe(FENCES[1]![1]);
});
