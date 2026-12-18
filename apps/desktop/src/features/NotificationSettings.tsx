// Settings → Notifications: Metro's sound, system (or browser) notifications
// and what counts. Saved to the account; whether this app may show
// notifications is this computer's (or browser's) own permission, asked only
// when the person presses Allow.
import { isWebApp } from "../platform";
import { settingsAccountScope } from "../settings";
import {
  loadPermission, notifyPermission, notifyPrefs, notifySummary, notifyUnsupported, prefsError, prefsSaving, previewSound,
  requestPermission, saveNotifyPrefs, systemNotificationsName,
} from "../notifications";
import type { NotifyPrefs } from "../notifications";
import { Action, Banner, Column, compactWidth, Label, PageHeader, SettingsPageLayout, ProblemNote, Row, titleCase, SegmentedControl, SettingRow, SettingsGroup, Toggle } from "../ui";

const MODES = [
  { value: "all", label: "All Messages" },
  { value: "mentions", label: "Mentions and Replies" },
] as const;

export function NotificationSettings() {
  void loadPermission();
  const web = isWebApp();
  const prefs = notifyPrefs;
  const busy = () => prefsSaving() || !notifySummary();
  const flip = (key: keyof Omit<NotifyPrefs, "mode">, label: string, testID: string) => (
    <Toggle label={label} testID={testID} checked={prefs()[key]} disabled={busy()}
      onChange={value => void saveNotifyPrefs({ [key]: value })} />
  );
  const permissionNote = () => {
    switch (notifyPermission()) {
      case "denied": return web ? "Blocked for this site. Allow them in your browser's site settings." : "Blocked. Allow Metro in your system's notification settings.";
      case "unavailable": return web ? "This browser can't show notifications." : "This computer can't show Metro's notifications.";
      default: return "";
    }
  };
  return (
    <SettingsPageLayout testID="notification-settings">
      <PageHeader title="Notifications" subtitle="Choose what Metro tells you about, and how." scope={settingsAccountScope()} />
      <If when={notifyUnsupported()}>
        <Banner variant="inline" tone="system" message="This feature needs a newer Metro server." />
      </If>
      <If when={!notifyUnsupported()}>
        <SettingsGroup title="How">
          <SettingRow label="Sound" description="A short Metro chime for new messages in conversations you aren't looking at.">
            <Row gap={2} align="center">
              <Action compact variant="ghost" label="Play" testID="notify-sound-preview" onPress={previewSound} />
              {flip("sound", "Sound", "notify-sound")}
            </Row>
          </SettingRow>
          <SettingRow label={titleCase(systemNotificationsName())} description={web
            ? "While this tab isn't in front. They show who wrote, where, and the start of the message."
            : "While Metro isn't in front. They show who wrote, where, and the start of the message."}>
            {flip("system", titleCase(systemNotificationsName()), "notify-system")}
          </SettingRow>
          <If when={prefs().system && notifyPermission() === "default"}>
            <SettingRow label={web ? "This Browser Hasn't Allowed Them Yet" : "This Computer Hasn't Allowed Them Yet"}>
              <Action compact label="Allow Notifications" testID="notify-allow" onPress={() => void requestPermission()} />
            </SettingRow>
          </If>
          <If when={prefs().system && permissionNote()}>
            <ProblemNote flush tone="system" testID="notify-permission" text={permissionNote()} />
          </If>
        </SettingsGroup>
        <SettingsGroup title="What">
          <SettingRow label="In Spaces" description="Direct messages and Chat replies always count." stacked={compactWidth()}>
            <SegmentedControl testID="notify-mode" accessibilityLabel="Notify in Spaces for" options={MODES}
              value={prefs().mode} disabled={busy()} onChange={mode => void saveNotifyPrefs({ mode })} />
          </SettingRow>
          <SettingRow label="Spaces">{flip("spaces", "Spaces", "notify-spaces")}</SettingRow>
          <SettingRow label="Direct Messages">{flip("dms", "Direct messages", "notify-dms")}</SettingRow>
          <SettingRow label="Chat Replies">{flip("chat", "Chat replies", "notify-chat")}</SettingRow>
        </SettingsGroup>
        <If when={prefsError()}>
          <Banner variant="inline" tone="danger" testID="notify-error" message={prefsError()} />
        </If>
        <Label variant="caption" color="muted">
          Unread counts stay when these are off. Muting a Space, room, thread or conversation (from its ⋯ menu) hides its count and silences it. Your own messages never notify.
        </Label>
      </If>
    </SettingsPageLayout>
  );
}
