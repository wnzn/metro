// Settings: a modal over whatever the user was doing (their Chat, a Space's
// room or its management, Search, Scheduled tasks). Closing it (Close,
// Escape, the backdrop) returns there as it was: the place, Space, room,
// draft and scroll are never touched, because the main panel stays mounted
// underneath. Its sections are its own navigation, side by side on a wide
// window (an icon rail while collapsed) and as a row of tabs on a narrow
// one, hidden there while collapsed; the app's sidebar only opens it.
// Each page owns its scroll area and loads its data when opened
// (src/settings.ts, src/routing.ts).

import { signal } from "nsh";
import type { JSX } from "nsh";
import { isWebApp } from "../platform";
import { closeSettings, enableSettingsExtension, openSettings, settingsExtensionAvailable, settingsOpen, settingsSection } from "../store";
import type { SettingsExtension, SettingsSection } from "../store";
import { Action, ActionBar, Column, compactWidth, Divider, IconButton, Label, Modal, ModalNav, ModalNavSection, ModalTab, ModalTabRow, PanelToggle, RailButton, Row, settingsPanel, Spacer, Surface } from "../ui";
import type { IconName } from "../ui";
import { AppearanceSettings } from "./AppearanceSettings";
import { AgentBrowserPage } from "./BrowserSettings";
import { ConnectionBanner } from "./Conversation";
import { MonitoringSettings } from "./MonitoringSettings";
import { NotificationSettings } from "./NotificationSettings";
import { ProfileSettings } from "./profile/ProfileSettings";
import { ProvidersSettings } from "./ProvidersSettings";
import { modelChoicesDirty, ModelChoicesSettings } from "./ModelChoicesSettings";
import { RunnersSettings } from "./RunnersSettings";
import { ChatSettings } from "./chatRunner/ChatSettings";
import { SpeechToTextSettings, TextToSpeechSettings } from "./voice/VoiceSettings";

type Page = { section: SettingsSection; label: string; icon: IconName; hook?: string };
type ExtensionPage = { Page: () => JSX.Element; dot?: () => string | undefined };
const extensions: Partial<Record<SettingsExtension, ExtensionPage>> = {};
/** Register once at startup, when the implementation is present. No stub tabs or deep links. */
export function registerSettingsPage(section: SettingsExtension, page: ExtensionPage) {
  extensions[section] = page;
  enableSettingsExtension(section);
}

const GROUPS: readonly { id: string; label: string; pages: readonly Page[] }[] = [
  { id: "you", label: "You", pages: [
    { section: "profile", label: "Profile", icon: "person" },
    { section: "connections", label: "Model Connections", icon: "providers", hook: "providers" },
    { section: "models", label: "Model Choices", icon: "routing", hook: "routing" },
    { section: "chat", label: "Personal Chat", icon: "chat" },
    { section: "browser", label: "Agent Browser", icon: "globe" },
    { section: "notifications", label: "Notifications", icon: "bell" },
    { section: "runners", label: "Runners", icon: "runner" },
  ] },
  { id: "voice", label: "Voice", pages: [
    { section: "speech-to-text", label: "Speech to Text", icon: "mic" },
    { section: "text-to-speech", label: "Text to Speech", icon: "volume" },
  ] },
  { id: "computer", label: "This Computer", pages: [
    { section: "websearch", label: "Web Search", icon: "search" },
    { section: "appearance", label: "Appearance", icon: "appearance" },
  ] },
  { id: "metro", label: "Metro", pages: [
    { section: "monitoring", label: "Monitoring", icon: "clock" },
    { section: "about", label: "About & Updates", icon: "metro" },
  ] },
];
/** The web app keeps its preferences in this browser and its About has no desktop updates. */
const groups = () => isWebApp()
  ? GROUPS.map((g) => g.id === "computer" ? { ...g, label: "This Browser" }
    : { ...g, pages: g.pages.map((p) => p.section === "about" ? { ...p, label: "About" } : p) })
  : GROUPS;
const isExtension = (section: SettingsSection): section is SettingsExtension => section === "websearch" || section === "about";
const visible = (pages: readonly Page[]) => pages.filter((p) => !isExtension(p.section) || settingsExtensionAvailable(p.section));
export const settingsPageDot = (section: SettingsSection) => isExtension(section) ? extensions[section]?.dot?.() : undefined;
const tabHook = (page: Page) => page.hook ?? page.section; // keep existing automation hooks

type PendingLeave = { kind: "close" } | { kind: "section"; section: SettingsSection };
const pendingLeave = signal<PendingLeave | null>(null);
const hasUnsavedDraft = () => settingsSection() === "models" && modelChoicesDirty();

function requestSection(section: SettingsSection) {
  if (section === settingsSection()) return;
  if (hasUnsavedDraft()) pendingLeave.set({ kind: "section", section });
  else openSettings(section);
}

function requestClose() {
  if (hasUnsavedDraft()) pendingLeave.set({ kind: "close" });
  else {
    pendingLeave.set(null);
    closeSettings();
  }
}

function confirmDiscard() {
  const next = pendingLeave();
  pendingLeave.set(null);
  if (!next) return;
  if (next.kind === "close") closeSettings();
  else openSettings(next.section);
}

