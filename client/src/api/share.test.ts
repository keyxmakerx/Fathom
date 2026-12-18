import { beforeEach, describe, expect, it, vi } from 'vitest';

import { concatBytes, lp, readLp, toHex, u64LE, utf8 } from '../crypto/bytes';

const signed: { method: string; path: string; body?: Uint8Array }[] = [];
let answers: Record<string, unknown> = {};

vi.mock('./signedFetch', () => ({
  signedFetch: async (method: string, path: string, body?: Uint8Array) => {
    signed.push({ method, path, body });
    const key = `${method} ${path.replace(/\/grants\/[A-Z0-9]+\/revoke/, '/grants/G/revoke')}`;
    return new TextEncoder().encode(JSON.stringify(answers[key] ?? {}));
  },
}));
vi.mock('../crypto/keys', async () => {
  const subtle = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify']);
  return {
    getEnrolledKeyPair: async () => subtle,
    exportPublicKeyRaw: async (key: CryptoKey) => new Uint8Array(await crypto.subtle.exportKey('raw', key)),
    signMessage: async () => new Uint8Array(64),
  };
});
vi.mock('../state/sessionState', () => ({ getSession: () => ({ kind: 'steward', address: 'a@b.c', accountId: 'ME' }) }));

import { grantBytes } from './grantBytes';
import { makeSteward, ownKeyFingerprint, parseAccess, setShare, shareGrantBytes, stopSharing, type AccessPerson } from './share';

const fpr = (n: number) => new Uint8Array(32).fill(n);
/** A revocation's time must be now, by this browser's clock. */
const NOW = Math.floor(Date.now() / 1000);
/** This browser's own key fingerprint: what a proposal must name as the granter's. */
let mine: Uint8Array = fpr(1);
const grantFor = (capability: 'read' | 'draw', subject = 'P1') =>
  toHex(shareGrantBytes({ organisation: 'O', rootPubkeyFpr: fpr(3), scope: 'S', subject, subjectKeyFpr: fpr(2), capability, granter: 'ME', granterKeyFpr: mine, effectiveFromUnix: 100, authEpoch: 3 }));
const revokeFor = (grant: string, at: number) => toHex(concatBytes(lp(utf8('fathom/grant/revoke/v1')), lp(utf8('O')), lp(utf8(grant)), lp(fpr(9)), u64LE(at)));

const person = (direct: AccessPerson['direct']): AccessPerson => ({
  account: 'P1',
  email: 'p@x',
  name: 'P',
  you: false,
  standing: direct[0]?.capability ?? null,
  inherited: false,
  direct,
});

beforeEach(async () => {
  mine = await ownKeyFingerprint();
  signed.length = 0;
  answers = {
    'POST /organisations/O/scopes/S/grants/propose': proposal('read'),
    'GET /organisations/O/scopes/S/grants/G/revoke': { at: NOW, bytes: revokeFor('G', NOW) },
  };
});

function proposal(capability: 'read' | 'draw', bytes = grantFor(capability), granter = mine) {
  return {
    subject: 'P1',
    capability,
    effective_from_unix: 100,
    auth_epoch: 3,
    granter_key_fpr: toHex(granter),
    subject_key_fpr: toHex(fpr(2)),
    root_pubkey_fpr: toHex(fpr(3)),
    bytes,
  };
}

describe('parseAccess', () => {
  it('reads people, their standing and their direct grants', () => {
    const bytes = utf8(
      JSON.stringify({
        people: [
          { account: 'A', email: 'a@x', name: 'A', you: true, capability: 'steward', inherited: false, direct: [] },
          { account: 'B', email: 'b@x', name: 'B', you: false, capability: 'read', inherited: false, direct: [{ grant: 'G1', capability: 'read' }] },
          { account: 'C', email: 'c@x', name: 'C', you: false, capability: null, inherited: false, direct: [] },
        ],
      }),
    );
    const people = parseAccess(bytes);
    expect(people.map((p) => p.standing)).toEqual(['steward', 'read', null]);
    expect(people[1].direct).toEqual([{ grant: 'G1', capability: 'read' }]);
  });

  it('refuses a body with no people list', () => {
    expect(() => parseAccess(utf8('{}'))).toThrow(/malformed/);
  });
});

