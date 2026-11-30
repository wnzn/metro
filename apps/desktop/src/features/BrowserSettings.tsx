// Settings → Web search → Agent browser: the person's own browser policy.
// The browser is always their own Metro desktop app, so they alone choose
// and approve: Off or Ask me (once per run and exact development origin),
// with an override per Space, plus the personal
// Chat opt-in (off by default). Agents also need `browser` in their tools,
// which only the Space owner turns on.

import { signal } from "nsh";
import { BROWSER_MODES } from "../api/browser";
import type { BrowserMode, BrowserPrefs } from "../api/browser";
import { DESKTOP_ONLY, isWebApp } from "../platform";
import { apiClient, spaces } from "../store";
import { Action, Badge, Label, Picker, ProblemNote, SegmentedControl, SettingRow, SettingsGroup, Toggle } from "../ui";

const LABELS: Record<BrowserMode, string> = { off: "Off", approve: "Ask me", allow: "Ask me" };
const MODES = BROWSER_MODES.filter(m => m !== "allow");
const askMode = (mode: BrowserMode): BrowserMode => mode === "allow" ? "approve" : mode;
const INHERIT = "inherit";

export function AgentBrowserSettings() {
  const prefs = signal<BrowserPrefs | null>(null);
  const error = signal<string | null>(null);
  const busy = signal(false);
  const load = async () => {
    const c = apiClient();
    if (!c) return;
    error.set(null);
    try { prefs.set(await c.browserPrefs()); } catch { error.set("Couldn't load your browser settings from this server."); }
  };
  const save = async (change: (c: NonNullable<ReturnType<typeof apiClient>>) => Promise<BrowserPrefs>) => {
    const c = apiClient();
    if (!c || busy()) return;
    busy.set(true);
    error.set(null);
    try { prefs.set(await change(c)); } catch { error.set("Couldn't save that. Try again."); } finally { busy.set(false); }
  };
  void load();
  const options = MODES.map(m => ({ value: m, label: LABELS[m], testID: `browser-mode:${m}` }));
  return (
    <SettingsGroup title="Agent browser" testID="browser-settings"
      description={isWebApp()
        ? `Agents can use a private browser tab in your Metro desktop app, which you watch live. ${DESKTOP_ONLY}.`
        : "Agent browser testing is off unless this desktop is configured with development origins. Watch the agent in the inspector’s Web tab or take over at any time. Your own browser tabs are separate."}>
      <If when={prefs()} else={
        <If when={error()} else={<Badge label="Loading" tone="neutral" />}>
          {m => <ProblemNote text={m()} testID="browser-settings-error" action={<Action label="Reload" onPress={() => void load()} />} />}
        </If>
      }>
        {p => (
          <>
            <SettingRow label="When an agent wants your browser"
              description="Ask me: approve each configured development origin for the current run. Off: agents get no browser. Space owners still choose which agents may use it.">
              <SegmentedControl accessibilityLabel="When an agent wants your browser" testID="browser-mode" options={options}
                value={askMode(p().mode)} disabled={busy()} onChange={mode => void save(c => c.setBrowserPrefs({ mode }))} />
            </SettingRow>
            <SettingRow label="Allow the browser in personal Chat" description="Off by default. Lets your Chat agent use the browser under the setting above.">
              <Toggle label="Allow the browser in personal Chat" testID="browser-chat-opt-in" checked={p().personalChat} disabled={busy()}
                onChange={on => void save(c => c.setBrowserPrefs({ personalChat: on }))} />
            </SettingRow>
            <Each of={spaces()} key={s => s.id}>
              {s => (
                <SettingRow label={`In ${s().name}`} description="Your choice for agents in this Space; only you can change it.">
                  <Picker accessibilityLabel={`Agent browser in ${s().name}`} testID={`browser-space:${s().id}`} disabled={busy()}
                    items={[{ value: INHERIT, label: `As above (${LABELS[p().mode]})` }, ...MODES.map(m => ({ value: m, label: LABELS[m] }))]}
                    value={p().spaces[s().id] ? askMode(p().spaces[s().id]!) : INHERIT}
                    onChange={v => void save(c => c.setBrowserSpaceMode(s().id, !v || v === INHERIT ? null : v as BrowserMode))} />
                </SettingRow>
              )}
            </Each>
            <Label variant="caption" color="muted" testID="browser-settings-privacy">
              People who can read the conversation can see the agent’s addresses and actions, not what it types. Only use test sites and test data you control. The WebView is not a network sandbox.
            </Label>
            <If when={error()}>{m => <ProblemNote text={m()} testID="browser-settings-error" />}</If>
          </>
        )}
      </If>
    </SettingsGroup>
  );
}
