import type { RoomEvent } from "../../api/client";
import { Column, Icon, InlineLink, Label, Row } from "../../ui";
import { CommandBlock, DisclosureToggle } from "../../ui/activity";
import { toneForEvent } from "../eventKinds";
import { taskInspectorForRoom } from "../inspector/taskNavigation";
import { MODE_LABEL } from "../shellPolicy/copy";
import { disclosureKey, disclosureScope, isOpen, toggle } from "./disclosure";
import { readShellModeChange, readTaskEnd, taskEndSummary } from "./taskActivity";

export function TaskEndedRow(props: { event: RoomEvent; delivery?: string; spaceId: string; roomId: string }) {
  const task = () => readTaskEnd(props.event.text);
  const key = () => disclosureKey(disclosureScope(), `task:${props.event.id}`, "output");
  const navigation = () => taskInspectorForRoom(props.spaceId, props.roomId);
  return (
    <Column gap={1} testID={`task-ended:${props.event.id}`}>
      <If when={task()} else={<Label variant="caption" color="muted">Background task ended. Details are unavailable.</Label>}>
        {(t) => (
          <>
            <Row gap={1} align="center" wrap>
              <Icon name="server" size={14} color="muted" />
              <Label variant="caption" color="muted">Background task</Label>
              <Label variant="strong">{t().label}</Label>
              <Label variant="caption" color={toneForEvent("task_ended", "system", t())}>{taskEndSummary(t())}</Label>
              <If when={navigation()}>
                {registration => <InlineLink label="Show Task" accessibilityLabel={`Show background task ${t().label}`}
                  testID={`show-task:${props.event.id}`}
                  onPress={() => {
                    const current = navigation();
                    if (current && current === registration()) {
                      current.show({ spaceId: props.spaceId, roomId: props.roomId, taskId: t().id });
                    }
                  }} />}
              </If>
            </Row>
            <If when={props.delivery}>
              {(agent) => <Label variant="caption" color="muted" testID={`task-told:${props.event.id}`}>Told {agent()} while it was working</Label>}
            </If>
            <If when={t().tail}>
              {(tail) => <>
                <Row><DisclosureToggle label={isOpen(key()) ? "Hide Output" : "Show Output"} expanded={isOpen(key())}
                  onPress={() => toggle(key())} testID={`task-output-toggle:${props.event.id}`} /></Row>
                <If when={isOpen(key())}><CommandBlock text={tail()} testID={`task-output:${props.event.id}`} /></If>
              </>}
            </If>
          </>
        )}
      </If>
    </Column>
  );
}

export function ShellModeChangedRow(props: { event: RoomEvent }) {
  const change = () => readShellModeChange(props.event.text);
  const reason = (code: unknown) => code === "built_in_multiple_spaces" ? "the built-in runner serves more than one Space"
    : code === "classify_unavailable" ? "organization runners can’t use Decisions checks" : null;
  return (
    <Row gap={1} align="center" wrap testID={`shell-mode-changed:${props.event.id}`}>
      <Icon name="server" size={14} color="muted" />
      <If when={change()} else={<Label variant="caption" color="muted">Agent command mode changed.</Label>}>
        {(c) => <>
          <Label variant="caption" color="muted">{`${c().by} set agent commands to`}</Label>
          <Label variant="strong">{MODE_LABEL[c().to]}</Label>
          <If when={c().effective !== c().to}>
            <Label variant="caption" color="warning">{`(works as ${MODE_LABEL[c().effective]}${reason(c().reason) ? `: ${reason(c().reason)}` : ""})`}</Label>
          </If>
        </>}
      </If>
    </Row>
  );
}