describe('setShare', () => {
  it('proposes then signs, sending the proposal back with the signature', async () => {
    await setShare('O', 'S', person([]), 'read');
    expect(signed.map((s) => `${s.method} ${s.path}`)).toEqual([
      'POST /organisations/O/scopes/S/grants/propose',
      'POST /organisations/O/scopes/S/grants/sign',
    ]);
    // eight fields: seven from the proposal and the signature
    let rest = signed[1].body!;
    const fields: string[] = [];
    while (rest.length > 0) {
      const f = readLp(rest);
      fields.push(new TextDecoder().decode(f.value));
      rest = f.rest;
    }
    expect(fields.slice(0, 7)).toEqual(['P1', 'read', '100', '3', toHex(mine), toHex(fpr(2)), toHex(fpr(3))]);
    expect(fields[7]).toBe('00'.repeat(64));
  });

  it('revokes the grant that differs before adding the new one', async () => {
    await setShare('O', 'S', person([{ grant: 'G', capability: 'draw' }]), 'read');
    expect(signed.map((s) => s.method + ' ' + s.path.split('/scopes/S/')[1])).toEqual([
      'GET grants/G/revoke',
      'POST grants/G/revoke',
      'POST grants/propose',
      'POST grants/sign',
    ]);
    const named = readLp(signed[2].body!);
    expect(named.value).toEqual(utf8(toHex(mine)));
    expect(readLp(named.rest).value).toEqual(utf8('P1'));
  });

  it('does nothing when the choice is already what they have', async () => {
    await setShare('O', 'S', person([{ grant: 'G', capability: 'read' }]), 'read');
    expect(signed).toEqual([]);
  });

  it('"none" only revokes', async () => {
    await setShare('O', 'S', person([{ grant: 'G', capability: 'read' }]), 'none');
    expect(signed.map((s) => s.method)).toEqual(['GET', 'POST']);
  });
});

describe('what the key will sign', () => {
  it('refuses a proposal whose bytes are not the grant that was chosen', async () => {
    answers['POST /organisations/O/scopes/S/grants/propose'] = proposal('read', grantFor('draw'));
    await expect(setShare('O', 'S', person([]), 'read')).rejects.toThrow(/not the one you chose/);
    expect(signed.map((s) => s.path.split('/scopes/S/')[1])).toEqual(['grants/propose']);
  });

  it('refuses a proposal naming someone else', async () => {
    answers['POST /organisations/O/scopes/S/grants/propose'] = proposal('read', grantFor('read', 'SOMEONE_ELSE'));
    await expect(setShare('O', 'S', person([]), 'read')).rejects.toThrow(/not the one you chose/);
  });

  it('refuses a proposal naming a key that is not this browser’s', async () => {
    // Someone signed in on two browsers has a key in each; this one cannot sign for the other.
    answers['POST /organisations/O/scopes/S/grants/propose'] = proposal('read', grantFor('read'), fpr(7));
    await expect(setShare('O', 'S', person([]), 'read')).rejects.toThrow(/not this browser’s/);
    expect(signed.map((s) => s.path.split('/scopes/S/')[1])).toEqual(['grants/propose']);
  });

  it('refuses revoke bytes that are not a revocation of this grant at this time', async () => {
    answers['GET /organisations/O/scopes/S/grants/G/revoke'] = { at: NOW, bytes: revokeFor('OTHER', NOW) };
    await expect(setShare('O', 'S', person([{ grant: 'G', capability: 'read' }]), 'none')).rejects.toThrow(/other than this revocation/);
    answers['GET /organisations/O/scopes/S/grants/G/revoke'] = { at: NOW, bytes: revokeFor('G', NOW + 1) };
    await expect(setShare('O', 'S', person([{ grant: 'G', capability: 'read' }]), 'none')).rejects.toThrow(/other than this revocation/);
    expect(signed.filter((s) => s.method === 'POST')).toEqual([]);
  });
});

