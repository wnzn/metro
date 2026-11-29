// How the workspace navigation (./Sidebar) is laid out, and its one toggle.
//
// The desktop app: the whole panel, or (collapsed) its icon rail; a narrow
// window (under 900) hides it instead of the rail. Its state is saved on
// this device (`navigationPanel`).
//
// The web app, by the browser's width: from 1024 up as the desktop app;
// from 720 to 1023 the rail, opened as the whole panel only on request (for
// this page's life); under 720 a drawer over the page that the toggle opens
// and that closes as soon as a place is chosen.

import { signal, untracked, windowSize } from "nsh";
import { isWebApp } from "../platform";
import { compactWidth, navigationPanel } from "../ui";

export type NavigationMode = "full" | "rail" | "hidden" | "drawer";

const drawerOpen = signal(false);
const railExpanded = signal(false);

/** The web app in a browser under 720 wide: the navigation is a drawer. */
export const navigationDrawer = () => isWebApp() && windowSize().width < 720;
const webRail = () => isWebApp() && !navigationDrawer() && windowSize().width < 1024;

export function navigationMode(): NavigationMode {
  if (navigationDrawer()) return "drawer";
  if (webRail()) return railExpanded() ? "full" : "rail";
  return navigationPanel.open() ? "full" : compactWidth() ? "hidden" : "rail";
}

/** The navigation shows as a whole panel (or its drawer is open). */
export function navigationShown(): boolean {
  if (navigationDrawer()) return drawerOpen();
  if (webRail()) return railExpanded();
  return navigationPanel.open();
}

/** The drawer is open (web app under 720). */
export const navigationDrawerOpen = () => navigationDrawer() && drawerOpen();

export function toggleNavigation() {
  if (untracked(navigationDrawer)) drawerOpen.set(!untracked(drawerOpen));
  else if (untracked(webRail)) railExpanded.set(!untracked(railExpanded));
  else navigationPanel.toggle();
}

/** Shows the whole panel (the rail's New Space opens it on its form). */
export function expandNavigation() {
  if (untracked(navigationDrawer)) drawerOpen.set(true);
  else if (untracked(webRail)) railExpanded.set(true);
  else navigationPanel.expand();
}

export function closeNavigationDrawer() {
  drawerOpen.set(false);
}
