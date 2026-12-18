import { Text, View, mount, signal } from "nsh";
import "./appearance";
import { DeleteMessageButton, EmptyState, MessageToolbar, SuggestionChip } from "./index";

function Fixture() {
  const picked = signal("none");
  const active = signal(false);
  const deleted = signal(0);
  return (
    <View class="flex-1 gap-(--space-3) bg-background p-(--space-3)">
      <View class="h-[320px]">
        <EmptyState testID="empty" glyph="chat" title="Ask Metro Anything" text="Suggestions only fill the message box.">
          <SuggestionChip testID="chip:a" label="Plan my week" onPress={() => picked.set("a")} />
          <SuggestionChip testID="chip:b" label="Summarize a room" disabled onPress={() => picked.set("b")} />
        </EmptyState>
      </View>
      <View class="h-[120px]">
        <EmptyState testID="plain" title="No Replies Yet" />
      </View>
      <View class="h-[110px] flex-row justify-end">
      <MessageToolbar testID="toolbar" open>
        <DeleteMessageButton testID="delete" accessibilityLabel="Delete message" tooltip="Delete" active={active()}
          onPress={() => { active.set(!active()); deleted.set(deleted() + 1); }} />
      </MessageToolbar>
      </View>
      <Text class="text-foreground">{`Picked: ${picked()}`}</Text>
      <Text class="text-foreground">{`Deletes: ${deleted()}`}</Text>
    </View>
  );
}

mount(Fixture);
