import { cableWidthScale } from './geometry';

/** Steps the canvas-wide value takes, rounded down from the exact one. */
const STEPS = [1, 1.25, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10, 12, 16, 20, 25, 32];

export function cableScaleStep(k: number): number {
  let step = 1;
  for (const s of STEPS) if (s <= k) step = s;
  return k > 32 ? Math.floor(k) : step;
}

const SPOT = 'drawing-chassis__cable-end';

/**
 * Cables keep their on-screen width when zoomed out (`cableWidthScale`), through `--cable-k`. A custom property set
 * on the drawing restyles every element under it, a quarter of a second a wheel tick at estate size (#72). So the
 * exact value goes only where it is read: on React Flow's edge layer, for the cables and their end squares, and on
 * each unseen spot over a cable's end on a plate. The drawing carries it rounded down to a step, as a spot's value
 * until it gets its own, so a spot is never larger than its square and never covers its neighbour's.
 */
export class CableScale {
  private k = 0;
  private step = 0;
  private layer: ElementCSSInlineStyle | null = null;
  private spots: HTMLCollectionOf<Element> | null = null;
  private given = new WeakMap<Element, number>();

  follow(container: HTMLElement | null, zoom: number): void {
    if (container == null) return;
    const k = Math.round(cableWidthScale(zoom) * 100) / 100;
    const step = cableScaleStep(k);
    if (step !== this.step) {
      this.step = step;
      container.style.setProperty('--cable-k', String(step));
    }
    if (this.layer == null || !(this.layer as unknown as Node).isConnected) {
      this.layer = container.querySelector<HTMLElement>('.react-flow__edges');
      this.k = 0;
    }
    this.spots ??= container.getElementsByClassName(SPOT);
    if (k !== this.k) {
      this.k = k;
      this.layer?.style.setProperty('--cable-k', String(k));
    }
    this.refresh();
  }

  /** Gives each spot without it the exact value: one drawn since the last move. Cheap when none is new. */
  refresh(): void {
    if (this.spots == null || this.k === 0) return;
    const want = String(this.k);
    for (let i = 0; i < this.spots.length; i += 1) {
      const spot = this.spots[i]!;
      // What each spot was given is kept here, not read back from its style: a style read costs far more.
      if (this.given.get(spot) === this.k) continue;
      this.given.set(spot, this.k);
      (spot as unknown as ElementCSSInlineStyle).style.setProperty('--cable-k', want);
    }
  }
}
