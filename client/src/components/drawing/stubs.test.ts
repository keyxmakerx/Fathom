import { describe, expect, it } from 'vitest';

import { axisToward, boxOffScreen, endOffScreen, mergePanelTags, packStubTags, stubOut, stubRun, stubTagText, visibleRect, type StubEnd, type TagSpot } from './stubs';

describe('stubs', () => {
  it('is off screen only past the inset, and sticky at the edge', () => {
    const rect = visibleRect({ x: 0, y: 0, zoom: 1 }, { width: 1000, height: 600 });
    expect(endOffScreen({ x: 500, y: 300 }, rect, 1, false)).toBe(false);
    expect(endOffScreen({ x: 1020, y: 300 }, rect, 1, false)).toBe(false);
    expect(endOffScreen({ x: 1030, y: 300 }, rect, 1, false)).toBe(true);
    expect(endOffScreen({ x: 995, y: 300 }, rect, 1, true)).toBe(true);
    expect(endOffScreen({ x: 980, y: 300 }, rect, 1, true)).toBe(false);
  });
  it('drawing only what is on screen, an end is on screen only while its box reaches in, as React Flow sees it (i72 fix 4)', () => {
    const rect = visibleRect({ x: 0, y: 0, zoom: 0.5 }, { width: 500, height: 300 }); // flow 0..1000 by 0..600
    const port = (x: number, y: number) => ({ x, y, w: 10, h: 10 });
    expect(boxOffScreen(port(500, 300), rect, 0.5, false)).toBe(false);
    // Just past the edge: the centre test's inset would have counted it on screen, and drawn a stub React Flow culls.
    expect(endOffScreen({ x: 1015, y: 300 }, rect, 0.5, false)).toBe(false);
    expect(boxOffScreen(port(1010, 300), rect, 0.5, false)).toBe(true);
    expect(boxOffScreen(port(300, -12), rect, 0.5, false)).toBe(true);
    // Reaching in by a screen pixel (two flow units at half zoom) counts.
    expect(boxOffScreen(port(992, 300), rect, 0.5, false)).toBe(false);
    expect(boxOffScreen(port(300, 597), rect, 0.5, false)).toBe(false);
    // Sticky: a stubbed cable needs its end well in before it is drawn whole again.
    expect(boxOffScreen(port(992, 300), rect, 0.5, true)).toBe(true);
    expect(boxOffScreen(port(970, 300), rect, 0.5, true)).toBe(false);
  });
  it('maps the viewport to flow space', () => {
    expect(visibleRect({ x: -200, y: 100, zoom: 2 }, { width: 400, height: 400 })).toEqual({ x0: 100, y0: -50, x1: 300, y1: 150 });
  });
  it('names the far end and its rack', () => {
    expect(stubTagText('sw-09', 'R7')).toBe('→ sw-09 · in rack R7');
    expect(stubTagText('sw-09', null)).toBe('→ sw-09');
    expect(stubTagText('', 'R7', 3)).toBe('→ unnamed device · in rack R7 · ×3');
  });
  it('runs square along the dominant axis', () => {
    expect(axisToward({ x: 0, y: 0 }, { x: 500, y: 100 })).toEqual({ dx: 1, dy: 0 });
    expect(axisToward({ x: 0, y: 0 }, { x: 10, y: -500 })).toEqual({ dx: 0, dy: -1 });
    expect(stubRun({ x: 10, y: 20 }, 1, 0, 50)).toEqual({ d: 'M 10 20 L 60 20', end: { x: 60, y: 20 } });
  });
});

