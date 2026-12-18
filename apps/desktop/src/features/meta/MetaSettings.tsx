import { spaces } from "../../store";
import { Action, Banner, Checkbox, Column, Label, Row, SettingRow, SettingsGroup, Toggle } from "../../ui";
import { loadSpaceAccess, NOTICE_BODY, saveSpaceAccess, setSpaceIncluded, spaceAccess, spaceAccessBusy, spaceAccessError, spaceAccessSaved, spaceAccessUnsupported } from "./state";

/** Spaces-in-Chat groups, embedded inside Settings → Personal Chat. */
export function MetaSettingsGroups() {
  void loadSpaceAccess();
  return (
    <Column gap={3} testID="metro-chat-settings">
      <If when={spaceAccessUnsupported()}>
        <Banner variant="inline" tone="system" message="This feature needs a newer Metro server." />
      </If>
      <If when={spaceAccessError()}>
        <Banner title={spaceAccessError()} tone="danger">
          <Row><Action compact label="Try Again" disabled={spaceAccessBusy()} onPress={() => void loadSpaceAccess()} /></Row>
        </Banner>
      </If>
      <If when={spaceAccess()} else={<If when={spaceAccessBusy()}><Label color="muted">Loading…</Label></If>}>
        {access => <>
          <SettingsGroup title="Spaces in Chat" description="Let Chat read and post in your Spaces, as you.">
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
    </Column>
  );
}
