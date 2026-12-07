// Asking before the app quits with unsaved edits in the Files tab. NSH 0.6.1
// reports a quit request for the Quit item and the platform's quit key (and
// on the web the browser asks before the page goes); while anything listens
// the app decides, so this listens only while some file has unsaved edits
// and answers with a dialog. It does not see the title bar's close button on
// Windows and Linux (NSH reports that for the app's own extra windows only).

import { Application } from "nsh/desktop";
import { cleanup, effect, signal } from "nsh";
import { Action, ActionBar, Column, Label, Modal } from "../../ui";
import { isWebApp } from "../../platform";
import { unsavedPaths } from "./filesState";

const asking = signal(false);

/** A pending macOS quit request must be answered: cancel it (keep editing). Other platforms and hosts ignore it. */
function cancelRequest() {
  try { Application.cancelQuitRequest(); } catch { /* a host without the application module: nothing pending */ }
}

/** Close the dialog without quitting. */
function keepEditing() {
  asking.set(false);
  cancelRequest();
}

/** Mount once in the shell. */
export function UnsavedFilesGuard() {
  effect(() => {
    // Everything saved while the dialog was open: nothing left to ask about.
    if (unsavedPaths().length === 0) { if (asking()) keepEditing(); return; }
    try {
      // On the web the browser asks the person itself; a listener is what makes it do so.
      const stop = Application.on("quitRequest", () => { if (!isWebApp()) asking.set(true); });
      Application.setQuitRequestOptions({ mainWindowClose: true });
      return () => { stop(); };
    } catch {
      // A host without the application module (or without its capability): nothing to listen to.
      return;
    }
  });
  cleanup(() => { if (asking()) cancelRequest(); asking.set(false); });
  return (
    <Modal open={asking() && unsavedPaths().length > 0} size="compact" title="Unsaved Changes" testID="files-quit" onClose={keepEditing}>
      <Column pad={4} gap={3}>
        <Label heading variant="title">Quit with Unsaved Changes?</Label>
        <Label>{unsavedPaths().length === 1 ? "A file in Files has edits that aren't saved:" : `${unsavedPaths().length} files in Files have edits that aren't saved:`}</Label>
        <Column gap={1}>
          <Each of={unsavedPaths().slice(0, 6)} key={p => p}>{p => <Label variant="mono" lines={1}>{p()}</Label>}</Each>
          <If when={unsavedPaths().length > 6}><Label variant="caption" color="muted">{`and ${unsavedPaths().length - 6} more`}</Label></If>
        </Column>
        <ActionBar>
          <Action label="Keep Editing" variant="primary" testID="files-quit-keep" onPress={keepEditing} />
          <Action label="Quit Without Saving" variant="destructive" testID="files-quit-quit" onPress={() => { asking.set(false); Application.quit(); }} />
        </ActionBar>
      </Column>
    </Modal>
  );
}
