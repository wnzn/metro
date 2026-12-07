// A test-only entry (theme.test.tsx opens it): the real AppearanceSettings
// inside the same surfaces the app uses, plus one of each shared primitive,
// so the tests can read the colors NSH actually shows and drive the new
// primitives. Not part of the app bundle.

import { mount, signal } from "nsh";
import { AppearanceSettings } from "../features/AppearanceSettings";
import { Action, ActionsMenu, AgentAvatar, AskAgentChooser, Banner, BrandPicker, Column, DataTable, Disclosure, Drawer, Label, NavItem, Picker, Row, Surface } from "./index";

function Fixture() {
  const last = signal("none");
  const open = signal(false);
  const picked = signal<string | null>(null);
  const brandPicked = signal<string | null>(null);
  const drawer = signal(false);
  return (
    <Surface variant="app" testID="fx-app">
      <Surface variant="sidebar" pad={2} gap={1} testID="fx-sidebar">
        <NavItem testID="fx-nav" label="Appearance" prefix="" selected onPress={() => {}} />
        <NavItem label="Runner" prefix="" selected={false} onPress={() => {}} />
      </Surface>
      <Surface variant="panel" testID="fx-panel">
        <Column pad={4} gap={2}>
          <Surface variant="card" pad={3} testID="fx-card">
            <Label testID="fx-card-text">Fixture card</Label>
            <Label testID="fx-card-muted" color="muted" variant="caption">
              Fixture quiet card
            </Label>
          </Surface>
          <Label testID="fx-body">Fixture body</Label>
          <Label testID="fx-muted" color="muted">
            Fixture quiet page
          </Label>
          <Row gap={2} align="center">
            <Action testID="fx-primary" label="Primary" variant="primary" onPress={() => {}} />
            <Action testID="fx-disabled" label="Fixture off" variant="primary" disabled onPress={() => {}} />
            <Action testID="fx-destructive" label="Fixture remove" variant="destructive" onPress={() => last.set("remove")} />
            <Action testID="fx-destructive-off" label="Fixture remove off" variant="destructive" disabled onPress={() => {}} />
            <Action testID="fx-ghost-off" label="Fixture ghost off" variant="ghost" disabled onPress={() => {}} />
            <Action testID="fx-danger" label="Fixture delete" variant="danger" onPress={() => {}} />
            <Action testID="fx-edge" label="Fixture edge" variant="ghost" compact edgeAligned onPress={() => {}} />
            <ActionsMenu
              testID="fx-menu"
              label="Fixture more"
              items={[
                { id: "fx-menu-rename", label: "Fixture rename", onPress: () => last.set("rename") },
                { id: "fx-menu-off", label: "Fixture unavailable", onPress: () => last.set("off"), disabled: true },
                { id: "fx-menu-delete", label: "Fixture delete item", onPress: () => last.set("delete"), destructive: true },
              ]}
            />
          </Row>
          <Label testID="fx-last">{`Last: ${last()}`}</Label>
          <DataTable
            testID="fx-table"
            rowHeader="Usage"
            columns={[{ key: "conversation", label: "This Conversation", numeric: true }, { key: "today", label: "Today", numeric: true }]}
            rows={[
              { key: "tokens", label: "Tokens", values: { conversation: "1,200", today: "3,400" }, testID: "fx-table:tokens" },
              { key: "calls", label: "Model Calls", values: { conversation: "2" }, testID: "fx-table:calls" },
            ]}
          />
          <Row gap={2}><Action testID="fx-secondary" label="Fixture secondary" variant="secondary" onPress={() => {}} /><Action testID="fx-drawer-open" label="Fixture open drawer" onPress={() => drawer.set(true)} /></Row>
          <Drawer testID="fx-drawer" title="Fixture drawer" open={drawer()} onClose={() => drawer.set(false)}>
            <Column pad={4}><Label>Fixture drawer content</Label></Column>
          </Drawer>
          <Banner testID="fx-banner" variant="inline" tone="danger" title="Fixture failed" message="Fixture banner message" />
          <Disclosure testID="fx-disclosure" title="Fixture details" summary="2 items" open={open()} onToggle={(v) => open.set(v)}>
            <Label>Fixture hidden content</Label>
          </Disclosure>
          <Picker
            testID="fx-picker"
            accessibilityLabel="Fixture picker"
            items={[
              { value: "a", label: "Fixture alpha", detail: "Fixture alpha detail" },
              { value: "b", label: "Fixture beta" },
            ]}
            value={picked()}
            onChange={(v) => picked.set(v)}
            placeholder="Fixture choose"
          />
          <Picker
            testID="fx-grouped-picker"
            accessibilityLabel="Fixture grouped picker"
            items={[
              { value: "a", label: "Fixture plain alpha", group: "Fixture group" },
              { value: "b", label: "Fixture plain beta", group: "Fixture group", disabled: true },
            ]}
            value={picked()}
            onChange={(v) => picked.set(v)}
            placeholder="Fixture plain choice"
            searchable
          />
          <BrandPicker
            testID="fx-brand-picker"
            accessibilityLabel="Fixture provider"
            items={[
              { value: "a", label: "Fixture provider alpha", hint: "Fixture provider hint", mark: { letters: "A", tone: "agent" } },
              { value: "b", label: "Fixture provider beta", disabled: true, mark: { letters: "B", tone: "warning" } },
            ]}
            value={brandPicked()}
            onChange={(v) => brandPicked.set(v)}
            placeholder="Choose a provider"
          />
          <Row>
            <AskAgentChooser
              testID="fx-ask-agent"
              heading="Fixture agents"
              choices={[
                { id: "one", title: "Fixture agent one", accessibilityLabel: "Fixture agent one", checked: true, onSelect: () => {}, leading: <AgentAvatar color="#0891b2" initial="C" size="sm" /> },
                { id: "two", title: "Fixture agent two", accessibilityLabel: "Fixture agent two", checked: false, onSelect: () => {}, leading: <AgentAvatar color="#4f46e5" initial="I" size="sm" /> },
              ]}
            />
          </Row>
        </Column>
        <AppearanceSettings />
      </Surface>
    </Surface>
  );
}

mount(Fixture);
