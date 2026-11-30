// Settings → Web search → Agent browser: the person's own browser policy.
// The browser is always their own Metro desktop app, so they alone choose
// and approve: Off, Ask me (the default: once per run, and again for each
// private address) or Allow, with an override per Space, plus the personal
// Chat opt-in (off by default). Agents also need `browser` in their tools,
// which only the Space owner turns on.

import { signal } from "nsh";
import { BROWSER_MODES } from "../api/browser";
import type { BrowserMode, BrowserPrefs } from "../api/browser";
import { DESKTOP_ONLY, isWebApp } from "../platform";
import { apiClient, spaces } from "../store";
import { Action, Badge, Label, Picker, ProblemNote, SegmentedControl, SettingRow, SettingsGroup, Toggle } from "../ui";

const LABELS: Record<BrowserMode, string> = { off: "Off", approve: "Ask me", allow: "Allow" };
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
  const options = BROWSER_MODES.map(m => ({ value: m, label: LABELS[m], testID: `browser-mode:${m}` }));
  return (
    <SettingsGroup title="Agent browser" testID="browser-settings"
      description={isWebApp()
        ? `Agents can use a private browser tab in your Metro desktop app, which you watch live. ${DESKTOP_ONLY}.`
        : "Agents can use a private browser tab in this app's inspector (Web), which you watch live and can take over. It runs only on your own desktop app, never on the server or anyone else's computer."}>
      <If when={prefs()} else={
        <If when={error()} else={<Badge label="Loading" tone="neutral" />}>
          {m => <ProblemNote text={m()} testID="browser-settings-error" action={<Action label="Reload" onPress={() => void load()} />} />}
        </If>
      }>
        {p => (
          <>
            <SettingRow label="When an agent wants your browser"
              description="Ask me: once per run, and again for each loopback, LAN or other private address. Allow: never asks. Off: agents get no browser. Space owners still choose which agents may use it.">
              <SegmentedControl accessibilityLabel="When an agent wants your browser" testID="browser-mode" options={options}
                value={p().mode} disabled={busy()} onChange={mode => void save(c => c.setBrowserPrefs({ mode }))} />
            </SettingRow>
            <SettingRow label="Allow the browser in personal Chat" description="Off by default. Lets your Chat agent use the browser under the setting above.">
              <Toggle label="Allow the browser in personal Chat" testID="browser-chat-opt-in" checked={p().personalChat} disabled={busy()}
                onChange={on => void save(c => c.setBrowserPrefs({ personalChat: on }))} />
            </SettingRow>
            <Each of={spaces()} key={s => s.id}>
              {s => (
                <SettingRow label={`In ${s().name}`} description="Your choice for agents in this Space; only you can change it.">
                  <Picker accessibilityLabel={`Agent browser in ${s().name}`} testID={`browser-space:${s().id}`} disabled={busy()}
                    items={[{ value: INHERIT, label: `As above (${LABELS[p().mode]})` }, ...BROWSER_MODES.map(m => ({ value: m, label: LABELS[m] }))]}
                    value={p().spaces[s().id] ?? INHERIT}
                    onChange={v => void save(c => c.setBrowserSpaceMode(s().id, !v || v === INHERIT ? null : v as BrowserMode))} />
                </SettingRow>
              )}
            </Each>
            <Label variant="caption" color="muted" testID="browser-settings-privacy">
              People who can read the conversation see the addresses the agent opens and the elements it uses, not what it types. Pages see an ordinary private browser on your network. Metro doesn't resolve addresses: a public name that leads to a private address isn't recognized as private.
            </Label>
            <If when={error()}>{m => <ProblemNote text={m()} testID="browser-settings-error" />}</If>
          </>
        )}
      </If>
    </SettingsGroup>
  );
}
