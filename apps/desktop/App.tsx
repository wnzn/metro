import { cleanup, mount } from "nsh";
import { lstat, readdir, rmdir, unlink } from "fs/promises";
import proc from "process";
import { AboutSettings } from "./src/features/AboutSettings";
import { ConnectScreen } from "./src/features/ConnectScreen";
import { WebSignIn } from "./src/features/WebSignIn";
import { isWebApp } from "./src/platform";
import { registerSettingsPage } from "./src/features/SettingsView";
import { Shell } from "./src/features/Shell";
import { WebSearchSettings } from "./src/features/WebSearchSettings";
import { me, openSettings, settingsAnchor, status } from "./src/store";
import { startWorkspace } from "./src/startupWorkspace";
import { sweepStagedDownloads } from "./src/features/inspector/web";
import { Surface } from "./src/ui";
import { desktopUpdates, updateAvailable } from "./src/updates";
import { registerWebSearchSettingsAction } from "./src/webSearch";

registerSettingsPage("about", {
  Page: () => <AboutSettings focusPrivacy={settingsAnchor() === "privacy"} />,
  dot: () => updateAvailable() ? "Update available" : undefined,
});
registerSettingsPage("websearch", {
  Page: () => <WebSearchSettings
    focusBrowser={settingsAnchor() === "agent-browser"}
    onOpenAbout={() => openSettings("about")}
    onOpenPrivacy={() => openSettings("about-privacy")} />,
});

function SignedInWorkspace() {
  cleanup(registerWebSearchSettingsAction(() => { if (me()) openSettings("websearch"); }));
  return <Shell />;
}

function App() {
  // The web app signs in to the server that served it; there is no local
  // workspace or saved server to open.
  const web = isWebApp();
  if (!web) {
    void startWorkspace();
    // Web view downloads an earlier run left staged (see the Web tab).
    void sweepStagedDownloads(proc.dataDir, { readdir: path => readdir(path), lstat, unlink, rmdir });
  }
  const signedIn = () => {
    const phase = status().phase;
    return phase === "online" || phase === "retrying";
  };
  return (
    <Surface variant="panel" onLaidOut={desktopUpdates.start}>
      <If when={signedIn()} else={web ? <WebSignIn /> : <ConnectScreen />}>
        <SignedInWorkspace />
      </If>
    </Surface>
  );
}

mount(App);
