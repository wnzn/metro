// The confirmation of an irreversible composer command (`/clear`). It names what will be
// deleted, never touches the draft, and runs the command only on the explicit action.

import { compacting, confirmPendingCommand, dismissPendingCommand, pendingCommand } from "../../store";
import { Action, ActionBar, Column, Label, Modal } from "../../ui";

export function ConfirmCommand() {
  return (
    <If when={pendingCommand()}>
      {(command) => (
        <Modal open size="compact" title={command().title} testID="confirm-command" onClose={() => { if (!compacting()) dismissPendingCommand(); }}>
          <Column pad={4} gap={3}>
            <Label heading variant="title">{command().title}</Label>
            <Label>{command().message}</Label>
            <ActionBar>
              <Action label="Cancel" testID="confirm-command-cancel" disabled={compacting()} onPress={dismissPendingCommand} />
              <Action label={command().action} testID="confirm-command-confirm" variant="destructive" busy={compacting()} busyLabel="Deleting…"
                onPress={() => void confirmPendingCommand()} />
            </ActionBar>
          </Column>
        </Modal>
      )}
    </If>
  );
}
