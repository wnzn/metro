import { expect, test } from "nsh/test";
import { readRunnerPlatform, readTaskCount } from "../api/runnerPlatform";
import { parseInstalledRunner } from "./installedRunner/installedRunner";
import { runnerPlatformLabel } from "./runnerPlatformLabel";

test("runner OS display includes a container note and leaves unknown fields out", () => {
  const linux = readRunnerPlatform({
    os: "linux", os_version: "Ubuntu 24.04.1 LTS", arch: "x86_64", shell: "/bin/sh", sandbox: "docker",
  });
  expect(runnerPlatformLabel(linux)).toBe("Linux · Ubuntu 24.04.1 LTS · x86_64 · /bin/sh · runs in a container");
  expect(runnerPlatformLabel(readRunnerPlatform({
    os: "future", os_version: "garbage\nvalue", arch: "not an arch", shell: "future", sandbox: "future", other: "ignored",
  }))).toBe("Unknown OS");
  expect(runnerPlatformLabel(readRunnerPlatform(null))).toBe("OS not reported (the runner is older than Metro 0.7.4).");
});

test("local runner status accepts real L3 metadata and legacy or malformed reports", () => {
  const old = { available: true, state: "online", runner: { id: "rn-1", name: "Laptop" } };
  const status = parseInstalledRunner({ ...old, platform: { os: "windows", shell: "cmd.exe" }, running_tasks: 2, stopping_tasks: 0 });
  expect(runnerPlatformLabel(status?.platform)).toBe("Windows · cmd.exe");
  expect(status?.runningTasks).toBe(2);
  expect(status?.stoppingTasks).toBe(0);
  expect(parseInstalledRunner(old)?.runningTasks).toBe(undefined);
  expect(parseInstalledRunner({ ...old, platform: [], running_tasks: -1, stopping_tasks: "1" })?.stoppingTasks).toBe(undefined);
  expect(readTaskCount(Number.MAX_SAFE_INTEGER + 1)).toBe(null);
});
