// Scheduled prompts: prompts the server sends to the agent for the user, once
// or on a recurrence, in their personal Chat or a Space room. Each counts as
// the user asking the agent. This file is the page and its form; the list of
// tasks, their cards and history are in ScheduledTaskList.tsx.
//
// A new task opens as a one-time reminder at the next whole hour in this
// device's time zone, to the user's personal Chat: typing the prompt and
// confirming the shown time is enough. Everything stays editable, and
// nothing is scheduled until Schedule is pressed.

import { cleanup, effect, untracked } from "nsh";
import { loadErrorText } from "../api/client";
import { spaces } from "../store";
import { sentence } from "../ui/titleCase";
import { Action, Banner, Column, Field, Label, PageHeader, PageLayout, Picker, Row, SegmentedControl, SettingRow, SettingsGroup, Surface, Toggle } from "../ui";
import type { PickerItem } from "../ui";
import { ConnectionBanner } from "./Conversation";
import { TaskList } from "./ScheduledTaskList";
import {
  atTaskLimit,
  chooseZone,
  closeForm,
  destinationRooms,
  deviceZone,
  formCron,
  formCronPreview,
  formDestination,
  formEnabled,
  formError,
  formName,
  formOnceDate,
  formOnceTime,
  formOnceZone,
  formOpen,
  formPrompt,
  formRecurTime,
  formRecurrence,
  formTimezone,
  formWeekday,
  formWhen,
  formZoneChoice,
  loadSchedules,
  MAX_NAME_CHARS,
  MAX_ONCE_AHEAD_DAYS,
  MAX_PROMPT_CHARS,
  nameFromPrompt,
  onceZoneName,
  openNewTask,
  roomsFor,
  saveForm,
  scheduleBusy,
  scheduleNotice,
  setDestinationChat,
  setDestinationRoom,
  setDestinationSpace,
  tasks,
  tasksError,
  tickNow,
  typeZone,
} from "./discovery/scheduleState";
import type { RecurrenceKind, ZoneChoice } from "./discovery/scheduleState";
import { describeInstant, onceInstant, WEEKDAY_NAMES } from "./discovery/time";

/** How often "Next in …" is brought up to date while the page is shown. */
const TICK_MS = 30_000;

export function ScheduledTasksView() {
  // Opening the page loads the list fresh, and keeps "in 3 h" current.
  effect(() => untracked(() => void loadSchedules()));
  tickNow();
  const timer = setInterval(tickNow, TICK_MS);
  cleanup(() => clearInterval(timer));
  return (
    <Surface variant="panel" grow testID="schedules-view">
      <ConnectionBanner />
      <PageLayout width="list" gap={6} testID="schedules-page">
        <PageHeader title="Scheduled Prompts" subtitle="Prompts Metro sends for you, once or on a repeat.">
          <If when={!formOpen()}>
            <Action testID="schedule-new" label="New Prompt" variant="primary" disabled={atTaskLimit()} onPress={openNewTask} />
          </If>
        </PageHeader>
        <Messages />
        <If when={formOpen()}>
          <TaskForm />
        </If>
        <TaskList />
      </PageLayout>
    </Surface>
  );
}

function Messages() {
  return (
    <Column gap={2}>
      <If when={tasksError()}>
        {(message) => (
          <Banner
            tone="danger"
            variant="inline"
            testID="schedules-error"
            /* The list never loaded: a load error. Otherwise an action failed and the list may be stale. */
            title={tasks() === null ? sentence("Couldn't load scheduled prompts") : undefined}
            message={tasks() === null ? loadErrorText(message(), "Scheduled Prompts") : message()}
            action={<Action testID="schedules-reload" label={tasks() === null ? "Try Again" : "Refresh"} variant="secondary" compact onPress={() => void loadSchedules()} />}
          />
        )}
      </If>
      <If when={scheduleNotice()}>{(message) => <Banner tone="success" variant="inline" testID="schedules-notice" message={message()} />}</If>
    </Column>
  );
}

// ------------------------------------------------------------------ the form

