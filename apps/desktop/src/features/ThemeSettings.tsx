// Appearance → Theme: Metro's built-in theme, the JSON themes saved on this
// computer (or in this browser), and what to do with them: Use, Edit (JSON with
// a live preview), Duplicate, Delete, Import JSON and the example theme.
// Themes are saved locally, never to the signed-in account. Format and keys:
// docs/themes.md.

import { cleanup, computed, effect, signal, untracked } from "nsh";
import type { ViewRef } from "nsh";
import { Action, ActionBar, Badge, Banner, BUILTIN_THEME_ID, Column, compactWidth, ConfirmInline, Field, FormRow, Label, Modal, Row, SettingRow, SettingsGroup, ThemeEditor } from "../ui";
import { activeThemeId, deleteTheme, duplicateTheme, importTheme, loadSavedThemes, nameProblem, parseTheme, saveTheme, savedThemes, selectTheme, showChosenTheme, showTheme, themeStartupNotice } from "../ui";
import type { SavedTheme } from "../ui";
import { isWebApp } from "../platform";
import { pickThemeFile, saveExampleTheme } from "./themeFiles";

type Feedback = { tone: "success" | "danger"; message: string };

const asJson = (theme: Pick<SavedTheme, "name" | "cssVars">) =>
  JSON.stringify({ name: theme.name, version: 1, cssVars: theme.cssVars }, null, 2) + "\n";

export function ThemeSettings() {
  const web = isWebApp();
  const where = web ? "in this browser" : "on this computer";
  const feedback = signal<Feedback | null>(null);
  const importing = signal(false);
  const editing = signal<string | null>(null);
  const busy = signal(false);
  void loadSavedThemes();
  const report = (result: { ok: true; message: string } | { ok: false; error: string }) =>
    feedback.set(result.ok ? { tone: "success", message: result.message } : { tone: "danger", message: result.error });

  const use = async (id: string, name: string) => {
    if (busy()) return;
    busy.set(true);
    const result = await selectTheme(id);
    busy.set(false);
    feedback.set(result.ok ? { tone: "success", message: `Using ${name}. Saved ${where}.` } : { tone: "danger", message: result.error });
  };
  const copy = async (id: string) => {
    if (busy()) return;
    busy.set(true);
    const result = await duplicateTheme(id);
    busy.set(false);
    feedback.set(result.ok ? { tone: "success", message: `Saved a copy as ${result.value.name}.` } : { tone: "danger", message: result.error });
  };
  const remove = async (theme: SavedTheme) => {
    if (busy()) return;
    busy.set(true);
    if (editing() === theme.id) editing.set(null);
    const result = await deleteTheme(theme.id);
    busy.set(false);
    feedback.set(result.ok ? { tone: "success", message: `Deleted ${theme.name}.` } : { tone: "danger", message: result.error });
  };

  return (
    <Column gap={2}>
      <If when={themeStartupNotice()}>{notice => <Banner variant="inline" tone="warning" testID="theme-startup-notice" message={notice()} />}</If>
      <If when={feedback()}>{f => <Banner variant="inline" tone={f().tone} testID="theme-feedback" message={f().message} />}</If>
      <SettingsGroup testID="theme-section" title="Theme" description={`Colors, sizes and fonts. Themes are saved ${where}; Dark, Light and System still apply inside the one you use.`}>
        <ThemeRow id={BUILTIN_THEME_ID} name="Metro" description="The built-in theme." busy={busy()}
          onUse={() => void use(BUILTIN_THEME_ID, "Metro")} onDuplicate={() => void copy(BUILTIN_THEME_ID)} />
        <Each of={savedThemes()} key={theme => theme.id}>{theme =>
          <ThemeRow id={theme().id} name={theme().name} description={`Saved ${where}.`} busy={busy()} saved
            onUse={() => void use(theme().id, theme().name)} onEdit={() => { feedback.set(null); editing.set(theme().id); }}
            onDuplicate={() => void copy(theme().id)} onDelete={() => void remove(theme())} />
        }</Each>
        <SettingRow label="Add a Theme" description={web ? "Import a theme from JSON. Copy the example to start from every key." : "Import a theme from JSON. Save the example to start from every key."} stacked={compactWidth()}>
          <Row gap={2} wrap>
            <Action testID="theme-import" label="Import JSON…" variant="secondary" onPress={() => { feedback.set(null); importing.set(true); }} />
            <Action testID="theme-example" label={web ? "Copy Example Theme" : "Save Example Theme"} variant="secondary"
              onPress={() => void saveExampleTheme().then(report)} />
          </Row>
        </SettingRow>
      </SettingsGroup>
      {/* Keyed by id, so Apply (which replaces the saved theme) doesn't rebuild the editor under the cursor. */}
      <If when={editing()}>{id =>
        <EditTheme id={id()} where={where} onClose={() => editing.set(null)} onFeedback={feedback.set} />}
      </If>
      <If when={importing()}>
        <ImportTheme onClose={() => importing.set(false)}
          onImported={theme => { importing.set(false); feedback.set({ tone: "success", message: `Imported ${theme.name}, saved ${where}. Press Use to show it.` }); }} />
      </If>
    </Column>
  );
}

