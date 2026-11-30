// Settings › Voice: Speech to text (dictation in the composers) and Text to
// speech (Read aloud, and reading agent replies aloud). Each page picks the
// connection (your default, or any you can use: your own or one shared with
// you), shows its model, and has a Test. Connections themselves are added in
// Model connections, like every other capability.

import { batch, cleanup, effect, signal, untracked } from "nsh";
import type { AvailableModel } from "../../api/client";
import { SUGGESTED_VOICES, VOICE_NAME } from "../../api/voice";
import { apiClient, onSessionEnd, openSettings, sessionGuard } from "../../store";
import { settingsAccountScope } from "../../settings";
import { Action, Banner, Column, compactWidth, Field, Label, PageHeader, PageLayout, Picker, Row, SettingRow, SettingsGroup, Toggle } from "../../ui";
import type { PickerItem } from "../../ui";
import {
  canRecord,
  dictationBlock,
  dictationFor,
  cancelDictation,
  finishDictation,
  loadVoiceSettings,
  readAloud,
  readingError,
  readingKey,
  saveVoiceSettings,
  startDictation,
  stopReading,
  voiceSaving,
  voiceSettings,
  voiceSettingsError,
  voiceSupport,
} from "./voiceState";

type Kind = "transcription" | "speech";

const usable = signal<AvailableModel[] | null>(null);
const usableError = signal<string | null>(null);
onSessionEnd(() => batch(() => { usable.set(null); usableError.set(null); }));

async function loadUsable() {
  const c = apiClient();
  if (!c) return;
  const still = sessionGuard();
  try {
    // Every scope you can use a connection in; each use checks its own again.
    const models = await c.availableModels(undefined);
    if (still()) { usable.set(models.filter((m) => m.capability === "transcription" || m.capability === "speech")); usableError.set(null); }
  } catch (e) {
    if (still()) usableError.set(e instanceof Error ? e.message : String(e));
  }
}

function choiceItems(kind: Kind): PickerItem[] {
  const list = (usable() ?? []).filter((m) => m.capability === kind && m.model);
  return [
    { value: "", label: "Your default", detail: "Your own default connection of this kind" },
    ...list.map((m) => ({
      value: m.connectionId,
      label: m.name,
      group: m.owned ? "Yours" : "Shared with you",
      detail: m.owned ? `${m.model}` : `${m.model} · on its owner's endpoint; they see what is sent and may pay for it`,
    })),
  ];
}

function useVoicePage() {
  effect(() => {
    void loadVoiceSettings(true);
    void loadUsable();
  });
}

function ConnectionChoice(props: { kind: Kind; testID: string }) {
  const settings = voiceSettings;
  const choice = () => (props.kind === "speech" ? settings()?.speech : settings()?.transcription);
  const effective = () => choice()?.effective ?? null;
  return (
    <>
      <SettingRow label="Connection" description="Add one in Model connections; a connection someone shared with you works too." stacked>
        <Row gap={2} align="center" wrap>
          <Picker testID={`${props.testID}-connection`} accessibilityLabel="Connection" items={choiceItems(props.kind)}
            value={choice()?.connectionId ?? ""} disabled={voiceSaving() || !settings()}
            onChange={(v) => void saveVoiceSettings(props.kind === "speech" ? { speechConnectionId: v || null } : { transcriptionConnectionId: v || null })} />
          <Action testID={`${props.testID}-add`} variant="ghost" compact label="Model connections" onPress={() => openSettings("connections")} />
        </Row>
      </SettingRow>
      <SettingRow label="In use" description={effective()
        ? `${effective()!.name} · ${effective()!.model}${effective()!.owned ? "" : " · shared with you"}`
        : voiceSupport() === "loading" ? "Checking voice settings…"
        : voiceSupport() === "unavailable" ? "Voice settings couldn't be loaded from this server."
        : props.kind === "speech" ? "None yet: add a text to speech connection." : "None yet: add a speech to text connection."}
        testID={`${props.testID}-effective`} />
    </>
  );
}

function Problems() {
  return (
    <>
      <If when={voiceSettingsError()}>{(m) => <Banner variant="inline" tone="danger" testID="voice-settings-error" message={m()} />}</If>
      <If when={usableError()}>{(m) => <Banner variant="inline" tone="warning" message={`Your connections couldn't be listed: ${m()}`} />}</If>
    </>
  );
}

const PRIVACY_STT = "Metro sends your recording to the speech-to-text endpoint when you stop and transcribe or reach the time limit. Cancel before upload to discard it. Whoever runs the endpoint receives the audio; a shared connection's owner may pay for it.";
const PRIVACY_TTS = "Whoever runs the text-to-speech endpoint receives the message text. Metro may use a temporary audio file on this device if the desktop player needs it.";

