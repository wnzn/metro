// The Web tab: a small private browser, and this conversation's web activity.
//
// - The list: this conversation's web searches, the pages agents read and
//   the https links in its messages. Nothing loads until the person
//   presses one (or types an address); then it opens in a tab here.
// - The browser: any number of tabs (the strip scrolls) with Back, Forward,
//   Reload, an address bar and Open in browser. Each tab is its own private
//   session. Tabs belong to this app, not to a conversation: they stay as
//   the person moves around until they close them, and go when they sign out.
// - The agent's tab: an agent run that uses the browser (`browser_*` tools)
//   drives a tab here, live. It's marked, says which agent is using it, and
//   Take over pauses the agent until Release. Its approvals show above the
//   tabs with the full origin, and the person's choice answers them: Allow
//   for this run, or Don't allow. Neither choice saves the site.
// - A lent tab: an agent can ask to use one of the person's own open tabs
//   (`browser_use_tab`). The approval card names the tab (title and
//   address); while it's lent the tab wears the agent's badge. Take over
//   pauses the agent (Resume continues), Release hands the tab back; the tab
//   stays open either way.
// - Expand and Restore (a floating inspector only, saved on this device):
//   Expand fills the conversation's transcript area with the inspector
//   while the Web tab shows; the composer stays. The pages are native views
//   at the Shell's level, so neither remounts or reloads them.
// - Safeguards (0.7.0, kept): only https pages, or http on this computer or
//   the network, stay open; any other navigation is stopped as the web view
//   reports it (its first request may already be out). Downloads have a
//   listener, so the platform doesn't save to Downloads: NSH stages the
//   file in Metro's data folder, which is deleted as it finishes, fails or
//   is cancelled, and swept at the next start (sweepStagedDownloads).
// - Where this app can't show web pages (the web app, a platform without a
//   web view), pages open in the person's browser and there is no agent
//   browser.

import { announce, cleanup, effect, openUrl, signal } from "nsh";
import type { WebViewDownload, WebViewRef } from "nsh";
import { rmdir, unlink } from "fs/promises";
import proc from "process";
import type { RoomEvent } from "../../api/client";
import { isWebApp, DESKTOP_ONLY } from "../../platform";
import { openSettings } from "../../store";
import { Action, ActionBar, Banner, Column, Field, Label, Row } from "../../ui";
import { BrowserFrame, BrowserTabStrip, EntryRow, ExactOrigin, InspectorPinned, FloatingLayer, InspectorBody, InspectorButton, InspectorHeader, InspectorNote, InspectorSection, LayerSlot } from "../../ui/inspector";
import { httpsLink } from "../../ui/pageMarkdown";
import { addressFromInput } from "./addresses";
import {
  activeTabId, approvals, attachView, back, browserSlot, browserVisible, closeTab, CONSOLE_SCRIPT, decide, forward, go, listShown,
  loadFailed, navigated, openTab, pageMessage, release, releaseTab, reload, takeOver, tabs,
} from "./browser";
import type { ApprovalRequest, BrowserTab } from "./browser";
import { askWebView, webViewAvailable } from "./state";
import { stagedDownload, webItems } from "./web";
import type { WebPageItem } from "./web";

export async function openInBrowser(url: string) {
  const safe = httpsLink(url);
  if (!safe) {
    announce("Only https pages open in your browser.");
    return;
  }
  const failed = () => announce("Could not open the link in your browser.");
  await openUrl(safe).then(result => { if (!result.opened) failed(); }, failed);
}

/** Expand and Restore: whether the inspector is expanded now, and the change. Null where it can't expand (a sheet or dialog). */
export type WebExpand = { on: boolean; set: (on: boolean) => void } | null;

export function WebTab(props: { events: readonly RoomEvent[]; covered: boolean; expand?: WebExpand }) {
  askWebView();
  const browsing = () => webViewAvailable() === true;
  effect(() => {
    browserVisible.set(browsing() && !props.covered);
    return () => browserVisible.set(false);
  });
  const showTabs = () => browsing() && tabs().length > 0 && !listShown();
  const open = (url: string) => {
    if (!browsing()) { void openInBrowser(url); return; }
    openTab(url);
    listShown.set(false);
  };
  return (
    <Column grow testID="inspector-web">
      <If when={approvals().length > 0}>
        <InspectorPinned testID="browser-approvals">
          <Each of={approvals()} key={a => a.jobId}>{a => <ApprovalCard request={a()} />}</Each>
        </InspectorPinned>
      </If>
      <If when={showTabs()} else={<WebList events={props.events} browsing={browsing()} onOpen={open} expand={props.expand ?? null} />}>
        <Browser covered={props.covered} expand={props.expand ?? null} />
      </If>
    </Column>
  );
}