function ThemeRow(props: {
  id: string; name: string; description: string; busy: boolean; saved?: boolean;
  onUse: () => void; onDuplicate: () => void; onEdit?: () => void; onDelete?: () => void;
}) {
  const current = () => activeThemeId() === props.id;
  const confirming = signal(false);
  let opener: ViewRef | undefined;
  // The confirmation spans the row, so the row stacks while it's open.
  return (
    <SettingRow testID={`theme-row:${props.id}`} label={props.name} description={props.description} stacked={compactWidth() || confirming()}>
      <Row gap={2} wrap align="center">
        <If when={current()} else={<Action testID={`theme-use:${props.id}`} label="Use" variant="secondary" compact disabled={props.busy} onPress={props.onUse}
          accessibilityLabel={`Use ${props.name}`} />}>
          <Badge tone="success" label="In Use" testID={`theme-current:${props.id}`} />
        </If>
        <If when={props.saved}>
          <Action testID={`theme-edit:${props.id}`} label="Edit" variant="ghost" compact accessibilityLabel={`Edit ${props.name}`} onPress={() => props.onEdit?.()} />
        </If>
        <Action testID={`theme-duplicate:${props.id}`} label="Duplicate" variant="ghost" compact disabled={props.busy} accessibilityLabel={`Duplicate ${props.name}`} onPress={props.onDuplicate} />
        <If when={props.saved}>
          <Action testID={`theme-delete:${props.id}`} label="Delete" variant="ghost" compact accessibilityLabel={`Delete ${props.name}`}
            viewRef={node => { opener = node; }} onPress={() => confirming.set(!confirming())} />
        </If>
      </Row>
      <If when={props.saved && confirming()}>
        <ConfirmInline testID={`theme-confirm:${props.id}`} open={confirming()} onOpenChange={confirming.set} returnFocus={() => opener}
          title={`Delete ${props.name}?`} message={`This removes the theme. ${current() ? "Metro's built-in theme returns. " : ""}Nothing else changes.`}
          confirmLabel="Delete Theme" scopeKey={props.id} onConfirm={() => { confirming.set(false); props.onDelete?.(); }} />
      </If>
    </SettingRow>
  );
}

