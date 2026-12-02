// D4: Settings labels are Title Case. The unit cases pin the rule; the scan
// reads the Settings sources and checks every literal page title, group
// title, row label, button, disclosure, option and tab label. Descriptions,
// help text, banners, badges and status chips stay sentence case and are not
// scanned.
import { readFile } from "fs/promises";
import { expect, test } from "nsh/test";
import { isTitleCase, titleCase } from "./titleCase";

test("Title Case keeps short words lowercase unless first, and product terms as spelled", () => {
  expect(titleCase("color scheme")).toBe("Color Scheme");
  expect(titleCase("allow notifications")).toBe("Allow Notifications");
  expect(titleCase("agent browser")).toBe("Agent Browser");
  expect(titleCase("the model sees")).toBe("The Model Sees");
  expect(titleCase("What the Model Sees")).toBe("What the Model Sees");
  expect(titleCase("Mentions and Replies")).toBe("Mentions and Replies");
  expect(titleCase("Save Routing & Search")).toBe("Save Routing & Search");
  expect(titleCase("use-case routing")).toBe("Use-Case Routing");
  expect(titleCase("Add MCP Server")).toBe("Add MCP Server");
  expect(titleCase("Metro in Chat")).toBe("Metro in Chat");
  expect(titleCase("Decisions Connection")).toBe("Decisions Connection");
  expect(titleCase("Custom Endpoint (Server)")).toBe("Custom Endpoint (Server)");
  expect(titleCase("Change Picture…")).toBe("Change Picture…");
  expect(titleCase("Release Notes on GitHub")).toBe("Release Notes on GitHub");
  expect(isTitleCase("Color Scheme")).toBe(true);
  expect(isTitleCase("Color Scheme")).toBe(false);
  expect(titleCase(titleCase("turn on local tools"))).toBe("Turn on Local Tools");
});

const FILES = [
  "src/features/AboutSettings.tsx", "src/features/AppearanceSettings.tsx", "src/features/BrowserSettings.tsx",
  "src/features/ModelChoicesSettings.tsx", "src/features/MonitoringSettings.tsx", "src/features/NotificationSettings.tsx",
  "src/features/ProvidersSettings.tsx", "src/features/RunnersSettings.tsx", "src/features/SettingsView.tsx",
  "src/features/WebSearchSettings.tsx", "src/features/installedRunner/InstalledRunnerSection.tsx",
  "src/features/installedRunner/RunnerConfigSection.tsx", "src/features/localtools/LocalToolsCard.tsx",
  "src/features/meta/ChatNotice.tsx", "src/features/meta/MetaSettings.tsx", "src/features/profile/ProfileSettings.tsx",
  "src/features/shellPolicy/ShellPolicySettings.tsx", "src/features/space/SpaceManagementPages.tsx",
  "src/features/space/SpaceSettings.tsx", "src/features/space/TestRunner.tsx", "src/features/voice/VoiceSettings.tsx",
];
// Component → the props that are labels people read as titles, rows or buttons.
const PROPS: Record<string, readonly string[]> = {
  Action: ["label"], SettingRow: ["label"], SettingsGroup: ["title"], PageHeader: ["title"],
  ConfirmInline: ["label", "triggerLabel"], Toggle: ["label"], Checkbox: ["label"], OfficialLink: ["label"],
  Modal: ["title"], Disclosure: ["title"],
};
// Sentences and status lines keep sentence case.
const sentenceLike = (text: string) => /[.:,?—]/.test(text);

test("every Settings page title, group title, row label, button and tab is Title Case", async () => {
  const bad: string[] = [];
  let checked = 0;
  for (const file of FILES) {
    const source = await readFile(file, "utf8");
    for (const m of source.matchAll(/\b(label|title|triggerLabel)="([^"]+)"/g)) {
      const before = source.slice(0, m.index);
      const tags = [...before.matchAll(/<([A-Z][A-Za-z]*)\b/g)];
      const component = tags[tags.length - 1]?.[1] ?? "";
      if (!PROPS[component]?.includes(m[1]!) || sentenceLike(m[2]!)) continue;
      checked++;
      if (!isTitleCase(m[2]!)) bad.push(`${file}: ${component} ${m[1]}="${m[2]}" -> "${titleCase(m[2]!)}"`);
    }
    // Option, fact and tab lists: `{ …, label: "…" }` objects (status chips carry a tone and are skipped).
    for (const line of source.split("\n")) {
      if (line.includes("tone:") || line.includes("variant:")) continue;
      for (const m of line.matchAll(/\blabel: "([^"]+)"/g)) {
        if (sentenceLike(m[1]!)) continue;
        checked++;
        if (!isTitleCase(m[1]!)) bad.push(`${file}: label: "${m[1]}" -> "${titleCase(m[1]!)}"`);
      }
    }
  }
  expect(checked).toBeGreaterThan(300);
  expect(bad).toEqual([]);
});
