import { announce, signal } from "nsh";
import { goPages, pagesRoute, refreshPages, scopeVisible, pagesProblem } from "../pagesState";
import type { PageMeta } from "../api/pages";
import { apiClient, ApiError, describe, disconnect, mainPlace, onSessionEnd, sessionGuard } from "../store";
import { Action, ActionBar, Column, Field, IconPicker, Label, Modal, ProblemNote } from "../ui";

type NameOrIcon = { name: string } | { icon: string | null };
type Edit = {
  operation: "rename" | "icon";
  kind: "Space" | "room" | "thread" | "page";
  name: string;
  icon?: string | null;
  valid: () => boolean;
  save: (patch: NameOrIcon) => Promise<boolean>;
};
type Remove = { operation: "delete"; page: PageMeta; valid: () => boolean };

const target = signal<Edit | Remove | null>(null);
const name = signal("");
const icon = signal<string | null>(null);
const error = signal("");
const busy = signal(false);
onSessionEnd(() => { target.set(null); busy.set(false); error.set(""); name.set(""); icon.set(null); });

export function editSidebarItem(next: Edit) {
  if (busy() || !next.valid()) return;
  name.set(next.name);
  icon.set(next.icon ?? null);
  error.set("");
  target.set(next);
}

export function deleteListedPage(page: PageMeta) {
  if (busy() || !page.can_delete || !scopeVisible(page)) return;
  error.set("");
  target.set({ operation: "delete", page, valid: sessionGuard(page.space_id ?? undefined) });
}

function changed(t: Edit | Remove) {
  if (t.operation === "delete") return true;
  return t.operation === "rename" ? !!name().trim() && name().trim() !== t.name : icon() !== (t.icon ?? null);
}

async function confirm(t: Edit | Remove) {
  if (busy() || target() !== t || !t.valid() || !changed(t)) return;
  const sameSession = sessionGuard();
  busy.set(true);
  error.set("");
  try {
    if (t.operation === "delete") {
      const client = apiClient();
      if (!client) return;
      await client.deletePage(t.page.id);
      if (!t.valid() || target() !== t) return;
      const route = pagesRoute();
      if (mainPlace() === "pages" && (route.kind === "home" || route.kind === "page" && route.id === t.page.id)) {
        goPages({ kind: "home", spaceId: route.kind === "home" ? route.spaceId : t.page.space_id ?? undefined, afterDelete: true });
      } else announce("Page deleted. You can restore it from Recently deleted for 30 days.");
      void refreshPages();
    } else if (!await t.save(t.operation === "rename" ? { name: name().trim() } : { icon: icon() })) {
      if (t.valid()) error.set("This item is no longer available.");
      return;
    }
    if (target() === t) target.set(null);
  } catch (e) {
    if (sameSession() && e instanceof ApiError && e.kind === "auth") disconnect(e.message);
    else if (target() === t && t.valid()) {
      error.set(t.operation === "delete" || t.kind === "page" ? pagesProblem(e) : describe(e, "Couldn't save the change"));
    }
  } finally {
    if (sameSession()) busy.set(false);
  }
}

/** One set of dialogs for sidebar and Pages list actions. */
export function SidebarDialogs() {
  const live = () => { const item = target(); return item?.valid() ? item : null; };
  const close = () => { if (!busy()) target.set(null); };
  const title = (t: Edit | Remove) => t.operation === "delete" ? "Delete Page"
    : t.operation === "rename" ? `Rename ${t.kind}` : `Change ${t.kind} Icon`;
  return <If when={live()}>{item => {
    const removing = () => { const t = item(); return t.operation === "delete" ? t.page : null; };
    const maxLength = () => { const t = item(); return t.operation !== "delete" && t.kind === "page" ? 120 : 80; };
    return <Modal open size="compact" title={title(item())} testID={`sidebar-${item().operation}-dialog`} onClose={close}>
      <Column pad={4} gap={3}>
        <Label heading variant="title">{title(item())}</Label>
        <If when={item().operation === "rename"}>
          <Field testID="sidebar-rename-name" accessibilityLabel="Name" value={name()} onChange={name.set} autoFocus
            maxLength={maxLength()} disabled={busy()} onSubmit={() => void confirm(item())} />
        </If>
        <If when={item().operation === "icon"}>
          <IconPicker testID="sidebar-icon-picker" accessibilityLabel="Icon" value={icon()} onChange={icon.set} disabled={busy()} />
        </If>
        <If when={removing()}>{page =>
          <>
            <Label variant="strong">{`Delete “${page().title}”?`}</Label>
            <Label>{page().space_id ? "This removes the page for everyone in this Space." : "This removes the page from your list."} You can restore it for 30 days.</Label>
          </>
        }</If>
        <If when={error()}>{message => <ProblemNote text={message()} />}</If>
        <ActionBar>
          <Action label="Cancel" variant="ghost" onPress={close} disabled={busy()} />
          <Action testID={`sidebar-${item().operation}-confirm`}
            label={item().operation === "delete" ? "Delete Page" : item().operation === "rename" ? "Rename" : "Save Icon"}
            variant={item().operation === "delete" ? "danger" : "primary"} busy={busy()} disabled={!changed(item())}
            onPress={() => void confirm(item())} />
        </ActionBar>
      </Column>
    </Modal>;
  }}</If>;
}
