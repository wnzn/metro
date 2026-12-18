import { Text, View, mount } from "nsh";
import "./appearance";
import { AppTopBar, headerMinimal, headerTight, PlaceTitle, SpaceTile } from "./chrome";

// The room header as SpaceView builds it, with a long room name, in the app's header row.
function Fixture() {
  return (
    <View class="flex-1 flex-col bg-background">
      <AppTopBar testID="bar" collapseSearchBelow={560}
        leading={<Text class="text-foreground">≡</Text>}
        search={<Text class="text-foreground">Search</Text>}
        trailing={<Text class="text-foreground">Members</Text>}
        title={
          <PlaceTitle testID="room-header" minimal={headerMinimal()} tight={headerTight()}
            lead={<SpaceTile initial="P" seed="s1" />} parent="Product Design Studio" parentTooltip="A room of this Space"
            title="# quarterly-planning-and-roadmap-review-for-the-whole-organization" titleTestID="room-title" />
        } />
      <Text testID="state" class="text-foreground">{`tight: ${headerTight()} minimal: ${headerMinimal()}`}</Text>
    </View>
  );
}

mount(Fixture);