/** Expand over the conversation, or Restore the inspector's size. */
export function ExpandButton(props: { expand: WebExpand }) {
  return (
    <If when={props.expand}>
      {x => (
        <InspectorButton glyph={x().on ? "restore" : "expand"} testID={x().on ? "inspector-restore" : "inspector-expand"}
          accessibilityLabel={x().on ? "Restore the inspector's size" : "Expand the inspector"}
          tooltip={x().on ? "Restore (show the conversation)" : "Expand over the conversation"}
          onPress={() => {
            const next = !x().on;
            x().set(next);
            announce(next ? "Inspector expanded over the conversation." : "Inspector restored. The conversation shows again.");
          }} />
      )}
    </If>
  );
}

function WebList(props: { events: readonly RoomEvent[]; browsing: boolean; onOpen: (url: string) => void; expand: WebExpand }) {
  const items = () => webItems(props.events);
  const pages = () => items().pages.filter(p => props.browsing || !!httpsLink(p.url));
  const address = signal("");
  const invalid = signal(false);
  const submit = () => {
    const url = addressFromInput(address());
    invalid.set(!url);
    if (url) { address.set(""); props.onOpen(url); }
  };
  return (
    <InspectorBody testID="inspector-web-list">
      <If when={props.browsing}>
        <Row gap={2}>
          <Field grow value={address()} onChange={v => { address.set(v); invalid.set(false); }} onSubmit={submit} verbatim
            placeholder="Go to an address" accessibilityLabel="Address" testID="web-address-new"
            error={invalid() ? "Enter an https address, or http on this computer or your network." : null} />
          <If when={tabs().length > 0} else={
            <Action label="New tab" variant="ghost" compact testID="web-new-tab" onPress={() => props.onOpen("")} />
          }>
            <Action label="Tabs" variant="ghost" compact testID="web-show-tabs" onPress={() => listShown.set(false)} />
          </If>
          <ExpandButton expand={props.expand} />
        </Row>
        <If when={invalid()}>
          <Label variant="caption" color="danger" testID="web-address-invalid">Enter an https address, or http on this computer or your network.</Label>
        </If>
      </If>
      <If when={items().searches.length === 0 && pages().length === 0}>
        <InspectorNote testID="web-empty" title="No web activity yet"
          text="Searches, pages agents read or open, and links in messages show up here. Nothing opens until you choose it." />
      </If>
      <If when={pages().length > 0}>
        <InspectorSection title="Pages and links" testID="web-pages">
          <Each of={pages()} key={p => p.id}>
            {p => <PageRow page={p()} browsing={props.browsing} onOpen={props.onOpen} />}
          </Each>
        </InspectorSection>
      </If>
      <If when={items().searches.length > 0}>
        <InspectorSection title="Searches" testID="web-searches">
          <Each of={items().searches} key={s => s.id}>
            {s => (
              <EntryRow testID={`web-search:${s().id}`} glyph="search" title={s().query} lines={2}
                detail={[s().keywords.length ? `Keywords: ${s().keywords.join(", ")}` : "", s().failed ? "Failed" : s().result].filter(Boolean).join(" · ") || undefined} />
            )}
          </Each>
        </InspectorSection>
      </If>
      <If when={webViewAvailable() === false}>
        <Label variant="caption" color="muted" testID="web-browser-only">
          {isWebApp() ? `Pages open in your browser here. Agent browser: ${DESKTOP_ONLY}.` : "Pages open in your browser here."}
        </Label>
      </If>
    </InspectorBody>
  );
}

function PageRow(props: { page: WebPageItem; browsing: boolean; onOpen: (url: string) => void }) {
  const p = () => props.page;
  return (
    <EntryRow testID={`web-page:${p().url}`} glyph="globe" title={p().host}
      detail={`${p().source === "fetched" ? "Read" : p().source === "browser" ? "Opened" : "Shared"} by ${p().by} · ${p().url}`}
      accessibilityLabel={`${props.browsing ? "Open" : "Open in your browser"}: ${p().url}`}
      onPress={() => props.onOpen(p().url)}
      trailing={httpsLink(p().url) ? <InspectorButton glyph="external" testID={`web-page-browser:${p().url}`} accessibilityLabel={`Open ${p().host} in your browser`}
        onPress={() => void openInBrowser(p().url)} /> : undefined} />
  );
}

