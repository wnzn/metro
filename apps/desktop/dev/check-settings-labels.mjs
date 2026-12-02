// Lint for Settings: every literal page title, group title, row label, button,
// disclosure, option and tab label is Title Case (decision D4), and every
// Settings page and Space settings tab uses SettingsPageLayout with no layout
// overrides. Descriptions, help text, banners, badges and status chips stay
// sentence case and are not scanned.
//
//   cd apps/desktop && node --experimental-strip-types dev/check-settings-labels.mjs
import { readFileSync } from "node:fs";
import { isTitleCase, titleCase } from "../src/ui/titleCase.ts";

const FILES = [
  "src/ui/settings.tsx", "src/ui/IconPicker.tsx", "src/ui/iconChoices.ts", "src/ui/providers.tsx", "src/ui/modelPicker.tsx",
  "src/ui/runnerInstall.tsx", "src/features/TokenReveal.tsx",
  "src/features/AboutSettings.tsx", "src/features/AppearanceSettings.tsx", "src/features/BrowserSettings.tsx",
  "src/features/ModelChoicesSettings.tsx", "src/features/MonitoringSettings.tsx", "src/features/NotificationSettings.tsx",
  "src/features/ProvidersSettings.tsx", "src/features/RunnersSettings.tsx", "src/features/SettingsView.tsx", "src/features/chatRunner/ChatSettings.tsx",
  "src/features/WebSearchSettings.tsx", "src/features/ThemeSettings.tsx", "src/features/installedRunner/InstalledRunnerSection.tsx",
  "src/features/installedRunner/RunnerConfigSection.tsx", "src/features/localtools/LocalToolsCard.tsx",
  "src/features/meta/ChatNotice.tsx", "src/features/meta/MetaSettings.tsx", "src/features/profile/ProfileSettings.tsx",
  "src/features/shellPolicy/ShellPolicySettings.tsx", "src/features/space/SpaceManagementPages.tsx",
  "src/features/space/SpaceSettings.tsx", "src/features/space/TestRunner.tsx", "src/features/voice/VoiceSettings.tsx",
];
const PAGES = [
  "src/features/AboutSettings.tsx", "src/features/AppearanceSettings.tsx", "src/features/ModelChoicesSettings.tsx",
  "src/features/MonitoringSettings.tsx", "src/features/NotificationSettings.tsx", "src/features/ProvidersSettings.tsx",
  "src/features/RunnersSettings.tsx", "src/features/WebSearchSettings.tsx", "src/features/meta/MetaSettings.tsx", "src/features/chatRunner/ChatSettings.tsx",
  "src/features/profile/ProfileSettings.tsx", "src/features/space/SpaceManagementPages.tsx",
  "src/features/space/SpaceSettings.tsx", "src/features/voice/VoiceSettings.tsx",
];
// Component -> the props that are labels people read as titles, rows or buttons.
const PROPS = {
  Action: ["label"], SettingRow: ["label"], SettingsGroup: ["title"], PageHeader: ["title"],
  ConfirmInline: ["label", "triggerLabel"], Toggle: ["label"], Checkbox: ["label"], OfficialLink: ["label"],
  Modal: ["title"], Disclosure: ["title"],
};
// Function calls whose result is user data or already Title Case (names the person or server chose, labels built elsewhere).
const DATA_LABELS = new Set(["toolCount"]);
// Sentences and status lines keep sentence case.
// Wire values shown as written (reasoning_effort) are not prose either.
const sentenceLike = (text) => /[.:,?—_]/.test(text);

