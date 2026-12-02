// One layout contract for every Settings page and Space settings tab:
// SettingsPageLayout (src/ui/settings.tsx) owns the outer gutter, the gap
// between groups and the content width. Pages pass only a testID and a footer.
import { readFile } from "fs/promises";
import { expect, test } from "nsh/test";

const PAGES = [
  "src/features/AboutSettings.tsx", "src/features/AppearanceSettings.tsx", "src/features/ModelChoicesSettings.tsx",
  "src/features/MonitoringSettings.tsx", "src/features/NotificationSettings.tsx", "src/features/ProvidersSettings.tsx",
  "src/features/RunnersSettings.tsx", "src/features/WebSearchSettings.tsx", "src/features/meta/MetaSettings.tsx",
  "src/features/profile/ProfileSettings.tsx", "src/features/space/SpaceManagementPages.tsx",
  "src/features/space/SpaceSettings.tsx", "src/features/voice/VoiceSettings.tsx",
];

test("every Settings page and Space settings tab uses SettingsPageLayout with no layout overrides", async () => {
  let pages = 0;
  for (const file of PAGES) {
    const source = await readFile(file, "utf8");
    expect(source.includes("<PageLayout")).toBe(false);
    for (const m of source.matchAll(/<SettingsPageLayout\b([^>]*(?:=>[^>]*)*?)>/g)) {
      pages++;
      expect(/\b(pad|padX|padY|gap|inset|width|wide)=/.test(m[1]!)).toBe(false);
    }
  }
  // Settings pages (12) plus Space General, Members, Runner, Agents and Your Preferences.
  expect(pages).toBeGreaterThanOrEqual(17);
});
