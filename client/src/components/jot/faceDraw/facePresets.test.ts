import { describe, expect, it } from 'vitest';

import { layOut, PRESET_GAP, type PresetPort } from './facePresets';
import { faceSummary, nextLabel } from './faceItems';

const sfp = (label: string, x: number): PresetPort => ({ id: label, label, x, y: 10, w: 14, h: 9 });
const face = { w: 482.6, h: 44.45 };

describe('layout presets for a group of ports', () => {
  const four = [sfp('xe3', 300), sfp('xe0', 280), sfp('xe2', 320), sfp('xe1', 290)];

  it('one row, in label order, from the group corner', () => {
    const out = layOut(four, 'one-row', face);
    expect(out.map((p) => p.id)).toEqual(['xe0', 'xe1', 'xe2', 'xe3']);
    const step = 14 + PRESET_GAP;
    expect(out.map((p) => p.cx)).toEqual([280 + step / 2, 280 + step * 1.5, 280 + step * 2.5, 280 + step * 3.5]);
    expect(new Set(out.map((p) => p.cy)).size).toBe(1);
  });

  it('two rows, odd on top: 1 and 3 above 2 and 4', () => {
    const out = new Map(layOut(four, 'odd-top', face).map((p) => [p.id, p]));
    expect(out.get('xe0')!.cy).toBeLessThan(out.get('xe1')!.cy);
    expect(out.get('xe0')!.cx).toBe(out.get('xe1')!.cx);
    expect(out.get('xe2')!.cx).toBeGreaterThan(out.get('xe0')!.cx);
  });

  it('two rows, first half on top, and every centre stays on the face', () => {
    const out = new Map(layOut(four, 'first-half-top', { w: 300, h: 30 }).map((p) => [p.id, p]));
    expect(out.get('xe0')!.cy).toBe(out.get('xe1')!.cy);
    expect(out.get('xe2')!.cy).toBeGreaterThan(out.get('xe0')!.cy);
    for (const p of out.values()) {
      expect(p.cx).toBeLessThanOrEqual(300 - 7);
      expect(p.cy).toBeLessThanOrEqual(30 - 4.5);
    }
  });
});

describe('labels and counts', () => {
  it('names a port from the palette after the ones taken', () => {
    expect(nextLabel(new Set(['1', '2']), '')).toBe('3');
    expect(nextLabel(new Set(), 'con')).toBe('con');
    expect(nextLabel(new Set(['usb']), 'usb')).toBe('usb2');
  });

  it('summarises a face the way the panel says it', () => {
    const port = (label: string, connector: string, service: string | null = null) => ({ label, connector, service }) as never;
    const s = faceSummary([port('1', 'rj45'), port('2', 'rj45'), port('sfp1', 'sfp_plus'), port('con', 'rj45', 'console'), port('usb', 'usb')], (c) => c.toUpperCase());
    expect(s).toBe('2 RJ45 · 1 SFP_PLUS · con · usb');
  });
});