const bad = [];
let checked = 0;
for (const file of FILES) {
  const source = readFileSync(file, "utf8");
  for (const m of source.matchAll(/\b(label|title|triggerLabel)="([^"]+)"/g)) {
    const tags = [...source.slice(0, m.index).matchAll(/<([A-Z][A-Za-z]*)\b/g)];
    const component = tags[tags.length - 1]?.[1] ?? "";
    if (!PROPS[component]?.includes(m[1]) || sentenceLike(m[2])) continue;
    checked++;
    if (!isTitleCase(m[2])) bad.push(`${file}: ${component} ${m[1]}="${m[2]}" -> "${titleCase(m[2])}"`);
  }

  // The same props written as expressions: label={a ? "x" : "y"}, title={`...`} is skipped (dynamic).
  for (const m of source.matchAll(/\b(label|title|triggerLabel)=\{/g)) {
    let depth = 1, i = m.index + m[0].length;
    const start = i;
    while (i < source.length && depth > 0) { const c = source[i]; if (c === "{") depth++; else if (c === "}") depth--; i++; }
    const tags = [...source.slice(0, m.index).matchAll(/<([A-Z][A-Za-z]*)\b/g)];
    const component = tags[tags.length - 1]?.[1] ?? "";
    if (!PROPS[component]?.includes(m[1])) continue;
    // A label that is a bare function call must be wrapped in titleCase(...) or be listed as data.
    const bare = /^\s*([A-Za-z_$][\w$.]*)\(([^()]*)\)\s*$/.exec(source.slice(start, i - 1));
    if (bare && !DATA_LABELS.has(bare[1])) bad.push(`${file}: ${component} ${m[1]}={${bare[1]}(...)} is a function call; wrap it in titleCase(...) or list it in DATA_LABELS`);
    const expr = source.slice(start, i - 1);
    for (const lit of expr.matchAll(/"([^"\n]+)"/g)) {
      if (/[=!]==?\s*$/.test(expr.slice(0, lit.index))) continue; // a comparison, not a label
      if (sentenceLike(lit[1]) || /^[a-z]+$/.test(lit[1]) && lit[1].length < 3) continue;
      checked++;
      if (!isTitleCase(lit[1])) bad.push(`${file}: ${component} ${m[1]}={... "${lit[1]}" ...} -> "${titleCase(lit[1])}"`);
    }
  }
  // Picker choices written as choice(value, "Label") and fallbacks such as `?? "No icon"` in a picker.
  for (const m of source.matchAll(/\bchoice\([^,()]+,\s*"([^"]+)"\)/g)) {
    if (sentenceLike(m[1])) continue;
    checked++;
    if (!isTitleCase(m[1])) bad.push(`${file}: choice(..., "${m[1]}") -> "${titleCase(m[1])}"`);
  }
  if (file.endsWith("IconPicker.tsx")) {
    for (const m of source.matchAll(/\?\? \(?[^"\n]*?"([^"]+)"/g)) {
      const t = m[1];
      if (t && !sentenceLike(t) && !/^[a-z-]+$/.test(t) && !isTitleCase(t)) bad.push(`${file}: "${t}" -> "${titleCase(t)}"`);
    }
  }
  // Option, fact and tab lists: `{ ..., label: "..." }` (status chips carry a tone and are skipped).
  for (const line of source.split("\n")) {
    if (line.includes("tone:") || line.includes("variant:")) continue;
    for (const m of line.matchAll(/\blabel: "([^"]+)"/g)) {
      if (sentenceLike(m[1])) continue;
      checked++;
      if (!isTitleCase(m[1])) bad.push(`${file}: label: "${m[1]}" -> "${titleCase(m[1])}"`);
    }
  }
}

let layouts = 0;
for (const file of PAGES) {
  const source = readFileSync(file, "utf8");
  if (source.includes("<PageLayout")) bad.push(`${file}: uses PageLayout; Settings pages use SettingsPageLayout`);
  for (const m of source.matchAll(/<SettingsPageLayout\b([^>]*)>/g)) {
    layouts++;
    if (/\b(pad|padX|padY|gap|inset|width|wide)=/.test(m[1].split("footer=")[0])) bad.push(`${file}: SettingsPageLayout overrides layout (${m[1].trim()})`);
  }
}
// Settings pages (12) plus Space General, Members, Runner, Agents and Your Preferences.
if (layouts < 18) bad.push(`found ${layouts} SettingsPageLayout pages, expected at least 18`);
if (checked < 300) bad.push(`checked only ${checked} labels, expected at least 300`);

if (bad.length) {
  console.error(bad.join("\n"));
  process.exit(1);
}
console.log(`ok: ${checked} labels are Title Case; ${layouts} pages use SettingsPageLayout`);
