// The personal Chat (outside every Space). Its inspector (./inspector) floats
// over the conversation: the agent runs in the user's Spaces, sending a task
// to an explicitly chosen Space and room, the context, tools, web activity
// and usage. These controls are the user's, and the server checks access
// for each, including when Metro uses Spaces on the user's behalf.
//
// An empty Chat offers a few suggested drafts. Pressing one only fills an
// empty message box: it never sends, and never replaces what the user typed.

import { sentence } from "../ui/titleCase";
import { signal } from "nsh";
import {
  activeChatThread,
  activeEvents,
  chatThreadsSupported,
  activeLoaded,
  chatUnavailable,
  draft,
  mainChatEvents,
  openChatReplyThread,
  setChatDelivery,
  setDraft,
  spaces,
  chatDelivery,
} from "../store";
import { Action, Banner, Column, EmptyState, Label, MoreMenu, SegmentedControl, Surface, SuggestionChip } from "../ui";
import { InspectorHost, StripClearance } from "../ui/inspector";
import { Composer, ConnectionBanner, focusComposer, ThreadAnchor, Transcript } from "./Conversation";
import { ChatThreadDialogs, threadMenuItems } from "./chatThreads/ChatThreads";
import { ConfirmCommand } from "./commands/ConfirmCommand";
import { CreateSpaceForm } from "./CreateSpaceForm";
import { inspectorCoversConversation } from "../conversationLayout";
import { Inspector, InspectorToggle } from "./inspector/Inspector";
import { ModelOnboarding, needsChatModel } from "./ModelOnboarding";
import { ChatNotice } from "./meta/ChatNotice";
import { chatStopBusy, chatStopError, runningChatTurn, stopChatReply } from "./meta/state";
import { refPicker } from "./refs/RefPicker";

/** What Send does while Metro replies (the composer shows it only then). */
const DELIVERY_OPTIONS = [
  { value: "queue", label: "Queue", description: "Send after this reply" },
  { value: "steer", label: "Steer", description: "Add to this reply" },
] as const;

/** Drafts the empty Chat suggests without relying on any tool being available. */
export const CHAT_SUGGESTIONS: readonly { label: string; draft: string }[] = [
  { label: "Plan My Day", draft: "Help me plan my day. Here's what I need to get done: " },
  { label: "Draft a Status Update", draft: "Help me write a short status update about: " },
  { label: "Explain Something Simply", draft: "Explain this in plain words: " },
];

/** The Chat's title in the app's header row: "Chat", or the open thread's name. */
export function ChatHeaderTitle() {
  return (
    <Label variant="heading" testID="room-title" lines={1} heading>
      {activeChatThread()?.title ?? "Chat"}
    </Label>
  );
}

/** The Chat's actions in the header row: an open thread's menu, and the inspector. */
export function ChatHeaderActions() {
  return (
    <>
      <If when={activeChatThread()}>
        {(t) => <MoreMenu testID="chat-thread-actions" accessibilityLabel={`More for ${t().title}`} items={threadMenuItems(t(), "chat-header")} />}
      </If>
      <InspectorToggle place="chat" />
    </>
  );
}