/** The exact origin an approval asks for ("https://dev.example:8443"), from the request; null when it names none. */
export function approvalOrigin(r: ApprovalRequest): string | null {
  const given = r.origin;
  if (given) return given;
  if (!r.url) return null;
  try {
    const origin = new URL(r.url).origin;
    return origin && origin !== "null" ? origin : null;
  } catch { return null; }
}

function ApprovalCard(props: { request: ApprovalRequest }) {
  const r = () => props.request;
  const id = () => r().approvalId;
  const origin = () => approvalOrigin(r());
  const tab = () => r().kind === "tab" ? r().tab ?? null : null;
  const message = () => tab()
    ? `${r().agent} wants to use your open tab and act in it while you watch: read the page, click and type. Anything you're signed in to there is in reach. This approval ends with the run, and the tab stays open.`
    : r().privateSite
    ? `${r().agent} wants to open and interact with this site on this computer or your network while you watch. Allow it only if you control the site. This approval ends with the run.`
    : `${r().agent} wants to open and interact with pages at this exact address while you watch. This approval ends with the run and does not save the site.`;
  return (
    <Banner tone="warning" variant="inline" testID={`browser-approval:${id()}`} title={tab() ? "Let the agent use this open tab?" : "Let the agent browse this site?"}>
      <Column gap={2}>
        <If when={tab()}>
          {t => <Label variant="caption" testID={`browser-approval-tab:${id()}`}>{t().title || "Untitled tab"}</Label>}
        </If>
        <If when={origin()} else={<Label variant="caption" testID={`browser-approval-origin:${id()}`}>Site address unavailable</Label>}>
          {o => <ExactOrigin origin={o()} testID={`browser-approval-origin:${id()}`} />}
        </If>
        <Label variant="caption" color="muted">{message()}</Label>
        <ActionBar justify="start">
          <Action label="Allow for this run" variant="primary" compact disabled={!origin()} testID={`browser-approval-allow:${id()}`}
            onPress={() => decide(r().jobId, "approve")} />
          <Action label="Don't allow" variant="ghost" compact testID={`browser-approval-deny:${id()}`} onPress={() => decide(r().jobId, "deny")} />
        </ActionBar>
        <Row>
          <Action label="Browser settings…" variant="ghost" compact edgeAligned testID={`browser-approval-settings:${id()}`}
            onPress={() => openSettings("websearch-browser")} />
        </Row>
      </Column>
    </Banner>
  );
}

const active = () => tabs().find(t => t.id === activeTabId()) ?? null;

function Browser(props: { covered: boolean; expand: WebExpand }) {
  const address = signal<{ tab: string; text: string } | null>(null);
  const shownAddress = () => { const a = address(), t = active(); return a && t && a.tab === t.id ? a.text : t?.url ?? ""; };
  const submit = () => {
    const t = active();
    const url = addressFromInput(shownAddress());
    if (!t) return;
    if (!url) { announce("Enter an https address, or http on this computer or your network."); return; }
    address.set(null);
    if (!t.agent || t.takenOver) go(t.id, url);
  };
  return (
    <Column grow testID="web-browser">
      <BrowserTabStrip testID="browser-tabs" accessibilityLabel="Browser tabs" active={active()?.id ?? null}
        tabs={tabs().map(t => ({ id: t.id, title: tabTitle(t), agent: !!t.agent && !t.agent.done, working: t.busy }))}
        onSelect={activeTabId.set} onClose={closeTab} onNew={() => { openTab(); }} />
      <If when={active()}>
        {t => {
          const locked = () => !!t().agent && !t().takenOver;
          return (
            <InspectorHeader>
              <InspectorButton glyph="close" testID="web-browser-close" accessibilityLabel="Back to web activity" onPress={() => listShown.set(true)} />
              <InspectorButton glyph="back" testID="web-browser-back" accessibilityLabel="Back" disabled={locked() || !t().canGoBack} onPress={() => back(t().id)} />
              <InspectorButton glyph="forward" testID="web-browser-forward" accessibilityLabel="Forward" disabled={locked() || !t().canGoForward} onPress={() => forward(t().id)} />
              <InspectorButton glyph="refresh" testID="web-browser-reload" accessibilityLabel="Reload" disabled={locked() || !t().url} onPress={() => reload(t().id)} />
              <Field grow value={shownAddress()} onChange={text => address.set({ tab: t().id, text })} onSubmit={submit} verbatim
                disabled={locked()} placeholder="Address" accessibilityLabel={t().title ? `Address, ${t().title}` : "Address"} testID="web-browser-url" />
              <InspectorButton glyph="external" testID="web-browser-open" accessibilityLabel="Open in your browser" disabled={!httpsLink(t().url)}
                onPress={() => void openInBrowser(t().url)} />
              <ExpandButton expand={props.expand} />
            </InspectorHeader>
          );
        }}
      </If>
      <If when={active()?.agent ? active() : null}>
        {t => <AgentBar tab={t()} />}
      </If>
      <If when={active()?.notice}>
        {m => <Row padX={3} padY={2}><Label variant="caption" color="muted" testID="web-browser-notice">{m()}</Label></Row>}
      </If>
      <If when={active()?.error}>
        {m => <Row padX={3} padY={2}><Label variant="caption" color="danger" testID="web-browser-error">{m()}</Label></Row>}
      </If>
      <If when={!props.covered} else={<Column grow />}>
        <LayerSlot onRect={browserSlot.set} />
      </If>
    </Column>
  );
}

