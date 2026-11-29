import { expect, test } from "nsh/test";
import { setWebAppForTests } from "./platform";
import { clearWebToken, keepWebToken, readWebToken, useMemoryWebStorageForTests } from "./webSession";

test("keeps the token in this tab by default, in this browser only when asked, never both", () => {
  setWebAppForTests("https://metro.example.com");
  const { session, local } = useMemoryWebStorageForTests();
  expect(readWebToken()).toBe(null);
  keepWebToken("tok-a", false);
  expect([...session.values()]).toEqual(["tok-a"]);
  expect(local.size).toBe(0);
  expect(readWebToken()).toEqual({ token: "tok-a", remember: false });
  keepWebToken("tok-b", true);
  expect(session.size).toBe(0);
  expect([...local.values()]).toEqual(["tok-b"]);
  expect(readWebToken()).toEqual({ token: "tok-b", remember: true });
  clearWebToken();
  expect(session.size + local.size).toBe(0);
  expect(readWebToken()).toBe(null);
});

test("ignores a stored value with whitespace and does nothing on the desktop app", () => {
  setWebAppForTests("https://metro.example.com");
  const { session } = useMemoryWebStorageForTests();
  session.set("metro.web.token", "two words");
  expect(readWebToken()).toBe(null);
  setWebAppForTests(null);
  const { local } = useMemoryWebStorageForTests();
  keepWebToken("tok", true);
  expect(local.size).toBe(0);
  expect(readWebToken()).toBe(null);
  setWebAppForTests(undefined);
});
