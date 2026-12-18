import { describe, expect, it } from 'vitest';

import type { DesignSummary } from '../../api/designs';
import type { Organisation } from '../../api/organisations';
import { findSampleCopy, sampleHome } from './sampleCopy';

// Sign-off ui-r1-sample A: the sample opens in the Practice space and reopens the copy there.

const design = (designId: string, name: string | null, createdAtUnix: number): DesignSummary => ({
  designId,
  name,
  createdAtUnix,
  scopeId: 's',
  createdBy: 'a',
  capability: 'draw' as DesignSummary['capability'],
  latestVersion: 1,
});

describe('where the sample opens', () => {
  it('is the Practice space, never a real organisation, whichever comes first', () => {
    const real = { organisationId: 'R', displayName: 'Home network', role: 'admin' } as Organisation;
    const practice = { organisationId: 'P', displayName: 'Practice space', role: 'admin', practice: true } as Organisation;
    expect(sampleHome([real, practice])?.organisationId).toBe('P');
    expect(sampleHome([real])).toBeNull();
  });
});

describe('the copy to reopen', () => {
  const none = { samples: [], sampleOf: {} };

  it('is none in an empty space, so one is made', () => {
    expect(findSampleCopy([], none, 'home-lab', 'Sample home lab')).toBeNull();
  });

  it('is the one this browser remembers making, the newest of them', () => {
    const designs = [design('A', 'Renamed by me', 10), design('B', 'Sample home lab', 20), design('C', 'Mine', 30)];
    const steps = { samples: ['A'], sampleOf: { A: 'home-lab' } };
    expect(findSampleCopy(designs, steps, 'home-lab', 'Sample home lab')?.designId).toBe('A');
  });

  it('keeps the two samples apart', () => {
    const designs = [design('A', 'Sample home lab', 10), design('B', 'Practice home lab', 20)];
    const steps = { samples: ['A', 'B'], sampleOf: { A: 'home-lab', B: 'practice-lab' } };
    expect(findSampleCopy(designs, steps, 'practice-lab', 'Practice home lab')?.designId).toBe('B');
    expect(findSampleCopy(designs, steps, 'home-lab', 'Sample home lab')?.designId).toBe('A');
  });

  it('reads a copy made before the sample was recorded as the home lab', () => {
    const designs = [design('A', 'x', 10)];
    expect(findSampleCopy(designs, { samples: ['A'], sampleOf: {} }, 'home-lab', 'Sample home lab')?.designId).toBe('A');
    expect(findSampleCopy(designs, { samples: ['A'], sampleOf: {} }, 'practice-lab', 'Practice home lab')).toBeNull();
  });

  it('falls back to the newest still named as the sample came, for a copy made in another browser', () => {
    const designs = [design('A', 'Sample home lab', 10), design('B', 'Sample home lab', 20), design('C', 'Other', 30)];
    expect(findSampleCopy(designs, none, 'home-lab', 'Sample home lab')?.designId).toBe('B');
  });
});
