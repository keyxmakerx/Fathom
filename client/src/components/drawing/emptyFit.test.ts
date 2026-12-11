import { describe, expect, it } from 'vitest';

import { clearOfNote, NOTE_GAP_PX, paddingClearOf } from './emptyFit';

const pane = { top: 44, bottom: 900, height: 856 };

describe('the empty design fits its rack above the note', () => {
  it('keeps the plain padding when there is no note', () => {
    expect(paddingClearOf(pane, null)).toBe(0.1);
    expect(paddingClearOf(null, { top: 750, bottom: 843, height: 93 })).toBe(0.1);
  });

  it('takes the note and a gap off the bottom, in pixels', () => {
    const p = paddingClearOf(pane, { top: 750, bottom: 843, height: 93 });
    expect(p).toEqual({ top: '10%', right: '10%', left: '10%', bottom: `${900 - 750 + NOTE_GAP_PX}px` });
  });

  it('ignores a note outside the pane', () => {
    expect(paddingClearOf(pane, { top: 950, bottom: 1000, height: 50 })).toBe(0.1);
    expect(paddingClearOf(pane, { top: 0, bottom: 30, height: 30 })).toBe(0.1);
  });
});

describe('the note joins a fit already clear of the tool row and the zoom buttons', () => {
  const note = { top: 750, bottom: 843, height: 93 };
  const covered = { top: '60px', right: '40px', bottom: '70px', left: '40px' } as const;

  it('changes nothing without a note', () => {
    expect(clearOfNote(covered, pane, null)).toBe(covered);
    expect(clearOfNote(0.1, pane, null)).toBe(0.1);
  });

  it('keeps the other sides and takes the higher bottom', () => {
    expect(clearOfNote(covered, pane, note)).toEqual({ ...covered, bottom: `${900 - 750 + NOTE_GAP_PX}px` });
    expect(clearOfNote({ ...covered, bottom: '400px' }, pane, note)).toEqual({ ...covered, bottom: '400px' });
  });

  it('takes the note padding as it is over a plain numeric padding', () => {
    expect(clearOfNote(0.1, pane, note)).toEqual(paddingClearOf(pane, note));
  });
});
