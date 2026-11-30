import { colorScheme, mount, setColorScheme, signal, windowSize } from "nsh";
import { Action, Column, Label, Row, Surface } from "../../src/ui";
import { BrowserFrame, FloatingLayer, LayerSlot } from "../../src/ui/inspector";
import type { LayerRect } from "../../src/ui/inspector";

function Fixture() {
  const scheme = signal<"light" | "dark" | null>(null);
  const rect = signal<LayerRect | null>(null);
  const active = signal("first");
  const shown = signal(true);
  const samples = signal<Record<string, string>>({});
  const toggle = (change: () => void) => { samples.set({}); change(); };
  return (
    <Surface variant="panel">
      <Column grow padX={4} padY={4} gap={2}>
        <Row gap={2}>
          <Action testID="use-light" label="Light" onPress={() => { setColorScheme("light"); scheme.set("light"); }} />
          <Action testID="use-dark" label="Dark" onPress={() => { setColorScheme("dark"); scheme.set("dark"); }} />
          <Action testID="switch-tab" label="Switch tab" onPress={() => toggle(() => active.set(active() === "first" ? "second" : "first"))} />
          <Action testID="toggle-layer" label="Toggle browser" onPress={() => toggle(() => shown.set(!shown()))} />
          <Action testID="clear-samples" label="Clear samples" onPress={() => samples.set({})} />
        </Row>
        <Label>{`Theme ${colorScheme()}`}</Label>
        <Label>{`Window ${windowSize().width}`}</Label>
        <Label>{`Slot ${Math.round(rect()?.width ?? 0)}×${Math.round(rect()?.height ?? 0)}`}</Label>
        <Label>{`First ${samples().first ?? "waiting"}`}</Label>
        <Label>{`Second ${samples().second ?? "waiting"}`}</Label>
        <LayerSlot onRect={rect.set} />
      </Column>
      <If when={scheme()}>
        {theme => (
          <FloatingLayer rect={shown() ? rect() : null}>
            <Each of={["first", "second"]} key={id => id}>
              {id => <BrowserFrame
                src={`http://127.0.0.1:38576/${theme()}/${id()}`}
                hidden={!shown() || active() !== id()}
                onMessage={data => samples.set({ ...samples(), [id()]: data })}
              />}
            </Each>
          </FloatingLayer>
        )}
      </If>
    </Surface>
  );
}

mount(Fixture);
