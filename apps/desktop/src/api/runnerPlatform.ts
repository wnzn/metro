/** Display-only host report; recognized fields match the server sanitizer. */
export type RunnerPlatform = {
  os: "linux" | "macos" | "windows" | "other";
  osVersion: string | null;
  arch: string | null;
  shell: "/bin/sh" | "cmd.exe" | null;
  sandbox: "none" | "docker" | null;
};

export function readRunnerPlatform(value: unknown): RunnerPlatform | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const v = value as Record<string, unknown>;
  const osVersion = typeof v.os_version === "string" ? v.os_version.trim() : "";
  return {
    os: v.os === "linux" || v.os === "macos" || v.os === "windows" ? v.os : "other",
    osVersion: /^[A-Za-z0-9 ._()/+-]{1,64}$/.test(osVersion) ? osVersion : null,
    arch: typeof v.arch === "string" && /^[a-z0-9_]{1,16}$/.test(v.arch) ? v.arch : null,
    shell: v.shell === "/bin/sh" || v.shell === "cmd.exe" ? v.shell : null,
    sandbox: v.sandbox === "none" || v.sandbox === "docker" ? v.sandbox : null,
  };
}

export function readTaskCount(v: unknown): number | null {
  return typeof v === "number" && Number.isSafeInteger(v) && v >= 0 ? v : null;
}
