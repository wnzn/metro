import { lstat, readdir, unlink } from "fs/promises";
import proc from "process";
import { unixModes } from "../library/privateDir";

const FILE = /^[0-9a-f]{8}-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\.mp3$/;
const nativeFs = { lstat, readdir, unlink };
type VoiceFs = {
  lstat(path: string): Promise<{ mode: number; isDirectory(): boolean; isSymbolicLink(): boolean; isFile(): boolean }>;
  readdir(path: string): Promise<string[]>;
  unlink(path: string): Promise<void>;
};

/** No fallback without the lock holder's namespace (including older launchers). */
export function voiceScratchDir(dataDir: string | null, namespace: string | undefined): string | null {
  return dataDir && namespace?.length === 64 && /^[0-9a-f]{64}$/.test(namespace)
    ? `${dataDir}/voice-primary-${namespace}` : null;
}

/** Only call while the launcher's instance lock protects this directory. */
export async function cleanVoiceFiles(dir: string, run: string, fs: VoiceFs = nativeFs, platform = proc.platform) {
  try {
    const folder = await fs.lstat(dir);
    if (folder.isSymbolicLink() || !folder.isDirectory() || (unixModes(platform) && (folder.mode & 0o077))) return;
    for (const name of await fs.readdir(dir)) {
      if (name.length !== 49 || !FILE.test(name) || name.startsWith(`${run}-`)) continue;
      const path = `${dir}/${name}`;
      try {
        const entry = await fs.lstat(path);
        if (!entry.isSymbolicLink() && entry.isFile()) await fs.unlink(path);
      } catch { /* no longer present or not removable */ }
    }
  } catch { /* no safe voice folder to sweep */ }
}
