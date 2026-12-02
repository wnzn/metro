// Files for Appearance → Theme: saving the example theme to this computer's
// Downloads folder (the desktop app) and reading a theme file the person picks
// (the desktop app and the web app).

import { Clipboard, Picker } from "nsh";
import { mkdir, stat, writeFile } from "fs/promises";
import { homedir } from "os";
import { desktopOnly } from "../platform";
import { EXAMPLE_THEME_FILE, exampleThemeJson } from "../ui";

export type FileOutcome = { ok: true; message: string } | { ok: false; error: string };

const why = (error: unknown) => String((error as Error)?.message ?? error);

/**
 * Desktop: writes the example theme to Downloads, never over a file that's
 * there (`metro-example-theme (1).json`). Web: copies it, since the web app has
 * no way to write to disk; the Import box takes it back pasted.
 */
export async function saveExampleTheme(): Promise<FileOutcome> {
  const text = exampleThemeJson();
  if (!desktopOnly.localFiles()) {
    try {
      await Clipboard.writeText(text);
      return { ok: true, message: "Copied the example theme. Paste it into a file, edit it, then use Import JSON…." };
    } catch (error) {
      return { ok: false, error: `Couldn't copy the example theme: ${why(error)}` };
    }
  }
  try {
    const dir = `${homedir()}/Downloads`;
    await mkdir(dir, { recursive: true });
    const dot = EXAMPLE_THEME_FILE.lastIndexOf(".");
    const stem = EXAMPLE_THEME_FILE.slice(0, dot), ext = EXAMPLE_THEME_FILE.slice(dot);
    let path = `${dir}/${EXAMPLE_THEME_FILE}`;
    for (let n = 1; n < 1000; n++) {
      try {
        await stat(path);
        path = `${dir}/${stem} (${n})${ext}`;
      } catch {
        break;
      }
    }
    await writeFile(path, text);
    return { ok: true, message: `Saved the example theme to ${path}.` };
  } catch (error) {
    return { ok: false, error: `Couldn't save the example theme: ${why(error)}` };
  }
}

/** The text of one JSON file the person picks, `null` if they cancel. */
export async function pickThemeFile(): Promise<{ ok: true; name: string; text: string } | { ok: false; error: string } | null> {
  try {
    const [picked] = await Picker.pickFiles({ multiple: false, filters: [{ name: "Theme JSON", extensions: ["json"] }] });
    if (!picked) return null;
    if (picked.status !== "read" || !picked.file) return { ok: false, error: `"${picked.name}" is too large to read.` };
    return { ok: true, name: picked.name, text: await picked.file.text() };
  } catch (error) {
    return { ok: false, error: `Couldn't read the file: ${why(error)}` };
  }
}
