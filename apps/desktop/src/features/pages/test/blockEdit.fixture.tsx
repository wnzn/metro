import { mount, signal } from "nsh";
import type { PageSpec } from "../../../api/pages";
import { Action, Column, Label, Surface } from "../../../ui";
import { PageRenderer } from "../PageRenderer";
import { lit } from "./sample";

const spec: PageSpec = { format: 1, title: "Block edit fixture", refresh: "off", blocks: [
  { type: "Heading", key: "brief", content: [lit("Release brief")] },
  { type: "Heading", key: "owners", content: [lit("Owners")] },
] };

function App() {
  const target = signal("");
  const selecting = signal(true);
  return <Surface variant="app">
    <Column grow pad={4} gap={4}>
      <Action testID="select" label="Toggle selection" onPress={() => selecting.set(!selecting())} />
      <PageRenderer spec={spec} data={null} editTarget={target()} onEdit={selecting() ? key => target.set(key) : undefined} />
      <Action testID="after" label="Continue" onPress={() => target.set("continued")} />
      <Label>{target()}</Label>
    </Column>
  </Surface>;
}

mount(App);
