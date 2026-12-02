// Numbers as the inspector shows them.

/** 950, 12.3k, 1.2M: for the strip and short labels. */
export function formatTokens(n: number): string {
  if (!Number.isFinite(n) || n < 0) return "0";
  if (n < 1000) return String(Math.round(n));
  if (n < 1_000_000) return `${trim(n / 1000)}k`;
  return `${trim(n / 1_000_000)}M`;
}

const trim = (v: number) => (v >= 100 ? String(Math.round(v)) : v.toFixed(1).replace(/\.0$/, ""));

/** 12,345: exact counts in lists. */
export function groupDigits(n: number): string {
  const s = String(Math.round(Math.max(0, n)));
  return s.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

/** A counter the provider may not report. */
export const counter = (n: number | null) => n === null ? "not reported" : groupDigits(n);

/** A whole percent, clamped to 0–999. */
export const percent = (part: number, whole: number) => whole > 0 ? Math.min(999, Math.round((part / whole) * 100)) : 0;

/** A file size: 0 B, 12 KB, 3.4 MB. */
export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${trim(n / 1024)} KB`;
  return `${trim(n / (1024 * 1024))} MB`;
}

/** When a file last changed, short: "14:05" today, "Dec 2" this year, "Dec 2, 2025" before. `zone` and `locale` as the app's clock has them. */
export function formatFileTime(ms: number, nowMs: number, clock: { zone: string; hourCycle: "h11" | "h12" | "h23" | "h24"; locale?: string }): string {
  const day = (t: number) => new Intl.DateTimeFormat("en-CA", { timeZone: clock.zone, year: "numeric", month: "2-digit", day: "2-digit" }).format(new Date(t));
  const format = (options: Intl.DateTimeFormatOptions) => {
    try { return new Intl.DateTimeFormat(clock.locale, { ...options, timeZone: clock.zone }).format(new Date(ms)); }
    catch { return new Intl.DateTimeFormat(undefined, { ...options, timeZone: clock.zone }).format(new Date(ms)); }
  };
  if (day(ms) === day(nowMs)) return format({ hour: "numeric", minute: "2-digit", hourCycle: clock.hourCycle });
  return day(ms).slice(0, 4) === day(nowMs).slice(0, 4) ? format({ month: "short", day: "numeric" }) : format({ month: "short", day: "numeric", year: "numeric" });
}
