// Appearance is saved on this computer, not to the signed-in account.
import { cleanup, signal } from "nsh";
import { Action, APPEARANCE_OPTIONS, appearancePreference, Badge, Banner, compactWidth, PageHeader, PageLayout, resolvedAppearance, SegmentedControl, setAppearancePreference, SettingRow, SettingsGroup } from "../ui";
import type { AppearancePreference } from "../ui";
import { isWebApp } from "../platform";
import { ThemeSettings } from "./ThemeSettings";

export function AppearanceSettings() {
  const web = isWebApp();
  const where = web ? "in this browser" : "on this computer";
  const shown = () => `${resolvedAppearance() === "dark" ? "Dark" : "Light"}, from your system`;
  const state = signal<"saving" | "saved" | "failed" | null>(null);
  let mounted = true;
  cleanup(() => { mounted = false; });
  const save = async (value: AppearancePreference) => {
    if (state() === "saving") return;
    state.set("saving");
    const saved = await setAppearancePreference(value);
    if (mounted) state.set(saved ? "saved" : "failed");
  };
  return (
    <PageLayout testID="appearance-settings" pad={compactWidth() ? 4 : 6} gap={6} footer={state() === "saved" || state() === "failed" ? (
      <Banner variant="inline" testID="appearance-feedback" tone={state() === "saved" ? "success" : "danger"}
        message={state() === "saved" ? `Appearance saved ${where}.` : "Appearance changed, but couldn't be saved for next time."}
        action={state() === "failed" ? <Action label="Try again" onPress={() => void save(appearancePreference())} /> : undefined} />
    ) : undefined}>
      <PageHeader title="Appearance" subtitle="Choose how Metro looks: its color scheme and theme." scope={{ kind: "computer" }} />
      <SettingsGroup title="Color Scheme">
        <SettingRow label="Color Scheme" description={web ? "System, the default, follows your browser and operating system." : "Dark is the default; System follows your operating system."} stacked={compactWidth()}>
          <SegmentedControl testID="appearance" accessibilityLabel="Color scheme" options={APPEARANCE_OPTIONS}
            value={appearancePreference()} disabled={state() === "saving"} onChange={(v) => void save(v)} />
        </SettingRow>
        <If when={appearancePreference() === "system"}>
          <SettingRow label="Showing now" description={web ? "Changes when your browser or operating system does." : "Changes when your operating system does."}>
            <Badge tone="neutral" testID="appearance-shown" label={shown()} />
          </SettingRow>
        </If>
      </SettingsGroup>
      <ThemeSettings />
    </PageLayout>
  );
}