export function SpeechToTextSettings() {
  useVoicePage();
  const key = "settings:test-dictation";
  effect(() => { cleanup(() => untracked(() => cancelDictation(key))); });
  const tested = signal<string | null>(null);
  const state = () => dictationFor(key);
  return (
    <PageLayout testID="speech-to-text-settings" pad={compactWidth() ? 4 : 6} gap={6}>
      <PageHeader title="Speech to text" subtitle="Dictate into any message box: record, check the text, then send it yourself." scope={settingsAccountScope()} />
      <Problems />
      <SettingsGroup title="Dictation" description={PRIVACY_STT}>
        <ConnectionChoice kind="transcription" testID="stt" />
        <SettingRow label="Test" description={dictationBlock()?.message ??
          "Record a few words to see the transcript. Metro won't post it to a conversation."} stacked>
          <If when={canRecord()}>
            <Column gap={2}>
              <Row gap={2} align="center" wrap>
                <If when={state()?.phase === "recording"}>
                  <Action testID="stt-test-stop" variant="primary" label="Stop and transcribe" onPress={() => void finishDictation()} />
                </If>
                <If when={state()?.phase === "starting" || state()?.phase === "recording" || state()?.phase === "transcribing"} else={
                  <Action testID="stt-test" label="Record a test" disabled={!!dictationBlock()}
                    onPress={() => { tested.set(null); void startDictation(key, null, (t) => tested.set(t)); }} />
                }>
                  <If when={state()?.phase === "starting"}><Label>Waiting for the microphone…</Label></If>
                  <If when={state()?.phase === "transcribing"}><Label>Transcribing…</Label></If>
                  <Action testID="stt-test-cancel" variant="ghost" label="Cancel" onPress={() => cancelDictation(key)} />
                </If>
              </Row>
              <If when={tested()}>{(t) => <Label testID="stt-test-result" lines={4}>{`“${t()}”`}</Label>}</If>
              <If when={state()?.phase === "error" ? state() : null}>
                {(s) => <Label testID="stt-test-error" color="danger">{(s() as { message: string }).message}</Label>}
              </If>
            </Column>
          </If>
        </SettingRow>
      </SettingsGroup>
    </PageLayout>
  );
}

export function TextToSpeechSettings() {
  useVoicePage();
  const voiceDraft = signal<string | null>(null);
  const voice = () => voiceDraft() ?? voiceSettings()?.voice ?? "";
  const voiceProblem = () => (voice() && !VOICE_NAME.test(voice()) ? "Letters, digits and _ - . + : only, up to 64." : null);
  const saveVoice = async () => {
    if (voiceProblem()) return;
    if (await saveVoiceSettings({ voice: voice().trim() || null })) voiceDraft.set(null);
  };
  const testKey = "settings:test-speech";
  return (
    <PageLayout testID="text-to-speech-settings" pad={compactWidth() ? 4 : 6} gap={6}>
      <PageHeader title="Text to speech" subtitle="Have messages read aloud." scope={settingsAccountScope()} />
      <Problems />
      <SettingsGroup title="Read aloud" description={PRIVACY_TTS}>
        <ConnectionChoice kind="speech" testID="tts" />
        <SettingRow label="Voice" description={`Empty uses ${voiceSettings()?.defaultVoice ?? "alloy"}. OpenAI offers ${SUGGESTED_VOICES.join(", ")}; other endpoints list their own.`} stacked>
          <Row gap={2} align="center" wrap>
            <Field testID="tts-voice" accessibilityLabel="Voice" placeholder={voiceSettings()?.defaultVoice ?? "alloy"} value={voice()}
              onChange={voiceDraft.set} maxLength={64} />
            <Action testID="tts-voice-save" label="Save" busy={voiceSaving()} busyLabel="Saving…"
              disabled={voiceDraft() === null || !!voiceProblem()} onPress={() => void saveVoice()} />
          </Row>
          <If when={voiceProblem()}>{(m) => <Label color="danger">{m()}</Label>}</If>
        </SettingRow>
        <SettingRow label="Test" description="Hear the voice with a short sentence." stacked>
          <Row gap={2} align="center">
            <Action testID="tts-test" label={readingKey() === testKey ? "Stop" : "Play a sample"}
              busy={false} disabled={!voiceSettings()?.speech.effective}
              onPress={() => readingKey() === testKey ? stopReading() : void readAloud(testKey, "Hello! This is how Metro reads messages aloud.", null)} />
          </Row>
          <If when={readingError()?.key === testKey ? readingError() : null}>{(e) => <Label testID="tts-test-error" color="danger">{e().message}</Label>}</If>
        </SettingRow>
      </SettingsGroup>
      <SettingsGroup title="Agent replies">
        <SettingRow label="Read agent replies aloud"
          description="New replies in the conversation you're viewing, only while Metro is in use. Earlier messages are never read by themselves.">
          <Toggle testID="tts-auto" label="Read agent replies aloud" checked={voiceSettings()?.readRepliesAloud === true}
            disabled={voiceSaving() || !voiceSettings()} onChange={(on) => void saveVoiceSettings({ readRepliesAloud: on })} />
        </SettingRow>
      </SettingsGroup>
    </PageLayout>
  );
}
