import { signal } from "nsh";

export type TaskInspectorTarget = { spaceId: string; roomId: string; taskId: string };

/** Standalone L7a seam. At integration, alias the reviewed transcript signal here. */
export const taskInspectorNavigation = signal<((target: TaskInspectorTarget) => void) | null>(null);
