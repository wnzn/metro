// Labels and help for runner shell policies. Short and literal; the help
// says what happens, nothing more. Domain mapping only, no UI.

import type { ShellApprover, ShellDowngrade, ShellMode } from "../../api/shell";
import type { PickerItem } from "../../ui";
import { sentence, titleCase } from "../../ui/titleCase";

export const MODE_LABEL: Record<ShellMode, string> = {
  off: "Deny All",
  approve: "Ask Every Time",
  classify: "Decisions Checks",
  allow: "Allow All",
};

const classifyHelp = (owner: string) =>
  `Decisions checks each command on the ${owner}'s connection. Flagged or unclear ones wait for an approver.`;

export const MODE_HELP: Record<ShellMode, string> = {
  off: "Agents can't run commands.",
  approve: "Each command waits for an approver.",
  classify: classifyHelp("runner owner"),
  allow: "Commands run without asking.",
};

export const modeHelp = (mode: ShellMode, dedicated: boolean) =>
  mode === "classify" && dedicated ? classifyHelp("Space owner") : MODE_HELP[mode];

export const APPROVER_LABEL: Record<ShellApprover, string> = {
  owner: "Runner owner",
  members: "Any Space member",
};

/** For a dedicated runner the owner is the Space owner. */
export const DEDICATED_APPROVER_LABEL: Record<ShellApprover, string> = {
  owner: "Space owner",
  members: "Any Space member",
};

/** For an organization runner the owner is any org admin. */
export const ORG_APPROVER_LABEL: Record<ShellApprover, string> = {
  owner: "Org admin",
  members: "Any Space member",
};

export function downgradeText(reason: ShellDowngrade): string {
  return reason === "built_in_multiple_spaces"
    ? "A built-in runner allows commands only while it serves exactly one Space, so each command asks."
    : "Organization runners can't use Decisions checks, so each command asks.";
}

export const CLASSIFY_UNAVAILABLE = "Organization runners can't use Decisions checks.";

export function modeItems(organization: boolean, inherit?: ShellMode, dedicated = false): PickerItem[] {
  const items: PickerItem[] = (["off", "approve", "classify", "allow"] as const).map((mode) => ({
    value: mode,
    label: titleCase(MODE_LABEL[mode]),
    detail: mode === "classify" && organization ? CLASSIFY_UNAVAILABLE : modeHelp(mode, dedicated),
    disabled: mode === "classify" && organization,
  }));
  return inherit ? [{ value: "inherit", label: `Inherit (${titleCase(MODE_LABEL[inherit])})`, detail: "Use the runner default." }, ...items] : items;
}

export function approverItems(labels: Record<ShellApprover, string>, inherit?: ShellApprover): PickerItem[] {
  const items: PickerItem[] = (["owner", "members"] as const).map((a) => ({ value: a, label: titleCase(labels[a]) }));
  return inherit ? [{ value: "inherit", label: `Inherit (${titleCase(labels[inherit])})` }, ...items] : items;
}

/** "Ask every time · Runner owner approves". */
export function effectiveText(mode: ShellMode, approver: ShellApprover, labels: Record<ShellApprover, string> = APPROVER_LABEL): string {
  if (mode === "off" || mode === "allow") return MODE_LABEL[mode];
  return sentence(`${MODE_LABEL[mode]} · ${labels[approver]} approves`);
}
