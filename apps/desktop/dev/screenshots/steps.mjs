// Prints the `nsh test App.tsx` steps of one capture scenario on stdout (see
// capture.sh). Inputs come from the environment; a token is read from
// TOKEN_FILE (mode 600) and JSON-quoted into a `type` step, so it never
// appears in argv, logs or a screenshot (screenshots are taken before it is
// typed or after it is gone).
//
//   URL=… SPACE=<space id> SITE=<space id> SHOTS=/shots TOKEN_FILE=… THEME=dark|light [REVIEW=1]
//     node steps.mjs <scenario>      # or --list: the scenarios, in run order
//
// Each shot names its file in docs/screenshots and the theme it's taken in;
// in the other theme it's skipped (and a scenario with nothing to take
// prints nothing). REVIEW=1 takes every shot in every theme, as
// <file>-<theme>.png. NSH ends a steps run at 30 s, so scenarios stay short.
// Steps wrapped in T() log STEP-FAIL with what's on screen and go on;
// capture.sh fails the run when one does.
import { readFileSync } from "node:fs";

const q = JSON.stringify;
const { URL, SPACE, SITE, CAPTURE_SPACE, CAPTURE_IMAGE, SHOTS = "/shots", TOKEN_FILE, THEME = "dark", REVIEW } = process.env;
if (THEME !== "dark" && THEME !== "light") throw new Error("THEME must be dark or light");
const token = () => {
  if (!TOKEN_FILE) throw new Error("TOKEN_FILE is required");
  return readFileSync(TOKEN_FILE, "utf8").trim();
};

let taken = 0;
/** A screenshot for docs/screenshots/<file>.png, taken in `theme` only (or in both, renamed, with REVIEW). */
const shot = (file, theme) => {
  if (REVIEW) { taken++; return `await app.screenshot(${q(`${SHOTS}/${file}-${THEME}.png`)})`; }
  if (theme !== THEME) return "";
  taken++;
  return `await app.screenshot(${q(`${SHOTS}/${file}.png`)})`;
};
const T = (s) => `try { ${s} } catch (e) { console.log("STEP-FAIL " + String(e).slice(0, 400)) }`;
const vp = (w, h) => [`await app.setViewport(${w}, ${h})`, `await app.wait(600)`];

const open = [`await app.setViewport(1440, 900)`, `await app.clear("id:server-url")`, `await app.type("id:server-url", ${q(URL)})`];
const theme = () =>
  THEME === "light"
    ? [
        `await app.press("id:nav-settings")`,
        `await app.press("id:nav-settings:appearance")`,
        `await app.waitFor("id:appearance-settings", { timeout: 10000 })`,
        `await app.press("id:appearance:light")`,
        `await app.press("id:settings-close")`,
        `await app.waitFor("id:workspace", { timeout: 10000 })`,
        `await app.wait(200)`,
      ]
    : [];
const connect = () => [
  `await app.type("id:access-token", ${q(token())})`,
  `await app.press("id:connect")`,
  `await app.waitFor("id:workspace", { timeout: 15000 })`,
  ...theme(),
];
const enterSpace = () => [
  `await app.waitFor(${q(`id:space:${SPACE}`)}, { timeout: 15000 })`,
  `await app.press(${q(`id:space:${SPACE}`)})`,
  `await app.waitFor("id:space-view", { timeout: 15000 })`,
  `await app.waitFor("text:/The workspace has/", { timeout: 15000 })`,
  `await app.wait(800)`,
];
/** Opens an inspector tab, through the ⋯ menu when the panel has no room for it. */
const tab = (t) => `if (!app.shows("id:inspector-tab:${t}")) { await app.press("id:inspector-tabs-more"); await app.press("id:inspector-tabs-more:${t}"); } else { await app.press("id:inspector-tab:${t}"); } await app.wait(1400);`;
const openInspector = `if (!app.shows("id:inspector")) await app.press("id:inspector-toggle"); await app.waitFor("id:inspector"); await app.wait(900);`;
const settings = (section, ready) => [
  `if (!app.shows("id:nav-settings:${section}")) await app.press("id:nav-settings")`,
  `await app.press("id:nav-settings:${section}")`,
  `await app.waitFor(${q(ready)}, { timeout: 10000 })`,
  `await app.wait(700)`,
];
const reviewNarrow = (file) => REVIEW ? [...vp(720, 820), shot(`${file}-720`, THEME), ...vp(1440, 900)] : [];