function tabTitle(t: BrowserTab): string {
  if (t.title) return t.title;
  if (t.url) { try { return new URL(t.url).host; } catch { return t.url; } }
  return t.agent ? t.agent.name : "New tab";
}

function AgentBar(props: { tab: BrowserTab }) {
  const t = () => props.tab;
  const name = () => t().agent!.name;
  // A tab the person lent keeps their page: Release hands it back for good,
  // Take over only pauses the agent, and Resume lets it carry on.
  const lent = () => t().borrowed && !t().agent!.done;
  return (
    <Banner tone={t().takenOver ? "warning" : "agent"} variant="bar" testID="browser-agent-bar"
      message={t().takenOver
        ? lent() ? `You took over. ${name()} waits until you resume or release this tab.` : `You took over. ${name()} waits until you release this tab.`
        : t().busy ? `${name()} is using this tab.` : lent() ? `Your tab · lent to ${name()}` : `Agent tab · ${name()}`}
      action={lent()
        ? (
          <Row gap={1}>
            <If when={t().takenOver} else={<Action label="Take over" variant="secondary" compact testID="browser-take-over" onPress={() => takeOver(t().id)} />}>
              <Action label="Resume" variant="secondary" compact testID="browser-resume" onPress={() => release(t().id)} />
            </If>
            <Action label="Release" variant="ghost" compact testID="browser-lent-release" onPress={() => releaseTab(t().id)} />
          </Row>
        )
        : t().takenOver
        ? <Action label="Release" variant="secondary" compact testID="browser-release" onPress={() => release(t().id)} />
        : <Action label="Take over" variant="secondary" compact testID="browser-take-over" onPress={() => takeOver(t().id)} />} />
  );
}

/** One native view per tab, mounted for the lifetime of the tab, not the inspector. */
export function BrowserLayer() {
  return (
    <If when={tabs().length > 0}>
      <FloatingLayer rect={browserSlot()} testID="web-browser-layer">
        <Each of={tabs().filter(t => t.mounted)} key={t => t.id}>
          {t => <TabFrame tab={t()} shown={!!browserSlot() && t().id === activeTabId()} />}
        </Each>
      </FloatingLayer>
    </If>
  );
}

function TabFrame(props: { tab: BrowserTab; shown: boolean }) {
  const id = props.tab.id;
  const src = props.tab.src; // Later address-bar loads use the existing native ref.
  // The web view this frame mounted: page messages count only from it.
  let view: WebViewRef | null = null;
  cleanup(() => { view = null; attachView(id, null); });
  const onDownload = (e: WebViewDownload) => {
    if (e.state === "started") {
      announce("Downloads aren't available here. Open the page in your browser to download files.");
      return;
    }
    // Finished, failed or cancelled (also when the tab closes): remove
    // whatever NSH staged. NSH can't cancel the transfer itself.
    const staged = stagedDownload(proc.dataDir, e.id, e.path);
    if (staged) void unlink(staged.file).catch(() => {}).then(() => rmdir(staged.dir)).catch(() => {});
  };
  return (
      <BrowserFrame src={src} hidden={!props.shown} testID={props.shown ? "web-browser-view" : `web-browser-view:${id}`}
        accessibilityLabel={`Web page ${props.tab.url || "blank"}`} beforeContent={props.tab.agent ? CONSOLE_SCRIPT : undefined}
        viewRef={node => { view = node; attachView(id, node); }}
        onNavigation={e => { navigated(id, e); }}
        onMessage={data => pageMessage(id, view, data)}
        onDownload={onDownload}
        onError={() => loadFailed(id, "This page couldn't load here. Try Reload, or open it in your browser.")} />
  );
}
