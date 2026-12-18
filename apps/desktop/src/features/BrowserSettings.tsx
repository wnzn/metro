// Settings → Agent Browser: the person's own account-wide browser policy.
// The browser is always their own Metro desktop app, so they alone choose
// and approve: Off, Ask every time, or Allow always, with compact per-Space
// overrides. The Personal Chat opt-in lives alongside the other Personal Chat
// opt-ins in Settings → Personal Chat. Agents also need `browser` in their
// tools, which only the Space owner turns on.
//
// Local and Private Sites (on by default, 0.7.5, with a per-Space override):
// localhost, private-network and Tailscale addresses follow that same
// policy. Off, only a site saved on this device can ask.
//
// On the desktop it also shows whether this computer is Ready (and why
// not), and optional saved sites on this device. Listing a site approves
// no run.

import { signal } from "nsh";
import { BROWSER_MODES } from "../api/browser";
import { loadErrorText } from "../api/client";
import type { BrowserMode, BrowserPrefs } from "../api/browser";
import { DESKTOP_ONLY, isWebApp } from "../platform";
import { settingsAccountScope } from "../settings";
import { apiClient, openSettings, spaces } from "../store";
import { Action, Badge, Banner, Column, Field, Label, PageHeader, Picker, ProblemNote, Row, SegmentedControl, SettingRow, SettingsGroup, SettingsPageLayout, SettingsStack, Toggle } from "../ui";
import { browserHostStatus, browserPolicyChanging, browserSupported } from "./inspector/browserHost";
import type { HostStatus } from "./inspector/browserHost";
import { addBrowserSite, browserDeviceSiteCount, browserSites, removeBrowserSite } from "./inspector/browserSites";
import type { BrowserSite } from "./inspector/browserSites";
import { sentence } from "../ui/titleCase";

const LABELS: Record<BrowserMode, string> = { off: "Off", approve: "Ask Every Time", allow: "Ask Every Time", public_always: "Allow Always" };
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
  webApp: boolean; supported: boolean | null; host: HostStatus; prefs: (Pick<BrowserPrefs, "mode" | "spaces"> & { localSites?: boolean }) | null;
  prefsFailed?: boolean;
}): BrowserStatus {
  if (input.webApp) return { state: "off", reason: "The agent browser runs only in the Metro desktop app." };
  if (input.supported === false) return { state: "off", reason: "This computer's browser can't run agent actions yet." };
  if (input.host === "refused") return { state: "off", reason: "This server didn't accept the browser from this app." };
  const p = input.prefs;
  if (!p) {
    return input.prefsFailed
      ? { state: "off", reason: "Couldn't load your browser settings from this server." }
      : { state: "checking", reason: "Loading your browser settings." };
  }
  if (p.mode === "off" && !Object.values(p.spaces).some(m => m !== "off")) {
    return { state: "off", reason: "“When an agent wants your browser” is Off." };
  }
  if (input.host !== "serving" || input.supported !== true) return { state: "checking", reason: "Checking this computer's web view." };
  const some = p.mode === "off" ? " in Spaces where it's enabled" : "";
  const local = p.localSites ? " and sites on this computer or your network" : "";
  return { state: "ready", reason: `Agents you allow can browse public HTTPS sites${local}${some}, under your policy below.` };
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
      description="Sites don't need to be saved. With Local and Private Sites off, an agent can still ask to open a site you save here by its exact address. This list stays on this computer; saving a site does not approve it.">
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
        <Badge label="From Environment" tone="neutral" variant="outline" testID={`browser-site-env:${props.site.origin}`} />
      </If>
    </Row>
  );
}

