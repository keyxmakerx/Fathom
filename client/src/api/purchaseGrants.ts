// Who can see purchases (ADR-0111 decision 2). A grant is a signed act, and ending one is
// another: the server fixes the bytes, this file rebuilds them from the person's own choice
// and refuses to sign if the two differ, as `teams.ts` does for a team act.

import { concatBytes, fromHex, lp, toHex, u32LE, u64LE, utf8 } from '../crypto/bytes';
import { signMessage } from '../crypto/keys';
import { getSession } from '../state/sessionState';
import { body } from './fieldDefinitions';
import { arrayOf, asRec, bool, int, jsonObject, oneOf, sameBytes, str, type Rec } from './json';
import type { Level } from './purchases';
import { NoSigningKeyHere, ownKeyFingerprint, signingKey } from './share';
import { signedFetch } from './signedFetch';

export type SubjectSort = 'person' | 'team';

/** In the one order the signed text uses. */
export const LEVEL_ORDER: readonly Level[] = ['receive', 'read', 'edit'];

export const levelText = (level: readonly Level[]): string => LEVEL_ORDER.filter((l) => level.includes(l)).join(',');

export interface GrantMember {
  account: string;
  name: string;
  /** The act that added them, which a team's grant covers or does not. */
  act: string;
  covered: boolean;
}

/** One subject's newest row. */
export interface Grant {
  act: string;
  subject: string;
  sort: SubjectSort;
  name: string;
  level: Level[];
  /** Unix seconds, or 0 for no end. */
  ends: number;
  signedBy: string;
  at: number;
  /** Its signature and its signer's authority check now. */
  counts: boolean;
  ended: boolean;
  members: GrantMember[];
}

const base = (organisation: string) => `/organisations/${encodeURIComponent(organisation)}/purchase-grants`;

function levelList(v: unknown, what: string): Level[] {
  if (!Array.isArray(v)) throw new Error(`malformed ${what} response: no level`);
  return v.map((l) => {
    if (!(LEVEL_ORDER as readonly unknown[]).includes(l)) throw new Error(`malformed ${what} response: bad level`);
    return l as Level;
  });
}

export function parseGrants(bytes: Uint8Array): Grant[] {
  const r = jsonObject(bytes, 'grants');
  return arrayOf(r, 'grants', 'grants').map((entry, i) => {
    const what = `grant ${i}`;
    const g = asRec(entry, what);
    return {
      act: str(g, 'act', what),
      subject: str(g, 'subject', what),
      sort: oneOf(g, 'sort', ['person', 'team'] as const, what),
      name: str(g, 'name', what),
      level: levelList(g.level, what),
      ends: int(g, 'ends', what),
      signedBy: str(g, 'signedBy', what),
      at: int(g, 'at', what),
      counts: bool(g, 'counts', what),
      ended: bool(g, 'ended', what),
      members: arrayOf(g, 'members', what).map((m, j) => {
        const who = asRec(m, `${what} member ${j}`);
        return { account: str(who, 'account', what), name: str(who, 'name', what), act: str(who, 'act', what), covered: bool(who, 'covered', what) };
      }),
    };
  });
}

/** The members of a team holding Receive whose membership its grant does not cover (decision 2.3). */
export function uncoveredMembers(grants: readonly Grant[], team: string): ReadonlySet<string> {
  const g = grants.find((x) => x.sort === 'team' && x.subject === team);
  if (!g || !g.level.includes('receive') || !g.counts || g.ended) return new Set();
  return new Set(g.members.filter((m) => !m.covered).map((m) => m.account));
}

export async function fetchGrants(organisation: string): Promise<Grant[]> {
  return parseGrants(await signedFetch('GET', base(organisation)));
}

