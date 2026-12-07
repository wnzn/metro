import type { PageMeta } from "../../api/pages";
import { pageIsArchived, refreshPages, scopeVisible } from "../../pagesState";
import { apiClient, sessionGuard } from "../../store";
import type { ActionsMenuItem } from "../../ui";
import { archiveAction } from "../archiveState";
import { deleteListedPage, editSidebarItem } from "../SidebarDialogs";
import { sidebarMenu } from "../sidebarMenu";
import { closeNavigationDrawer } from "../navigation";

export function pageMenu(page: PageMeta, prefix: string, options?: {
  extra?: readonly ActionsMenuItem[];
  remove?: () => void;
  archive?: () => void;
}) {
  const id = (action: string) => prefix ? `${prefix}-${action}:${page.id}` : `page-${action}`;
  const sid = page.space_id ?? undefined;
  const edit = (operation: "rename" | "icon") => {
    const grant = sessionGuard(sid);
    const valid = () => grant() && scopeVisible(page);
    closeNavigationDrawer();
    editSidebarItem({ operation, name: page.title, icon: page.icon, kind: "page", valid, save: async patch => {
      const client = apiClient();
      if (!client || !valid()) return false;
      await client.patchPage(page.id, "name" in patch
        ? { title: patch.name, base_version: page.head_version } : { icon: patch.icon });
      if (!valid()) return false;
      void refreshPages();
      return true;
    } });
  };
  const origin = prefix === "pages-row" ? "pages-home" : "sidebar";
  const archive = archiveAction({ kind: "page", id: page.id, spaceId: sid }, id("archive"), pageIsArchived(page.id) ?? page.archived, origin);
  return sidebarMenu({ kind: "page", canEdit: page.can_edit, canDelete: page.can_delete }, {
    rename: { id: id("rename"), onPress: () => edit("rename") },
    icon: { id: id("icon"), onPress: () => edit("icon") },
    archive: options?.archive ? { ...archive, onPress: options.archive } : archive,
    delete: { id: id("delete"), onPress: options?.remove ?? (() => {
      closeNavigationDrawer();
      deleteListedPage(page);
    }) },
    extra: options?.extra,
  });
}
