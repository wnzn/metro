import { Text, View, mount, signal } from "nsh";
import "./appearance";
import { InspectorHost, InspectorStrip, StripClearance, StripFact } from "./inspector";

// A host with top-anchored content under the minimized strip; "Open" swaps the strip for nothing (as the open panel does).
function Fixture() {
  const strip = signal(true);
  return (
    <View class="flex-1 flex-col bg-background">
      <View role="button" testID="toggle-strip" onPress={() => strip.set(!strip())}><Text class="text-foreground">Toggle strip</Text></View>
      <InspectorHost testID="host" layer={
        <If when={strip()}>
          <InspectorStrip testID="strip" onPress={() => strip.set(false)} accessibilityLabel="Show the inspector">
            <StripFact text="Context 12%" /><StripFact text="Runner online" separated />
          </InspectorStrip>
        </If>
      }>
        <View class="flex-col">
          <StripClearance />
          <Text testID="top-content" class="text-foreground">Add a Model to Start Chatting</Text>
        </View>
      </InspectorHost>
    </View>
  );
}

mount(Fixture);
