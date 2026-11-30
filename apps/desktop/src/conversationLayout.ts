import { platform, signal, windowSize } from "nsh";

/** A sidebar and a side panel leave enough room for the conversation at this width. */
export const sidePanelFits = () => windowSize().width >= 1100;

/** Narrow only; the inspector sheet never opens by itself. */
export const inspectorSheetOpen = signal(false);

/**
 * Wide windows: the open inspector is expanded over the transcript (the Web
 * tab's Expand, while that tab shows). The mounted Inspector sets it, and
 * clears it as it goes.
 */
export const inspectorExpandedShown = signal(false);

/**
 * The inspector replaces the main transcript, not the composer or a
 * separate reply pane: on narrow Linux while its sheet is open, and on any
 * wide window while it is expanded. A covered transcript is not on screen
 * (no read marks, notifications as for elsewhere, no automatic speech).
 */
export const inspectorCoversConversation = () =>
  inspectorExpandedShown() || platform.name === "linux" && !sidePanelFits() && inspectorSheetOpen();
