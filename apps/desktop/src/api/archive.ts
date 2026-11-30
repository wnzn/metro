import type { RequestFn } from "./client";

export type ArchiveKind = "space" | "room" | "thread" | "chat_thread" | "page";
export type ArchiveTarget = { kind: ArchiveKind; id: string; spaceId?: string };
export type ArchivedItem = ArchiveTarget & { name: string; spaceName?: string; parentRoomName?: string; icon?: string };
export const archiveKey = (target: ArchiveTarget) =>
  target.kind === "thread" || target.kind === "room" ? `${target.kind}:${target.spaceId}:${target.id}` : `${target.kind}:${target.id}`;

function isArchiveKind(kind: unknown): kind is ArchiveKind {
  return kind === "space" || kind === "room" || kind === "thread" || kind === "chat_thread" || kind === "page";
}

export function archiveApi(request: RequestFn) {
  return {
    async listArchive(): Promise<ArchivedItem[]> {
      const data = await request("GET", "/v1/archive") as { items?: unknown } | null;
      if (!Array.isArray(data?.items)) throw new Error("The server did not return an Archive list.");
      return (data.items as unknown[]).flatMap((value): ArchivedItem[] => {
        if (!value || typeof value !== "object" || Array.isArray(value)) return [];
        const item = value as Record<string, unknown>;
        if (!isArchiveKind(item.kind) || typeof item.id !== "string" || typeof item.name !== "string") return [];
        const spaceId = typeof item.space_id === "string" ? item.space_id : undefined;
        if ((item.kind === "thread" || item.kind === "room") && !spaceId) return [];
        return [{
          kind: item.kind, id: item.id, name: item.name, spaceId,
          spaceName: typeof item.space_name === "string" ? item.space_name : undefined,
          parentRoomName: typeof item.parent_room_name === "string" ? item.parent_room_name : undefined,
          icon: typeof item.icon === "string" ? item.icon : undefined,
        }];
      });
    },
    async setArchived(target: ArchiveTarget, archived: boolean): Promise<void> {
      const query = (target.kind === "thread" || target.kind === "room") && target.spaceId ? `?space_id=${encodeURIComponent(target.spaceId)}` : "";
      await request(archived ? "PUT" : "DELETE", `/v1/archive/${target.kind}/${encodeURIComponent(target.id)}${query}`);
    },
  };
}
