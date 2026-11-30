// The Web tab: a small private browser, and this conversation's web activity.
//
// - The list: this conversation's web searches, the pages agents read and
//   the https links in its messages. Nothing loads until the person
//   presses one (or types an address); then it opens in a tab here.
// - The browser: up to four tabs with Back, Forward, Reload, an address bar
//   and Open in browser. Each tab is its own private session. Tabs belong
//   to this app, not to a conversation: they stay as the person moves
//   around, and go when they sign out.
// - The agent's tab: an agent run that uses the browser (`browser_*` tools)
//   drives a tab here, live. It's marked, says which agent is using it, and
//   Take over pauses the agent until Release. Its approvals show above the
//   tabs, and the person's choice answers them.
// - Safeguards (0.7.0, kept): only https pages, or http on this computer or
//   the network, stay open; any other navigation is stopped as the web view
//   reports it (its first request may already be out). Downloads have a
//   listener, so the platform doesn't save to Downloads: NSH stages the
//   file in Metro's data folder, which is deleted as it finishes, fails or
//   is cancelled, and swept at the next start (sweepStagedDownloads).
// - Where this app can't show web pages (the web app, a platform without a
//   web view), pages open in the person's browser and there is no agent
//   browser.

import { announce, cleanup, openUrl, signal } from "nsh";
import type { WebViewDownload, WebViewRef } from "nsh";
import { rmdir, unlink } from "fs/promises";
import proc from "process";
import type { RoomEvent } from "../../api/client";
import { isWebApp, DESKTOP_ONLY } from "../../platform";
import { Action, Banner, Column, Field, Label, Row } from "../../ui";
import { BrowserFrame, BrowserTabStrip, EntryRow, InspectorBody, InspectorButton, InspectorHeader, InspectorNote, InspectorSection } from "../../ui/inspector";
import { httpsLink } from "../../ui/pageMarkdown";
import { addressFromInput } from "./addresses";
import {
  activeTabId, approvals, attachView, closeTab, CONSOLE_SCRIPT, decide, go, listShown, MAX_TABS, navigated, openTab,
  pageMessage, release, takeOver, tabs,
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

export function WebTab(props: { conversation: string; events: readonly RoomEvent[] }) {
  askWebView();
  const browsing = () => webViewAvailable() === true;
  const showTabs = () => browsing() && tabs().length > 0 && !listShown();
  const open = (url: string) => {
    if (!browsing()) { void openInBrowser(url); return; }
    listShown.set(false);
    openTab(url);
  };
  return (
    <Column grow testID="inspector-web">
      <If when={approvals().length > 0}>
        <Column gap={2} padX={3} padY={2}>
          <Each of={approvals()} key={a => a.jobId}>{a => <ApprovalCard request={a()} />}</Each>
        </Column>
      </If>
      <If when={showTabs()} else={<WebList conversation={props.conversation} events={props.events} browsing={browsing()} onOpen={open} />}>
        <Browser />
      </If>
    </Column>
  );
}

function WebList(props: { conversation: string; events: readonly RoomEvent[]; browsing: boolean; onOpen: (url: string) => void }) {
  const items = () => webItems(props.events);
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
          <If when={tabs().length > 0}>
            <Action label="Tabs" variant="ghost" compact testID="web-show-tabs" onPress={() => listShown.set(false)} />
          </If>
        </Row>
        <If when={invalid()}>
          <Label variant="caption" color="danger" testID="web-address-invalid">Enter an https address, or http on this computer or your network.</Label>
        </If>
      </If>
      <If when={items().searches.length === 0 && items().pages.length === 0}>
        <InspectorNote testID="web-empty" title="No web activity yet"
          text="Searches, pages agents read and links in messages show up here. Nothing opens until you choose it." />
      </If>
      <If when={items().pages.length > 0}>
        <InspectorSection title="Pages and links" testID="web-pages">
          <Each of={items().pages} key={p => p.id}>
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
      detail={`${p().source === "fetched" ? `Read by ${p().by}` : `Shared by ${p().by}`} · ${p().url}`}
      accessibilityLabel={`${props.browsing ? "Open" : "Open in your browser"}: ${p().url}`}
      onPress={() => props.onOpen(p().url)}
      trailing={<InspectorButton glyph="external" testID={`web-page-browser:${p().url}`} accessibilityLabel={`Open ${p().host} in your browser`}
        onPress={() => void openInBrowser(p().url)} />} />
  );
}

function ApprovalCard(props: { request: ApprovalRequest }) {
  const r = () => props.request;
  const message = () => r().kind === "private"
    ? `${r().agent} wants to open ${r().url ?? "a page"}, a private address on this computer or your network.`
    : r().url
      ? `${r().agent} wants to use your browser in this run, starting with ${r().url}, a private address.`
      : `${r().agent} wants to use your browser in this run. You can watch it here and take over at any time.`;
  return (
    <Banner tone="warning" variant="inline" testID={`browser-approval:${r().approvalId}`}
      title={r().kind === "private" ? "Open a private address?" : "Let the agent use your browser?"} message={message()}
      action={
        <Row gap={2}>
          <Action label="Don't allow" variant="ghost" compact testID={`browser-approval-deny:${r().approvalId}`} onPress={() => decide(r().jobId, "deny")} />
          <Action label="Allow" variant="primary" compact testID={`browser-approval-allow:${r().approvalId}`} onPress={() => decide(r().jobId, "approve")} />
        </Row>
      } />
  );
}