/** `authority::purchase_grant_bytes`, pinned by the same vectors as `tests/authority_vectors.rs`. */
export function purchaseGrantBytes(f: {
  organisation: string;
  rootPubkeyFpr: Uint8Array;
  actId: string;
  subject: string;
  sort: SubjectSort;
  level: string;
  /** Unix seconds, or 0. */
  ends: number;
  signer: string;
  signerKeyFpr: Uint8Array;
  atUnix: number;
  authEpoch: number;
  /** A team's only: the membership acts it covers, sorted. */
  covers: readonly string[];
}): Uint8Array {
  return concatBytes(
    lp(utf8('fathom/purchase/grant/v1')),
    lp(utf8(f.organisation)),
    lp(f.rootPubkeyFpr),
    lp(utf8(f.actId)),
    lp(utf8(f.subject)),
    lp(utf8(f.sort)),
    lp(utf8(f.level)),
    u64LE(f.ends),
    lp(utf8(f.signer)),
    lp(f.signerKeyFpr),
    u64LE(f.atUnix),
    u32LE(f.authEpoch),
    ...(f.sort === 'team' ? [u32LE(f.covers.length), ...f.covers.map((id) => lp(utf8(id)))] : []),
  );
}

export interface GrantChoice {
  subject: string;
  sort: SubjectSort;
  /** Empty takes access away. */
  level: Level[];
  ends: number;
  /** For a team: the `member_add` acts the Steward was shown. */
  covers: string[];
}

const REFUSED = 'The server proposed a change that is not the one you chose, so it was not signed.';

const listOf = (v: unknown): string[] | null => (Array.isArray(v) && v.every((x) => typeof x === 'string') ? (v as string[]) : null);
const sameList = (a: string[] | null, b: readonly string[]): boolean => a !== null && a.length === b.length && a.every((x, i) => x === b[i]);

/** Propose, check, sign with this browser's key, send. Answers the act's id. */
export async function signPurchaseGrant(organisation: string, choice: GrantChoice): Promise<string> {
  const key = await signingKey();
  const signer = getSession()?.accountId;
  if (!signer) throw new NoSigningKeyHere();
  const keyFpr = await ownKeyFingerprint();
  const level = LEVEL_ORDER.filter((l) => choice.level.includes(l));
  const covers = [...choice.covers].sort();
  const request = { subject: choice.subject, sort: choice.sort, level, ends: choice.ends, covers, key: toHex(keyFpr) };
  const proposal: Rec = jsonObject(await signedFetch('POST', `${base(organisation)}/propose`, body(request)), 'proposal');
  if (
    proposal.subject !== choice.subject ||
    proposal.sort !== choice.sort ||
    !sameList(listOf(proposal.level), level) ||
    proposal.ends !== choice.ends ||
    !sameList(listOf(proposal.covers), covers) ||
    proposal.signer !== signer ||
    proposal.signer_key_fpr !== toHex(keyFpr)
  ) {
    throw new Error(REFUSED);
  }
  const local = purchaseGrantBytes({
    organisation,
    rootPubkeyFpr: fromHex(str(proposal, 'root_fpr', 'proposal')),
    actId: str(proposal, 'act_id', 'proposal'),
    subject: choice.subject,
    sort: choice.sort,
    level: levelText(level),
    ends: choice.ends,
    signer,
    signerKeyFpr: keyFpr,
    atUnix: int(proposal, 'at', 'proposal'),
    authEpoch: int(proposal, 'auth_epoch', 'proposal'),
    covers,
  });
  if (!sameBytes(local, fromHex(str(proposal, 'bytes', 'proposal')))) throw new Error('The server proposed bytes that are not the change you chose, so they were not signed.');
  const signature = await signMessage(key, local);
  const back = {
    act_id: proposal.act_id,
    subject: choice.subject,
    sort: choice.sort,
    level,
    ends: choice.ends,
    covers,
    signer,
    signer_key_fpr: toHex(keyFpr),
    at: proposal.at,
    auth_epoch: proposal.auth_epoch,
    root_fpr: proposal.root_fpr,
    signature: toHex(signature),
  };
  const answer = jsonObject(await signedFetch('POST', `${base(organisation)}/sign`, body(back)), 'sign');
  return str(answer, 'act', 'sign');
}
