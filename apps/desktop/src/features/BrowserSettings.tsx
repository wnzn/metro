// Settings → Web search → Agent browser: the person's own browser policy.
// The browser is always their own Metro desktop app, so they alone choose
// and approve: Off, Ask every time, or Allow always for public HTTPS,
// with an override per Space, plus the personal
// Chat opt-in (off by default). Agents also need `browser` in their tools,
// which only the Space owner turns on.
//
// On the desktop it also shows whether this computer is Ready (and why
// not), and optional saved sites on this device. Private origins need
// local configuration, but listing a site approves no run.

import { signal } from "nsh";
import { BROWSER_MODES } from "../api/browser";
import type { BrowserMode, BrowserPrefs } from "../api/browser";
import { DESKTOP_ONLY, isWebApp } from "../platform";
import { apiClient, spaces } from "../store";
import { Action, Badge, Column, Field, Label, Picker, ProblemNote, Row, SegmentedControl, SettingRow, SettingsGroup, Toggle } from "../ui";
import { browserHostStatus, browserPolicyChanging, browserSupported } from "./inspector/browserHost";
import type { HostStatus } from "./inspector/browserHost";
import { addBrowserSite, browserDeviceSiteCount, browserSites, removeBrowserSite } from "./inspector/browserSites";
import type { BrowserSite } from "./inspector/browserSites";

const LABELS: Record<BrowserMode, string> = { off: "Off", approve: "Ask every time", allow: "Ask every time", public_always: "Allow always" };
const modes = (p: BrowserPrefs) => BROWSER_MODES.filter(m => m !== "allow" && (m !== "public_always" || p.publicAlwaysSupported));
const askMode = (mode: BrowserMode): BrowserMode => mode === "allow" ? "approve" : mode;
const INHERIT = "inherit";

export type BrowserStatus = { state: "ready" | "off" | "checking"; reason: string };

/**
 * Whether agents can use the browser on this computer, and the first reason
 * they can't: Ready needs the desktop app, a web view that can run agent
 * actions (`supported`, null until known), the server serving this app, a
 * policy that isn't Off everywhere. `prefs` is null until
 * the server's settings load (`prefsFailed`: they couldn't); never Ready
 * without them.
 */
export function agentBrowserStatus(input: {
  webApp: boolean; supported: boolean | null; host: HostStatus; prefs: Pick<BrowserPrefs, "mode" | "spaces"> | null;
  prefsFailed?: boolean;
}): BrowserStatus {
  if (input.webApp) return { state: "off", reason: "The agent browser runs only in the Metro desktop app." };
  if (input.supported === false) return { state: "off", reason: "This computer’s browser can’t run agent actions yet." };
  if (input.host === "refused") return { state: "off", reason: "This server didn’t accept the browser from this app." };
  const p = input.prefs;
  if (!p) {
    return input.prefsFailed
      ? { state: "off", reason: "Couldn’t load your browser settings from this server." }
      : { state: "checking", reason: "Loading your browser settings." };
  }
  if (p.mode === "off" && !Object.values(p.spaces).some(m => m !== "off")) {
    return { state: "off", reason: "“When an agent wants your browser” is Off." };
  }
  if (input.host !== "serving" || input.supported !== true) return { state: "checking", reason: "Checking this computer’s web view." };
  const some = p.mode === "off" ? " in Spaces where it’s enabled" : "";
  return { state: "ready", reason: `Agents you allow can browse public HTTPS sites${some}, under your policy below.` };
}

const STATUS_BADGE = {
  ready: { label: "Ready", tone: "success" },
  off: { label: "Off", tone: "neutral" },
  checking: { label: "Checking", tone: "neutral" },
} as const;

function SiteList() {
  const draft = signal("");
  const problem = signal<string | null>(null);
  const busy = signal(false);
  const add = async () => {
    if (busy()) return;
    busy.set(true);
    const why = await addBrowserSite(draft());
    busy.set(false);
    problem.set(why);
    if (!why) draft.set("");
  };
  return (
    <SettingRow stacked testID="browser-sites" label="Saved Sites"
      description="Public HTTPS sites don’t need to be saved. To let an agent ask to open a private development site you control, add its exact address here. This list stays on this computer; saving a site does not approve it.">
      <If when={browserSites().length} else={
        <Label variant="caption" color="muted" testID="browser-sites-empty">No saved sites.</Label>
      }>
        <Each of={browserSites()} key={s => `${s.source}:${s.origin}`}>
          {s => <SiteRow site={s()} onRemove={async origin => { problem.set(await removeBrowserSite(origin)); }} />}
        </Each>
      </If>
      <Row gap={2} align="center">
        <Field grow verbatim value={draft()} placeholder="https://example.com" accessibilityLabel="Site to add"
          testID="browser-site-input" error={problem()} disabled={busy()} maxLength={2048}
          onChange={v => { draft.set(v); problem.set(null); }} onSubmit={add} keepFocusOnSubmit />
        <Action label="Add Site" testID="browser-site-add" variant="secondary" disabled={busy() || !draft().trim()} onPress={add} />
      </Row>
      <If when={problem()}>{m => <Label variant="caption" color="danger" testID="browser-site-error">{m()}</Label>}</If>
      <Label variant="meta" testID="browser-sites-count">{`${browserDeviceSiteCount()} saved on this computer`}</Label>
    </SettingRow>
  );
}