describe('tags that would land on one another are spaced (i72 fix 3)', () => {
  const spot = (key: string, x: number, y: number, dir: 1 | -1, text = '→ lon1-srv0155 · in rack LON1-A16'): TagSpot => ({ key, own: key, tip: { x, y }, dir, end: { text, panTo: key } as StubEnd });
  /** The tag's box in flow px at zoom 1, as `drawing.css` draws it (12 px mono, 2 px by 6 px of padding, a border). */
  const box = (s: TagSpot) => {
    const w = s.end.text.length * 12 * 0.6 + 14;
    const h = 12 * 1.2 + 6;
    const x = s.tip.x + (s.end.nudge?.dx ?? 0) - w / 2;
    const y0 = s.tip.y + (s.end.nudge?.dy ?? 0);
    return { x, y: s.dir > 0 ? y0 : y0 - h, w, h };
  };
  const overlap = (a: ReturnType<typeof box>, b: ReturnType<typeof box>) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
  it('sixty tags on one spot in an aisle overlap none another', () => {
    const spots = Array.from({ length: 60 }, (_, i) => spot(`c${i}`, 1000 + (i % 3), 2000, 1));
    packStubTags(spots, 1);
    for (let i = 0; i < spots.length; i += 1) for (let j = i + 1; j < spots.length; j += 1) expect(overlap(box(spots[i]!), box(spots[j]!))).toBe(false);
  });
  it('a tag with room of its own stays at its tip', () => {
    const spots = [spot('a', 0, 0, 1), spot('b', 2000, 0, 1), spot('c', 0, 0, -1)];
    packStubTags(spots, 1);
    expect(spots.map((s) => s.end.nudge)).toEqual([undefined, undefined, undefined]);
  });
  it('tags step away from the rack they hang from', () => {
    const below = [spot('a', 0, 0, 1), spot('b', 5, 0, 1)];
    const above = [spot('c', 0, 0, -1), spot('d', 5, 0, -1)];
    packStubTags([...below, ...above], 1);
    expect(below[1]!.end.nudge!.dy).toBeGreaterThan(0);
    expect(above[1]!.end.nudge!.dy).toBeLessThan(0);
  });
});

describe('tags beside racks of different heights share one stack', () => {
  it('tips a little apart in one aisle are packed together', () => {
    const mk = (key: string, x: number, y: number): TagSpot => ({ key, own: key, tip: { x, y }, dir: 1, end: { text: '→ lon2-a01-cpp5 · in rack LON2-A01 · ×2', panTo: key } as StubEnd });
    const a = mk('a', 0, 1000);
    const b = mk('b', 10, 1012);
    packStubTags([a, b], 1);
    const yA = 1000 + (a.end.nudge?.dy ?? 0);
    const yB = 1012 + (b.end.nudge?.dy ?? 0);
    expect(Math.abs(yA - yB)).toBeGreaterThanOrEqual(12 * 1.2 + 6);
  });
});

describe('the two sides of a narrow aisle', () => {
  it('tags hanging down from one row and up from the next overlap none another', () => {
    const text = '→ lon2-a01-cpp5 · in rack LON2-A01 · ×2';
    const down = Array.from({ length: 8 }, (_, i): TagSpot => ({ key: `d${i}`, own: `d${i}`, tip: { x: i * 3, y: 0 }, dir: 1, end: { text, panTo: 'x' } as StubEnd }));
    const up = Array.from({ length: 8 }, (_, i): TagSpot => ({ key: `u${i}`, own: `u${i}`, tip: { x: i * 3, y: 60 }, dir: -1, end: { text, panTo: 'x' } as StubEnd }));
    const all = [...down, ...up];
    packStubTags(all, 1);
    const h = 12 * 1.2 + 6;
    const span = (s: TagSpot) => {
      const y0 = s.tip.y + (s.end.nudge?.dy ?? 0);
      return s.dir > 0 ? [y0, y0 + h] : [y0 - h, y0];
    };
    for (let i = 0; i < all.length; i += 1)
      for (let j = i + 1; j < all.length; j += 1) {
        const [a0, a1] = span(all[i]!);
        const [b0, b1] = span(all[j]!);
        expect(a0 < b1 && b0 < a1, `${all[i]!.key} and ${all[j]!.key}`).toBe(false);
      }
  });
});

