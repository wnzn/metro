// Two phases. First the Settings modals and the App's Settings registrations
// are walked from their declarations (Settings layout rules apply there).
// Then every non-test source file is walked for the same label forms (the
// app-wide Title Case rule, `appPhase` below). Status text that reaches a
// label prop on purpose is wrapped in sentence() from src/ui/titleCase.ts.
// From apps/desktop: npm ci --prefix dev --ignore-scripts --no-bin-links
// then node --experimental-strip-types dev/check-settings-labels.mjs.
import ts from "typescript";
import { relative } from "node:path";
import { titleCase } from "../src/ui/titleCase.ts";

const app = "App.tsx";
const roots = {
  "src/features/SettingsView.tsx": "SettingsModal",
  "src/features/space/SpaceSettings.tsx": "SpaceSettingsModal",
};
const allSources = ts.sys.readDirectory("src", [".ts", ".tsx"]).filter((f) => !f.endsWith(".d.ts"));
const program = ts.createProgram([app, ...Object.keys(roots), ...allSources], {
  module: ts.ModuleKind.ESNext,
  moduleResolution: ts.ModuleResolutionKind.Bundler,
  jsx: ts.JsxEmit.Preserve,
  skipLibCheck: true,
  types: [],
});
const checker = program.getTypeChecker();
const seen = new Set();
const checked = new Set();
const bad = new Set();
let layouts = 0;

// In particular, a new wrapper that forwards a label or a menu's options
// doesn't need to be registered here to have its call sites checked.
const labelProps = ["label", "title", "triggerLabel", "confirmLabel", "cancelLabel", "busyLabel", "heading", "tooltip", "emptyTitle", "backLabel"];
const proseLabels = new Set(["Badge", "Chip", "ProgressLine", "CopyBlock", "ReorderButtons"]);
// App-wide phase (`--app`, below) also checks Badge labels.
let appPhase = false;
let currentTag = "";
// Status, empty-state and notice components carry sentence-case prose in their
// title; everything else with a label or title is a control or heading.
const proseTitles = new Set(["InspectorNote", "Banner", "PlaceTitle"]);
// A status fact or message rendered through a label prop opts out by
// wrapping the text in `sentence("...")` (src/ui/titleCase.ts).
const specialLists = { Each: "of", FactList: "facts" };
// These shared components have sentence-case defaults for non-Settings pages.
const settingsOverrides = { ConnectionBanner: ["retryLabel"] };
// Literal wire spellings in the model thinking-format picker, not labels we author.
const wireNames = new Set(["reasoning_effort", "reasoning.effort"]);
const textControls = new Set(["Action", "Button", "Link", "Tab", "Disclosure", "ModalNavSection"]);
const declarations = (ref) => {
  const sym = checker.getSymbolAtLocation(ref);
  return (sym?.flags & ts.SymbolFlags.Alias ? checker.getAliasedSymbol(sym) : sym)?.declarations ?? [];
};
const sourcePath = (node) => relative(process.cwd(), node.getSourceFile().fileName).replaceAll("\\", "/");
const local = (node) => {
  const path = sourcePath(node);
  return path === app || path.startsWith("src/") && !path.endsWith(".d.ts");
};
const unwrap = (node) => {
  while (node && (ts.isParenthesizedExpression(node) || ts.isAsExpression(node)
      || ts.isNonNullExpression(node) || ts.isSatisfiesExpression(node))) node = node.expression;
  return node;
};
const nameOf = (node) => node && (ts.isIdentifier(node) || ts.isStringLiteralLike(node)) ? node.text : "";
const location = (node) => {
  const file = node.getSourceFile();
  return `${sourcePath(node)}:${file.getLineAndCharacterOfPosition(node.getStart()).line + 1}`;
};

function check(node, text) {
  if (!text.trim() || wireNames.has(text) || checked.has(node)) return;
  checked.add(node);
  const replacement = titleCase(text);
  if (replacement !== text) bad.add(`${location(node)}: [${currentTag}] ${JSON.stringify(text)} -> ${JSON.stringify(replacement)}`);
}

