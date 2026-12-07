import type { JSX } from "nsh";
import { activeSpace, replyAnchor, replyPane, rooms } from "../../store";
import type { RoomEvent } from "../../store";
import { Action, ActionsMenu, Banner, Column, IconButton, IconMark, Label, Row } from "../../ui";
import { ThreadAnchor, Transcript } from "../Conversation";
import { RoomIconMenu } from "../space/RoomIconMenu";
import { archiveAction, archiveError, archiveErrorOrigin, clearArchiveError } from "../archiveState";
import { deleteThreadAction } from "../space/DeleteThreadDialog";

export function ThreadPane(props: { onReply: (event: RoomEvent) => void; onClose: () => void; composer: JSX.Element }) {
  const thread = () => rooms().find(r => r.id === replyPane()?.roomId);
  return (
    <Column grow testID="reply-thread">
      <Row pad={3} gap={2} align="center" justify="between">
        <Row grow gap={2} align="center">
          <IconMark value={thread()?.icon} fallback="thread" />
          <Label heading variant="heading">Thread</Label>
        </Row>
        <Row gap={2} align="center">
          <If when={activeSpace()?.role === "owner" ? thread() : undefined}>{r =>
            <RoomIconMenu spaceId={activeSpace()?.id ?? ""} roomId={r().id} icon={r().icon} thread />
          }</If>
          <If when={thread()}>{r => <ActionsMenu label="Thread options" testID="reply-thread-actions"
            items={[
              archiveAction({ kind: "thread", id: r().id, spaceId: activeSpace()?.id }, `reply-thread-archive:${r().id}`, r().archived, "thread-pane"),
              ...deleteThreadAction(activeSpace()?.id, r(), `reply-thread-delete:${r().id}`),
            ]} />}</If>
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
            replyAnchor={anchor()} emptyTitle="No replies yet" emptyText="Keep this conversation together by replying here." />
          {props.composer}
        </>}
      </If>
    </Column>
  );
}