function Browser() {
  const active = () => tabs().find(t => t.id === activeTabId()) ?? tabs()[0] ?? null;
  const address = signal<{ tab: string; text: string } | null>(null);
  const shownAddress = () => { const a = address(), t = active(); return a && t && a.tab === t.id ? a.text : t?.url ?? ""; };
  const submit = () => {
    const t = active();
    const url = addressFromInput(shownAddress());
    if (!t) return;
    if (!url) { announce("Enter an https address, or http on this computer or your network."); return; }
    address.set(null);
    go(t.id, url);
  };
  const views = new Map<string, WebViewRef>();
  return (
    <Column grow testID="web-browser">
      <BrowserTabStrip testID="browser-tabs" accessibilityLabel="Browser tabs" active={active()?.id ?? null} canAdd={tabs().length < MAX_TABS}
        tabs={tabs().map(t => ({ id: t.id, title: tabTitle(t), agent: !!t.agent, working: t.busy }))}
        onSelect={activeTabId.set} onClose={closeTab} onNew={() => openTab()} />
      <If when={active()}>
        {t => (
          <InspectorHeader>
            <InspectorButton glyph="close" testID="web-browser-close" accessibilityLabel="Back to the list" onPress={() => listShown.set(true)} />
            <InspectorButton glyph="back" testID="web-browser-back" accessibilityLabel="Back" disabled={!t().canGoBack} onPress={() => views.get(t().id)?.goBack()} />
            <InspectorButton glyph="forward" testID="web-browser-forward" accessibilityLabel="Forward" disabled={!t().canGoForward} onPress={() => views.get(t().id)?.goForward()} />
            <InspectorButton glyph="refresh" testID="web-browser-reload" accessibilityLabel="Reload" disabled={!t().url} onPress={() => views.get(t().id)?.reload()} />
            <Field grow value={shownAddress()} onChange={text => address.set({ tab: t().id, text })} onSubmit={submit} verbatim
              placeholder="Address" accessibilityLabel={t().title ? `Address, ${t().title}` : "Address"} testID="web-browser-url" />
            <InspectorButton glyph="external" testID="web-browser-open" accessibilityLabel="Open in your browser" disabled={!httpsLink(t().url)}
              onPress={() => void openInBrowser(t().url)} />
          </InspectorHeader>
        )}
      </If>
      <If when={active()?.agent ? active() : null}>
        {t => <AgentBar tab={t()} />}
      </If>
      <If when={active()?.notice}>
        {m => <Row padX={3} padY={2}><Label variant="caption" color="muted" testID="web-browser-notice">{m()}</Label></Row>}
      </If>
      <Each of={tabs()} key={t => t.id}>
        {t => <TabFrame tab={t()} shown={t().id === active()?.id} onView={v => { if (v) views.set(t().id, v); else views.delete(t().id); }} />}
      </Each>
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
  return (
    <Banner tone={t().takenOver ? "warning" : "agent"} variant="bar" testID="browser-agent-bar"
      message={t().takenOver
        ? `You took over. ${t().agent!.name} waits until you release this tab.`
        : `${t().agent!.name} is using this tab${t().busy ? " now" : ""}.`}
      action={t().takenOver
        ? <Action label="Release" variant="secondary" compact testID="browser-release" onPress={() => release(t().id)} />
        : <Action label="Take over" variant="secondary" compact testID="browser-take-over" onPress={() => takeOver(t().id)} />} />
  );
}

/** One tab's web view. Hidden tabs keep their page. */
function TabFrame(props: { tab: BrowserTab; shown: boolean; onView: (v: WebViewRef | null) => void }) {
  const failure = signal<string | null>(null);
  const id = props.tab.id;
  cleanup(() => { props.onView(null); attachView(id, null); });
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
    <>
      <If when={props.shown ? failure() : null}>
        {m => <Row padX={3} padY={2}><Label variant="caption" color="danger" testID="web-browser-error">{m()}</Label></Row>}
      </If>
      <BrowserFrame src={props.tab.src} hidden={!props.shown} testID={props.shown ? "web-browser-view" : `web-browser-view:${id}`}
        accessibilityLabel={`Web page ${props.tab.url || "blank"}`} beforeContent={CONSOLE_SCRIPT}
        viewRef={node => { props.onView(node); attachView(id, node); }}
        onNavigation={e => { if (navigated(id, e) && !e.loading) failure.set(null); }}
        onMessage={data => pageMessage(id, data)}
        onDownload={onDownload}
        onError={() => failure.set("This page couldn't load here. Try Reload, or open it in your browser.")} />
    </>
  );
}
