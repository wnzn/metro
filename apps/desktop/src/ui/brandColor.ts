// Providers' own colour marks (./icons/LICENSE-brand-marks.txt, "Colour
// variants"), by Metro's provider key. A provider listed here is drawn in
// its own colours, never tinted; any other bundled mark stays the one-colour
// template in the theme's foreground.

import type { ImageAsset } from "nsh";
import azureOpenai from "./icons/brand-azure-openai-color.svg";
import cohere from "./icons/brand-cohere-color.svg";
import deepseek from "./icons/brand-deepseek-color.svg";
import embeddinggemma from "./icons/brand-embeddinggemma-color.svg";
import gemini from "./icons/brand-gemini-color.svg";
import huggingface from "./icons/brand-huggingface-color.svg";
import minimax from "./icons/brand-minimax-color.svg";
import mistral from "./icons/brand-mistral-color.svg";
import together from "./icons/brand-together-color.svg";
import venice from "./icons/brand-venice-color.svg";

const COLOR_LOGOS: Record<string, ImageAsset> = {
  "azure-openai": azureOpenai,
  "cohere": cohere,
  "deepseek": deepseek,
  "embeddinggemma": embeddinggemma,
  "gemini": gemini,
  "huggingface": huggingface,
  "minimax": minimax,
  "mistral": mistral,
  "together": together,
  "venice": venice,
};

/** The provider's colour mark, or undefined when it only has the one-colour template. */
export const colorBrandLogo = (key: string): ImageAsset | undefined =>
  Object.prototype.hasOwnProperty.call(COLOR_LOGOS, key) ? COLOR_LOGOS[key] : undefined;
