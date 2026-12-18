import { cleanup, signal } from "nsh";
import type { InputRef, JSX } from "nsh";
import { loadErrorText } from "../../api/client";
import type { TurnModelChoice } from "../../api/client";
import type { Draft, PageDiagnostic } from "../../api/pages";
import { hasSpace, goPages, refreshPages, rememberPageDraftModel, watchPageScope } from "../../pagesState";
import { apiClient, sessionGuard, spaces } from "../../store";
import { Action, Banner, Column, Field, Label, Row } from "../../ui";
import { ComposerModelTrigger, ModelOptionPicker, ThinkingChoice } from "../../ui/composerModelTrigger";
import { createComposerCatalog } from "../composerModels/catalog";

export function scopeName(spaceId?: string | null) {
  return spaceId ? spaces().find(s => s.id === spaceId)?.name ?? "Space" : "Personal";
}

export function scopeAudience(spaceId?: string | null) {
  return spaceId ? `Members of ${scopeName(spaceId)}` : "Only you";
}

export function showPage(page: { id: string; space_id: string | null }) {
  goPages({ kind: "page", id: page.id, spaceId: page.space_id ?? undefined });
  void refreshPages();
}

export function showDraft(draft: Draft, choice?: TurnModelChoice) {
  rememberPageDraftModel(draft.id, choice);
  goPages({ kind: "draft", id: draft.id, spaceId: draft.space_id ?? undefined, returnPage: draft.page_id ?? undefined });
}

/** A failed Pages request; a failed load passes `title` ("Couldn't load …") and the `feature`, so the cause reads friendly. */
export function PagesError(props: { message: string; onRetry?: () => void; retryLabel?: string; testID?: string; title?: string; feature?: string }) {
  return <If when={props.message}>
    <Banner testID={props.testID ?? "pages-error"} variant="inline" tone="danger" title={props.title}
      message={props.feature ? loadErrorText(props.message, props.feature) : props.message}
      action={props.onRetry ? <Action compact label={props.retryLabel ?? "Try Again"} onPress={() => props.onRetry?.()} /> : undefined} />
  </If>;
}

export function Diagnostics(props: { items: PageDiagnostic[] }) {
  return <If when={props.items.length}>
    <Column gap={1} testID="page-diagnostics">
      <Label variant="strong">Source Diagnostics</Label>
      <Each of={props.items.slice(0, 100)}>{item =>
        <Label color="warning" variant="caption">{`Line ${item().line}, column ${item().column}${item().key ? ` · ${item().key}` : ""}: ${item().message}`}</Label>
      }</Each>
    </Column>
  </If>;
}

/** Same model options, provider grouping and thinking controls as the chat
 * composer, but with a separate per-form catalog and an explicit page scope. */
function createPageModel(scopeId: () => string | null, initial?: TurnModelChoice) {
  const catalog = createComposerCatalog();
  const open = signal(false);
  // Explicit intent lives outside the fetchable catalogue. A refresh, failed
  // request, or lost share can remove options but can't choose Default.
  const intent = signal<{ scope: string | null; choice: TurnModelChoice } | null>(initial ? { scope: scopeId(), choice: initial } : null);
  const pin = () => intent()?.scope === scopeId() ? intent()?.choice : undefined;
  const current = () => catalog.current(scopeId());
  const selected = () => {
    const choice = pin();
    return choice && current()?.targets.find(t => t.choice.connectionId === choice.connectionId && (t.choice.modelId ?? t.modelId) === choice.modelId);
  };
  let alive = true;
  const load = async () => {
    const client = apiClient(), scope = scopeId();
    if (!client || !hasSpace(scope)) return;
    const guard = sessionGuard(scope ?? undefined);
    await catalog.load(scope, () => alive && guard() && scopeId() === scope && hasSpace(scope),
      () => client.availableCatalog(scope).then(result => result.models),
      () => client.providerCatalog().then(result => result.providers.map(({ id, name }) => ({ id, name }))));
  };
  let initialized = false;
  watchPageScope(scopeId, (_, visible, switched) => {
    catalog.clear();
    if (initialized && switched) { intent.set(null); open.set(false); }
    initialized = true;
    if (visible && (open() || pin())) void load();
  });
  cleanup(() => { alive = false; catalog.clear(); });
  const error = () => {
    if (!hasSpace(scopeId())) return "You no longer have access to this Space. Choose a different scope.";
    const choice = pin(), target = selected();
    if (!choice) return "";
    if (current()?.phase === "loading") return "Checking your selected model…";
    if (!target || (choice.reasoningEffort && !target.levels.includes(choice.reasoningEffort)))
      return "The selected model or thinking level is unavailable. Open Model to choose again or explicitly select Default.";
    return "";
  };
  const pick = (key: string, level?: string) => {
    if (!key) { intent.set(null); return; }
    const target = current()?.targets.find(t => t.key === key);
    if (target && (!level || target.levels.includes(level))) {
      intent.set({ scope: scopeId(), choice: { ...target.choice, modelId: target.choice.modelId ?? target.modelId, reasoningEffort: level } });
    }
  };
  return { open, current, selected, pin, pick, error, load, alive: () => alive };
}

