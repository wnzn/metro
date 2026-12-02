// File-type icons in their own colours (./icons/LICENSE-vscode-icons.txt),
// chosen by a file's name or media type; a kind (document, image, audio,
// video) is the fallback. Never tinted.

import type { ImageAsset } from "nsh";
import audio from "./icons/filetype/audio.svg";
import code from "./icons/filetype/code.svg";
import data from "./icons/filetype/data.svg";
import file from "./icons/filetype/file.svg";
import folder from "./icons/filetype/folder.svg";
import image from "./icons/filetype/image.svg";
import markdown from "./icons/filetype/markdown.svg";
import pdf from "./icons/filetype/pdf.svg";
import text from "./icons/filetype/text.svg";
import video from "./icons/filetype/video.svg";
import word from "./icons/filetype/word.svg";
import zip from "./icons/filetype/zip.svg";

type Kind = "document" | "image" | "audio" | "video";

const CODE = ["rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "java", "kt", "swift", "c", "h", "cc", "cpp", "hpp", "cs", "rb", "php",
  "lua", "sh", "bash", "zsh", "fish", "ps1", "bat", "sql", "html", "htm", "css", "scss", "less", "vue", "svelte", "dart", "scala", "zig", "ex", "exs", "pl", "r", "tf"];
const DATA = ["json", "jsonc", "yaml", "yml", "toml", "xml", "ini", "cfg", "conf", "env", "lock", "properties", "plist", "gradle"];

const BY_EXTENSION: Record<string, ImageAsset> = {
  pdf, md: markdown, markdown, doc: word, docx: word, odt: word, rtf: word,
  txt: text, log: text, csv: text,
  zip, gz: zip, tgz: zip, tar: zip, "7z": zip,
  ...Object.fromEntries(CODE.map(e => [e, code])),
  ...Object.fromEntries(DATA.map(e => [e, data])),
};

const IMAGE = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svgz", "tif", "tiff", "heic", "avif"];
const AUDIO = ["mp3", "wav", "ogg", "flac", "m4a", "aac", "opus"];
const VIDEO = ["mp4", "mov", "mkv", "webm", "avi", "m4v"];
/** Extensions that are never UTF-8 text (an archive, a program, a font, a database). */
const BINARY = ["pdf", "doc", "docx", "odt", "xls", "xlsx", "ppt", "pptx", "zip", "gz", "tgz", "tar", "7z", "bz2", "xz", "rar", "jar", "war",
  "exe", "dll", "so", "dylib", "a", "o", "obj", "class", "wasm", "bin", "dat", "db", "sqlite", "sqlite3", "ttf", "otf", "woff", "woff2", "iso", "dmg", "pyc", "node"];

const extensionOf = (name: string) => { const dot = name.lastIndexOf("."); return dot > 0 ? name.slice(dot + 1).toLowerCase() : ""; };

/** The coloured folder icon (never tinted). */
export const folderIcon: ImageAsset = folder;

/** The icon for a workspace file, by its name alone. */
export function workspaceFileIcon(name: string): ImageAsset {
  const e = extensionOf(name);
  if (IMAGE.includes(e)) return image;
  if (AUDIO.includes(e)) return audio;
  if (VIDEO.includes(e)) return video;
  return BY_EXTENSION[e] ?? file;
}

/**
 * Why a file can't be opened as text, judged by its name alone (nothing was
 * read); null when it may be text. A file that turns out not to be UTF-8
 * is refused by the runner (and the Files tab says so then).
 */
export function binaryReason(name: string): string | null {
  const e = extensionOf(name);
  if (IMAGE.includes(e)) return "This is an image. Files shows text only.";
  if (AUDIO.includes(e) || VIDEO.includes(e)) return "This is audio or video. Files shows text only.";
  if (BINARY.includes(e)) return "This isn't a text file. Files shows text only.";
  return null;
}

/** The icon for a file: by extension, then media type, then kind. */
export function fileTypeIcon(kind: Kind, name?: string, mimeType?: string | null): ImageAsset {
  const dot = name ? name.lastIndexOf(".") : -1;
  const byName = dot > 0 ? BY_EXTENSION[name!.slice(dot + 1).toLowerCase()] : undefined;
  if (byName) return byName;
  const mime = (mimeType ?? "").toLowerCase();
  if (mime === "application/pdf") return pdf;
  if (mime === "text/markdown") return markdown;
  if (mime === "application/zip") return zip;
  if (mime.startsWith("text/")) return text;
  if (kind === "image") return image;
  if (kind === "audio") return audio;
  if (kind === "video") return video;
  return file;
}
