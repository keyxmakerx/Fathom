import { describe, expect, it } from 'vitest';

import { toHex } from '../crypto/bytes';
import type { Freeze } from './planApprovals';
import { freezeWords, inForce, planStopBytes, wallToUnix, windowInFreeze } from './planStops';

// `PLAN_STOP_BYTES` from `crates/fathom-server/tests/vectors/gen_authority_vectors.py` (migration
// 0139), the same bytes `tests/authority_vectors.rs` pins.
const PLAN_STOP_BYTES = '13000000666174686f6d2f706c616e2f73746f702f76311a00000030314a515a3030303030303030303030303030303030303041412000000041414141414141414141414141414141414141414141414141414141414141411a00000030314a515a3030303030303030303030303030303030303050501a00000030314a515a30303030303030303030303030303030303030424206000000667265657a650180602c6b000000000055306b000000000d0000004575726f70652f4c6f6e646f6e0e000000486f6c6964617920667265657a65000000001a00000030314a515a303030303030303030303030303030303030304444200000004343434343434343434343434343434343434343434343434343434343434343800e80690000000007000000';

const freeze = (from: number, to: number): Freeze => ({ id: 'F', scope: null, from, to, zone: 'Europe/London', reason: 'Holiday freeze', by: 'A', at: 0 });

describe('a folder stop', () => {
  it('builds a freeze as the server does', () => {
    const bytes = planStopBytes({
      organisation: '01JQZ0000000000000000000AA',
      rootPubkeyFpr: new Uint8Array(32).fill(0x41),
      ruleId: '01JQZ0000000000000000000PP',
      scope: '01JQZ0000000000000000000BB',
      kind: 'freeze',
      required: true,
      fromUnix: 1_798_070_400,
      toUnix: 1_798_329_600,
      zone: 'Europe/London',
      reason: 'Holiday freeze',
      freezeOf: '',
      signer: '01JQZ0000000000000000000DD',
      signerKeyFpr: new Uint8Array(32).fill(0x43),
      atUnix: 1_770_000_000,
      authEpoch: 7,
    });
    expect(toHex(bytes)).toBe(PLAN_STOP_BYTES);
  });
});

describe('wall time in a zone', () => {
  it('reads a wall time in the zone it was set in, either side of a clock change', () => {
    // 24 December 2026 is GMT in London; 1 July is BST.
    expect(wallToUnix('2026-12-24T00:00', 'Europe/London')).toBe(Date.UTC(2026, 11, 24) / 1000);
    expect(wallToUnix('2026-07-01T09:00', 'Europe/London')).toBe(Date.UTC(2026, 6, 1, 8) / 1000);
    expect(wallToUnix('2026-07-01T09:00', 'America/New_York')).toBe(Date.UTC(2026, 6, 1, 13) / 1000);
  });

  it('takes a time with an offset as it says, and refuses what it cannot read', () => {
    expect(wallToUnix('2026-12-24T00:00-06:00', 'Europe/London')).toBe(Date.UTC(2026, 11, 24, 6) / 1000);
    expect(wallToUnix('soon', 'UTC')).toBeNull();
  });

  it('finds the freeze a planned window falls in, in the site zone', () => {
    const f = freeze(Date.UTC(2026, 11, 24) / 1000, Date.UTC(2026, 11, 27) / 1000);
    expect(windowInFreeze('2026-12-26T22:00', '2026-12-26T23:00', 'Europe/London', [f])).toBe(f);
    // In New York 26 Dec 22:00 is already the 27th in London: after the freeze.
    expect(windowInFreeze('2026-12-26T22:00', '2026-12-26T23:00', 'America/New_York', [f])).toBeNull();
    expect(windowInFreeze('', '', 'UTC', [f])).toBeNull();
    expect(inForce(f, Date.UTC(2026, 11, 25) / 1000)).toBe(true);
    expect(freezeWords(f)).toBe('Holiday freeze, 24 Dec 2026, 00:00 to 27 Dec 2026, 00:00 (Europe/London)');
  });
});
