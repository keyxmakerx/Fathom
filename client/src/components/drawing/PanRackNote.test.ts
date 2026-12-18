import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DRAG_PX, isRackPanDrag, PAN_NOTE_KEY, panNoteSeen } from './PanRackNote';

const rack = { closest: (s: string) => (s === '.react-flow__node-rack' ? {} : null) } as unknown as Element;
const bare = { closest: () => null } as unknown as Element;

describe('the Pan-tool rack note (#486 item 3)', () => {
  const store = new Map<string, string>();
  beforeEach(() => {
    store.clear();
    vi.stubGlobal('localStorage', { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => void store.set(k, v), removeItem: (k: string) => void store.delete(k) });
  });
  afterEach(() => vi.unstubAllGlobals());

  it('is for a drag of more than a click that began on a rack, with Pan and no Space', () => {
    expect(isRackPanDrag('pan', rack, DRAG_PX + 1, false)).toBe(true);
    expect(isRackPanDrag('pan', rack, DRAG_PX - 1, false)).toBe(false);
    expect(isRackPanDrag('select', rack, 50, false)).toBe(false);
    expect(isRackPanDrag('pan', rack, 50, true)).toBe(false);
    expect(isRackPanDrag('pan', bare, 50, false)).toBe(false);
  });

  it('is remembered once dismissed', () => {
    expect(panNoteSeen()).toBe(false);
    localStorage.setItem(PAN_NOTE_KEY, 'seen');
    expect(panNoteSeen()).toBe(true);
  });
});
