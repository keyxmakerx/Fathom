import { describe, expect, it } from 'vitest';

import { firmwareSectionFor, type PlanPanelMode } from './PlanExtras';

describe('the firmware part of the plan panel, in each mode', () => {
  it('shows the full section before and on the day, and the SCP/SFTP list alone after Done or a call-off', () => {
    const modes: Array<[PlanPanelMode, string]> = [['plan', 'full'], ['do', 'full'], ['record', 'ending-only'], ['off', 'ending-only']];
    for (const [mode, want] of modes) expect(firmwareSectionFor(mode), mode).toBe(want);
  });
});
