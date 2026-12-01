import type { RunnerPlatform } from "../api/runnerPlatform";

const OS_LABEL: Record<RunnerPlatform["os"], string> = {
  linux: "Linux", macos: "macOS", windows: "Windows", other: "Unknown OS",
};

export function runnerPlatformLabel(p: RunnerPlatform | null | undefined): string {
  return p
    ? [OS_LABEL[p.os], p.osVersion, p.arch, p.shell, p.sandbox === "docker" ? "runs in a container" : null].filter(Boolean).join(" · ")
    : "OS not reported (the runner is older than Metro 0.7.4).";
}
