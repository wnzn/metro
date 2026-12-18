import { cleanup, effect, signal, untracked } from "nsh";
import { BridgeError } from "../../device/bridge";
import { sessionGuard } from "../../store";
import { Action, Checkbox, Column, ConfirmInline, Disclosure, Field, Label, ProblemNote, Row, SettingRow } from "../../ui";
import { configPath, envName, parseRunnerConfig, serverName } from "./runnerConfig";
import type { ConfigCall, McpServer, RunnerConfig, ServerBody } from "./runnerConfig";

export function RunnerConfigSection(props: { call: ConfigCall; disabled?: boolean }) {
  const expanded = signal(false);
  return <Column padX={4} padY={2}>
    <Disclosure title="MCP Servers and Skills" testID="runner-config-toggle" open={expanded()} onToggle={expanded.set}>
      <If when={expanded()}><RunnerConfigEditor call={props.call} disabled={props.disabled} /></If>
    </Disclosure>
  </Column>;
}

function RunnerConfigEditor(props: { call: ConfigCall; disabled?: boolean }) {
  const config = signal<RunnerConfig | null>(null);
  const busy = signal(false);
  const error = signal("");
  const editing = signal<{ server: McpServer | null } | null>(null);
  const skills = signal(false), path = signal("");
  const removing = signal<string | null>(null);
  const locked = () => busy() || !!props.disabled;
  let mounted = true;
  cleanup(() => { mounted = false; });
  async function request(method: "GET" | "PUT" | "DELETE", path = configPath, body?: ServerBody | { path: string }) {
    if (!mounted || busy() || (method !== "GET" && props.disabled)) return false;
    const valid = sessionGuard();
    const live = () => mounted && valid();
    error.set("");
    busy.set(true);
    try {
      const updated = parseRunnerConfig(await props.call(method, path, body));
      if (!live()) return false;
      config.set(updated);
      return true;
    } catch (e) {
      if (live()) error.set(e instanceof BridgeError
        ? e.status === 404 && method === "GET" ? "This launcher doesn't support runner configuration." : e.message
        : "Couldn't read or change this computer's runner configuration.");
      return false;
    } finally {
      if (live()) busy.set(false);
    }
  }
  effect(() => { untracked(() => void request("GET")); });
  const serverPath = (name: string) => `${configPath}/mcp/${encodeURIComponent(name)}`;
  const saveServer = async (name: string, body: ServerBody) => {
    if (await request("PUT", serverPath(name), body)) editing.set(null);
  };
  const removeServer = async (name: string) => {
    if (await request("DELETE", serverPath(name))) removing.set(null);
  };
  const saveSkills = async () => {
    if (path().trim() && await request("PUT", `${configPath}/skills`, { path: path() })) skills.set(false);
  };
  return <Column gap={3} testID="runner-config">
    <If when={error() && !editing() && !skills()}><ProblemNote flush testID="runner-config-error" text={error()} /></If>
    <If when={config()} else={
      <If when={busy()} else={<Action label="Try Again" testID="runner-config-retry" onPress={() => void request("GET")} />}>
        <Label color="muted">Loading runner configuration…</Label>
      </If>
    }>
      {c => <>
        <Label variant="caption" color="muted" testID="runner-mcp-note">{c().note}</Label>
        <If when={c().error}>
          {message => <ProblemNote flush testID="runner-config-invalid" text={message()} />}
        </If>
        <Row align="center" gap={2} wrap>
          <Column grow><Label heading variant="heading">MCP Servers</Label></Column>
          <Action label="Refresh" testID="runner-config-refresh" variant="ghost" disabled={locked() || !!editing() || skills() || !!removing()} onPress={() => void request("GET")} />
          <Action label="Add MCP Server" testID="runner-mcp-add" variant="secondary" disabled={locked() || !!c().error || !!editing() || skills() || !!removing()}
            onPress={() => { error.set(""); editing.set({ server: null }); }} />
        </Row>
        <If when={!c().servers.length && !c().error}><Label color="muted">No MCP servers configured.</Label></If>
        <Each of={c().servers} key={s => s.name}>{s =>
          <Column gap={2} testID={`runner-mcp:${s().name}`}>
            <SettingRow label={s().name} description={`${s().status}${s().count === null ? "" : ` · ${s().count} ${s().count === 1 ? "tool" : "tools"}`}`}>
              <Action label="Edit" accessibilityLabel={`Edit ${s().name}`} testID={`runner-mcp-edit:${s().name}`} variant="ghost"
                disabled={locked() || !!editing() || skills() || !!removing()} onPress={() => { error.set(""); editing.set({ server: s() }); }} />
            </SettingRow>
            {/* Lined up with the row's name above. */}
            <Column padX={4} gap={1}>
              <If when={s().reason}>{reason => <Label variant="caption" color="muted">{reason()}</Label>}</If>
              <If when={s().envKeys.length > 0}>
                <Label variant="caption" color="muted">{`Environment keys: ${s().envKeys.join(", ")}`}</Label>
              </If>
              <ConfirmInline testID={`runner-mcp-remove:${s().name}`} triggerLabel="Remove…" confirmLabel="Remove Server"
                message={`Remove ${s().name} from this computer's runner? Its tools will no longer be available through this runner.`}
                disabled={locked() || !!editing() || skills() || (removing() !== null && removing() !== s().name)}
                open={removing() === s().name} onOpenChange={open => removing.set(open ? s().name : null)}
                onConfirm={() => void removeServer(s().name)} />
            </Column>
          </Column>
        }</Each>
        <If when={editing()}>{edit => <McpEditor server={edit().server} config={c()} disabled={locked()} error={error()}
          onCancel={() => { editing.set(null); error.set(""); }} onSave={(name, body) => void saveServer(name, body)} />}</If>
        <SettingRow label="Skills Folder" description="Skills are read-only. Put each skill in its own folder with a SKILL.md file." stacked>
          <Column gap={2}>
            <Label variant={c().skillsDir ? "mono" : "caption"} color="muted" testID="runner-skills-path">{c().skillsDir ?? "No folder selected."}</Label>
            <If when={skills()} else={
              <Row gap={2} wrap>
                <Action label={c().skillsDir ? "Change Folder…" : "Choose Folder…"} testID="runner-skills-choose"
                  disabled={locked() || !!c().error || !!editing() || !!removing()} onPress={() => { error.set(""); path.set(c().skillsDir ?? ""); skills.set(true); }} />
                <If when={c().skillsDir}>
                  <ConfirmInline testID="runner-skills-clear" triggerLabel="Clear Folder…" confirmLabel="Clear Folder"
                    message="Stop offering skills from this folder? No files will be deleted." disabled={locked() || !!editing() || !!removing()}
                    onConfirm={() => void request("DELETE", `${configPath}/skills`)} />
                </If>
              </Row>
            }>
              <Field testID="runner-skills-input" accessibilityLabel="Skills folder path" placeholder="Full path to an existing folder"
                value={path()} autoFocus verbatim onChange={path.set} disabled={locked()} onSubmit={() => void saveSkills()}
                onCancel={() => { if (!locked()) { skills.set(false); error.set(""); } }} />
              <If when={error()}><ProblemNote flush testID="runner-config-error" text={error()} /></If>
              <Row gap={2}>
                <Action label="Save Folder" testID="runner-skills-save" variant="primary" disabled={locked() || !path().trim()} onPress={() => void saveSkills()} />
                <Action label="Cancel" variant="ghost" disabled={locked()} onPress={() => { skills.set(false); error.set(""); }} />
              </Row>
            </If>
            <If when={c().skillsDir && !c().skills.length}><Label color="muted">No skills found.</Label></If>
            <Each of={c().skills} key={s => s.name}>{s => <Label variant="caption">{`${s().name} · ${s().description}`}</Label>}</Each>
            <Each of={c().issues}>{issue => <ProblemNote flush text={issue()} />}</Each>
          </Column>
        </SettingRow>
      </>}
    </If>
  </Column>;
}

