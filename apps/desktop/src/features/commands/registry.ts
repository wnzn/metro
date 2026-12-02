import { ApiError } from "../../api/client";
import type { Client, RoomEvent } from "../../api/client";

export type CommandPlace = "chat" | "room" | "thread";
type CommandScope = { kind: "chat"; thread?: string } | { kind: "room"; spaceId: string; roomId: string };
/** What a command asks the person to confirm before it runs. */
export type CommandConfirmation = { title: string; message: string; action: string };
type Command = {
  name: string;
  args: string;
  description: string;
  places: readonly CommandPlace[];
  privacy: (place: CommandPlace) => string;
  validate: (args: string) => string | null;
  /** Set for a command that can't be undone: it runs only after the person confirmed this. */
  confirm?: (scope: CommandScope) => CommandConfirmation;
  /** Shown once it ran. */
  done: (scope: CommandScope) => string;
  /** The events it wrote are applied to the transcript at once (nothing older can be skipped). */
  immediate?: boolean;
  run: (client: Client, scope: CommandScope, args: string) => Promise<RoomEvent | RoomEvent[]>;
};

const focusError = "Use at most 200 printable characters for the focus.";
const registry: readonly Command[] = [{
  name: "compact",
  args: "[focus]",
  description: "Summarize earlier messages",
  places: ["chat", "room", "thread"],
  privacy: place => place === "chat"
    ? "Uses your Chat connection. A shared connection’s owner can see the request."
    : "Uses your connection for this Space’s default agent. Its owner can see the request if shared. Space members can read the summary.",
  validate: (focus) => [...focus].length > 200 || /[\p{Cc}\p{Cs}]/u.test(focus) ? focusError : null,
  done: () => "Conversation summarized",
  run: (client, scope, focus) => client.compact(scope, focus),
}, {
  name: "clear",
  args: "",
  description: "Delete this conversation's messages",
  // The main Chat and its threads only; never a Space room, a Space thread or a DM.
  places: ["chat"],
  privacy: () => "Permanently deletes every message in this conversation after you confirm. Metro won’t see them again.",
  validate: args => args ? "Type /clear on its own." : null,
  confirm: scope => scope.kind === "chat" && scope.thread
    ? {
      title: "Delete all messages in this thread?",
      message: "Every message, reply and summary in this thread is permanently deleted, and Metro won’t see them again. Your main Chat and other threads aren’t touched. Files in your Library stay. This can’t be undone.",
      action: "Delete messages",
    }
    : {
      title: "Delete all messages in this Chat?",
      message: "Every message, reply and summary in your Chat is permanently deleted, and Metro won’t see them again. Your Chat threads keep their own messages. Files in your Library stay. This can’t be undone.",
      action: "Delete messages",
    },
  done: scope => scope.kind === "chat" && scope.thread ? "Thread cleared" : "Chat cleared",
  immediate: true,
  run: (client, scope) => scope.kind === "chat" ? client.clearChat(scope.thread) : Promise.reject(new Error("/clear works only in your Chat.")),
}];

export const isCommandDraft = (draft: string) => draft.startsWith("/") && !draft.startsWith("//");

export function parseCommand(draft: string, place: CommandPlace) {
  if (!isCommandDraft(draft)) return null;
  const name = /^\/(\S*)/.exec(draft)![1];
  return { name, command: registry.find(c => c.name === name && c.places.includes(place)), args: draft.slice(name.length + 1).trim() };
}

export function commandSuggestions(draft: string, place: CommandPlace) {
  if (!isCommandDraft(draft) || /\s/.test(draft)) return [];
  return registry.filter(c => c.places.includes(place) && c.name !== draft.slice(1) && c.name.startsWith(draft.slice(1)));
}

export function commandError(error: unknown, name = "compact"): string {
  if (name === "clear") {
    if (error instanceof ApiError) {
      if (error.status === 404 || error.status === 403) return "This conversation is no longer available.";
      if (error.status === 409) return "Wait for the current reply to finish.";
    }
    return "Couldn’t delete the messages. Try again.";
  }
  if (error instanceof ApiError) {
    if (error.status === 404 || error.status === 403) return "This conversation is no longer available.";
    if (error.status === 400) return focusError;
    if (error.status === 409) {
      if (error.details === "reply_running") return "Wait for the current reply to finish.";
      if (error.details === "nothing_new") return "Nothing new to summarize yet.";
      if (error.details === "compaction_running") return "A summary is already being written.";
    }
    if (error.status === 502 && error.details === "summary_failed") return `Couldn't summarize: ${error.message}`;
    if (error.kind === "timeout") return "Timed out waiting for the summary. Check the conversation before trying again.";
  }
  return "Couldn't summarize this conversation. Try again.";
}
