import "../../../App";
import { effect, Storage, untracked } from "nsh";
import { approvals, browserVisible, runJob } from "./browser";
import { setWebViewForTests } from "./state";

// The headless host cannot load a native page. Once the Web tab shows (after
// sign-in, whose session change clears pending approvals), three
// agent approvals arrive as relayed jobs would (each person's answer is
// written to `probe.decision.<approval id>` in Storage; a fourth, for public
// http, is denied without a card), plus one for an
// origin already on this device's sites (`listed`, shown only: it has no
// job waiting on it).
setWebViewForTests(true);

const LONG = "https://preview-1234567890.feature-branch-with-a-long-name.staging.example-company.test:8443";
let started = false;
effect(() => {
  if (!browserVisible() || started) return;
  started = true;
  untracked(() => {
    const ask = (n: string, url: string) => {
      const id = `bj_${n.repeat(32)}`;
      void runJob({ id, op: "approve", request: { approval_id: `ba-${n}`, kind: "origin", url, origin: new URL(url).origin, agent: "Scout" } })
        .then(a => Storage.setItem(`probe.decision.ba-${n}`, a.ok ? String(a.response.decision) : "failed"));
    };
    ask("a", `${LONG}/checkout?step=2`);
    ask("b", "http://localhost:5173/");
    ask("c", "http://localhost:5174/");
    // Public http is never an origin agents may open: denied, no card.
    ask("e", "http://public.example.org/");
    approvals.set([...approvals(), {
      jobId: `bj_${"d".repeat(32)}`, approvalId: "ba-d", kind: "origin", url: "http://127.0.0.1:3000/", origin: "http://127.0.0.1:3000", agent: "Scout", listed: true,
    }]);
  });
});
