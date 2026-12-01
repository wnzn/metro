import { signal } from "nsh";

export type TaskInspectorScope = { spaceId: string; roomId: string };
export type TaskInspectorTarget = TaskInspectorScope & { taskId: string };
export type TaskInspectorRegistration = TaskInspectorScope & { show(target: TaskInspectorTarget): void };

/** The current, verified inspector registers the transcript navigation action. */
export const taskInspectorNavigation = signal<TaskInspectorRegistration | null>(null);

export function taskInspectorForRoom(spaceId: string, roomId: string): TaskInspectorRegistration | null {
  const registration = taskInspectorNavigation();
  return registration?.spaceId === spaceId && registration.roomId === roomId ? registration : null;
}
