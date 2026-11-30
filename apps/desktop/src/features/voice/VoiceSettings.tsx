// Settings › Voice: Speech to text (dictation in the composers) and Text to
// speech (Read aloud, and reading agent replies aloud). Each page picks the
// connection (your default, or any you can use: your own or one shared with
// you), shows its model, and has a Test. Connections themselves are added in
// Model connections, like every other capability; each page lists the ways
// this server offers (OpenAI, a custom endpoint the server calls, a server on
// this computer) and opens that way's form there.

import { batch, cleanup, effect, signal, untracked } from "nsh";
import type { AvailableModel } from "../../api/client";
import { SUGGESTED_VOICES, VOICE_NAME } from "../../api/voice";
import { apiClient, onSessionEnd, openSettings, sessionGuard } from "../../store";
import { catalog, loadProviders, providerById, settingsAccountScope } from "../../settings";
import { DESKTOP_ONLY, desktopOnly } from "../../platform";
import { VOICE_EXAMPLE_URL } from "../../device/bridge";
import { VOICE_WAYS } from "../providerGroups";
import { startAdding } from "../ProvidersSettings";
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
    // The ways to add a connection come from the server's catalog.
    untracked(() => { if (!catalog()) void loadProviders(); });
  });
}

/** Opens Model connections on the form of one way (a catalog id). */
function addWay(id: string) {
  startAdding(id);
  openSettings("connections");
}

/**
 * The ways to add a connection of this kind that the server offers: OpenAI,
 * a custom endpoint the server calls (only on a URL the operator approved),
 * and a server on this computer (set up in the desktop app).
 */
function AddWays(props: { kind: Kind; testID: string }) {
  const ways = () => VOICE_WAYS[props.kind];
  const offered = (id: string) => !!catalog() && !!providerById(id);
  const any = () => offered(ways().openai) || offered(ways().custom) || offered(ways().device);
  const approved = () => (catalog()?.allowedBaseUrls ?? []).length > 0;
  const stt = props.kind === "transcription";
  const what = stt ? "recording" : "text";
  return (
    <If when={any()}>
      <SettingsGroup title={stt ? "Add a speech to text connection" : "Add a text to speech connection"}
        description="It's yours alone until you share it in Model connections." testID={`${props.testID}-ways`}>
        <If when={offered(ways().openai)}>
          <SettingRow label="OpenAI" description={`Your OpenAI API key, stored encrypted on the server. OpenAI receives the ${what}.`}>
            <Action testID={`${props.testID}-add-openai`} label="Add…" compact onPress={() => addWay(ways().openai)} />
          </SettingRow>
        </If>
        <If when={offered(ways().custom)}>
          <SettingRow label="Custom endpoint (server)" testID={`${props.testID}-custom`}
            description={approved()
              ? `An OpenAI-compatible server your operator approved. Metro's server sends it the ${what}.`
              : `An OpenAI-compatible server that Metro's server calls. Your operator has to approve its URL first, and none is approved yet: ask them, or use On this computer.`}>
            <Action testID={`${props.testID}-add-custom`} label="Add…" compact onPress={() => addWay(ways().custom)} />
          </SettingRow>
        </If>
        <If when={offered(ways().device)}>
          <SettingRow label="On this computer" testID={`${props.testID}-device`}
            description={`${stt ? "A local Whisper server" : "A local text to speech server"}, such as ${VOICE_EXAMPLE_URL}. Metro reaches it from this computer while Metro is open; any key stays here.`}>
            <If when={desktopOnly.bridge()} else={<Label testID={`${props.testID}-device-desktop-only`} color="muted">{DESKTOP_ONLY}</Label>}>
              <Action testID={`${props.testID}-add-device`} label="Set up…" compact onPress={() => addWay(ways().device)} />
            </If>
          </SettingRow>
        </If>
      </SettingsGroup>
    </If>
  );
}

function ConnectionChoice(props: { kind: Kind; testID: string }) {
  const settings = voiceSettings;
  const choice = () => (props.kind === "speech" ? settings()?.speech : settings()?.transcription);
  const effective = () => choice()?.effective ?? null;
  return (
    <>
      <SettingRow label="Connection" description="Add one below or in Model connections; a connection someone shared with you works too." stacked>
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
        : props.kind === "speech" ? "None yet: add a text to speech connection below." : "None yet: add a speech to text connection below."}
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
      <AddWays kind="transcription" testID="stt" />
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
      <AddWays kind="speech" testID="tts" />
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