describe('removing access (#50)', () => {
  const root = 'GET /organisations/O/grants/G/revoke';
  it('takes back access given to the whole organisation on its own path', async () => {
    answers[root] = { at: NOW, bytes: revokeFor('G', NOW) };
    await stopSharing('O', null, 'G');
    expect(signed.map((s) => `${s.method} ${s.path}`)).toEqual(['GET /organisations/O/grants/G/revoke', 'POST /organisations/O/grants/G/revoke']);
  });

  it('refuses a backdated revocation', async () => {
    answers[root] = { at: NOW - 86_400, bytes: revokeFor('G', NOW - 86_400) };
    await expect(stopSharing('O', null, 'G')).rejects.toThrow(/other than this revocation/);
    expect(signed.filter((s) => s.method === 'POST')).toEqual([]);
  });

  it('refuses anything but a 32-byte hash between the grant and the time', async () => {
    const padded = toHex(concatBytes(lp(utf8('fathom/grant/revoke/v1')), lp(utf8('O')), lp(utf8('G')), lp(new Uint8Array(40)), u64LE(NOW)));
    answers[root] = { at: NOW, bytes: padded };
    await expect(stopSharing('O', null, 'G')).rejects.toThrow(/other than this revocation/);
  });
});

describe('making an existing member a Steward (#50)', () => {
  const YEAR = 365 * 86_400;
  const DAY = 86_400;
  const stewardProposal = (sole: boolean, effectiveFrom: number, expires = NOW + YEAR) => ({
    subject: 'P1',
    capability: 'steward',
    effective_from_unix: effectiveFrom,
    auth_epoch: 3,
    expires_at_unix: expires,
    sole_steward_appointment: sole,
    granter_key_fpr: toHex(mine),
    subject_key_fpr: toHex(fpr(2)),
    root_pubkey_fpr: toHex(fpr(3)),
    bytes: toHex(
      grantBytes({
        organisation: 'O',
        rootPubkeyFpr: fpr(3),
        scope: '',
        subject: 'P1',
        subjectKeyFpr: fpr(2),
        capability: 'steward',
        granter: 'ME',
        granterKeyFpr: mine,
        effectiveFromUnix: effectiveFrom,
        expiresAtUnix: expires,
        soleSteward: sole,
        authEpoch: 3,
      }),
    ),
  });
  const propose = 'POST /organisations/O/stewards/propose';

  it('signs a sole appointment that waits a day, and says when it starts', async () => {
    answers[propose] = stewardProposal(true, NOW + DAY);
    answers['POST /organisations/O/stewards/sign'] = { needs_second: false };
    const made = await makeSteward('O', null, 'P1', true, NOW);
    expect(made).toEqual({ needsSecond: false, effectiveFromUnix: NOW + DAY });
    expect(signed.map((s) => s.path)).toEqual(['/organisations/O/stewards/propose', '/organisations/O/stewards/sign']);
  });

  it('refuses a sole appointment that starts at once: one signature would make a Steward', async () => {
    answers[propose] = stewardProposal(true, NOW);
    await expect(makeSteward('O', null, 'P1', true, NOW)).rejects.toThrow(/skips the wait/);
    expect(signed.map((s) => s.path)).toEqual(['/organisations/O/stewards/propose']);
  });

  it('refuses one needing a second Steward that starts later or earlier than now', async () => {
    answers[propose] = stewardProposal(false, NOW - DAY);
    await expect(makeSteward('O', null, 'P1', false, NOW)).rejects.toThrow(/skips the wait/);
  });

  it('refuses when the server’s answer is not what the page said before signing', async () => {
    answers[propose] = stewardProposal(false, NOW);
    await expect(makeSteward('O', null, 'P1', true, NOW)).rejects.toThrow(/needs a second Steward instead of waiting 24 hours/);
    expect(signed.map((s) => s.path)).toEqual(['/organisations/O/stewards/propose']);
  });

  it('refuses an expiry past a year', async () => {
    answers[propose] = stewardProposal(true, NOW + DAY, NOW + 2 * YEAR);
    await expect(makeSteward('O', null, 'P1', true, NOW)).rejects.toThrow(/outside a year/);
  });
});