/** The Settings modal. Mounted once by the Shell; shown while Settings is open. */
export function SettingsModal() {
  return (
    <>
      <Modal open={settingsOpen()} size="form" title="Settings" guardDismiss={hasUnsavedDraft()} onClose={requestClose} testID="settings-dialog">
        {/* Unmounted while closed: a typed key or a half-filled form never outlives the modal. */}
        <If when={settingsOpen()}>
          <SettingsContent />
        </If>
      </Modal>
      <Modal open={settingsOpen() && !!pendingLeave()} size="compact" title="Unsaved Changes" testID="settings-unsaved-guard" onClose={() => pendingLeave.set(null)}>
        <Column pad={4} gap={3}>
          <Label heading variant="title">Discard Unsaved Changes?</Label>
          <Label>You have unsaved changes in Model Choices. Leaving this page discards them.</Label>
          <ActionBar>
            <Action label="Keep Editing" variant="primary" testID="settings-unsaved-keep" onPress={() => pendingLeave.set(null)} />
            <Action label="Discard Changes" variant="destructive" testID="settings-unsaved-discard" onPress={confirmDiscard} />
          </ActionBar>
        </Column>
      </Modal>
    </>
  );
}

function SettingsContent() {
  const compact = compactWidth;
  return (
    <Row grow stacked={compact()} testID="settings">
      <If when={!compact()}><WideSections /></If>
      <Column grow>
        <Row align="center" padX={compact() ? 4 : 3} padY={2} gap={compact() ? 2 : undefined}>
          <If when={compact()}><Label variant="heading" heading>Settings</Label></If>
          <SectionsToggle />
          <Spacer />
          <CloseButton />
        </Row>
        <If when={compact() && settingsPanel.open()}>
          <ModalTabRow testID="settings-nav">
            <Tabs compact />
          </ModalTabRow>
        </If>
        {/* Switching widths replaces the navigation, not the open page or its reads. */}
        <SettingsPage />
      </Column>
    </Row>
  );
}

function WideSections() {
  // Collapsed, the sections stay as a rail of their icons.
  return (
    <If
      when={settingsPanel.open()}
      else={
        <Surface variant="rail" testID="settings-rail" accessibilityLabel="Settings sections">
          <Each of={groups()} key={(g) => g.id}>
            {(g, i) => (
              <>
                <If when={i() > 0}><Divider /></If>
                <Each of={visible(g().pages)} key={(p) => p.section}>
                  {(p) => (
                    <RailButton
                      testID={`rail-settings:${tabHook(p())}`}
                      label={p().label}
                      icon={p().icon}
                      dot={settingsPageDot(p().section)}
                      dotTestID={`rail-settings:${tabHook(p())}:dot`}
                      selected={settingsSection() === p().section}
                      onPress={() => requestSection(p().section)}
                    />
                  )}
                </Each>
              </>
            )}
          </Each>
        </Surface>
      }
    >
      <ModalNav testID="settings-nav" accessibilityLabel="Settings sections">
        <Row padX={3} padY={2}>
          <Label variant="heading" heading>Settings</Label>
        </Row>
        <Tabs compact={false} />
      </ModalNav>
    </If>
  );
}

function SectionsToggle() {
  return <PanelToggle side="left" name="settings sections" expanded={settingsPanel.open()}
    testID="toggle-settings-sections" onPress={settingsPanel.toggle} />;
}

function Tabs(props: { compact: boolean }) {
  return (
    <Each of={groups()} key={(g) => g.id}>
      {(g, i) => (
        <>
          <ModalNavSection testID={`settings-group:${g().id}`} label={g().label} compact={props.compact} divided={i() > 0} />
          <Each of={visible(g().pages)} key={(p) => p.section}>
            {(p) => (
              <ModalTab
                testID={`nav-settings:${tabHook(p())}`}
                label={p().label}
                icon={p().icon}
                dot={settingsPageDot(p().section)}
                compact={props.compact}
                selected={settingsSection() === p().section}
                onPress={() => requestSection(p().section)}
              />
            )}
          </Each>
        </>
      )}
    </Each>
  );
}

function CloseButton() {
  return <IconButton testID="settings-close" icon="close" accessibilityLabel="Close Settings" tooltip="Close (Esc)" onPress={requestClose} />;
}

function SettingsPage() {
  const extension = (section: SettingsExtension) => settingsExtensionAvailable(section) ? extensions[section] : undefined;
  return (
    <Surface variant="panel" grow testID="settings-page">
      <ConnectionBanner retryLabel="Retry Now" />
      {/* Profile (./profile, its own lane) loads when shown and resets at sign-out. */}
      <If when={settingsSection() === "profile"}>
        <ProfileSettings />
      </If>
      <If when={settingsSection() === "runners"}>
        <RunnersSettings />
      </If>
      <If when={settingsSection() === "chat"}>
        <ChatSettings />
      </If>
      <If when={settingsSection() === "browser"}>
        <AgentBrowserPage />
      </If>
      <If when={settingsSection() === "connections"}>
        <ProvidersSettings />
      </If>
      <If when={settingsSection() === "models"}>
        <ModelChoicesSettings onNavigate={requestSection} />
      </If>
      <If when={settingsSection() === "notifications"}>
        <NotificationSettings />
      </If>
      <If when={settingsSection() === "speech-to-text"}>
        <SpeechToTextSettings />
      </If>
      <If when={settingsSection() === "text-to-speech"}>
        <TextToSpeechSettings />
      </If>
      <If when={settingsSection() === "monitoring"}>
        <MonitoringSettings />
      </If>
      <If when={settingsSection() === "appearance"}>
        <AppearanceSettings />
      </If>
      <If when={settingsSection() === "websearch" ? extension("websearch") : undefined}>
        {(page) => <Extension page={page()} />}
      </If>
      <If when={settingsSection() === "about" ? extension("about") : undefined}>
        {(page) => <Extension page={page()} />}
      </If>
    </Surface>
  );
}

function Extension(props: { page: ExtensionPage }) {
  const Page = props.page.Page;
  return <Page />;
}
