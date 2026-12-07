// Title Case for Settings labels (decision D4): page titles, group titles, row
// labels, buttons, segmented options and tabs. Descriptions, help text and
// banners stay sentence case. Short articles, prepositions and conjunctions
// stay lowercase unless they come first. A word that already has a capital
// after its first letter ("GitHub", "MCP", "OpenAI", "ID") is a product or
// technical term and keeps its spelling, as do words that start with a
// non-letter.

export const TITLE_CASE_SMALL_WORDS: ReadonlySet<string> = new Set(["a", "an", "the", "and", "or", "for", "of", "on", "in", "to", "with", "at", "by"]);

const capitalize = (word: string) => word.charAt(0).toUpperCase() + word.slice(1);

function caseWord(word: string, first: boolean): string {
  // A word that opens a parenthesis counts as the start of its own phrase.
  if (word.startsWith("(") && word.length > 1) return "(" + caseWord(word.slice(1), true);
  if (!/^[A-Za-z]/.test(word)) return word;
  if (/[A-Z]/.test(word.slice(1))) return word; // MCP, GitHub, OpenAI, ID
  // Hyphenated compounds capitalise every part: "Use-Case Routing".
  return word.split("-").map((part, i) => {
    if (!part) return part;
    if (!first && i === 0 && TITLE_CASE_SMALL_WORDS.has(part.toLowerCase())) return part.toLowerCase();
    return capitalize(part);
  }).join("-");
}

/** `text` in Title Case. Idempotent. */
export function titleCase(text: string): string {
  let first = true;
  return text.split(" ").map((word) => {
    if (!word) return word;
    const cased = caseWord(word, first);
    first = false;
    return cased;
  }).join(" ");
}

/** True when `text` is already in Title Case. */
export const isTitleCase = (text: string) => titleCase(text) === text;

/**
 * Marks a status fact, empty-state or message that is rendered through a label
 * or title prop and intentionally stays in sentence case. Identity at run time;
 * the label check skips it.
 */
export const sentence = (text: string): string => text;