function McpEditor(props: {
  server: McpServer | null; config: RunnerConfig; disabled: boolean; error: string;
  onCancel: () => void; onSave: (name: string, body: ServerBody) => void;
}) {
  const current = props.server;
  const name = signal(current?.name ?? "");
  const timeout = signal(current?.timeout?.toString() ?? "");
  let next = 0;
  const argv = signal((current?.argv ?? [""]).map(value => ({ id: next++, value })));
  const env = signal((current?.envKeys ?? []).map(key => ({ id: next++, key, value: "", entered: false })));
  const replace = signal(!current?.envKeys.length);
  const editArg = (id: number, value: string) => argv.set(argv().map(a => a.id === id ? { id, value } : a));
  const editEnv = (id: number, patch: { key?: string; value?: string; entered?: boolean }) =>
    env.set(env().map(e => e.id === id ? { ...e, ...patch } : e));
  const problem = () => {
    const n = name().trim();
    if (!serverName.test(n)) return "Use 1–40 lowercase letters, digits, hyphens or underscores for the name.";
    if (!current && props.config.servers.some(s => s.name === n)) return "A server with this name is already configured. Edit it instead.";
    if (!argv()[0].value.trim()) return "Enter an executable.";
    const t = timeout().trim();
    if (t && (!/^\d+$/.test(t) || Number(t) < 1 || Number(t) > props.config.maxTimeout)) {
      return `Use a whole number from 1 to ${props.config.maxTimeout} seconds.`;
    }
    if (replace()) {
      const keys = env().map(e => e.key.trim());
      if (keys.some(k => !envName.test(k))) return "Enter a valid environment key for each row.";
      if (new Set(keys.map(k => k.toUpperCase())).size !== keys.length) return "Each environment key must be unique.";
      if (env().some(e => !e.entered)) return "Re-enter the value for each environment key you want to keep.";
    }
    return null;
  };
  const submit = () => {
    if (props.disabled || problem()) return;
    const t = timeout().trim();
    props.onSave(name().trim(), {
      argv: argv().map(a => a.value),
      ...(t ? { timeout_secs: Number(t) } : {}),
      ...(replace() ? { env: Object.fromEntries(env().map(e => [e.key.trim(), e.value])) } : {}),
    });
  };
  return <Column gap={2} testID="runner-mcp-editor">
    <Label heading variant="heading">{current ? `Edit ${current.name}` : "Add an MCP Server"}</Label>
    <If when={!current}>
      <Field testID="runner-mcp-name" accessibilityLabel="MCP server name" placeholder="MCP server name" value={name()}
        onChange={name.set} maxLength={40} autoFocus disabled={props.disabled} />
    </If>
    <Label variant="strong">Command</Label>
    <Label variant="caption" color="muted">Use one field for the executable and one for each argument. Metro passes them as entered, without a shell. Only run software you trust; it runs with your account's access.</Label>
    <Each of={argv()} key={a => a.id}>{(a, i) => <Row gap={2} align="center">
      <Field grow testID={`runner-mcp-argv:${i()}`} accessibilityLabel={i() === 0 ? "Executable" : `Argument ${i()}`}
        placeholder={i() === 0 ? "Executable" : `Argument ${i()}`} value={a().value} disabled={props.disabled}
        verbatim onChange={value => editArg(a().id, value)} maxLength={8192} />
      <If when={i() > 0}>
        <Action label="Remove" accessibilityLabel={`Remove argument ${i()}`} variant="ghost" disabled={props.disabled}
          onPress={() => argv.set(argv().filter(row => row.id !== a().id))} />
      </If>
    </Row>}</Each>
    <Action label="Add Argument" testID="runner-mcp-arg-add" variant="ghost" disabled={props.disabled || argv().length >= 256}
      onPress={() => argv.set([...argv(), { id: next++, value: "" }])} />
    <Label variant="strong">Timeout (Seconds)</Label>
    <Field testID="runner-mcp-timeout" accessibilityLabel="Timeout in seconds" placeholder={`Default: ${props.config.defaultTimeout}`}
      value={timeout()} disabled={props.disabled} onChange={timeout.set} />
    <Label variant="strong">Environment</Label>
    <Label variant="caption" color="muted">Use non-secret settings only. Saved values cannot be read back.</Label>
    <If when={!!current?.envKeys.length}>
      <Checkbox testID="runner-mcp-env-replace" label="Replace Saved Environment" checked={replace()} disabled={props.disabled} onChange={replace.set} />
    </If>
    <If when={replace()}>
      <Each of={env()} key={e => e.id}>{(e, i) => <Column gap={1}>
        <Field testID={`runner-mcp-env-key:${i()}`} accessibilityLabel={`Environment key ${i() + 1}`} placeholder="Key"
          value={e().key} verbatim disabled={props.disabled} maxLength={128} onChange={key => editEnv(e().id, { key })} />
        <Field testID={`runner-mcp-env-value:${i()}`} accessibilityLabel={`Environment value ${i() + 1}`} placeholder="Value"
          value={e().value} verbatim disabled={props.disabled} maxLength={4096} onChange={value => editEnv(e().id, { value, entered: true })} />
        <Action label="Remove Variable" testID={`runner-mcp-env-remove:${i()}`} variant="ghost" disabled={props.disabled}
          onPress={() => env.set(env().filter(row => row.id !== e().id))} />
      </Column>}</Each>
      <Action label="Add Variable" testID="runner-mcp-env-add" variant="ghost" disabled={props.disabled || env().length >= 32}
        onPress={() => env.set([...env(), { id: next++, key: "", value: "", entered: true }])} />
    </If>
    <If when={problem() && (current || name() || argv()[0].value)}>
      <Label variant="caption" color="muted">{problem()}</Label>
    </If>
    <If when={props.error}><ProblemNote flush testID="runner-config-error" text={props.error} /></If>
    <Row gap={2} wrap>
      <Action label="Save Server" testID="runner-mcp-save" variant="primary" disabled={props.disabled || !!problem()} onPress={submit} />
      <Action label="Cancel" variant="ghost" disabled={props.disabled} onPress={props.onCancel} />
    </Row>
  </Column>;
}
