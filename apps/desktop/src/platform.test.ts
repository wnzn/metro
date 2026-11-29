import { expect, test } from "nsh/test";
import { desktopOnly, isWebApp, setWebAppForTests, webNotSecure, webOrigin } from "./platform";

test("the web app's origin and its desktop-only features", () => {
  setWebAppForTests("https://metro.example.com");
  expect(isWebApp()).toBe(true);
  expect(webOrigin()).toBe("https://metro.example.com");
  expect(Object.values(desktopOnly).every((available) => !available())).toBe(true);
  setWebAppForTests(null);
  expect(isWebApp()).toBe(false);
  expect(webOrigin()).toBe(null);
  expect(Object.values(desktopOnly).every((available) => available())).toBe(true);
  setWebAppForTests(undefined);
});

test("only plain HTTP to a host that is neither loopback nor Tailscale is flagged", () => {
  expect(webNotSecure("https://metro.example.com")).toBe(false);
  expect(webNotSecure("http://127.0.0.1:8787")).toBe(false);
  expect(webNotSecure("http://localhost:8787")).toBe(false);
  expect(webNotSecure("http://[::1]:8787")).toBe(false);
  expect(webNotSecure("http://metro.tail1234.ts.net")).toBe(false);
  expect(webNotSecure("http://100.101.102.103:8787")).toBe(false);
  expect(webNotSecure("http://192.168.1.20:8787")).toBe(true);
  expect(webNotSecure("http://metro.example.com")).toBe(true);
  expect(webNotSecure(null)).toBe(false);
});