function TaskForm() {
  const editing = () => formOpen()?.mode === "edit";
  return (
    <SettingsGroup title={editing() ? "Edit Prompt" : "New Prompt"} testID="schedule-form">
      <SettingRow label="Prompt" stacked>
        <Field
          testID="schedule-prompt"
          accessibilityLabel="Prompt the agent gets"
          value={formPrompt()}
          onChange={formPrompt.set}
          placeholder="Remind me to send the weekly report."
          multiline
          autoFocus={!editing()}
          maxLength={MAX_PROMPT_CHARS}
        />
      </SettingRow>
      <SettingRow label="When">
        <SegmentedControl
          testID="schedule-when"
          accessibilityLabel="When it fires"
          value={formWhen()}
          onChange={formWhen.set}
          options={[
            { value: "once", label: "Once" },
            { value: "recurring", label: "Repeats" },
          ]}
        />
      </SettingRow>
      <If when={formWhen() === "once"} else={<RecurringRows />}>
        <OnceRows />
      </If>
      <DestinationRows />
      <SettingRow label="Name" stacked>
        <Field
          testID="schedule-name"
          accessibilityLabel="Prompt name (optional)"
          value={formName()}
          onChange={formName.set}
          placeholder={nameFromPrompt(formPrompt()) || "Optional: the prompt's first line"}
          maxLength={MAX_NAME_CHARS}
        />
      </SettingRow>
      <SettingRow label="Active" description={formEnabled() ? undefined : "Saved paused: it won't fire until you resume it."}>
        <Toggle testID="schedule-enabled" label="Active" checked={formEnabled()} onChange={formEnabled.set} />
      </SettingRow>
      <If when={formError()}>
        {(message) => (
          <Column padX={4} padY={2}>
            <Banner tone="danger" variant="inline" testID="schedule-form-error" message={message()} />
          </Column>
        )}
      </If>
      <Row padX={4} padY={3} gap={2} justify="end">
        <Action testID="schedule-cancel" label="Cancel" variant="ghost" onPress={closeForm} />
        <Action
          testID="schedule-save"
          label={editing() ? "Save Changes" : "Schedule"}
          busyLabel="Saving…"
          busy={scheduleBusy() === "save"}
          variant="primary"
          onPress={() => void saveForm()}
        />
      </Row>
    </SettingsGroup>
  );
}

function DestinationRows() {
  const items = (): PickerItem[] => [{ value: "chat", label: "Your Personal Chat" }, ...spaces().map((s) => ({ value: `space:${s.id}`, label: s.name, group: "A room in a Space you're in" }))];
  const value = () => {
    const d = formDestination();
    return d.kind === "chat" ? "chat" : `space:${d.spaceId}`;
  };
  const onChange = (v: string | null) => {
    if (v?.startsWith("space:")) setDestinationSpace(v.slice("space:".length));
    else setDestinationChat();
  };
  const spaceDest = () => {
    const d = formDestination();
    return d.kind === "room" ? d : null;
  };
  const roomItems = (sid: string): PickerItem[] =>
    (roomsFor(sid) ?? []).map((r) => ({ value: r.id, label: r.parentRoomId ? `Thread: ${r.name}` : `#${r.name}` }));
  const recipient = () => {
    const d = formDestination();
    if (d.kind === "chat") return "To: the agent in your personal Chat";
    const space = spaces().find((s) => s.id === d.spaceId);
    if (!space) return "You're not a member of that Space now. Pick another destination.";
    const room = d.roomId ? roomsFor(d.spaceId)?.find((r) => r.id === d.roomId) : null;
    return room ? `To: the agent in ${space.name} · #${room.name}` : `Pick a room in ${space.name}.`;
  };
  return (
    <SettingRow label="Where" stacked>
      <Column gap={2}>
        <Row gap={2} wrap>
          <Picker testID="schedule-destination" accessibilityLabel="Where the prompt goes" items={items()} value={value()} onChange={onChange} />
          <If when={spaceDest()}>
            {(d) => {
              const failed = () => {
                const own = destinationRooms()[d().spaceId];
                return own && "error" in own ? own.error : null;
              };
              return (
                <If
                  when={roomsFor(d().spaceId)}
                  else={
                    <Label variant="caption" color={failed() ? "danger" : "muted"} testID="schedule-rooms-state">
                      {failed() ?? "Loading rooms…"}
                    </Label>
                  }
                >
                  <Picker
                    testID="schedule-room"
                    accessibilityLabel="Room or thread"
                    items={roomItems(d().spaceId)}
                    value={d().roomId}
                    onChange={(v) => v && setDestinationRoom(v)}
                    placeholder="Pick a Room"
                  />
                </If>
              );
            }}
          </If>
        </Row>
        <Label variant="caption" color="muted" testID="schedule-recipient">
          {recipient()}
        </Label>
      </Column>
    </SettingRow>
  );
}