/** The JSON of one saved theme in an editor. What parses shows at once; Apply saves and uses it, Revert drops the edits. */
function EditTheme(props: { id: string; where: string; onClose: () => void; onFeedback: (value: Feedback | null) => void }) {
  const theme = untracked(() => savedThemes().find(t => t.id === props.id));
  if (!theme) return null; // deleted meanwhile
  const name = () => savedThemes().find(t => t.id === theme.id)?.name ?? theme.name;
  const baseline = signal(asJson(theme));
  const text = signal(baseline());
  const parsed = computed(() => parseTheme(text()));
  const failure = signal<string | null>(null);
  const saving = signal(false);
  const changed = () => text() !== baseline();
  // Live preview: the last text that parsed stays shown while the next one is invalid.
  effect(() => {
    const result = parsed();
    if (result.ok) showTheme(result.value.cssVars);
  });
  // Leaving without Apply puts the chosen theme back.
  cleanup(() => showChosenTheme());
  const error = () => {
    const result = parsed();
    return !result.ok ? result.error : failure();
  };
  const apply = async () => {
    const result = parsed();
    if (!result.ok || saving()) return;
    saving.set(true);
    failure.set(null);
    const saved = await saveTheme({ id: theme.id, name: result.value.name, cssVars: result.value.cssVars });
    if (!saved.ok) { saving.set(false); failure.set(saved.error); return; }
    const chosen = await selectTheme(saved.value.id);
    saving.set(false);
    if (!chosen.ok) { failure.set(chosen.error); return; }
    baseline.set(text());
    props.onFeedback({ tone: "success", message: `Applied ${saved.value.name}. Saved ${props.where}.` });
  };
  const revert = () => {
    failure.set(null);
    text.set(baseline());
    showChosenTheme();
  };
  return (
    <SettingsGroup testID="theme-edit" title="Edit Theme" description={`${name()}. Changes show as you type. Apply saves and uses the theme; Revert drops what you changed.`}>
      <Column pad={4} gap={3}>
        <ThemeEditor testID="theme-edit-text" accessibilityLabel={`JSON of ${name()}`} value={text()} onChange={text.set} autoFocus />
        <If when={error()} else={<Label variant="caption" color={changed() ? "accent" : "muted"} testID="theme-edit-status">
          {changed() ? "Showing your changes. Not saved yet." : "No changes."}
        </Label>}>{message => <Banner variant="inline" tone="danger" testID="theme-edit-error" message={message()} />}</If>
        <ActionBar justify="start">
          <Action testID="theme-edit-apply" label="Apply" variant="primary" busy={saving()} busyLabel="Saving…" disabled={!parsed().ok || !changed()} onPress={() => void apply()} />
          <Action testID="theme-edit-revert" label="Revert" variant="secondary" disabled={!changed() && !failure()} onPress={revert} />
          <Action testID="theme-edit-close" label="Close" variant="ghost" onPress={props.onClose} />
        </ActionBar>
      </Column>
    </SettingsGroup>
  );
}

/** Paste JSON (or pick a file), name it, import it. A bad theme says which key is wrong and nothing is saved. */
function ImportTheme(props: { onClose: () => void; onImported: (theme: SavedTheme) => void }) {
  const text = signal("");
  const typedName = signal<string | null>(null);
  const failure = signal<string | null>(null);
  const picking = signal(false);
  const saving = signal(false);
  const parsed = computed(() => text().trim() ? parseTheme(text()) : null);
  const name = () => typedName() ?? (() => { const p = parsed(); return p?.ok ? p.value.name : ""; })();
  const problem = () => {
    const p = parsed();
    if (p && !p.ok) return p.error;
    if (p?.ok) return nameProblem(name());
    return failure();
  };
  const change = (value: string) => { failure.set(null); text.set(value); };
  const choose = async () => {
    if (picking()) return;
    picking.set(true);
    const file = await pickThemeFile();
    picking.set(false);
    if (!file) return;
    if (!file.ok) { failure.set(file.error); return; }
    typedName.set(null);
    change(file.text);
  };
  const submit = async () => {
    const p = parsed();
    if (!p?.ok || saving()) return;
    saving.set(true);
    const result = await importTheme(text(), name());
    saving.set(false);
    if (result.ok) props.onImported(result.value);
    else failure.set(result.error);
  };
  return (
    <Modal open title="Import Theme" size="form" onClose={props.onClose} testID="theme-import-dialog">
      <Column pad={4} gap={3}>
        <Label>Paste a theme as JSON, or choose a file. Only Metro's theme keys are accepted; see docs/themes.md.</Label>
        <ThemeEditor size="paste" testID="theme-import-text" accessibilityLabel="Theme JSON" value={text()} onChange={change}
          placeholder={'{ "name": "Orange", "version": 1, "cssVars": { "light": { "primary": "orange" } } }'} autoFocus />
        <Row gap={2} wrap align="center">
          <Action testID="theme-import-file" label="Choose File…" variant="secondary" busy={picking()} busyLabel="Reading…" onPress={() => void choose()} />
        </Row>
        <FormRow label="Name" hint="Starts as the name in the JSON. A theme's name is unique.">
          <Field testID="theme-import-name" value={name()} onChange={typedName.set} placeholder="Theme name" verbatim />
        </FormRow>
        <If when={problem()}>{message => <Banner variant="inline" tone="danger" testID="theme-import-error" message={message()} />}</If>
        <ActionBar>
          <Action testID="theme-import-cancel" label="Cancel" variant="ghost" onPress={props.onClose} />
          <Action testID="theme-import-save" label="Import" variant="primary" busy={saving()} busyLabel="Importing…"
            disabled={!parsed()?.ok || !!nameProblem(name())} onPress={() => void submit()} />
        </ActionBar>
      </Column>
    </Modal>
  );
}
