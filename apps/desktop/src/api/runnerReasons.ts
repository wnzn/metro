// The fixed reason codes a runner reports for an MCP server (Metro's own
// categories, never the server's text), and the sentence each shows as.
// The Tools tab and the built-in runner's settings both use these.

export const RUNNER_REASONS: Readonly<Record<string, string>> = {
  start_failed: "The server couldn’t be started.",
  initialize_failed: "The server failed to initialize.",
  protocol_version: "The server negotiated an unsupported MCP protocol version.",
  timed_out: "The server timed out.",
  exited: "The server exited before answering.",
  list_failed: "Listing its tools failed.",
  call_failed: "A tool call failed.",
  invalid_output: "The server sent output that isn’t valid MCP.",
  stopped: "Stopped when the runner stopped.",
  failed: "The last session failed.",
  sandbox_required: "Needs METRO_SANDBOX=docker on this runner.",
  disabled: "This runner won’t start it.",
};

/** A reason code as a sentence; an unknown one as the generic failure. */
export function reasonLabel(code: string): string {
  return Object.hasOwn(RUNNER_REASONS, code) ? RUNNER_REASONS[code] : RUNNER_REASONS.failed;
}

/** Whether `code` is one of the fixed codes. */
export const isReasonCode = (code: string) => Object.hasOwn(RUNNER_REASONS, code);
