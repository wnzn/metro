import { effect, untracked } from "nsh";
import { me } from "../../store";
import { Action, Banner, PercentField, SettingRow, SettingsGroup, Toggle } from "../../ui";
import {
  compactionAuto,
  compactionBusy,
  compactionNotice,
  compactionPercent,
  compactionProblem,
  compactionSaved,
  compactionUnsupported,
  compactionValid,
  editCompactionAuto,
  editCompactionPercent,
  loadCompaction,
} from "./compactionState";

export function CompactionSettings() {
  effect(() => {
    if (me()) untracked(() => void loadCompaction());
  });
  return (
    <If when={!!me() && !compactionUnsupported()}>
      <SettingsGroup title="Conversation Summaries" testID="compaction-settings"
        description="Keep earlier messages in context for agent runs you start. Saved messages stay visible in Chat and Spaces.">
        <If when={compactionSaved()} else={
          <SettingRow label="Summary Settings" description={compactionProblem() ?? "Loading summary settings…"}>
            <If when={compactionProblem()}><Action label="Try Again" onPress={() => void loadCompaction()} /></If>
          </SettingRow>
        }>
          <SettingRow label="Summarize Automatically"
            description="On by default. Summarizing can make one extra call to the connection answering your run. If shared, its owner can see the request.">
            <Toggle label="Summarize Automatically" testID="compaction-auto" checked={compactionAuto()} disabled={compactionBusy()}
              onChange={editCompactionAuto} />
          </SettingRow>
          <SettingRow stacked label="Summarize at" description="40–90% of the model’s context budget (70% by default). Summaries can also run when a conversation has too many messages.">
            <PercentField accessibilityLabel="Automatic summary threshold" testID="compaction-percent" value={compactionPercent()}
              disabled={compactionBusy()} onChange={editCompactionPercent}
              error={compactionValid() ? null : "Enter a whole number from 40 to 90."} />
          </SettingRow>
        </If>
      </SettingsGroup>
    </If>
  );
}

/** Feedback for Conversation Summaries, shown in the unified Model Choices footer. */
export function CompactionFeedback() {
  return (
    <>
      <If when={compactionSaved() ? compactionProblem() : null}>
        {(message) => <Banner variant="inline" tone="danger" testID="compaction-error" message={message()} />}
      </If>
      <If when={compactionNotice()}>
        <Banner variant="inline" tone="success" testID="compaction-notice" message="Summary settings saved." />
      </If>
    </>
  );
}
