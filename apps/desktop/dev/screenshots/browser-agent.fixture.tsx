import { mount, signal } from "nsh";
import { BridgeProbe } from "../../src/features/inspector/BridgeProbe";
import { bridgeSupport } from "../../src/features/inspector/bridge";
import { approvals, browserSlot, decide, pageOnScreen } from "../../src/features/inspector/browser";
import { browserJobs } from "../../src/features/inspector/browserHost";
import { BrowserLayer } from "../../src/features/inspector/WebTab";
import { Action, Column, Label, Row } from "../../src/ui";
import { LayerSlot } from "../../src/ui/inspector";

const origin = "http://127.0.0.1:38576";
const url = `${origin}/agent`;

function Fixture() {
  const supported = signal(false);
  const configured = signal(false);
  const result = signal("Checking WebView");
  void bridgeSupport().then(ok => { supported.set(ok); result.set(ok ? "Bridge ready" : "Bridge unavailable"); });
  const serve = browserJobs(supported, () => true, () => true, pageOnScreen,
    async () => ({ mode: "public_always", personalChat: true, spaces: {}, online: true }),
    o => configured() && o === origin);
  let seq = 0;
  const job = (op: string, extra: Record<string, unknown> = {}) => serve({
    id: `bj_${(++seq).toString(16).padStart(32, "0")}`, op,
    request: { run_id: "run-local-agent-fixture", guard: { origins: [origin] }, ...extra },
  });
  const run = async () => {
    const automatic = await job("open", { url, public_always: { origins: [origin], space_id: null } });
    if (automatic.ok || automatic.error !== "policy_changed") return result.set("Private auto guard failed");
    const ask = () => job("approve", { kind: "origin", approval_id: "ba-local", origin, url });
    const unconfigured = await ask();
    if (unconfigured.ok || unconfigured.error !== "private_not_configured") return result.set("Private setup guard failed");
    configured.set(true);
    const approval = await ask();
    if (!approval.ok || approval.response.decision !== "approve") return result.set("Approval failed");
    const open = await job("open", { url });
    if (!open.ok) return result.set(`Open failed: ${open.error}`);
    const snap = await job("snapshot");
    if (!snap.ok) return result.set(`Snapshot failed: ${snap.error}`);
    const field = (snap.response.fields as { ref: string; text: string; value?: string }[]).find(f => f.text.includes("Fixture code"));
    if (!field || field.value !== undefined) return result.set("Credential field read guard failed");
    const typed = await job("type", { ref: field.ref, text: "fixture", submit: false });
    if (typed.ok || typed.error !== "credential_field") return result.set("Credential field type guard failed");
    const clicked = await job("click", { ref: field.ref });
    if (clicked.ok || clicked.error !== "credential_field") return result.set("Credential field click guard failed");
    const button = (snap.response.buttons as { ref: string; text: string }[]).find(b => b.text.includes("Count"));
    if (!button) return result.set("Button missing");
    const click = await job("click", { ref: button.ref });
    if (!click.ok) return result.set(`Click failed: ${click.error}`);
    const read = await job("snapshot");
    result.set(read.ok && String(read.response.text).includes("Counted once") ? "Private page opened, read and clicked" : "Click not observed in page");
  };
  return (
    <Column grow padX={4} padY={4} gap={2}>
      <Row gap={2}>
        <Action label="Check local page" testID="start-agent" disabled={!supported()} onPress={() => void run()} />
        <If when={approvals()[0]}>
          {a => <Action label="Allow for This Run" testID="approve-agent" onPress={() => decide(a().jobId, "approve")} />}
        </If>
        <Label>{result()}</Label>
      </Row>
      <LayerSlot onRect={browserSlot.set} />
      <BrowserLayer />
      <BridgeProbe />
    </Column>
  );
}

mount(Fixture);