function SiteRow(props: { site: BrowserSite; onRemove: (origin: string) => void }) {
  return (
    <Row gap={2} align="start" testID={`browser-site:${props.site.origin}`}>
      <Column grow>
        <Label variant="mono" testID={`browser-site-origin:${props.site.origin}`}>{props.site.origin}</Label>
      </Column>
      <If when={props.site.source === "environment"} else={
        <Action label="Remove" compact variant="ghost" testID={`browser-site-remove:${props.site.origin}`}
          accessibilityLabel={`Remove ${props.site.origin}`} onPress={() => props.onRemove(props.site.origin)} />
      }>
        <Badge label="From environment" tone="neutral" variant="outline" testID={`browser-site-env:${props.site.origin}`} />
      </If>
    </Row>
  );
}

export function AgentBrowserSettings(props: { focusTitle?: boolean }) {
  const prefs = signal<BrowserPrefs | null>(null);
  const error = signal<string | null>(null);
  const loadFailed = signal(false);
  const busy = signal(false);
  const load = async () => {
    const c = apiClient();
    if (!c) return;
    error.set(null);
    loadFailed.set(false);
    try { prefs.set(await c.browserPrefs()); } catch { loadFailed.set(true); error.set("Couldn't load your browser settings from this server."); }
  };
  const save = async (change: (c: NonNullable<ReturnType<typeof apiClient>>) => Promise<BrowserPrefs>) => {
    const c = apiClient();
    if (!c || busy()) return;
    busy.set(true);
    error.set(null);
    browserPolicyChanging(true);
    let saved: BrowserPrefs | undefined;
    try { saved = await change(c); prefs.set(saved); } catch { error.set("Couldn't save that. Try again."); }
    finally { browserPolicyChanging(false, saved); busy.set(false); }
  };
  void load();
  return (
    <SettingsGroup title="Agent Browser" testID="browser-settings" focusTitle={props.focusTitle} titleAlignment="center"
      description={isWebApp()
        ? `Agents can use a private browser tab in your Metro desktop app, which you watch live. ${DESKTOP_ONLY}.`
        : "Agents can browse in a private tab in the Web tab. Keep it in view while they work, or choose Take over to pause them."}>
      <If when={!isWebApp()}>
        {() => {
          const status = () => agentBrowserStatus({ webApp: false, supported: browserSupported(), host: browserHostStatus(), prefs: prefs(), prefsFailed: loadFailed() });
          return (
            <SettingRow label="Status" description={status().reason} testID="browser-status-row">
              <Badge label={STATUS_BADGE[status().state].label} tone={STATUS_BADGE[status().state].tone} testID="browser-status" />
            </SettingRow>
          );
        }}
      </If>
      <If when={prefs()} else={
        <If when={error()} else={<Badge label="Loading" tone="neutral" />}>
          {m => <ProblemNote text={m()} testID="browser-settings-error" action={<Action label="Reload" onPress={() => void load()} />} />}
        </If>
      }>
        {p => (
          <>
            <SettingRow stacked label="When an Agent Wants Your Browser"
              description={p().publicAlwaysSupported
                ? "Ask every time: approve each site once per run. Allow always: agents can open any public HTTPS site without asking, including sites a page links to. What agents type or open can send parts of your conversation to those sites. Private sites still ask. Off: agents get no browser."
                : "Ask every time: approve each exact site once per run. Off: agents get no browser."}>
              <SegmentedControl accessibilityLabel="When an agent wants your browser" testID="browser-mode" options={modes(p()).map(m => ({ value: m, label: LABELS[m], testID: `browser-mode:${m}` }))}
                value={askMode(p().mode)} disabled={busy()} onChange={mode => void save(c => c.setBrowserPrefs({ mode }))} />
            </SettingRow>
            <SettingRow label="Allow the Browser in Personal Chat" description="On by default. The Chat agent follows your browser policy above.">
              <Toggle label="Allow the Browser in Personal Chat" testID="browser-chat-opt-in" checked={p().personalChat} disabled={busy()}
                onChange={on => void save(c => c.setBrowserPrefs({ personalChat: on }))} />
            </SettingRow>
            <Each of={spaces()} key={s => s.id}>
              {s => (
                <SettingRow label={`In ${s().name}`} description="Your choice for agents in this Space; only you can change it.">
                  <Picker accessibilityLabel={`Agent browser in ${s().name}`} testID={`browser-space:${s().id}`} disabled={busy()}
                    items={[{ value: INHERIT, label: `As above (${LABELS[p().mode]})` }, ...modes(p()).map(m => ({ value: m, label: LABELS[m] }))]}
                    value={p().spaces[s().id] ? askMode(p().spaces[s().id]!) : INHERIT}
                    onChange={v => void save(c => c.setBrowserSpaceMode(s().id, !v || v === INHERIT ? null : v as BrowserMode))} />
                </SettingRow>
              )}
            </Each>
            <If when={!isWebApp()}><SiteList /></If>
            <Label variant="caption" color="muted" testID="browser-settings-privacy">
              People who can read the conversation can see the agent’s addresses and actions, not what it types. Don’t share credentials or private links. The WebView is not a network sandbox.
            </Label>
            <If when={error()}>{m => <ProblemNote text={m()} testID="browser-settings-error" />}</If>
          </>
        )}
      </If>
    </SettingsGroup>
  );
}
