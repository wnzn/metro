import "../../../App";
import { effect, Storage, untracked } from "nsh";
import { browserVisible, navigated, openTab, runJob } from "./browser";
import { setWebViewForTests } from "./state";

// The headless host cannot load a native page. The person has one tab open
// (as the Web tab's browser would have after a page loaded); once the Web tab
// shows, an agent run asks to use it, as relayed jobs would. The person's
// answer is written to `probe.decision.ba-tab`; after an approval the
// agent's `browser_use_tab` job binds the tab (as the server's would).
setWebViewForTests(true);

const ORIGIN = "https://mail.example.com";
let started = false;
effect(() => {
  // Once the Web tab shows (sign-in clears tabs and pending approvals first).
  if (!browserVisible() || started) return;
  started = true;
  untracked(() => {
    const tab = openTab(`${ORIGIN}/inbox`);
    navigated(tab, { url: `${ORIGIN}/inbox`, title: "Inbox", loading: false, canGoBack: false, canGoForward: false });
    setTimeout(() => {
      void runJob({ id: `bj_${"a".repeat(32)}`, op: "approve", request: {
        approval_id: "ba-tab", kind: "tab", tab, title: "Inbox", url: `${ORIGIN}/inbox`, origin: ORIGIN, agent: "Scout", run_id: "run-9",
      } }).then(async a => {
        const decision = a.ok ? String(a.response.decision) : "failed";
        await Storage.setItem("probe.decision.ba-tab", decision);
        if (decision !== "approve") return;
        const bound = await runJob({ id: `bj_${"b".repeat(32)}`, op: "use_tab", request: {
          v: 1, run_id: "run-9", agent: "Scout", tab, origin: ORIGIN, guard: { origins: [ORIGIN] },
        } }, () => true);
        await Storage.setItem("probe.bound", bound.ok ? "yes" : bound.error);
      });
    }, 50);
  });
});
