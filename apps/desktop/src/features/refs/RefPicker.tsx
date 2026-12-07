// The composer's `#` picker: tag a file, Page, room or thread (and in
// personal Chat, a Space) by picking it from what the server says may be
// tagged at this destination. Typing `#` opens it at the caret; the #
// button opens it at the button. A pick writes `#Name` bound to the item;
// the tagged items show above the field and pressing one removes it. The
// server checks each tag again on send and refuses a stale one (the draft
// stays).

import { announce, batch, computed, effect, keymap, signal, untracked } from "nsh";
import type { Bounds, JSX, ViewRef } from "nsh";
import type { RefItem, RefKind } from "../../api/refs";
import { apiClient, composerScope, currentRefDraft, describe, draft, refDraft, sessionGuard, setDraft } from "../../store";
import { AnchoredPopover, PopoverNote, RecipientBar, RecipientChip, SuggestionList, SuggestionOption, ToolbarIconButton } from "../../ui";
import { focusComposer } from "../Conversation";
import { pickRef, refSuggestion, removeRef } from "./draft";

export const KIND_LABEL: Record<RefKind, string> = { file: "File", page: "Page", room: "Room", space: "Space" };

function detail(item: RefItem) {
  const kind = KIND_LABEL[item.kind];
  return item.spaceName ? `${kind} · ${item.spaceName}` : item.kind === "space" ? kind : `${kind} · Personal`;
}

/**
 * The picker for one composer. `spaceId`: the destination Space, or null
 * for personal Chat. The caller passes the handlers to its Composer
 * (merged with its own) and places `button`, `chips` and `popover`.
 */
