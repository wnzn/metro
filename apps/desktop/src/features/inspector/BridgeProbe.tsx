// The device check for the agent browser's message bridge (bridge.ts): a
// real, off-screen about:blank web view, shown only while bridgeSupport()
// runs, then removed. Mounted once at the app's level (Shell.tsx).

import { ProbeFrame } from "../../ui/probeFrame";
import { probeAttached, probeLoad, probeMessage, probing } from "./bridge";

export function BridgeProbe() {
  return (
    <If when={probing()}>
      <ProbeFrame testID="browser-bridge-probe" viewRef={node => probeAttached(node)}
        onLoad={() => probeLoad()} onMessage={probeMessage} />
    </If>
  );
}