export function ChatView() {
  const tags = refPicker({ spaceId: () => null, enabled: () => !chatUnavailable() });
  return (
    <Surface variant="app" testID="chat-view">
      <Surface variant="panel" grow>
        <ConnectionBanner />
        <If when={spaces().length === 0}>
          <Onboarding />
        </If>
        {/* The inspector floats over the conversation, never narrowing it, and never covers the composer (the footer),
            which the keyboard reaches first. */}
        <InspectorHost testID="chat-conversation" layer={<Inspector place="chat" />} coversConversation={inspectorCoversConversation()} footer={<>
          <ChatNotice />
          <If when={runningChatTurn() && chatStopError()}><Banner tone="danger" message={chatStopError()} /></If>
          <Composer placeholder={activeChatThread() ? "Message this thread" : "Message your Chat"} agentHint="No runner or workspace tools here." disabled={!!chatUnavailable()}
            tools={tags.button()} above={<>{tags.chips()}{tags.popover()}</>}
            onSubmitIntercept={tags.handlers.intercept} onCaretMove={tags.handlers.onCaretMove}
            onSelectionChange={tags.handlers.onSelectionChange} onFocusChange={tags.handlers.onFocusChange}
            footnote={activeChatThread() ? "A thread in your Chat. Only you can open it." : "Only you can open this chat in Metro."}
            stopReply={runningChatTurn() ? <>
              <SegmentedControl testID="chat-delivery" compact accessibilityLabel="While Metro replies, Send"
                value={chatDelivery()} onChange={setChatDelivery} options={DELIVERY_OPTIONS} />
              <Action testID="chat-stop" compact variant="destructive" label="Stop"
                accessibilityLabel="Stop Metro's reply" busy={chatStopBusy() === runningChatTurn()} busyLabel="Stopping…" onPress={() => {
                  const id = runningChatTurn();
                  if (!id) return;
                  focusComposer();
                  void stopChatReply(id);
                }} />
            </> : undefined} />
        </>}>
          <If
            when={chatUnavailable()}
            else={
              <Column grow>
                <If when={threadAnchor()}>
                  {(anchor) => <><StripClearance /><Column padX={4} padY={2} testID="chat-thread-anchor"><ThreadAnchor event={anchor()} /></Column></>}
                </If>
                <If when={activeLoaded() && activeEvents().length === 0} else={
                  <Transcript emptyText="No messages yet."
                    onReply={activeChatThread() || !chatThreadsSupported() ? undefined : event => void openChatReplyThread(event)} />
                }>
                  <ChatEmpty />
                </If>
              </Column>
            }
          >
            {(message) => (
              <Column grow pad={6} align="center" justify="center">
                <Label color="muted">{message()}</Label>
              </Column>
            )}
          </If>
        </InspectorHost>
      </Surface>
      <ChatThreadDialogs />
      <ConfirmCommand />
    </Surface>
  );
}

/** The main-Chat message a reply thread answers, while it is loaded and not deleted. */
function threadAnchor() {
  const id = activeChatThread()?.anchorEventId;
  if (id === undefined) return null;
  const event = mainChatEvents().find(e => e.id === id);
  return event && event.kind !== "deleted" ? event : null;
}

/** An empty Chat: what it is for, and drafts that only fill an empty message box. */
function ChatEmpty() {
  const typed = () => draft().trim().length > 0;
  return (
    <Column grow>
      {/* Clear of the minimized inspector on a narrow window; a thread's anchor above already made that room. */}
      <If when={!threadAnchor()}><StripClearance /></If>
      {/* Shows only while nothing can answer yet (no model of mine, none shared, no operator model). */}
      <Column padX={6} padY={needsChatModel() ? 4 : 0}>
        <ModelOnboarding testID="chat-onboarding" />
      </Column>
      <EmptyState testID="chat-empty" glyph="chat" title="Ask Metro Anything" text="Ask about your Spaces or plan something. A suggestion only fills the message box.">
        <Each of={[...CHAT_SUGGESTIONS]} key={(s) => s.label}>
          {(s) => (
            <SuggestionChip
              testID={`chat-suggestion:${CHAT_SUGGESTIONS.indexOf(s())}`}
              label={s().label}
              disabled={typed()}
              accessibilityLabel={typed() ? `${s().label} (the message box already has text)` : `Start a draft: ${s().label}`}
              onPress={() => {
                // Never replaces what the user typed, and never sends.
                if (!typed()) setDraft(s().draft);
              }}
            />
          )}
        </Each>
      </EmptyState>
    </Column>
  );
}

function Onboarding() {
  const name = signal("");
  return (
    <Banner tone="neutral" testID="onboarding">
      <Column grow gap={2}>
        <Label variant="strong">{sentence("You're not in any Space yet")}</Label>
        <Label variant="caption" color="muted">
          Create one, or ask a Space owner to add you.
        </Label>
        <CreateSpaceForm onboarding name={name} setName={name.set} />
      </Column>
    </Banner>
  );
}
