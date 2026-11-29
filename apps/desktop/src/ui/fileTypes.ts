// File-type icons in their own colours (./icons/LICENSE-vscode-icons.txt),
// chosen by a file's name or media type; a kind (document, image, audio,
// video) is the fallback. Never tinted.

import type { ImageAsset } from "nsh";
import audio from "./icons/filetype/audio.svg";
import file from "./icons/filetype/file.svg";
import image from "./icons/filetype/image.svg";
import markdown from "./icons/filetype/markdown.svg";
import pdf from "./icons/filetype/pdf.svg";
import text from "./icons/filetype/text.svg";
import video from "./icons/filetype/video.svg";
import word from "./icons/filetype/word.svg";
import zip from "./icons/filetype/zip.svg";

type Kind = "document" | "image" | "audio" | "video";

const BY_EXTENSION: Record<string, ImageAsset> = {
  pdf, md: markdown, markdown, doc: word, docx: word, odt: word, rtf: word,
  txt: text, log: text, csv: text, json: text,
  zip, gz: zip, tgz: zip, tar: zip, "7z": zip,
};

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
