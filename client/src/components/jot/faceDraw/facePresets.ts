// Layout presets for a group of ports (d62): one row, two rows odd on top, or two rows with the first
// half on top. Pure: ports in (their size in millimetres), centres out, kept on the face.

export type PresetName = 'one-row' | 'odd-top' | 'first-half-top';

export const PRESETS: Array<{ name: PresetName; words: string }> = [
  { name: 'one-row', words: 'one row' },
  { name: 'odd-top', words: 'two rows, odd on top' },
  { name: 'first-half-top', words: 'two rows, first half on top' },
];

export interface PresetPort {
  id: string;
  label: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

/** The gap kept between ports in a preset, millimetres. */
export const PRESET_GAP = 2;

function natural(a: PresetPort, b: PresetPort): number {
  return a.label.localeCompare(b.label, undefined, { numeric: true });
}

/**
 * Lays `ports` out from the group's own top-left corner. Columns are as wide as the widest port, so
 * mixed cages still line up; the order is the labels' natural order. Every centre is kept on the face.
 */
export function layOut(ports: readonly PresetPort[], preset: PresetName, face: { w: number; h: number }): Array<{ id: string; cx: number; cy: number }> {
  if (ports.length === 0) return [];
  const ordered = [...ports].sort(natural);
  const cellW = Math.max(...ordered.map((p) => p.w)) + PRESET_GAP;
  const cellH = Math.max(...ordered.map((p) => p.h)) + PRESET_GAP;
  const x0 = Math.min(...ordered.map((p) => p.x));
  const y0 = Math.min(...ordered.map((p) => p.y));
  const place = (i: number): { col: number; row: number } => {
    if (preset === 'one-row') return { col: i, row: 0 };
    if (preset === 'odd-top') return { col: Math.floor(i / 2), row: i % 2 };
    const top = Math.ceil(ordered.length / 2);
    return i < top ? { col: i, row: 0 } : { col: i - top, row: 1 };
  };
  const keep = (v: number, half: number, span: number) => Math.max(half, Math.min(span - half, v));
  return ordered.map((p, i) => {
    const { col, row } = place(i);
    return {
      id: p.id,
      cx: keep(x0 + col * cellW + cellW / 2, p.w / 2, face.w),
      cy: keep(y0 + row * cellH + cellH / 2, p.h / 2, face.h),
    };
  });
}
