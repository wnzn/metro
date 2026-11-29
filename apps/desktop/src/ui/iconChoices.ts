import type { IconName } from "./chrome";

type Choice = { label: string; value: string; glyph?: IconName };
const named = (glyph: IconName, label: string): Choice => ({ label, value: `metro:${glyph}`, glyph });
const emoji = (label: string, value: string): Choice => ({ label, value });

export const iconGroups: readonly { label: string; choices: readonly Choice[] }[] = [
  { label: "Work", choices: [
    named("settings", "Settings"), named("clock", "Clock"), named("check", "Check"), named("runner", "Runner"),
    emoji("Briefcase", "💼"), emoji("Calendar", "📅"), emoji("Target", "🎯"), emoji("Toolbox", "🧰"), emoji("Hammer", "🔨"),
  ] },
  { label: "Documents", choices: [
    named("file", "File"), named("library", "Library"), named("pencil", "Pencil"), named("copy", "Copy"),
    emoji("Folder", "📁"), emoji("Notebook", "📓"), emoji("Books", "📚"), emoji("Clipboard", "📋"), emoji("Bookmark", "🔖"),
  ] },
  { label: "Data", choices: [
    named("server", "Server"), named("device", "Computer"), named("routing", "Routing"), named("search", "Search"),
    emoji("Bar chart", "📊"), emoji("Trend", "📈"), emoji("Disk", "💾"), emoji("Microscope", "🔬"), emoji("Abacus", "🧮"),
  ] },
  { label: "People", choices: [
    named("person", "Person"), named("chat", "Chat"), named("agent", "Agent"), named("thread", "Thread"),
    emoji("Team", "👥"), emoji("Handshake", "🤝"), emoji("Megaphone", "📣"), emoji("Idea", "💡"), emoji("Wave", "👋"),
  ] },
  { label: "Places", choices: [
    named("metro", "Metro"), emoji("Home", "🏠"), emoji("Office", "🏢"), emoji("Globe", "🌐"), emoji("Map", "🗺"),
    emoji("Pin", "📍"), emoji("Mountain", "⛰"), emoji("Beach", "🏖"), emoji("City", "🏙"),
  ] },
  { label: "Objects", choices: [
    named("send", "Send"), emoji("Camera", "📷"), emoji("Key", "🔑"), emoji("Lock", "🔒"), emoji("Package", "📦"),
    emoji("Link", "🔗"), emoji("Paperclip", "📎"), emoji("Gift", "🎁"), emoji("Bell", "🔔"),
  ] },
  { label: "Symbols", choices: [
    named("hash", "Hash"), named("plus", "Plus"), emoji("Star", "⭐"), emoji("Heart", "❤"), emoji("Lightning", "⚡"),
    emoji("Fire", "🔥"), emoji("Sparkles", "✨"), emoji("Flag", "🚩"), emoji("Music", "🎵"),
  ] },
];

const choices = new Map(iconGroups.flatMap(g => g.choices.map(c => [c.value, c] as const)));
export const iconChoice = (value?: string | null) => value == null ? undefined : choices.get(value);

export function searchIcons(query: string) {
  const text = query.trim().toLowerCase();
  return iconGroups.map(g => ({ ...g, choices: g.choices.filter(c => c.label.toLowerCase().includes(text)) }))
    .filter(g => g.choices.length);
}
