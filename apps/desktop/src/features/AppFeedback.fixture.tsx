import { mount } from "nsh";
import { ConnectScreen } from "./ConnectScreen";
import { Shell } from "./Shell";
import { actionError, openLocation, status } from "../store";
import { Action, Row, Surface } from "../ui";

function FixtureApp() {
  const signedIn = () => {
    const phase = status().phase;
    return phase === "online" || phase === "retrying";
  };
  return (
    <Surface variant="panel">
      <If when={signedIn()} else={<ConnectScreen />}>
        <Shell />
        <Row>
          <Action compact testID="trigger-gone-space" label="Trigger gone space"
            onPress={() => void openLocation({ spaceId: "gone-space", roomId: "lobby" })} />
          <Action compact testID="trigger-action-error" label="Trigger action error"
            onPress={() => actionError.set("Something went wrong")} />
        </Row>
      </If>
    </Surface>
  );
}

mount(FixtureApp);
