import { computed, signal, Storage, untracked } from "nsh";

/** A panel's width range, in points: where it starts, and how far a resize may take it. */
export type PanelSize = { initial: number; min: number; max: number };

/** A side panel: whether it is open, and (resizable ones) its width. */
export type LayoutPanel = ReturnType<typeof panel>;

/** Device-local layout only. Store each panel separately so toggling one
 * never changes another. An early click (or resize) wins over an
 * outstanding read. The width is stored apart from the collapsed state, so
 * collapsing and reopening a panel keeps the width the user chose.
 *
 * `setLimit` narrows the range to what the window has room for right now
 * (the inspector, which may grow over most of the conversation). The width
 * drawn stays within it, but the saved width is kept, so a wider window
 * gets the chosen width back. */
function panel(name: string, size: PanelSize = { initial: 0, min: 0, max: 0 }, startOpen = true) {
  const key = `metro.layout.${name}`;
  const widthKey = `${key}.width`;
  const open = signal(startOpen);
  const wanted = signal(size.initial);
  const limit = signal(Number.POSITIVE_INFINITY);
  /**
   * The widest it may be drawn now: its range, within the room the window
   * has, never below its narrowest. Always finite: an unbounded range with
   * no limit yet is as wide as it is (or its default).
   */
  const max = computed(() => {
    const top = Math.min(size.max, limit());
    return Math.max(size.min, Number.isFinite(top) ? top : Math.max(size.initial, wanted()));
  });
  const width = computed(() => Math.min(wanted(), max()));
  let edited = false;
  let resized = false;
  let writes = Promise.resolve();
  const write = (k: string, v: string) => {
    writes = writes.then(() => Storage.setItem(k, v)).catch(() => {});
  };
  const clamp = (w: number, top = size.max) => {
    const v = Math.min(top, Math.max(size.min, w));
    return Math.round(Number.isFinite(v) ? v : size.initial);
  };
  void Storage.getItem(key).then(value => {
    if (!edited && (value === "collapsed" || value === "expanded")) open.set(value === "expanded");
  }).catch(() => {});
  if (size.initial > 0) {
    void Storage.getItem(widthKey).then(value => {
      const saved = Number(value);
      if (!resized && value && Number.isFinite(saved) && saved > 0) wanted.set(clamp(saved));
    }).catch(() => {});
  }
  const setOpen = (next: boolean) => {
    edited = true;
    open.set(next);
    write(key, next ? "expanded" : "collapsed");
  };
  return {
    open,
    /** The width it is drawn at (points), within `size` and the current limit. */
    width,
    /** The widest it may be drawn now (points). */
    max,
    size,
    toggle() {
      setOpen(!untracked(open));
    },
    collapse() {
      if (untracked(open)) setOpen(false);
    },
    expand() {
      if (!untracked(open)) setOpen(true);
    },
    /** Sets the width, clamped to its range and limit; `persist: false` while a drag is still going on. */
    setWidth(w: number, persist = true) {
      resized = true;
      const next = clamp(w, untracked(max));
      wanted.set(next);
      if (persist) write(widthKey, String(next));
    },
    /** Back to its default width. */
    resetWidth() {
      resized = true;
      wanted.set(size.initial);
      write(widthKey, String(size.initial));
    },
    /** The most points the window has room for now (Infinity: no limit). Never saved. */
    setLimit(points: number) {
      const next = Number.isFinite(points) ? Math.max(0, Math.round(points)) : Number.POSITIVE_INFINITY;
      if (untracked(limit) !== next) limit.set(next);
    },
  };
}

/** A device-local on/off layout choice, saved as `on` / `off`; an early change wins over an outstanding read. */
function layoutFlag(name: string, initial = false) {
  const key = `metro.layout.${name}`;
  const on = signal(initial);
  let edited = false;
  let writes = Promise.resolve();
  void Storage.getItem(key).then(value => {
    if (!edited && (value === "on" || value === "off")) on.set(value === "on");
  }).catch(() => {});
  return {
    on,
    set(next: boolean) {
      edited = true;
      if (untracked(on) === next) return;
      on.set(next);
      writes = writes.then(() => Storage.setItem(key, next ? "on" : "off")).catch(() => {});
    },
  };
}

export const navigationPanel = panel("navigation", { initial: 256, min: 200, max: 400 });
/**
 * The floating inspector (Chat and Space rooms): open, or minimized to its
 * strip (the default). No fixed widest: the Inspector limits it to the
 * conversation's width less a small part that keeps showing.
 */
export const inspectorPanel = panel("inspector", { initial: 392, min: 320, max: Number.POSITIVE_INFINITY }, false);
/** The open inspector fills the conversation's transcript area (the composer stays); kept until Restore. */
export const inspectorExpanded = layoutFlag("inspector.expanded");
export const threadPanel = panel("thread", { initial: 380, min: 320, max: 520 });
export const settingsPanel = panel("settings-sections", { initial: 228, min: 180, max: 320 });
