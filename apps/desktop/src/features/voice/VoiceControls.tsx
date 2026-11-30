// The voice controls a conversation shows: the mic button and its status
// line in a composer, Read aloud on a message, and the one hidden player.
// State lives in ./voiceState; these only bind it to the UI primitives.

import { cleanup, effect, untracked, Video } from "nsh";
import type { VoiceSettings } from "../../api/voice";
import { openSettings } from "../../store";
import { Action, ComposerContext, Label, Row, ToolbarIconButton } from "../../ui";
import {
  canRecord,
  cancelDictation,
  dictationFor,
  dictationNotSetUp,
  dismissDictation,
  finishDictation,
  loadVoiceSettings,
  readAloud,
  reading,
  readingEnded,
  readingError,
  readingFailed,
  readingKey,
  startDictation,
  voiceSettings,
} from "./voiceState";

const clock = (s: number) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
const notSetUp = (s: VoiceSettings | null) => !!s && !s.transcription.effective;

/**
 * The composer's mic: record, then transcribe into the draft through
 * `insert`. Shown only where this app can record. A dictation ends (nothing
 * inserted) when the composer switches to another conversation or goes.
 */
export function DictationButton(props: { scopeKey: string; spaceId: string | null; disabled?: boolean; insert: (text: string) => void; testID?: string }) {
  effect(() => {
    const key = props.scopeKey;
    cleanup(() => untracked(() => cancelDictation(key)));
  });
  effect(() => { if (canRecord()) void loadVoiceSettings(); });
  const state = () => dictationFor(props.scopeKey);
  const recording = () => state()?.phase === "recording";
  const press = () => {
    if (recording()) { void finishDictation(); return; }
    if (notSetUp(voiceSettings())) { dictationNotSetUp(props.scopeKey); return; }
    void startDictation(props.scopeKey, props.spaceId, props.insert);
  };
  return (
    <If when={canRecord()}>
      <ToolbarIconButton
        testID={props.testID ?? "dictate"}
        icon={recording() ? "stop" : "mic"}
        active={recording()}
        accessibilityLabel={recording() ? "Stop recording and transcribe into the message" : "Dictate: record and transcribe into the message"}
        tooltip={recording() ? "Stop and transcribe" : "Dictate"}
        disabled={props.disabled || state()?.phase === "transcribing"}
        onPress={press}
      />
    </If>
  );
}

/** The line in the composer while dictating: time and Done/Cancel, "Transcribing…", or what went wrong. */
export function DictationBar(props: { scopeKey: string; testID?: string }) {
  const state = () => dictationFor(props.scopeKey);
  const setUpMissing = () => state()?.phase === "error" && (state() as { setUp: boolean }).setUp;
  const id = props.testID ?? "dictation";
  return (
    <If when={state()}>
      {(s) => (
        <ComposerContext testID={id}>
          <Row grow gap={2} align="center">
            <If when={s().phase === "recording"}>
              <Label testID={`${id}-time`} color="danger" tabular>{`● ${clock((s() as { seconds: number }).seconds)}`}</Label>
              <Label variant="caption" color="muted">{`Recording, up to ${clock(voiceSettings()?.maxRecordingSeconds ?? 300)}. Nothing is sent until you send it.`}</Label>
            </If>
            <If when={s().phase === "transcribing"}>
              <Label variant="caption" color="muted" testID={`${id}-busy`}>Transcribing…</Label>
            </If>
            <If when={s().phase === "error"}>
              <Label variant="caption" color="danger" lines={2} testID={`${id}-error`}>
                {(s() as { message: string }).message}
              </Label>
            </If>
          </Row>
          <If when={s().phase === "recording"}>
            <Action compact variant="ghost" testID={`${id}-cancel`} label="Cancel" onPress={() => cancelDictation(props.scopeKey)} />
            <Action compact variant="primary" testID={`${id}-done`} label="Done" onPress={() => void finishDictation()} />
          </If>
          <If when={s().phase === "transcribing"}>
            <Action compact variant="ghost" testID={`${id}-cancel`} label="Cancel" onPress={() => cancelDictation(props.scopeKey)} />
          </If>
          <If when={s().phase === "error"}>
            <If when={setUpMissing()}>
              <Action compact variant="ghost" testID={`${id}-setup`} label="Set up" onPress={() => openSettings("speech-to-text")} />
            </If>
            <Action compact variant="ghost" testID={`${id}-dismiss`} label="Dismiss" onPress={() => dismissDictation(props.scopeKey)} />
          </If>
        </ComposerContext>
      )}
    </If>
  );
}

/** Whether Read aloud is offered: a text to speech connection is in use. */
export const readAloudReady = () => !!voiceSettings()?.speech.effective;

/** Read aloud on a message; pressed again (or on another message) it stops. */
export function ReadAloudButton(props: { messageKey: string; text: string; spaceId: string | null; testID?: string }) {
  effect(() => { void loadVoiceSettings(); });
  const active = () => readingKey() === props.messageKey;
  const failed = () => readingError()?.key === props.messageKey ? readingError()!.message : null;
  return (
    <If when={readAloudReady()}>
      <ToolbarIconButton
        testID={props.testID}
        icon={active() ? "stop" : "volume"}
        active={active()}
        accessibilityLabel={active() ? (reading()?.phase === "loading" ? "Preparing audio. Stop" : "Stop reading aloud") : failed() ? `Read aloud failed: ${failed()}. Try again` : "Read this message aloud"}
        tooltip={active() ? "Stop" : failed() ? `Couldn't read aloud: ${failed()}` : "Read aloud"}
        onPress={() => void readAloud(props.messageKey, props.text, props.spaceId)}
      />
    </If>
  );
}

/** The one player for Read aloud, out of sight. Mounted once by the Shell. */
export function VoicePlayer() {
  return (
    <If when={reading()?.phase === "playing" ? reading()?.url : null}>
      {(url) => (
        <Video
          src={url()}
          paused={false}
          class="absolute h-px w-px opacity-0"
          accessibilityElementsHidden
          onEnd={() => readingEnded()}
          onError={(e: { message?: string }) => void readingFailed(e?.message ?? "")}
        />
      )}
    </If>
  );
}
