import { describe, expect, it } from 'vitest';

import { CableScale, cableScaleStep } from './cableScale';

interface Fake {
  set: [string, string][];
  isConnected: boolean;
  style: { setProperty: (k: string, v: string) => void; getPropertyValue: (k: string) => string };
  querySelector: () => Fake | null;
  getElementsByClassName: () => Fake[];
}

/** An element that records the properties set on it. */
function fake(layer: Fake | null = null, spots: Fake[] = []): Fake {
  const set: [string, string][] = [];
  const now = new Map<string, string>();
  return {
    set,
    isConnected: true,
    style: {
      setProperty: (k: string, v: string) => {
        set.push([k, v]);
        now.set(k, v);
      },
      getPropertyValue: (k: string) => now.get(k) ?? '',
    },
    querySelector: () => layer,
    getElementsByClassName: () => spots,
  };
}

describe('cable width on screen', () => {
  it('rounds the canvas-wide value down to a step, never above the exact one', () => {
    for (let k = 1; k <= 40; k += 0.01) expect(cableScaleStep(k)).toBeLessThanOrEqual(k + 1e-9);
    expect(cableScaleStep(1)).toBe(1);
    expect(cableScaleStep(1.24)).toBe(1);
    expect(cableScaleStep(1.25)).toBe(1.25);
  });

  it('sets the exact value on the edge layer and each spot, and the drawing only when the step changes', () => {
    const layer = fake();
    const spot = fake();
    const spots = [spot];
    const drawing = fake(layer, spots);
    const scale = new CableScale();
    for (const zoom of [0.9, 0.88, 0.86, 0.84, 0.82]) scale.follow(drawing as unknown as HTMLElement, zoom);
    expect(drawing.set).toEqual([['--cable-k', '1']]);
    expect(layer.set.map(([, v]) => v)).toEqual(['1.11', '1.14', '1.16', '1.19', '1.22']);
    expect(spot.set.map(([, v]) => v)).toEqual(['1.11', '1.14', '1.16', '1.19', '1.22']);
    scale.follow(drawing as unknown as HTMLElement, 0.5);
    expect(drawing.set.at(-1)).toEqual(['--cable-k', '2']);
    expect(layer.set.at(-1)).toEqual(['--cable-k', '2']);
    // A spot drawn after the move gets the value on the next refresh, and one that has it is left alone.
    const late = fake();
    spots.push(late);
    scale.refresh();
    expect(late.set).toEqual([['--cable-k', '2']]);
    expect(spot.set.length).toBe(6);
  });
});