function PageModel(props: { model: ReturnType<typeof createPageModel>; disabled?: boolean; compact?: boolean }) {
  const { open, current, selected, pin, pick, load } = props.model;
  return <Column gap={2}>
    <Row stacked={!props.compact} gap={props.compact ? 1 : 2} align={props.compact ? "center" : "start"} wrap={props.compact}>
      <Label variant="strong">Model for This Draft</Label>
      <ComposerModelTrigger model={selected()?.model ?? (pin()?.modelId || (pin() ? "Check selection" : null))}
        thinking={pin()?.reasoningEffort ?? "Provider default"} mark={selected()?.provider.mark ?? null}
        accessibilityLabel="Model for this draft" onPress={() => {
          if (props.disabled) return;
          open.set(!open());
          if (open()) void load();
        }} />
    </Row>
    <If when={open()}>
      <If when={current()?.phase === "ready"} else={<Row gap={2} align="center">
        <Label variant="caption">{current()?.phase === "failed" ? "Could not load available models." : "Loading available models…"}</Label>
        <If when={current()?.phase === "failed"}><Action compact label="Try Again" onPress={() => void load()} /></If>
        <If when={current()?.phase === "failed" && pin()}><Action compact label="Use Default Model" disabled={props.disabled} onPress={() => pick("")} /></If>
      </Row>}>
        <ModelOptionPicker testID="page-model-options" value={selected()?.key ?? (pin() ? null : "")}
          options={[{ value: "", model: "Default Model", title: "Default Model", detail: "Your normal routing" },
            ...(current()?.targets ?? []).map(t => ({ value: t.key, model: t.model, modelId: t.modelId, provider: t.provider,
              detail: [t.connection, t.detail].filter(Boolean).join(" · "), title: t.label, thinking: t.levels.join(" · ") }))]}
          onChange={key => { if (!props.disabled) pick(key ?? ""); }} />
        <If when={selected()?.levels.length}>
          <ThinkingChoice testID="page-model-thinking" value={pin()?.reasoningEffort ?? ""}
            options={[{ value: "", label: "Provider Default" }, ...(selected()?.levels ?? []).map(level => ({ value: level, label: level }))]}
            onChange={level => { const key = selected()?.key; if (key && !props.disabled) pick(key, level || undefined); }} />
        </If>
      </If>
    </If>
  </Column>;
}

type DraftSend = (prompt: string, choice?: TurnModelChoice) => void;
export function DraftPrompt(props: {
  spaceId: string | null; initial?: string; initialModel?: TurnModelChoice; label?: string; busy?: boolean; blocked?: boolean;
  compact?: boolean; focus?: boolean; inputRef?: (node: InputRef) => void; onCancel?: () => void;
  layout?: (fields: JSX.Element, generate: JSX.Element, checking: () => boolean) => JSX.Element;
} & ({ onSubmit: DraftSend; prepareSubmit?: never } | { prepareSubmit: () => DraftSend; onSubmit?: never })) {
  const prompt = signal(props.initial ?? "");
  const checking = signal(false);
  const model = createPageModel(() => props.spaceId, props.initialModel);
  const submit = async () => {
    const text = prompt().trim(), choice = model.pin(), sid = props.spaceId;
    if (props.busy || props.blocked || checking() || !text || model.error()) return;
    const send = props.prepareSubmit?.() ?? props.onSubmit;
    if (!send) return;
    if (!choice) { send(text); return; }
    const grant = sessionGuard(sid ?? undefined);
    checking.set(true);
    try {
      // A share, device or model list can change while this sheet stays open.
      // Verify the explicit choice again; the server then checks at use time.
      await model.load();
      if (model.alive() && grant() && props.spaceId === sid && model.pin() === choice && !model.error()) send(text, choice);
    } finally { if (model.alive()) checking.set(false); }
  };
  const privacyNote = () => <Label variant="caption" color="muted">Only you can review this draft until you apply it.</Label>;
  const fields = <Column gap={2}>
    <Field testID="page-prompt" accessibilityLabel={props.label ?? "Describe the page you want"} multiline value={prompt()}
      placeholder={props.label ?? "Describe the page you want"} onChange={prompt.set} maxLength={4000} disabled={props.busy || checking()}
      autoFocus={props.focus} inputRef={node => props.inputRef?.(node)} onCancel={props.onCancel} />
    <PageModel model={model} compact={props.compact} disabled={props.busy || checking()} />
    <If when={model.error()}>{message => <Label color="warning">{message()}</Label>}</If>
    <If when={!props.compact}>{privacyNote()}</If>
  </Column>;
  const generate = <Action testID="page-generate" label="Generate Draft" busyLabel={checking() ? "Checking Model…" : "Building Draft…"} variant="primary"
    disabled={props.blocked || !prompt().trim() || !!model.error()} busy={props.busy || checking()} onPress={() => void submit()} />;
  return props.layout ? props.layout(fields, generate, checking) : <Column gap={2}>
    {fields}
    <Row gap={2} wrap align="center" justify={props.compact ? "between" : "end"}>
      <If when={props.compact}>{privacyNote()}</If>
      {generate}
    </Row>
  </Column>;
}
