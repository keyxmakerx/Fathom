// The passkey routes' answers, read the way `api.rs` writes them (ADR-0100). The bytes are
// laid out by hand here, from the handlers' doc comments, not by any encoder this client has.
import { describe, expect, it } from 'vitest';

import { toBase64Url } from '../crypto/bytes';
import { parseBegun, parsePasskeyList, passkeyIdsFromProbe } from './passkeys';

function u32le(n: number): number[] {
  return [n & 0xff, (n >>> 8) & 0xff, (n >>> 16) & 0xff, (n >>> 24) & 0xff];
}
function u64le(n: number): number[] {
  return [...u32le(n), ...u32le(Math.floor(n / 2 ** 32))];
}
function lp(bytes: number[] | string): number[] {
  const list = typeof bytes === 'string' ? Array.from(new TextEncoder().encode(bytes)) : bytes;
  return [...u32le(list.length), ...list];
}

describe('parsePasskeyList (GET /credentials/passkeys)', () => {
  it('reads the scope and each passkey with its flags', () => {
    const bytes = Uint8Array.from([
      ...lp('fathom.example'),
      ...u32le(2),
      ...lp('AAEC'),
      ...lp('Work laptop'),
      ...u64le(1_765_000_000),
      ...u64le(0),
      ...u32le(4),
      ...lp('AwQF'),
      ...lp('Phone'),
      ...u64le(1_765_000_100),
      ...u64le(1_765_000_200),
      ...u32le(1 | 2 | 4),
    ]);
    const list = parsePasskeyList(bytes);
    expect(list.rpId).toBe('fathom.example');
    expect(list.passkeys).toEqual([
      {
        id: 'AAEC',
        name: 'Work laptop',
        createdAtUnix: 1_765_000_000,
        lastUsedAtUnix: 0,
        syncable: false,
        synced: false,
        userVerified: true,
      },
      {
        id: 'AwQF',
        name: 'Phone',
        createdAtUnix: 1_765_000_100,
        lastUsedAtUnix: 1_765_000_200,
        syncable: true,
        synced: true,
        userVerified: true,
      },
    ]);
  });

  it('reads an empty scope as passkeys off', () => {
    expect(parsePasskeyList(Uint8Array.from([...lp(''), ...u32le(0)]))).toEqual({ rpId: '', passkeys: [] });
  });

  it('refuses bytes left over after the list', () => {
    expect(() => parsePasskeyList(Uint8Array.from([...lp(''), ...u32le(0), 9]))).toThrow(/trailing/);
  });
});

describe('parseBegun (POST /credentials/passkeys/begin)', () => {
  it('reads the challenge, scope, user and the passkeys to exclude', () => {
    const challenge = Array.from({ length: 32 }, (_, i) => i);
    const handle = Array.from({ length: 32 }, () => 7);
    const begun = parseBegun(
      Uint8Array.from([
        ...lp(challenge),
        ...lp('fathom.example'),
        ...lp(handle),
        ...lp('owner@example.test'),
        ...u32le(1),
        ...lp([1, 2, 3]),
      ]),
    );
    expect(Array.from(begun.challenge)).toEqual(challenge);
    expect(begun.rpId).toBe('fathom.example');
    expect(Array.from(begun.userHandle)).toEqual(handle);
    expect(begun.userName).toBe('owner@example.test');
    expect(begun.exclude.map((id) => Array.from(id))).toEqual([[1, 2, 3]]);
  });
});

describe('passkeyIdsFromProbe (the sign-in probe’s 401)', () => {
  it('reads the ids from the passkeys line', () => {
    const a = Uint8Array.from([1, 2, 3, 250]);
    const b = Uint8Array.from([255, 254]);
    const message = `second factor needed\npasskeys ${toBase64Url(a)},${toBase64Url(b)}\n`;
    expect(passkeyIdsFromProbe(message).map((id) => Array.from(id))).toEqual([Array.from(a), Array.from(b)]);
  });

  it('reads none from an answer without the line', () => {
    expect(passkeyIdsFromProbe('second factor needed')).toEqual([]);
  });

  it('drops an entry that is not base64url rather than guessing', () => {
    expect(passkeyIdsFromProbe('second factor needed\npasskeys not+base64/,AQI').map((id) => Array.from(id))).toEqual([
      [1, 2],
    ]);
  });
});
