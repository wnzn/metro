import { mount, signal } from "nsh";
import { Action, Column, IconPicker, Label, Modal } from "./index";

function Fixture() {
  const value = signal<string | null>("old");
  const open = signal(false);
  return <Column pad={4} gap={3} grow>
    <Action testID="open" label="Open settings" onPress={() => open.set(true)} />
    <Modal testID="settings" title="Icon settings" open={open()} onClose={() => open.set(false)}>
      <Column pad={4} gap={3}>
        <IconPicker testID="pick" accessibilityLabel="Page icon" value={value()} onChange={value.set} />
        <Column testID="chosen"><Label>{value() ?? "null"}</Label></Column>
      </Column>
    </Modal>
  </Column>;
}

mount(Fixture);
