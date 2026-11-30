import { platform, signal, windowSize } from "nsh";

/** A sidebar and a side panel leave enough room for the conversation at this width. */
export const sidePanelFits = () => windowSize().width >= 1100;

/** Narrow only; the inspector sheet never opens by itself. */
export const inspectorSheetOpen = signal(false);

/** On narrow Linux, the sheet replaces the main transcript, not the composer or a separate reply pane. */
export const inspectorCoversConversation = () => platform.name === "linux" && !sidePanelFits() && inspectorSheetOpen();
