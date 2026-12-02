import { mount, signal, untracked } from "nsh";
import { BridgeProbe } from "../../src/features/inspector/BridgeProbe";
import { bridgeSupport } from "../../src/features/inspector/bridge";
import { activeTabId, approvals, browserSlot, decide, openTab, pageOnScreen, releaseTab, tabs } from "../../src/features/inspector/browser";
import { browserJobs } from "../../src/features/inspector/browserHost";
import { BrowserLayer } from "../../src/features/inspector/WebTab";
import { Action, Column, Label, Row } from "../../src/ui";
import { LayerSlot } from "../../src/ui/inspector";
import type { BrowserPrefs } from "../../src/api/browser";

// Native check (real GTK WebView): the person opens a page; an agent run
// lists tabs, takes that tab (one approval), snapshots, clicks Sign up,
// can't read its console, and the person releases it; the tab stays open.
// Then local sites over http with no saved site: Ask every time (one card),
// Allow always (no card), and Local and Private Sites off (refused).

const O = "http://127.0.0.1:38577";
const prefs: BrowserPrefs = { mode: "approve", personalChat: true, spaces: {}, online: true, localSites: true, localSpaces: {}, localSitesSupported: true };

function Fixture() {
  const supported = signal(false);
  const log = signal<string[]>([]);
  const say = (m: string) => log.set([...untracked(log), m]);
  void bridgeSupport().then(ok => { supported.set(ok); say(ok ? "Bridge ready" : "Bridge unavailable"); });
  // No saved site: the third argument says no site is configured.
  const serve = browserJobs(supported, () => true, () => true, pageOnScreen, async () => prefs, () => false);
  let seq = 0;
  const job = (op: string, request: Record<string, unknown>) => serve({ id: `bj_${(++seq).toString(16).padStart(32, "0")}`, op, request: { v: 1, agent: "Scout", ...request } });
  const sleep = (ms: number) => new Promise<void>(r => setTimeout(r, ms));
  const until = async (f: () => boolean, ms = 15_000) => { for (const end = Date.now() + ms; !f() && Date.now() < end;) await sleep(50); return f(); };
  const fail = (m: string): never => { say(`FAIL: ${m}`); throw new Error(m); };
  const must = async (label: string, p: Promise<{ ok: boolean; [k: string]: any }>) => {
    const a = await p;
    if (!a.ok) fail(`${label}: ${a.error}`);
    say(`ok: ${label}`);
    return a.response as Record<string, any>;
  };
  const run = async () => {
    // The person opens a page in their own tab.
    const mine = openTab(`${O}/signup`);
    // GTK may report a title late or not at all; give the page a moment.
    await until(() => !!tabs().find(t => t.id === mine)?.title, 6_000);
    await sleep(1_500);
    say(`tab state: ${JSON.stringify({ ...tabs().find(t => t.id === mine), src: undefined })}`);
    say("ok: person-opened tab loaded");
    const guard = { origins: [O] };
    const listed = await must("browser_tabs", job("tabs", { run_id: "run-A" }));
    const row = (listed.tabs as any[]).find(t => t.id === mine);
    if (!row || row.owner !== "person" || row.origin !== O || !row.selected) fail(`tab listing ${JSON.stringify(listed)}`);
    // One approval for the tab, then it's the run's.
    const asked = job("approve", { run_id: "run-A", kind: "tab", approval_id: "ba-tab", tab: mine, title: row.title, origin: O, url: `${O}/signup` });
    if (!await until(() => approvals().length === 1)) fail("no approval card");
    say("ok: one approval card for the tab");
    decide(approvals()[0]!.jobId, "approve");
    if (!(await asked).ok) fail("approval");
    await must("browser_use_tab", job("use_tab", { run_id: "run-A", tab: mine, origin: O, guard }));
    if (!tabs().find(t => t.id === mine)?.borrowed) fail("tab not marked lent");
    const snap = await must("snapshot in the lent tab", job("snapshot", { run_id: "run-A", guard }));
    const button = (snap.buttons as any[]).find(b => b.text.includes("Sign up"));
    if (!button) fail("no Sign up button");
    await must("click Sign up", job("click", { run_id: "run-A", ref: button.ref, guard }));
    const after = await must("snapshot after the click", job("snapshot", { run_id: "run-A", guard }));
    if (!String(after.text).includes("Signed up")) fail("the click didn't happen in the person's tab");
    say("ok: Sign up clicked in the person's own tab");
    const con = await job("console", { run_id: "run-A", guard });
    if (con.ok || con.error !== "lent_tab") fail("console on a lent tab");
    say("ok: browser_console refused on a lent tab");
    releaseTab(mine);
    if (!tabs().some(t => t.id === mine) || tabs().find(t => t.id === mine)?.agent) fail("release");
    const gone = await job("snapshot", { run_id: "run-A", guard });
    if (gone.ok) fail("agent still acting after release");
    say("ok: released; the tab is still open and the agent can't act");

    // localhost over http, defaults (Local and Private Sites on), no saved site.
    const approve = (run_id: string) => job("approve", { run_id, kind: "origin", approval_id: `ba-${run_id}`, origin: O, url: `${O}/signup` });
    const askedLocal = approve("run-B");
    if (!await until(() => approvals().length === 1)) fail("no card for the local site");
    decide(approvals()[0]!.jobId, "approve");
    if (!(await askedLocal).ok) fail("local approval");
    await must("open the local site", job("open", { run_id: "run-B", url: `${O}/signup`, guard }));
    await must("snapshot of the opened local site", job("snapshot", { run_id: "run-B", guard }));
    say("ok: localhost over http, no saved site, one card");
    // Allow always: the person's tab again, and no card.
    prefs.mode = "public_always";
    const auto = { origins: [O], space_id: null };
    await must("use_tab under Allow always", job("use_tab", { run_id: "run-C", tab: mine, origin: O, guard, public_always: auto }));
    if (approvals().length) fail("a card under Allow always");
    await must("snapshot, Allow always", job("snapshot", { run_id: "run-C", guard, public_always: auto }));
    say("ok: Allow always took the tab with no question");
    releaseTab(mine);
    // Local and Private Sites off: refused.
    prefs.localSites = false;
    const off = await approve("run-D");
    if (off.ok || off.error !== "private_not_configured") fail("local site with the setting off");
    say("ok: setting off refuses the local site");
    say("ALL OK");
  };
  void until(() => supported()).then(() => run()).catch(e => say(`FAIL: ${String(e)}`));
  return (
    <Column grow padX={4} padY={4} gap={2}>
      <Row gap={2}>
        <If when={approvals()[0]}>{a => <Label>{`Card ${a().kind}`}</Label>}</If>
        <Label>{log().join(" | ")}</Label>
      </Row>
      <LayerSlot onRect={browserSlot.set} />
      <BrowserLayer />
      <BridgeProbe />
    </Column>
  );
}

mount(Fixture);
