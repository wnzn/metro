import { settingsAccountScope } from "../../settings";
import { spaces } from "../../store";
import { Action, Banner, Checkbox, Column, compactWidth, Label, PageHeader, SettingsPageLayout, Row, SettingRow, SettingsGroup, Toggle } from "../../ui";
import { loadSpaceAccess, NOTICE_BODY, saveSpaceAccess, setSpaceIncluded, spaceAccess, spaceAccessBusy, spaceAccessError, spaceAccessSaved, spaceAccessUnsupported } from "./state";

export function MetaSettings() {
  void loadSpaceAccess();
  return <SettingsPageLayout testID="metro-chat-settings">
    <PageHeader title="Metro in Chat" subtitle="Let Chat read and post in your Spaces, as you." scope={settingsAccountScope()} />
    <If when={spaceAccessUnsupported()}>
      <Label color="muted">This feature needs a newer Metro Server.</Label>
    </If>
    <If when={spaceAccessError()}>
      <Banner title={spaceAccessError()} tone="danger">
        <Row><Action compact label="Reload Settings" disabled={spaceAccessBusy()} onPress={() => void loadSpaceAccess()} /></Row>
      </Banner>
    </If>
    <If when={spaceAccess()} else={<If when={spaceAccessBusy()}><Label color="muted">Loading…</Label></If>}>
      {access => <>
        <SettingsGroup title="Access">
          <SettingRow label="Use My Spaces in Chat" description="Metro reads and posts only where you can, as you.">
            <Toggle label="Use My Spaces in Chat" testID="metro-chat-enabled" checked={access().enabled}
              disabled={spaceAccessBusy()} onChange={enabled => void saveSpaceAccess({ enabled })} />
          </SettingRow>
        </SettingsGroup>
        <SettingsGroup title="Spaces Metro Can Use">
          <If when={spaces().length > 0} else={<SettingRow label="No Spaces" description="You're not in any Spaces." />}>
            <Column padX={4} padY={3} gap={2}>
              <Each of={spaces()} key={s => s.id}>{s =>
                <Checkbox label={s().name} testID={`metro-chat-space:${s().id}`}
                  checked={!access().excluded_space_ids.includes(s().id)} disabled={!access().enabled || spaceAccessBusy()}
                  onChange={included => setSpaceIncluded(s().id, included)} />
              }</Each>
            </Column>
          </If>
        </SettingsGroup>
        <Column gap={1}>
          <Label variant="caption" color="muted">{NOTICE_BODY}</Label>
          <If when={spaceAccessSaved()}><Label variant="caption" color="muted">Saved</Label></If>
        </Column>
      </>}
    </If>
  </SettingsPageLayout>;
}
