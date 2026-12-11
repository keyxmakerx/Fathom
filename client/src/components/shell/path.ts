/** One step of the breadcrumb under the tabs (UI-SPEC "The bar", point 3):
 * `Northwind › HQ › Building A › IDF-2`. `onSelect`, if given, fires when
 * this specific part is clicked; only the part marked `opensTree` opens the
 * tree popover (the owner, 2026-10-10: every crumb opening the same menu read
 * as pointless). */
export interface PathPart {
  label: string;
  onSelect?: () => void;
  /** This crumb opens the list of places and designs to switch to. */
  opensTree?: boolean;
  /** What a click does, as a tooltip. */
  hint?: string;
  /** The design's crumb, renamed in place: double-click it, its pencil, or
   * Rename… in its menu. Absent where the person may not draw. */
  rename?: { onRename: (name: string) => Promise<void> };
  /** Sign-off ui-r1-sample A: on a copy of a sample, "Start again" in the design's menu puts it back as it came. One
   * new save, so History keeps everything before it. Absent on a design of the person's own, or without Draw. */
  startAgain?: () => Promise<void>;
}

export interface PathItem extends PathPart {
  /** True for the last part only: drawn ink and 700. Every part before it
   * is muted. */
  current: boolean;
}

/** Pure: mark the last part of the path current, the rest not — the shell brief
 * "separators muted, the last part ink 700, the rest muted". An empty path
 * (Home; nothing is in scope yet) returns an empty list. */
export function pathToItems(path: readonly PathPart[]): PathItem[] {
  const lastIndex = path.length - 1;
  return path.map((part, index) => ({ ...part, current: index === lastIndex }));
}

/** The path with "Start again" on the design's own crumb (the one that opens the menu), when `startAgain` is given. */
export function withStartAgain(path: readonly PathPart[], startAgain: (() => Promise<void>) | undefined): PathPart[] {
  if (startAgain === undefined) return [...path];
  return path.map((part) => (part.opensTree === true ? { ...part, startAgain } : part));
}
