import { Text, View, mount, signal } from "nsh";
import "./appearance";
import { ComposerPolicyTrigger } from "./composerPolicyTrigger";
import { BackgroundTaskCard } from "./inspector";

const OPTIONS = [
  { value: "allow", label: "Allow all", detail: "Commands run without asking." },
  { value: "approve", label: "Ask every time", detail: "Each command waits for an approver.", checked: true },
  { value: "classify", label: "Decisions checks", detail: "Decisions checks each command.", disabledReason: "Organization runners can't use Decisions checks." },
  { value: "off", label: "Deny all", detail: "Agents can't run commands." },
];

function Fixture() {
  const stopped = signal(0);
  const label = signal("Running");
  const picked = signal("none");
  const fail = signal(false);
  const busy = signal(false);
  const saves = signal(0);
  const slow = signal(false);
  const menuOpen = signal(false);
  const announcing = signal(false);
  const readOnly = signal(false);
  return (
    <View class="flex-1 gap-(--space-3) bg-background p-(--space-3)">
      <ComposerPolicyTrigger
        testID="policy"
        value="Ask every time"
        accessibilityLabel="Agent commands: Ask every time. Change for this Space"
        title="Agent commands"
        subtitle="Shell commands and background tasks on Alice's desktop, for everyone in this Space"
        options={OPTIONS}
        downgraded
        downgradedLabel="works as Ask every time"
        busy={busy()}
        error={fail() ? "The runner or its policy changed." : null}
        open={menuOpen()}
        onOpenChange={(o) => menuOpen.set(o)}
        readOnly={readOnly()}
        readOnlyNote="Only the Space owner (Alice) can change this."
        footer={["Approver: Space owner", "Waiting approvals stay until someone decides them."]}
        onSelect={(v) => { if (busy()) return; saves.set(saves() + 1); picked.set(v); if (slow()) busy.set(true); }}
      />
      <BackgroundTaskCard
        testID="task"
        title="dev server"
        command={"npm run dev -- --port 5173\n# long second line"}
        status={{ tone: "runner", label: label() }}
        announceChanges={announcing()}
        meta={["@builder", "started by Alice", "12 min", "1.2 MB"]}
        tail={{ text: "line 5\nline 6", fullText: "line 1\nline 2\nline 3\nline 4\nline 5\nline 6", total: "Output 1.2 MB in total" }}
        actions={[
          { id: "stop", kind: "stop", label: "Stop", busyLabel: "Stopping…", accessibilityLabel: "Stop background task dev server", onPress: () => stopped.set(stopped() + 1) },
          { id: "run", kind: "run", label: "Show run", onPress: () => {} },
        ]}
      />
      <BackgroundTaskCard testID="ended" title="build" command="make all" status={{ tone: "success", label: "Finished · exit 0" }} tail={{ text: "done", folded: true }} />
      <View role="button" testID="end" onPress={() => label.set("Stopping…")}><Text class="text-foreground">End it</Text></View>
      <View role="button" testID="toggle-announce" onPress={() => announcing.set(!announcing())}><Text class="text-foreground">Toggle announce</Text></View>
      <View role="button" testID="toggle-slow" onPress={() => slow.set(!slow())}><Text class="text-foreground">Slow saves</Text></View>
      <View role="button" testID="resolve" onPress={() => { busy.set(false); fail.set(true); }}><Text class="text-foreground">Resolve save with error</Text></View>
      <View role="button" testID="toggle-ro" onPress={() => readOnly.set(!readOnly())}><Text class="text-foreground">Toggle read only</Text></View>
      <Text class="text-foreground">{`Stopped: ${stopped()}`}</Text>
      <Text class="text-foreground">{`Menu: ${menuOpen() ? "open" : "closed"}`}</Text>
      <Text class="text-foreground">{`Saves: ${saves()}`}</Text>
      <Text class="text-foreground">{`Picked: ${picked()}`}</Text>
    </View>
  );
}

mount(Fixture);
