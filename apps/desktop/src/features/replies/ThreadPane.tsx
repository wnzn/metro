import type { JSX } from "nsh";
import { sentence } from "../../ui/titleCase";
import { activeSpace, replyAnchor, replyPane, rooms } from "../../store";
import type { RoomEvent } from "../../store";
import { Action, Banner, Column, IconButton, IconMark, InlineLink, Label, MoreMenu, Row } from "../../ui";
import { ThreadAnchor, Transcript } from "../Conversation";
import { archiveError, archiveErrorOrigin, clearArchiveError } from "../archiveState";
import { roomMenuItems } from "../space/roomMenu";

export function ThreadPane(props: {
  onReply: (event: RoomEvent) => void;
  onClose: () => void;
  onCloseToRoom?: () => void;
  narrowRoomName?: string;
  composer: JSX.Element;
}) {
  const thread = () => rooms().find(r => r.id === replyPane()?.roomId);
  return (
    <Column grow testID="reply-thread">
      <Row pad={3} gap={2} align="center" justify="between">
        <Row grow gap={2} align="center">
          <IconMark value={thread()?.icon} fallback="thread" />
          <Label heading variant="heading">Thread</Label>
        </Row>
        <Row gap={2} align="center">
          <If when={thread()}>{r => (
            <MoreMenu
              testID="reply-thread-actions"
              accessibilityLabel="Thread actions"
              items={roomMenuItems(activeSpace()?.id ?? "", r(), "reply-thread", {
                rename: false,
                archiveOrigin: "thread-pane",
                muteOrigin: "chat-header",
              }).menu}
            />
          )}</If>
          <IconButton icon="close" accessibilityLabel="Close thread" onPress={props.onClose} testID="close-thread" />
        </Row>
      </Row>
      <If when={archiveError() && archiveErrorOrigin() === "thread-pane" ? archiveError() : ""}>
        {message => (
          <Column padX={3}>
            <Banner testID="thread-archive-error" tone="danger" variant="inline" message={message()}
              action={<Action compact label="Dismiss" onPress={clearArchiveError} />} />
          </Column>
        )}
      </If>
      <If when={replyAnchor()} else={
        <Column grow pad={4}><Label color="muted">Loading thread…</Label></Column>
      }>
        {anchor => <>
          <Column padX={3} padY={2}><ThreadAnchor event={anchor()} /></Column>
          <Transcript roomId={replyPane()?.roomId} testID="thread-transcript" onReply={props.onReply}
            replyAnchor={anchor()} emptyTitle={sentence("No replies yet")} emptyText="Keep this conversation together by replying here." />
          {props.composer}
          <If when={props.narrowRoomName}>
            {name => (
              <Row padX={3} padY={1} align="center" justify="center" testID="narrow-room-notice">
                <InlineLink
                  testID="close-thread-to-post"
                  label={sentence(`Close thread to post in #${name()}`)}
                  onPress={() => (props.onCloseToRoom ?? props.onClose)()}
                />
              </Row>
            )}
          </If>
        </>}
      </If>
    </Column>
  );
}
