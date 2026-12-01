import "../../../App";
import { effect, keymap, Storage } from "nsh";
import { taskInspectorNavigation } from "./taskNavigation";

// Exercise malformed and stale navigation requests that the live transcript
// cannot produce, without adding any fixture UI to Metro.
const id = (n: number) => `tk-${n.toString(16).padStart(16, "0")}`;
const show = (spaceId: string, roomId: string, n: number) => taskInspectorNavigation()?.show({ spaceId, roomId, taskId: id(n) });
let old: ReturnType<typeof taskInspectorNavigation> = null;
keymap.bind("alt+1", () => show("acme", "lobby", 1), { when: "always" });
keymap.bind("alt+2", () => show("acme", "other", 1), { when: "always" });
keymap.bind("alt+3", () => show("side", "lobby", 1), { when: "always" });
keymap.bind("alt+4", () => show("acme", "lobby", 9), { when: "always" });
keymap.bind("alt+8", () => { old = taskInspectorNavigation(); }, { when: "always" });
keymap.bind("alt+9", () => old?.show({ spaceId: "side", roomId: "lobby", taskId: id(1) }), { when: "always" });
effect(() => { void Storage.setItem("probe.taskNavigation", taskInspectorNavigation() ? "registered" : "none"); });
