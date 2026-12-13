import { describe, expect, it } from 'vitest';

import type { Freeze } from '../../api/planApprovals';
import { stopWhy, sureClashes } from './planStopsModel';

const freeze: Freeze = { id: 'F', scope: null, from: 100, to: 200, zone: 'UTC', reason: 'Quarter end', by: 'A', at: 0 };
const clash = (maybe?: boolean) => ({ kind: 'plan', id: 'x', title: 't', stage: 'planned', devices: [], ports: [], windowStart: '', windowEnd: '', ...(maybe === undefined ? {} : { elsewhere: { design: 'D', designName: 'London', number: 4, maybe } }) }) as never;

describe('a folder stop on one plan', () => {
  it('counts every clash here, and only sure ones elsewhere', () => {
    expect(sureClashes([clash(), clash(true), clash(false)], { devices: [], maybe: true })).toBe(2);
    expect(sureClashes([], { devices: [], maybe: false })).toBe(1);
  });

  it('holds for a freeze in force whether or not clashes stop, and for a clash only where they do', () => {
    expect(stopWhy(false, [freeze], 0, 150)).toMatch(/^A change freeze is in force: Quarter end/);
    expect(stopWhy(false, [freeze], 3, 250)).toBeNull();
    expect(stopWhy(true, [freeze], 1, 250)).toMatch(/stops clashing work/);
    expect(stopWhy(true, [], 0, 250)).toBeNull();
  });
});
