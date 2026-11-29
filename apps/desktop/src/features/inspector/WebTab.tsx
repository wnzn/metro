// The Web tab: this conversation's web searches, the pages agents read, and
// the https links in its messages. Nothing loads until the user presses a
// page: then it opens here, in a private web view with Back, Forward,
// Reload and Open in browser, or straight in the browser where this app
// can't show web pages (the web app, a platform without a web view).

import { announce, effect, openUrl, signal } from "nsh";
import type { WebViewDownload, WebViewNavigation, WebViewRef } from "nsh";
import { rmdir, unlink } from "fs/promises";
import proc from "process";
import type { RoomEvent } from "../../api/client";
import { Column, Label, Row } from "../../ui";
import { BrowserFrame, EntryRow, InspectorBody, InspectorButton, InspectorHeader, InspectorNote, InspectorSection } from "../../ui/inspector";
import { httpsLink } from "../../ui/pageMarkdown";
import { askWebView, webViewAvailable } from "./state";
import { stagedDownload, webItems, webViewMayShow } from "./web";
import type { WebPageItem } from "./web";

/** The page open in the Web tab, if any: kept while the user switches tabs, dropped with the conversation. */
export const openPage = signal<{ conversation: string; url: string } | null>(null);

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
  const items = () => webItems(props.events);
  const page = () => { const p = openPage(); return p && p.conversation === props.conversation ? p.url : null; };
  effect(() => {
    const p = openPage();
    if (p && p.conversation !== props.conversation) openPage.set(null);
  });
  const open = (item: WebPageItem) => {
    if (webViewAvailable()) openPage.set({ conversation: props.conversation, url: item.url });
    else void openInBrowser(item.url);
  };
  return (
    <If when={page()} else={
      <InspectorBody testID="inspector-web">
        <If when={items().searches.length === 0 && items().pages.length === 0}>
          <InspectorNote testID="web-empty" title="No web activity yet"
            text="Searches, pages agents read and links in messages show up here. Nothing opens until you choose it." />
        </If>
        <If when={items().pages.length > 0}>
          <InspectorSection title="Pages and links" testID="web-pages">
            <Each of={items().pages} key={p => p.id}>
              {p => (
                <EntryRow testID={`web-page:${p().url}`} glyph="globe" title={p().host}
                  detail={`${p().source === "fetched" ? `Read by ${p().by}` : `Shared by ${p().by}`} · ${p().url}`}
                  accessibilityLabel={`${webViewAvailable() ? "Open" : "Open in your browser"}: ${p().url}`}
                  onPress={() => open(p())}
                  trailing={<InspectorButton glyph="external" testID={`web-page-browser:${p().url}`} accessibilityLabel={`Open ${p().host} in your browser`}
                    onPress={() => void openInBrowser(p().url)} />} />
              )}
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
          <Label variant="caption" color="muted" testID="web-browser-only">Pages open in your browser here.</Label>
        </If>
      </InspectorBody>
    }>
      {url => <Browser url={url()} onClose={() => openPage.set(null)} />}
    </If>
  );
}

/**
 * One page, in a private web view. It stays on https pages: any other
 * navigation (a link, a redirect, a script) is stopped as soon as the web
 * view reports it, and the view goes back (or closes when there's nothing to
 * go back to). That happens after the navigation starts, so its first
 * request may already have gone out. Downloads have a listener, so the
 * platform's own download handling (which may save to Downloads) doesn't
 * run, per NSH's `onDownload` contract: NSH stages the file in Metro's data
 * folder. NSH can't cancel the transfer, so the bytes are still fetched; the
 * staged file is deleted when it finishes, fails or is cancelled, and
 * anything left over is swept at the next start (sweepStagedDownloads).
 */
function Browser(props: { url: string; onClose: () => void }) {
  let view: WebViewRef | undefined;
  const nav = signal<WebViewNavigation | null>(null);
  const failure = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const halted = signal(false);
  const current = () => nav()?.url || props.url;
  const onNavigation = (e: WebViewNavigation) => {
    if (!webViewMayShow(e.url)) {
      view?.stopLoading();
      notice.set("Only https pages open here, so that page was stopped. Open the link in your browser if you trust it.");
      if (e.canGoBack) view?.goBack();
      else halted.set(true);
      return;
    }
    nav.set(e);
    if (!e.loading) failure.set(null);
  };
  const onDownload = (e: WebViewDownload) => {
    if (e.state === "started") {
      notice.set("Downloads aren't available here. Open the page in your browser to download files.");
      return;
    }
    // Finished, failed or cancelled (also when the tab closes): remove
    // whatever NSH staged. NSH can't cancel the transfer itself.
    const staged = stagedDownload(proc.dataDir, e.id, e.path);
    if (staged) void unlink(staged.file).catch(() => {}).then(() => rmdir(staged.dir)).catch(() => {});
  };
  return (
    <Column grow testID="web-browser">
      <InspectorHeader>
        <InspectorButton glyph="close" testID="web-browser-close" accessibilityLabel="Back to the list" onPress={props.onClose} />
        <InspectorButton glyph="back" testID="web-browser-back" accessibilityLabel="Back" disabled={halted() || !nav()?.canGoBack} onPress={() => view?.goBack()} />
        <InspectorButton glyph="forward" testID="web-browser-forward" accessibilityLabel="Forward" disabled={halted() || !nav()?.canGoForward} onPress={() => view?.goForward()} />
        <InspectorButton glyph="refresh" testID="web-browser-reload" accessibilityLabel="Reload" disabled={halted()} onPress={() => { failure.set(null); view?.reload(); }} />
        <Column grow>
          <Label variant="caption" color="muted" lines={1} testID="web-browser-url">{nav()?.title || current()}</Label>
        </Column>
        <InspectorButton glyph="external" testID="web-browser-open" accessibilityLabel="Open in your browser" onPress={() => void openInBrowser(current())} />
      </InspectorHeader>
      <If when={failure()}>
        {m => <Row padX={3} padY={2}><Label variant="caption" color="danger" testID="web-browser-error">{m()}</Label></Row>}
      </If>
      <If when={notice()}>
        {m => <Row padX={3} padY={2}><Label variant="caption" color="muted" testID="web-browser-notice">{m()}</Label></Row>}
      </If>
      <If when={!halted()}>
        <BrowserFrame src={props.url} testID="web-browser-view" accessibilityLabel={`Web page ${current()}`}
          viewRef={node => { view = node; }} onNavigation={onNavigation} onDownload={onDownload}
          onError={() => failure.set("This page couldn't load here. Try Reload, or open it in your browser.")} />
      </If>
    </Column>
  );
}