// Static alternatives feeding a label. Dynamic names, descriptions and wire
// data aren't transformed. For templates check the literal words around data,
// treating each substitution as an opaque word, not as the label itself.
function value(node, mode = "label", visited = new Set()) {
  node = unwrap(node);
  if (!node || visited.has(node) || !local(node)) return;
  visited.add(node);
  const next = (n, m = mode) => value(n, m, visited);
  if (ts.isStringLiteralLike(node) || ts.isJsxText(node)) {
    if (mode === "label") check(node, node.text.trim().replace(/\s+/g, " "));
  } else if (ts.isTemplateExpression(node) && mode === "label") {
    const chunks = [node.head.text, ...node.templateSpans.map((span) => span.literal.text)];
    const text = chunks.join("${…}").trim();
    check(node, text);
  } else if (ts.isJsxExpression(node)) {
    next(node.expression);
  } else if (ts.isJsxElement(node) && ["Text", "Label"].includes(node.openingElement.tagName.getText())) {
    // A tooltip drawn by hand: tooltip={<Text>literal</Text>}.
    for (const child of node.children) next(child);
  } else if (ts.isConditionalExpression(node)) {
    next(node.whenTrue);
    next(node.whenFalse);
  } else if (ts.isBinaryExpression(node)) {
    if ([ts.SyntaxKind.QuestionQuestionToken, ts.SyntaxKind.BarBarToken].includes(node.operatorToken.kind)) next(node.left);
    if ([ts.SyntaxKind.QuestionQuestionToken, ts.SyntaxKind.BarBarToken, ts.SyntaxKind.AmpersandAmpersandToken].includes(node.operatorToken.kind)) next(node.right);
  } else if (ts.isArrayLiteralExpression(node)) {
    for (const element of node.elements) next(element);
  } else if (ts.isSpreadElement(node) || ts.isReturnStatement(node) || ts.isVariableDeclaration(node)) {
    next(node.expression ?? node.initializer);
  } else if (ts.isObjectLiteralExpression(node)) {
    for (const member of node.properties) {
      if (ts.isSpreadAssignment(member)) next(member.expression);
      else if (mode === "dict") next(member.initializer, "label");
      else if (mode === "list" && (["title", "label"].includes(nameOf(member.name))
          || nameOf(member.name) === "model" && node.properties.some((p) => nameOf(p.name) === "value"))) {
        next(member.initializer ?? member.name, "label");
      }
      else if (mode === "list" && ["items", "options", "pages"].includes(nameOf(member.name))) next(member.initializer ?? member.name);
    }
  } else if (ts.isIdentifier(node) || ts.isPropertyAccessExpression(node)) {
    for (const d of declarations(ts.isPropertyAccessExpression(node) ? node.name : node)) {
      if (ts.isPropertyAssignment(d)) next(d.initializer);
      else if (ts.isVariableDeclaration(d)) next(d);
    }
  } else if (ts.isElementAccessExpression(node) && mode === "label") {
    next(node.expression, "dict");
  } else if (ts.isCallExpression(node)) {
    if (["titleCase", "sentence"].includes(nameOf(node.expression))) return;
    if (mode === "list" && nameOf(node.expression) === "choice") next(node.arguments[1], "label");
    else if (mode === "list" && ts.isPropertyAccessExpression(node.expression)
        && ["map", "flatMap", "filter", "concat"].includes(node.expression.name.text)) {
      const mapper = node.arguments[0];
      const mapped = mapper && ts.isArrowFunction(mapper) ? unwrap(mapper.body) : undefined;
      // A map can explicitly replace the input's copy, e.g. onboarding is
      // shared with Chat but formats its method titles for Settings.
      if (node.expression.name.text !== "map" || !mapped || !ts.isObjectLiteralExpression(mapped)
          || !mapped.properties.some((p) => ["title", "label"].includes(nameOf(p.name)))) {
        next(node.expression.expression);
      }
      for (const arg of node.arguments) next(arg);
    } else if (ts.isIdentifier(node.expression)) {
      for (const d of declarations(node.expression)) next(ts.isVariableDeclaration(d) ? d.initializer : d);
    }
  } else if (ts.isArrowFunction(node) || ts.isFunctionDeclaration(node) || ts.isFunctionExpression(node)) {
    if (node.body && ts.isBlock(node.body)) {
      const visit = (child) => {
        if (ts.isReturnStatement(child)) next(child);
        else if (mode === "list" && ts.isCallExpression(child) && ts.isPropertyAccessExpression(child.expression)
            && child.expression.name.text === "push") {
          for (const arg of child.arguments) next(arg);
        }
        else if (!ts.isFunctionLike(child)) ts.forEachChild(child, visit);
      };
      visit(node.body);
    } else next(node.body);
  }
}