describe('one tag per patch panel, leaving toward the nearer end of its rack (card i72)', () => {
  const frame = { top: 0, bottom: 1000 };
  it('a stub leaves toward the nearer end of its rack frame, never down the length of the rack', () => {
    const lead = { x: 0, y: 0, dir: 1 as const };
    // A panel at the top of the rack, its port in the lower row: up and out of the port's top, not down past the fans.
    expect(stubOut({ x: 100, y: 40, w: 10, h: 8 }, frame, lead)).toEqual({ x: 105, y: 40, dir: -1 });
    expect(stubOut({ x: 100, y: 900, w: 10, h: 8 }, frame, lead)).toEqual({ x: 105, y: 908, dir: 1 });
    expect(stubOut({ x: 100, y: 900, w: 10, h: 8 }, undefined, lead)).toBe(lead);
  });

  const far = (name: string, rack: string | null, count = 2) => ({ name, rack, count });
  const spotOf = (key: string, own: string, x: number, dir: 1 | -1, f: { name: string; rack: string | null; count: number }): TagSpot => ({
    key,
    own,
    tip: { x, y: 0 },
    dir,
    end: { text: stubTagText(f.name, f.rack, f.count), panTo: f.name, far: f },
  });

  it('every stub leaving one device the same way shares one tag, the one in the middle, with the count', () => {
    const spots = [10, 20, 30, 40, 50].map((x, i) => spotOf(`t${i}`, 'cpp5', x, -1, far(`lon1-a${10 + i}-pp1`, `LON1-A${10 + i}`)));
    const kept = mergePanelTags(spots);
    expect(kept).toEqual([spots[2]]);
    expect(spots[2]!.end.text).toBe('→ 5 racks · ×10');
    // Its list: each far end, and the device a press on it pans to.
    expect(spots[2]!.end.many).toEqual([10, 11, 12, 13, 14].map((n) => ({ text: `lon1-a${n}-pp1 · in rack LON1-A${n} · ×2`, panTo: `lon1-a${n}-pp1` })));
    expect(spots.filter((s) => s.end.noTag === true).length).toBe(4);
    // Every stub under the shared tag draws as a hairline, so the panel's stubs stay apart.
    expect(spots.every((s) => s.end.shared === true)).toBe(true);
  });
  it('names the one rack when every far end is in it, and the one device when they share it', () => {
    const one = [spotOf('a', 'pp1', 0, 1, far('lon1-a01-cpp1', 'LON1-A01')), spotOf('b', 'pp1', 10, 1, far('lon1-a01-cpp4', 'LON1-A01'))];
    expect(mergePanelTags(one)[0]!.end.text).toBe('→ 2 devices · in rack LON1-A01 · ×4');
    const same = [spotOf('a', 'pp1', 0, 1, far('lon1-a01-cpp1', 'LON1-A01')), spotOf('b', 'pp1', 10, 1, far('lon1-a01-cpp1', 'LON1-A01', 1))];
    const [kept] = mergePanelTags(same);
    expect(kept!.end.text).toBe('→ lon1-a01-cpp1 · in rack LON1-A01 · ×3');
    expect(kept!.end.many).toBeUndefined();
  });
  it('keeps the tags of other devices and of the other side apart, and lists every far end in counting order', () => {
    const spots = [spotOf('a', 'x', 0, 1, far('p', 'R1')), spotOf('b', 'x', 0, -1, far('q', 'R2')), spotOf('c', 'y', 0, 1, far('r', 'R3'))];
    expect(mergePanelTags(spots)).toEqual(spots);
    expect(spots.some((s) => s.end.shared === true)).toBe(false);
    const many = Array.from({ length: 20 }, (_, i) => spotOf(`m${i}`, 'core', i, 1, far(`d${String(i).padStart(2, '0')}`, `R${i}`)));
    const [kept] = mergePanelTags(many);
    expect(kept!.end.many).toHaveLength(20);
    expect(kept!.end.many!.map((f) => f.panTo).slice(0, 3)).toEqual(['d00', 'd01', 'd02']);
    const counted = mergePanelTags(['a10', 'a2', 'a1'].map((n, i) => spotOf(n, 'p', i, 1, far(n, `R-${n}`))))[0]!;
    expect(counted.end.many!.map((f) => f.panTo)).toEqual(['a1', 'a2', 'a10']);
  });
});

describe('a far-end tag for an end the drawing does not show (#462)', () => {
  it('names a rear port and the rack it is in', () => {
    expect(stubTagText('lon1-a01-cpp5', 'LON1-A01', 1, null, 'rear 7')).toBe('→ lon1-a01-cpp5 rear 7 · in rack LON1-A01');
  });
  it('names a floor when the far end is in no rack', () => {
    expect(stubTagText('brs1-pc054', null, 1, 'BRS1 floor')).toBe('→ brs1-pc054 · BRS1 floor');
  });
});
