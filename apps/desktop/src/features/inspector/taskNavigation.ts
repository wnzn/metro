import { signal } from "nsh";

export type TaskInspectorTarget = { spaceId: string; roomId: string; taskId: string };

/** The current, verified inspector registers the transcript navigation action. */
export const taskInspectorNavigation = signal<((target: TaskInspectorTarget) => void) | null>(null);