function OnceRows() {
  const preview = () => {
    const at = onceInstant(formOnceDate(), formOnceTime(), onceZoneName());
    if (!at.ok) return { ok: false, text: at.error };
    const zone = onceZoneName();
    const utc = describeInstant(at.instantMs, "UTC");
    return { ok: true, text: zone === "UTC" ? `Fires ${utc}.` : `Fires ${describeInstant(at.instantMs, zone)}, which is ${utc}.` };
  };
  return (
    <Column>
      <SettingRow label="Date and Time" stacked>
        <Row gap={2} align="center">
          <Field testID="schedule-once-date" accessibilityLabel={`Date, YYYY-MM-DD, at most ${MAX_ONCE_AHEAD_DAYS} days ahead`} value={formOnceDate()} onChange={formOnceDate.set} placeholder="YYYY-MM-DD" maxLength={10} />
          <Field testID="schedule-once-time" accessibilityLabel="Time, HH:MM, 24-hour" value={formOnceTime()} onChange={formOnceTime.set} placeholder="HH:MM" maxLength={5} />
        </Row>
      </SettingRow>
      <SettingRow label="Time Zone">
        <SegmentedControl
          testID="schedule-once-zone"
          accessibilityLabel="Time zone of the date and time"
          value={formOnceZone()}
          onChange={formOnceZone.set}
          options={[
            { value: "device", label: `This Device (${deviceZone()})` },
            { value: "utc", label: "UTC" },
          ]}
        />
      </SettingRow>
      <Column padX={4} padY={2}>
        <Label variant="caption" color={preview().ok ? "muted" : "danger"} testID="schedule-once-preview">
          {preview().text}
        </Label>
      </Column>
    </Column>
  );
}

function RecurringRows() {
  const weekdayItems: PickerItem[] = WEEKDAY_NAMES.map((name, i) => ({ value: String(i), label: name }));
  const zone = () => formTimezone().trim();
  return (
    <Column>
      <SettingRow label="Repeats">
        <SegmentedControl<RecurrenceKind>
          testID="schedule-repeat"
          accessibilityLabel="How it repeats"
          value={formRecurrence()}
          onChange={formRecurrence.set}
          options={[
            { value: "daily", label: "Every Day" },
            { value: "weekdays", label: "Weekdays" },
            { value: "weekly", label: "Weekly" },
            { value: "custom", label: "Cron" },
          ]}
        />
      </SettingRow>
      <If
        when={formRecurrence() === "custom"}
        else={
          <SettingRow label="At" stacked>
            <Row gap={2} align="center">
              <Field testID="schedule-repeat-time" accessibilityLabel="Time, HH:MM, 24-hour" value={formRecurTime()} onChange={formRecurTime.set} placeholder="HH:MM" maxLength={5} />
              <If when={formRecurrence() === "weekly"}>
                <Picker testID="schedule-weekday" accessibilityLabel="Day of the week" items={weekdayItems} value={String(formWeekday())} onChange={(v) => v !== null && formWeekday.set(Number(v))} />
              </If>
            </Row>
          </SettingRow>
        }
      >
        <SettingRow
          label="Cron Expression"
          description="Minute hour day month weekday: 30 8 * * 1-5 is 08:30 on weekdays. At most every 15 minutes."
          stacked
        >
          <Field testID="schedule-cron" accessibilityLabel="Cron expression" value={formCron()} onChange={formCron.set} placeholder="0 9 * * 1-5" maxLength={100} />
        </SettingRow>
      </If>
      <SettingRow label="Time Zone" stacked>
        <Column gap={2}>
          <SegmentedControl<ZoneChoice>
            testID="schedule-zone"
            accessibilityLabel="Time zone of the schedule"
            value={formZoneChoice()}
            onChange={chooseZone}
            options={[
              { value: "device", label: `This Device (${deviceZone()})` },
              { value: "utc", label: "UTC" },
              { value: "other", label: "Other" },
            ]}
          />
          <Field testID="schedule-timezone" accessibilityLabel="Time zone (IANA name)" value={formTimezone()} onChange={typeZone} placeholder="An IANA name, such as Asia/Manila" maxLength={64} />
        </Column>
      </SettingRow>
      <Column padX={4} padY={2}>
        <Label variant="caption" color={formCronPreview() ? "muted" : "danger"} testID="schedule-cron-preview">
          {formCronPreview()
            ? `Sends cron “${formCronPreview()}” in ${zone() || "(no time zone)"}.`
            : "Enter the time as HH:MM, for example 09:00."}
        </Label>
      </Column>
    </Column>
  );
}