function textLabel(node) {
  if (ts.isJsxElement(node) && ["Text", "Label"].includes(node.openingElement.tagName.getText())) {
    for (const child of node.children) textLabel(child);
  } else value(node);
}

// Every Text or Label literal inside a control's JSX, however deep (inside
// If, Each or a fragment): the visible words of a hand-made button in src/ui.
function deepText(node) {
  if (ts.isJsxElement(node) && ["Text", "Label"].includes(node.openingElement.tagName.getText())) {
    for (const child of node.children) if (ts.isJsxText(child)) value(child);
  } else if (ts.isJsxElement(node) || ts.isJsxFragment(node)) {
    for (const child of node.children) deepText(child);
  } else if (ts.isJsxExpression(node) && node.expression) {
    const visit = (n) => { if (ts.isJsxElement(n) || ts.isJsxFragment(n)) deepText(n); else if (!ts.isFunctionLike(n) || ts.isArrowFunction(n)) ts.forEachChild(n, visit); };
    visit(node.expression);
  }
}

function walk(node) {
  if (!node || seen.has(node) || !local(node)) return;
  seen.add(node);
  if (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) {
    const targets = declarations(node.tagName);
    const tag = nameOf(targets[0]?.name) || node.tagName.getText();
    const attributes = new Map(node.attributes.properties.filter(ts.isJsxAttribute).map((a) => [a.name.getText(), a.initializer]));
    currentTag = tag;
    for (const key of labelProps) {
      currentTag = tag + "." + key;
      // A tooltip names its button; on other components it is hover help.
      if (key === "tooltip" && !/Button$|^InspectorStrip$/.test(tag)) continue;
      if (appPhase && key === "title" && proseTitles.has(tag)) continue;
      if (key !== "label" || !proseLabels.has(tag) || appPhase && tag === "Badge") value(attributes.get(key));
    }
    // Hand-made tooltips and buttons in src/ui: TooltipText's text, and the
    // literal words nested inside a Button's children (an If's Text, say).
    if (appPhase && tag === "TooltipText") { currentTag = "TooltipText.text"; value(attributes.get("text")); }
    if (appPhase && tag === "Button" && ts.isJsxOpeningElement(node) && sourcePath(node).startsWith("src/ui/")) {
      currentTag = "Button(children)";
      for (const child of node.parent.children) deepText(child);
    }
    // A picker's placeholder is the text on its closed button, so it is a label.
    if (appPhase && tag === "Picker") { currentTag = "Picker.placeholder"; value(attributes.get("placeholder")); }
    for (const key of ["items", "options", specialLists[tag]]) { currentTag = tag + "." + key; value(attributes.get(key), "list"); }
    currentTag = tag + ".override";
    for (const override of appPhase ? [] : settingsOverrides[tag] ?? []) {
      if (!attributes.has(override)) bad.add(`${location(node)}: ${tag} requires a Settings ${override}`);
      else value(attributes.get(override));
    }
    if (tag === "SettingsPageLayout") {
      ++layouts;
      for (const key of ["pad", "padX", "padY", "gap", "inset", "width", "wide"]) {
        if (attributes.has(key)) bad.add(`${location(node)}: SettingsPageLayout overrides ${key}`);
      }
    } else if (!appPhase && tag === "PageLayout" && sourcePath(node) !== "src/ui/settings.tsx") {
      bad.add(`${location(node)}: Settings pages use SettingsPageLayout, not PageLayout`);
    }
    const variant = attributes.get("variant");
    if (ts.isJsxOpeningElement(node) && (textControls.has(tag) || tag === "Label" &&
        (attributes.has("heading") || variant && ts.isStringLiteralLike(variant)
          && ["heading", "title", "strong"].includes(variant.text) && !attributes.has("color")))) {
      currentTag = tag + "(children)";
      for (const child of node.parent.children) textLabel(child);
    }
    // Include names passed by reference as JSX components, including imports
    // and exports from UI barrels. Do not enter event handlers or hooks via
    // symbol resolution: they don't render labels in this surface.
    for (const d of targets) walk(d);
  } else if (ts.isCallExpression(node) && ts.isIdentifier(node.expression)) {
    for (const d of declarations(node.expression)) {
      const body = ts.isVariableDeclaration(d) ? d.initializer : d.body;
      if (body && local(body) && /<[A-Z]/.test(body.getText())) walk(body);
    }
    if (nameOf(node.expression) === "choice") value(node.arguments[1]);
    // Local menu builders such as sidebarMenu's add(action, "Label").
    if (appPhase && nameOf(node.expression) === "add" && node.arguments.length >= 2) value(node.arguments[1]);
  } else if (ts.isPropertyAssignment(node) && ["label", "title"].includes(nameOf(node.name))) {
    // Statically declared menu and tab entries (including lists captured by
    // render callbacks). Status objects have their own sentence-case copy.
    const names = new Set(node.parent.properties.map((p) => nameOf(p.name)));
    // App-wide, any string stored under a `label` or `title` key is a label
    // (tables of tool names, kinds, options), unless it is wrapped in sentence().
    if (appPhase) value(node.initializer);
    // App-wide, a status pill's label (`{ tone, label }`) is a badge label too.
    if ((appPhase && node.parent.properties.length <= 6 && names.has("tone") && nameOf(node.name) === "label"
        || !names.has("tone") && !names.has("variant")) && (names.has("value") || names.has("tone") || names.has("section")
        || names.has("onPress") || names.has("onSelect") || names.has("run"))) value(node.initializer);
  } else if (ts.isIdentifier(node) && (node.parent.tagName === node || ts.isJsxExpression(node.parent))) {
    for (const d of declarations(node)) {
      if (ts.isVariableDeclaration(d) && d.initializer) walk(d.initializer);
    }
  }
  ts.forEachChild(node, walk);
}

