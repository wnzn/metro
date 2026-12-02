import { expect, test } from "nsh/test";
import theme from "../../theme/theme.json";
import { checkThemeShape, exampleTheme, exampleThemeJson, mergedTheme, parseTheme, themeKeys } from "./themes";

const doc = (cssVars: unknown, extra: Record<string, unknown> = {}) => ({ name: "T", version: 1, cssVars, ...extra });
const refused = (value: unknown) => {
  const result = checkThemeShape(value);
  if (result.ok) throw new Error("expected a refusal");
  return result.error;
};

test("the example theme holds every key theme.json defines, and parses back", () => {
  const example = exampleTheme();
  for (const group of ["theme", "light", "dark"] as const) {
    expect(Object.keys(example.cssVars[group]!)).toEqual(Object.keys(theme.cssVars[group]));
    expect(themeKeys(group)).toEqual(Object.keys(theme.cssVars[group]));
  }
  expect(example.version).toBe(1);
  const again = parseTheme(exampleThemeJson());
  expect(again.ok).toBe(true);
  expect(again.ok && again.value.cssVars).toEqual(example.cssVars);
});

test("a file may hold only the keys it changes", () => {
  const result = parseTheme(JSON.stringify(doc({ light: { primary: "orange" }, dark: { primary: "#ff8800" } })));
  expect(result.ok).toBe(true);
  const merged = mergedTheme(result.ok ? result.value.cssVars : {});
  expect(merged.cssVars.light.primary).toBe("orange");
  expect(merged.cssVars.light.background).toBe(theme.cssVars.light.background);
  expect(merged.cssVars.theme.radius).toBe(theme.cssVars.theme.radius);
});

test("unknown keys are refused with the key named", () => {
  expect(refused(doc({}, { colour: 1 }))).toContain('"colour"');
  expect(refused(doc({ midnight: {} }))).toContain('"cssVars.midnight"');
  expect(refused(doc({ light: { primry: "red" } }))).toContain('"cssVars.light.primry"');
  // A key belongs to the group theme.json defines it in.
  expect(refused(doc({ theme: { primary: "red" } }))).toContain('"cssVars.theme.primary"');
  expect(refused(doc({ light: { radius: "4px" } }))).toContain('"cssVars.light.radius"');
});

test("the file's own fields are checked", () => {
  expect(refused(null)).toContain("JSON object");
  expect(refused(doc({}, { name: "  " }))).toContain('"name"');
  expect(refused({ name: "T", cssVars: {} })).toContain('"version"');
  expect(refused(doc({}, { version: 2 }))).toContain('"version" must be 1, not 2');
  expect(refused({ name: "T", version: 1 })).toContain('"cssVars"');
  expect(refused(doc({ light: [] }))).toContain('"cssVars.light"');
  expect(refused(doc({ light: { primary: "" } }))).toContain('"cssVars.light.primary"');
  expect(refused(doc({ light: { primary: null } }))).toContain('"cssVars.light.primary"');
  expect(refused(doc({ light: { primary: { r: 1 } } }))).toContain('"cssVars.light.primary"');
});

test("text that isn't JSON says so", () => {
  const result = parseTheme("{ not json");
  expect(!result.ok && result.error).toContain("isn't valid JSON");
});

test("a value NSH can't read names the key and the appearance", () => {
  const dark = parseTheme(JSON.stringify(doc({ dark: { primary: "not-a-color" } })));
  expect(!dark.ok && dark.error).toContain('"cssVars.dark.primary"');
  expect(!dark.ok && dark.error).toContain("not-a-color");
  const light = parseTheme(JSON.stringify(doc({ light: { background: "#12" } })));
  expect(!light.ok && light.error).toContain('"cssVars.light.background"');
});

test("the shared theme group's lengths and colors are checked too", () => {
  const shared = (vars: Record<string, string | number>) => {
    const result = parseTheme(JSON.stringify(doc({ theme: vars })));
    return result.ok ? null : result.error;
  };
  expect(shared({ radius: "banana" })).toContain('"cssVars.theme.radius"');
  expect(shared({ "text-md": "big" })).toContain('"cssVars.theme.text-md"');
  expect(shared({ "brand-blue": "not-a-color" })).toContain('"cssVars.theme.brand-blue"');
  expect(shared({ scrim: "12" })).toContain('"cssVars.theme.scrim"');
  expect(shared({ radius: "8px", "text-md": 16, "space-1": "0.25rem", "brand-blue": "orange", scrim: "#000000cc", "font-sans": "Georgia, serif" })).toBe(null);
});
