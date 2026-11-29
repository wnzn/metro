// Prints the `nsh test App.tsx` steps of the Model routing and sharing
// capture on stdout (see capture-routing.sh). The token is read from
// TOKEN_FILE (mode 600) and JSON-quoted into a `type` step; every screenshot
// is taken after it has gone from the screen. NSH ends a steps run at 30 s,
// so each scenario is its own run.
//
//   URL=… SPACE=<space id> SHARED=<connection id> SHOTS=/shots TOKEN_FILE=… [THEME=dark|light]
//     node routing-steps.mjs routing|sharing|turn
import { readFileSync } from "node:fs";

const q = JSON.stringify;
const { URL, SPACE, SHARED, SHOTS = "/shots", TOKEN_FILE, THEME = "dark" } = process.env;
if (!URL || !SPACE || !SHARED || !TOKEN_FILE) throw new Error("URL, SPACE, SHARED and TOKEN_FILE are required");
const token = readFileSync(TOKEN_FILE, "utf8").trim();
const shot = (name) => `await app.screenshot(${q(`${SHOTS}/${name}`)})`;
/** A step whose failure is logged with what is on screen, and the run goes on (the shot after it shows the state). */
const T = (s) => `try { ${s} } catch (e) { console.log("STEP-FAIL " + String(e).slice(0, 600)) }`;

export const ASK = "Please analyze the causal chain for the incident review.";

const signIn = [
  `await app.setViewport(1440, 900)`,
  `await app.clear("id:server-url")`,
  `await app.type("id:server-url", ${q(URL)})`,
  `await app.type("id:access-token", ${q(token)})`,
  `await app.press("id:connect")`,
  `await app.waitFor("id:workspace", { timeout: 15000 })`,
  ...(THEME === "light"
    ? [`await app.press("id:nav-settings")`, `await app.press("id:nav-settings:appearance")`, `await app.press("id:appearance:light")`, `await app.press("id:settings-close")`]
    : []),
];

const scenarios = {
  // Model choices: the use cases, each with its answering chat model, then where text goes.
  routing: () => [
    ...signIn,
    `await app.press("id:nav-settings")`,
    `await app.press("id:nav-settings:routing")`,
    T(`await app.waitFor("id:case-label:1", { timeout: 15000 })`),
    T(`await app.scroll("id:case-label:1", 500)`),
    `await app.wait(500)`,
    shot("model-routing.png"),
    // "Where your text goes" is the page's last group: to the end.
    T(`await app.scroll("id:case-label:1", 6000)`),
    `await app.wait(400)`,
    shot("model-routing-dataflow.png"),
  ],
  // Sharing: a local model shared with one Space, and what that means.
  sharing: () => [
    ...signIn,
    `await app.press("id:nav-settings")`,
    `await app.press("id:nav-settings:providers")`,
    T(`await app.waitFor(${q(`id:connection-menu:${SHARED}`)}, { timeout: 15000 }); await app.press(${q(`id:connection-menu:${SHARED}`)}); await app.press(${q(`id:connection-sharing:${SHARED}`)})`),
    T(`await app.waitFor(${q(`id:sharing-warning:${SHARED}`)}, { timeout: 10000 }); await app.scroll(${q(`id:sharing-warning:${SHARED}`)}, 700)`),
    `await app.wait(500)`,
    shot("model-sharing.png"),
  ],
  // A real turn: an unaddressed message, judged by System One under Alice's
  // opt-in, routed to a use case answered by Bob's shared model.
  turn: () => [
    ...signIn,
    `await app.press(${q(`id:space:${SPACE}`)})`,
    `await app.waitFor("id:space-view", { timeout: 15000 })`,
    `await app.type("id:composer", ${q(ASK)})`,
    `await app.press("id:send")`,
    T(`await app.waitFor("text:/reply from shared-local/", { timeout: 20000 })`),
    T(`await app.press("label:/^Show details: /")`),
    `await app.wait(600)`,
    shot("route-attribution.png"),
  ],
};

const name = process.argv[2];
if (!scenarios[name]) throw new Error(`unknown scenario ${name}; one of ${Object.keys(scenarios).join(", ")}`);
process.stdout.write(scenarios[name]().join("\n") + "\n");
