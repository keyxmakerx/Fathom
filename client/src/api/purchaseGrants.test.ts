import { describe, expect, it } from 'vitest';

import { toHex } from '../crypto/bytes';
import { levelText, parseGrants, purchaseGrantBytes } from './purchaseGrants';

// The same hex as `PURCHASE_GRANT_*_BYTES` in `crates/fathom-server/tests/authority_vectors.rs`,
// laid out there by an independent script. If this file and that one stop agreeing, a signed
// construction moved.

const fill = (n: number) => new Uint8Array(32).fill(n);
const base = {
  organisation: '01JQZ0000000000000000000AA',
  rootPubkeyFpr: fill(0x41),
  actId: '01JQZ0000000000000000000SS',
  signer: '01JQZ0000000000000000000DD',
  signerKeyFpr: fill(0x43),
  atUnix: 1_770_000_000,
  authEpoch: 7,
};
const covers = ['01JQZ0000000000000000000TT', '01JQZ0000000000000000000VV'];

const PERSON =
  '18000000666174686f6d2f70757263686173652f6772616e742f76311a00000030314a515a3030303030303030303030303030303030303041412000000041414141414141414141414141414141414141414141414141414141414141411a00000030314a515a3030303030303030303030303030303030303053531a00000030314a515a30303030303030303030303030303030303030434306000000706572736f6e0c000000726563656976652c72656164803bb16a000000001a00000030314a515a303030303030303030303030303030303030304444200000004343434343434343434343434343434343434343434343434343434343434343800e80690000000007000000';
const TEAM =
  '18000000666174686f6d2f70757263686173652f6772616e742f76311a00000030314a515a3030303030303030303030303030303030303041412000000041414141414141414141414141414141414141414141414141414141414141411a00000030314a515a3030303030303030303030303030303030303053531a00000030314a515a303030303030303030303030303030303030304848040000007465616d070000007265636569766500000000000000001a00000030314a515a303030303030303030303030303030303030304444200000004343434343434343434343434343434343434343434343434343434343434343800e80690000000007000000020000001a00000030314a515a3030303030303030303030303030303030303054541a00000030314a515a303030303030303030303030303030303030305656';

describe('purchaseGrantBytes against the Rust vectors', () => {
  it('a person, with an end date', () => {
    const bytes = purchaseGrantBytes({ ...base, subject: '01JQZ0000000000000000000CC', sort: 'person', level: 'receive,read', ends: 1_790_000_000, covers: [] });
    expect(toHex(bytes)).toBe(PERSON);
  });

  it('a team, with the membership acts it covers', () => {
    const bytes = purchaseGrantBytes({ ...base, subject: '01JQZ0000000000000000000HH', sort: 'team', level: 'receive', ends: 0, covers });
    expect(toHex(bytes)).toBe(TEAM);
  });

  it('writes no list of acts for a person', () => {
    const args = { ...base, subject: '01JQZ0000000000000000000CC', sort: 'person' as const, level: 'receive', ends: 0 };
    expect(toHex(purchaseGrantBytes({ ...args, covers }))).toBe(toHex(purchaseGrantBytes({ ...args, covers: [] })));
  });
});

describe('a level', () => {
  it('is written in one order', () => {
    expect(levelText(['edit', 'receive'])).toBe('receive,edit');
    expect(levelText([])).toBe('');
  });
});

describe('parseGrants', () => {
  const row = { act: 'A', subject: 'S', sort: 'team', name: 'Field', level: ['receive'], ends: 0, signedBy: 'G', at: 5, counts: true, ended: false, members: [{ account: 'P', name: 'Pat', act: 'M', covered: false }] };
  const bytes = (v: unknown) => new TextEncoder().encode(JSON.stringify(v));

  it('reads a team and who is not covered', () => {
    expect(parseGrants(bytes({ grants: [row] }))[0]!.members[0]).toEqual({ account: 'P', name: 'Pat', act: 'M', covered: false });
  });

  it('refuses a level it does not know', () => {
    expect(() => parseGrants(bytes({ grants: [{ ...row, level: ['steward'] }] }))).toThrow(/level/);
  });
});