for (const [file, root] of Object.entries(roots)) {
  const decl = program.getSourceFile(file)?.statements.find((statement) => nameOf(statement.name) === root);
  if (!decl) bad.add(`${file}: could not find ${root}`);
  else walk(decl);
}
// Extensions can be registered in App or in another imported bootstrap
// module. Follow the registration's page, not the rest of that module.
function registeredPage(node, registrationNames) {
  if (ts.isCallExpression(node) && registrationNames.has(nameOf(node.expression))) {
    const options = unwrap(node.arguments[1]);
    if (options && ts.isIdentifier(options)) {
      for (const d of declarations(options)) if (ts.isVariableDeclaration(d)) walk(d.initializer);
    } else walk(options);
  }
  ts.forEachChild(node, (child) => registeredPage(child, registrationNames));
}
for (const source of program.getSourceFiles()) {
  if (!local(source)) continue;
  const names = new Set();
  for (const stmt of source.statements) {
    const bindings = ts.isImportDeclaration(stmt) && stmt.importClause?.namedBindings;
    if (!bindings || !ts.isNamedImports(bindings)) continue;
    for (const binding of bindings.elements) {
      if (nameOf(binding.propertyName ?? binding.name) === "registerSettingsPage") names.add(binding.name.text);
    }
  }
  if (names.size) registeredPage(source, names);
}
// App-wide phase: every UI label in every non-test source file.
let appFiles = 0;
const before = checked.size;
const settingsLayouts = layouts;
appPhase = true;
seen.clear();
for (const source of program.getSourceFiles()) {
  const path = sourcePath(source);
  if (!local(source) || /\.(test|fixture)\.tsx?$/.test(path) || /(^|\/)test\//.test(path) || path.startsWith("src/ui/theme") && path.includes("fixture")) continue;
  ++appFiles;
  walk(source);
}
if (settingsLayouts < 18) bad.add(`found ${settingsLayouts} SettingsPageLayout pages, expected at least 18`);
if (checked.size < 300) bad.add(`checked only ${checked.size} labels, expected at least 300`);
if (bad.size) {
  console.error([...bad].sort().join("\n"));
  process.exit(1);
}
console.log(`ok: ${checked.size} labels are Title Case (${checked.size - before} beyond Settings, across ${appFiles} app files); ${settingsLayouts} pages use SettingsPageLayout`);