/** Settings → Agent Browser: dedicated account-scoped Settings page. */
export function AgentBrowserPage() {
  const prefs = signal<BrowserPrefs | null>(null);
  const error = signal<string | null>(null);
  const loadFailed = signal(false);
  const busy = signal(false);
  const extraSpaceIds = signal<string[]>([]);
  const load = async () => {
    const c = apiClient();
    if (!c) return;
    error.set(null);
    loadFailed.set(false);
    try { prefs.set(await c.browserPrefs()); } catch (e) { loadFailed.set(true); error.set(loadErrorText(e, "the agent browser")); }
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
  const removeSpaceOverride = async (spaceId: string) => {
    const p = prefs();
    if (!p || busy()) return;
    extraSpaceIds.set(extraSpaceIds().filter(id => id !== spaceId));
    if (p.spaces[spaceId] !== undefined) await save(c => c.setBrowserSpaceMode(spaceId, null));
    if (prefs()?.localSpaces[spaceId] !== undefined) await save(c => c.setBrowserSpaceLocalSites(spaceId, null));
  };
  const overriddenSpaces = (p: BrowserPrefs) => {
    const extras = new Set(extraSpaceIds());
    return spaces().filter(s => p.spaces[s.id] !== undefined || p.localSpaces[s.id] !== undefined || extras.has(s.id));
  };
  const remainingSpaces = (p: BrowserPrefs) => {
    const shown = new Set(overriddenSpaces(p).map(s => s.id));
    return spaces().filter(s => !shown.has(s.id));
  };
  void load();
  return (
    <SettingsPageLayout testID="browser-settings">
      <SettingsStack>
        <PageHeader title="Agent Browser" scope={settingsAccountScope()}
          subtitle={isWebApp()
            ? `Agents can use a private browser tab in your Metro desktop app, which you watch live. ${DESKTOP_ONLY}.`
            : "Agents can browse in a private tab in the Web tab. Keep it in view while they work, or choose Take over to pause them."} />

        <SettingsGroup title="Default Policy" testID="browser-policy-group">
          <If when={!isWebApp()}>
            {() => {
              const status = () => agentBrowserStatus({ webApp: false, supported: browserSupported(), host: browserHostStatus(), prefs: prefs(), prefsFailed: loadFailed() });
              return (
                <SettingRow label="This Computer's Status" description={status().reason} testID="browser-status-row">
                  <Badge label={STATUS_BADGE[status().state].label} tone={STATUS_BADGE[status().state].tone} testID="browser-status" />
                </SettingRow>
              );
            }}
          </If>
          <If when={prefs()} else={
            <If when={error()} else={<SettingRow label="Browser Policy" description="Loading your browser settings…"><Badge label="Loading" tone="neutral" /></SettingRow>}>
              {m => <Column padX={4} padY={2}><Banner variant="inline" tone="danger" testID="browser-settings-error" title={sentence("Couldn't load browser settings")} message={m()}
                action={<Action compact label="Try Again" onPress={() => void load()} />} /></Column>}
            </If>
          }>
            {p => (
              <>
                <SettingRow stacked label="When an Agent Wants Your Browser"
                  description={p().publicAlwaysSupported
                    ? "Ask every time: approve each site once per run, and each open tab an agent wants to use (until you do, an agent sees your tabs' numbers and sites, not their titles). Allow always: agents can open any public HTTPS site, and local and private sites while Local and Private Sites is on, without asking, including sites a page links to. They can also list your open tabs with their titles and act in any of them, including ones you're signed in to. What agents type or open can send parts of your conversation to those sites. The tab list, and what an agent reads in a tab, goes to the model answering the run, so whoever owns a shared model connection can see it. Off: agents get no browser."
                    : "Ask every time: approve each exact site once per run. Off: agents get no browser."}>
                  <SegmentedControl accessibilityLabel="When an agent wants your browser" testID="browser-mode" options={modes(p()).map(m => ({ value: m, label: LABELS[m], testID: `browser-mode:${m}` }))}
                    value={askMode(p().mode)} disabled={busy()} onChange={mode => void save(c => c.setBrowserPrefs({ mode }))} />
                </SettingRow>
                <If when={p().localSitesSupported}>
                  <SettingRow label="Local and Private Sites" testID="browser-local-row"
                    description="On by default. Agents can open localhost, addresses on your network (192.168.x.x, 10.x.x.x), .local and .lan names and Tailscale (.ts.net) sites over http or https, under the policy above. That reaches routers, admin pages and dev servers on this computer's network. Off: only a site you save below can ask.">
                    <Toggle label="Local and Private Sites" testID="browser-local-sites" checked={p().localSites} disabled={busy()}
                      onChange={on => void save(c => c.setBrowserPrefs({ localSites: on }))} />
                  </SettingRow>
                </If>
                <SettingRow label="Personal Chat" description="Personal Chat's browser opt-in lives alongside your other Personal Chat opt-ins.">
                  <Action label="Open Personal Chat" variant="ghost" testID="browser-open-chat" onPress={() => openSettings("chat")} />
                </SettingRow>
                <Column padX={4} padY={2}>
                  <Label variant="caption" color="muted" testID="browser-settings-privacy">
                    People who can read the conversation can see the agent's addresses and actions, not what it types. Don't share credentials or private links. The WebView is not a network sandbox.
                  </Label>
                </Column>
                <If when={error()}>{m => <ProblemNote flush text={m()} testID="browser-settings-error" />}</If>
              </>
            )}
          </If>
        </SettingsGroup>

        <If when={prefs()}>
          {p => (
            <SettingsGroup title="Per-Space Overrides" testID="browser-space-overrides"
              description="Override your default policy for specific Spaces. Only you can change these.">
              <If when={overriddenSpaces(p()).length > 0} else={
                <SettingRow label="No Space Overrides" description="All Spaces follow the default policy above." testID="browser-space-overrides-empty" />
              }>
                <Each of={overriddenSpaces(p())} key={s => s.id}>
                  {s => (
                    <SettingRow label={s().name} stacked testID={`browser-space-override:${s().id}`}>
                      <Column gap={2}>
                        <Row gap={2} align="center" wrap>
                          <Column grow>
                            <Picker accessibilityLabel={`Agent browser in ${s().name}`} testID={`browser-space:${s().id}`} disabled={busy()}
                              items={[{ value: INHERIT, label: `Policy: As Above (${LABELS[p().mode]})` }, ...modes(p()).map(m => ({ value: m, label: `Policy: ${LABELS[m]}` }))]}
                              value={p().spaces[s().id] ? askMode(p().spaces[s().id]!) : INHERIT}
                              onChange={v => void save(c => c.setBrowserSpaceMode(s().id, !v || v === INHERIT ? null : v as BrowserMode))} />
                          </Column>
                          <If when={p().localSitesSupported}>
                            <Column grow>
                              <Picker accessibilityLabel={`Local and Private Sites in ${s().name}`} testID={`browser-local-space:${s().id}`} disabled={busy()}
                                items={[
                                  { value: INHERIT, label: `Local Sites: As Above (${p().localSites ? "On" : "Off"})` },
                                  { value: "on", label: "Local Sites: Allowed" },
                                  { value: "off", label: "Local Sites: Off" },
                                ]}
                                value={p().localSpaces[s().id] === undefined ? INHERIT : p().localSpaces[s().id] ? "on" : "off"}
                                onChange={v => void save(c => c.setBrowserSpaceLocalSites(s().id, v === "on" ? true : v === "off" ? false : null))} />
                            </Column>
                          </If>
                          <Action label="Remove" compact variant="ghost" testID={`browser-space-remove:${s().id}`}
                            accessibilityLabel={`Remove override for ${s().name}`} disabled={busy()}
                            onPress={() => void removeSpaceOverride(s().id)} />
                        </Row>
                      </Column>
                    </SettingRow>
                  )}
                </Each>
              </If>
              <If when={remainingSpaces(p()).length > 0}>
                <SettingRow label="Add Space Override" stacked testID="browser-space-add-row">
                  <Picker testID="browser-space-add" accessibilityLabel="Add Space override" placeholder="Choose a Space…"
                    disabled={busy()} value={null}
                    items={remainingSpaces(p()).map(s => ({ value: s.id, label: s.name }))}
                    onChange={id => {
                      if (id && !extraSpaceIds().includes(id)) extraSpaceIds.set([...extraSpaceIds(), id]);
                    }} />
                </SettingRow>
              </If>
            </SettingsGroup>
          )}
        </If>

        <If when={!isWebApp()}>
          <SettingsGroup title="This Computer" testID="browser-device-group">
            <SiteList />
          </SettingsGroup>
        </If>
      </SettingsStack>
    </SettingsPageLayout>
  );
}