export function refPicker(opts: { spaceId: () => string | null; enabled: () => boolean }) {
  const explicit = signal(false);
  const dismissedAt = signal<string | null>(null);
  const caret = signal<Bounds | null>(null);
  const selection = signal<{ start: number; end: number } | null>(null);
  const focused = signal(false);
  const highlighted = signal(0);
  const items = signal<readonly RefItem[]>([]);
  const loading = signal(false);
  const error = signal("");
  let button: ViewRef | null = null;

  const partial = computed(() => {
    const s = selection();
    if (s && s.start !== s.end) return null;
    return refSuggestion(currentRefDraft(), Math.min(s?.end ?? draft().length, draft().length));
  });
  const query = () => partial()?.query ?? "";
  const typing = () => !!partial() && focused();
  const open = () => opts.enabled() && (explicit() || (typing() && dismissedAt() !== draft() && (items().length > 0 || loading())));

  // Ask the server what may be tagged here, for the query being typed.
  let ticket = 0;
  effect(() => {
    const want = opts.enabled() && (explicit() || typing());
    const q = query(), sid = opts.spaceId();
    if (!want) return;
    const c = untracked(apiClient);
    if (!c) return;
    const mine = ++ticket;
    const ok = untracked(() => sessionGuard());
    const abort = new AbortController();
    const timer = setTimeout(() => {
      loading.set(true);
      c.suggestRefs(q, sid ?? undefined, abort.signal).then(found => {
        if (mine !== ticket || !ok()) return;
        batch(() => { items.set(found); error.set(""); highlighted.set(0); });
      }, (e: unknown) => {
        if (mine === ticket && ok() && !abort.signal.aborted) error.set(describe(e, "Could not list items to tag"));
      }).finally(() => { if (mine === ticket) loading.set(false); });
    }, q ? 120 : 0);
    return () => { clearTimeout(timer); abort.abort(); };
  });
  // A new place starts closed.
  let place = "";
  effect(() => {
    const key = `${composerScope()}:${opts.spaceId() ?? "chat"}`;
    if (key === place) return;
    place = key;
    untracked(() => batch(() => { explicit.set(false); items.set([]); error.set(""); dismissedAt.set(draft()); }));
  });

  function close() {
    batch(() => { explicit.set(false); dismissedAt.set(draft()); });
    focusComposer(Math.min(selection()?.end ?? draft().length, draft().length));
  }
  function choose(item: RefItem) {
    const s = selection();
    const pos = s && s.start === s.end ? Math.min(s.end, draft().length) : draft().length;
    const at = partial() ?? { start: pos, end: pos };
    const picked = pickRef(currentRefDraft(), at, item);
    if (!picked) {
      announce("That item can't be tagged here. Check the list and try again.");
      return;
    }
    batch(() => {
      refDraft.set(picked.draft);
      setDraft(picked.draft.text);
      explicit.set(false);
      selection.set({ start: picked.caret, end: picked.caret });
    });
    announce(`Tagged ${item.name}`);
    focusComposer(picked.caret);
  }
  effect(() => {
    if (!open() || !focused()) return;
    const move = (step: number) => () => {
      const n = items().length;
      if (!n) return;
      const i = (highlighted() + step + n) % n;
      highlighted.set(i);
      announce(`${items()[i]!.name}, ${detail(items()[i]!)}, ${i + 1} of ${n}`);
    };
    return keymap.bind({ down: move(1), up: move(-1), tab: () => { intercept(); }, escape: close }, { when: "always", repeat: true });
  });
  /** Return in the field: picks the highlighted item instead of sending. */
  function intercept() {
    const item = items()[highlighted()];
    if (!open() || !item) return false;
    choose(item);
    return true;
  }
  const toggle = () => {
    if (open()) close();
    else batch(() => { dismissedAt.set(null); explicit.set(true); });
  };
  const tags = () => currentRefDraft().anchors;

  const handlers = {
    onCaretMove: (e: { pageBounds: Bounds }) => caret.set(e.pageBounds),
    onSelectionChange: (s: { start: number; end: number }) => selection.set(s),
    onFocusChange: (f: boolean) => focused.set(f),
    intercept,
  };
  const buttonView = (disabled?: boolean): JSX.Element => (
    <ToolbarIconButton testID="tag" icon="hash" tooltip="Tag an Item (#)"
      accessibilityLabel={opts.spaceId() ? "Tag a file, Page, room or thread" : "Tag a Space, file, Page or room"}
      active={open()} disabled={disabled || !opts.enabled()} ref={node => (button = node)} onPress={toggle} />
  );
  const chips = (): JSX.Element => (
    <If when={tags().length > 0}>
      <RecipientBar testID="tag-chips" label="Tagged">
        <Each of={[...tags()]} key={a => `${a.start}:${a.kind}:${a.id}`}>
          {a => <RecipientChip item testID={`tag-chip:${a().kind}:${a().id}`} label={a().literal}
            accessibilityLabel={`Remove tag ${a().literal}`}
            onRemove={() => {
              const next = removeRef(currentRefDraft(), a().start);
              batch(() => { refDraft.set(next); setDraft(next.text); });
              focusComposer();
            }} />}
        </Each>
      </RecipientBar>
    </If>
  );
  const anchor = () => (typing() && !explicit() ? caret() ?? button : button);
  const popover = (): JSX.Element => (
    <If when={open()}>
      <AnchoredPopover anchor={anchor()} onClose={close} placement="top" align="start" role="listbox" bounded
        testID="tag-picker" accessibilityLabel="Tag an item">
        <PopoverNote lines={2} text={opts.spaceId() ? "Files, Pages, rooms and threads of this Space · ↑↓ then Return" : "Your Spaces, files, Pages and rooms · ↑↓ then Return"} />
        <SuggestionList testID="tag-options" accessibilityLabel="Items to tag">
          <Each of={[...items()]} key={i => `${i.kind}:${i.id}`}>
            {(item, index) => {
              return <SuggestionOption testID={`tag-option:${item().kind}:${item().id}`} title={item().name} detail={detail(item())}
                active={index() === highlighted()} accessibilityLabel={`Tag ${item().name}, ${detail(item())}`}
                onPress={() => choose(item())} />;
            }}
          </Each>
        </SuggestionList>
        <If when={error()}>{m => <PopoverNote lines={2} tone="danger" text={m()} />}</If>
        <If when={!loading() && !error() && items().length === 0}>
          <PopoverNote lines={2} testID="tag-none" text={query() ? `Nothing to tag matches “${query()}”.` : "Nothing to tag here yet."} />
        </If>
      </AnchoredPopover>
    </If>
  );
  return { handlers, button: buttonView, chips, popover };
}