const scenarios = {
  // The connect screen (before any token), then a refused token.
  connect: () => [
    ...open,
    `await app.wait(400)`,
    shot("connection", "dark"),
    `await app.type("id:access-token", "not-a-valid-token")`,
    `await app.press("id:connect")`,
    T(`await app.waitFor("id:connect-error", { timeout: 10000 })`),
    `await app.wait(300)`,
    shot("connection-error", "dark"),
  ],
  // The room with the minimized strip, the inspector on Context and its ⋯ menu.
  room: () => [...open, ...connect(), ...enterSpace(),
    shot("room-runner", "dark"), shot("inspector-strip", "light"),
    T(`${openInspector} ${tab("context")}`), shot("inspector-context", "dark"),
    T(`await app.press("id:inspector-tabs-more"); await app.wait(500)`), shot("inspector-more-tabs", "dark"),
    `await app.keyboard.press("Escape")`, `await app.wait(300)`,
    T(`await app.press("id:inspector-minimize"); await app.wait(400)`)],
  tabs: () => [...open, ...connect(), ...enterSpace(), T(openInspector),
    T(tab("tools")), shot("inspector-tools", "dark"),
    T(`${tab("files")} await app.wait(1200);`), shot("inspector-files", "dark"),
    T(tab("usage")), shot("inspector-usage", "light"),
    T(tab("runs")), shot("inspector-runs", "light"),
    T(tab("context"))],
  // A reply thread with a draft in its own message box.
  thread: () => [...open, ...connect(), ...enterSpace(),
    T(`await app.press("label:/^Reply to Bob/ >> nth=0"); await app.waitFor("id:thread-aside", { timeout: 10000 }); await app.wait(800)`),
    T(`await app.type("id:thread-aside >> id:composer", "I'll check the README before Friday.")`),
    `await app.wait(400)`,
    shot("thread", "dark")],
  // One agent turn: live while the model holds its answer, then finished and expanded.
  activity: () => [...open, ...connect(), ...enterSpace(),
    `await app.type("id:composer", "@")`,
    T(`await app.waitFor("id:pick:agent", { timeout: 5000 }); await app.press("id:pick:agent")`),
    `await app.type("id:composer", "what is in the workspace? Please list it again.")`,
    `await app.press("id:send")`,
    T(`await app.waitFor("text:Metro is thinking…", { timeout: 10000 }); await app.wait(1500)`),
    shot("agent-thinking", "dark"),
    T(`await app.waitUntil(() => !app.shows("text:Metro is thinking…"), { timeout: 15000 })`),
    T(`await app.press("label:/^Show details: Metro/ >> nth=1"); await app.wait(800)`),
    shot("agent-activity-expanded", "dark")],
  // The Chat: one exchange, and the inspector on Runs.
  chat: () => [...open, ...connect(),
    `await app.press("id:nav-chat")`, `await app.waitFor("id:chat-view", { timeout: 10000 })`,
    `await app.type("id:composer", "Summarise what changed in Acme this week")`, `await app.press("id:send")`,
    T(`await app.waitFor("text:/Scripted test model/", { timeout: 15000 })`),
    T(`${openInspector} ${tab("runs")}`),
    shot("chat-runs", "dark")],
  // Space settings: Members, and the Space's own (dedicated) runner.
  space: () => [...open, ...connect(), ...enterSpace(),
    `await app.press("id:space-settings-open")`, `await app.waitFor("id:space-settings-dialog", { timeout: 10000 })`,
    T(`await app.press("id:space-settings-tab:members"); await app.wait(700)`), shot("space-members", "dark"),
    T(`await app.press("id:space-settings-tab:runner"); await app.wait(900)`), shot("settings-space-runner", "dark")],
  // The room icon dialog with its pick list open.
  icon: () => [...open, ...connect(), ...enterSpace(),
    T(`await app.press("id:room-header-actions"); await app.press("text:Change icon…"); await app.waitFor("id:sidebar-icon-dialog"); await app.press("id:sidebar-icon-picker"); await app.wait(700)`),
    shot("icon-picker", "light")],
  // Settings: runners, model connections, profile, appearance. No secret is on screen.
  settings: () => [...open, ...connect(),
    ...settings("runners", "id:runners-settings"), shot("settings-runners", "dark"),
    ...settings("providers", "id:providers-settings"), shot("settings-providers", "dark"),
    ...settings("profile", "id:profile-settings"), shot("settings-profile", "dark"),
    ...settings("appearance", "id:appearance-settings"), shot("settings-appearance", "light")],
  "tagged-items": () => [...open, ...connect(),
    `await app.press(${q(`id:space:${CAPTURE_SPACE}`)})`,
    `await app.waitFor(${q(`id:${CAPTURE_IMAGE}`)}, { timeout: 10000 })`,
    `await app.wait(650)`,
    shot("tagged-image", "dark"), ...reviewNarrow("tagged-image"),
    `await app.press("id:tag")`, `await app.waitFor("id:tag-options")`,
    `await app.wait(400)`,
    shot("tag-picker", "dark"), ...reviewNarrow("tag-picker")],
  notifications: () => [...open, ...connect(),
    ...settings("notifications", "id:notification-settings"),
    shot("settings-notifications", "dark"), ...reviewNarrow("settings-notifications")],
  "voice-settings": () => [...open, ...connect(),
    ...settings("speech-to-text", "id:speech-to-text-settings"),
    `await app.waitFor("text:/Dictation fixture/")`,
    ...(REVIEW ? [shot("settings-speech-to-text", THEME), ...reviewNarrow("settings-speech-to-text")] : []),
    ...settings("text-to-speech", "id:text-to-speech-settings"),
    `await app.waitFor("text:/Read aloud fixture/")`,
    shot("settings-text-to-speech", "light"), ...reviewNarrow("settings-text-to-speech")],
  // A new on-device connection: its token shown once, masked (never revealed here).
  // It stays on the server, so this runs last.
  onboarding: () => [...open, ...connect(), ...settings("providers", "id:providers-settings"),
    `await app.press("id:provider-picker")`,
    T(`await app.press("id:provider-picker:custom"); await app.waitFor("id:provider-ways:custom", { timeout: 5000 }); await app.press("id:provider:device-openai-compatible"); await app.waitFor("id:device-form", { timeout: 5000 })`),
    T(`await app.clear("id:provider-name"); await app.type("id:provider-name", "Home GPU"); await app.press("id:provider-create-device"); await app.waitFor("id:token-reveal", { timeout: 10000 })`),
    `await app.wait(700)`,
    shot("settings-device-onboarding", "dark")],
};

if (process.argv[2] === "--list") {
  console.log(Object.keys(scenarios).join(" "));
} else {
  const name = process.argv[2];
  if (!scenarios[name]) throw new Error(`unknown scenario ${name}; one of ${Object.keys(scenarios).join(", ")}`);
  if (!URL) throw new Error("URL is required");
  const steps = scenarios[name]().filter(Boolean);
  if (taken) console.log(steps.join("\n"));
}
