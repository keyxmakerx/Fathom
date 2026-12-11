// Sharing a scope with people already in the organisation (round 9 bundle 2).
// Wire shapes are `design_api.rs`'s "Sharing a scope" routes. The grant is signed
// here, with this browser's enrolled key: the server fixes the bytes first and
// re-derives every field of them when the signature comes back.

import { concatBytes, fromHex, lp, toHex, u32LE, u64LE, utf8 } from '../crypto/bytes';
import { exportPublicKeyRaw, getEnrolledKeyPair, signMessage } from '../crypto/keys';
import { getSession } from '../state/sessionState';
import { keySlot } from './constants';
import { grantBytes, keyFingerprint } from './grantBytes';
import { sameBytes } from './json';
import { signedFetch } from './signedFetch';

/** What a person can do at a scope. `steward` is shown, never handed out. */
export type Standing = 'steward' | 'firmware' | 'draw' | 'read' | null;
/** What the Share panel grants: View, Draw or Firmware (r95). */
export type ShareCapability = 'read' | 'draw' | 'firmware';
/** What the Share panel can set: one of those, or nothing of its own. */
export type ShareChoice = ShareCapability | 'none';

export interface AccessPerson {
  account: string;
  email: string;
  name: string;
  you: boolean;
  standing: Standing;
  /** The standing comes from a grant above this scope; changing it here would not change it. */
  inherited: boolean;
  /** Live View/Draw grants made exactly here. */
  direct: { grant: string; capability: ShareCapability }[];
}

/** This browser does not hold the signing key the grant needs. */
export class NoSigningKeyHere extends Error {
  constructor() {
    super('Sharing needs the browser you set up your signing key in.');
    this.name = 'NoSigningKeyHere';
  }
}

const base = (organisation: string, scope: string) =>
  `/organisations/${encodeURIComponent(organisation)}/scopes/${encodeURIComponent(scope)}`;

function parseJson(bytes: Uint8Array, what: string): Record<string, unknown> {
  try {
    const parsed: unknown = JSON.parse(new TextDecoder().decode(bytes));
    if (typeof parsed === 'object' && parsed !== null) return parsed as Record<string, unknown>;
  } catch {
    // falls through to the one error below
  }
  throw new Error(`malformed ${what} response`);
}

const standingOf = (value: unknown): Standing =>
  value === 'steward' || value === 'firmware' || value === 'draw' || value === 'read' ? value : null;

export function parseAccess(bytes: Uint8Array): AccessPerson[] {
  const people = parseJson(bytes, 'access').people;
  if (!Array.isArray(people)) throw new Error('malformed access response');
  return people.map((entry: unknown, i): AccessPerson => {
    const p = (entry ?? {}) as Record<string, unknown>;
    if (typeof p.account !== 'string' || typeof p.email !== 'string' || typeof p.name !== 'string') {
      throw new Error(`malformed access response: person ${i}`);
    }
    const direct = Array.isArray(p.direct) ? p.direct : [];
    return {
      account: p.account,
      email: p.email,
      name: p.name,
      you: p.you === true,
      standing: standingOf(p.capability),
      inherited: p.inherited === true,
      direct: direct.flatMap((g: unknown) => {
        const row = (g ?? {}) as Record<string, unknown>;
        return typeof row.grant === 'string' && (row.capability === 'read' || row.capability === 'draw' || row.capability === 'firmware')
          ? [{ grant: row.grant, capability: row.capability }]
          : [];
      }),
    };
  });
}

export async function fetchAccess(organisation: string, scope: string): Promise<AccessPerson[]> {
  return parseAccess(await signedFetch('GET', `${base(organisation, scope)}/access`));
}

async function enrolledPair(): Promise<CryptoKeyPair> {
  const session = getSession();
  const pair = session ? await getEnrolledKeyPair(keySlot(session.kind, session.address)) : null;
  if (!pair) throw new NoSigningKeyHere();
  return pair;
}

export async function signingKey(): Promise<CryptoKey> {
  return (await enrolledPair()).privateKey;
}

/** The fingerprint of this browser's enrolled key, which a grant signed here must name as its granter's. */
export async function ownKeyFingerprint(): Promise<Uint8Array> {
  return keyFingerprint(await exportPublicKeyRaw((await enrolledPair()).publicKey));
}

function text(record: Record<string, unknown>, key: string): string {
  const value = record[key];
  if (typeof value === 'string' || typeof value === 'number') return String(value);
  throw new Error(`malformed proposal: no ${key}`);
}

/** `authority::grant_bytes` for a View/Draw grant at a folder: `grantBytes`
 * (`./grantBytes.ts`) with no expiry and no sole-steward flag. */
export function shareGrantBytes(f: {
  organisation: string;
  rootPubkeyFpr: Uint8Array;
  scope: string;
  subject: string;
  subjectKeyFpr: Uint8Array;
  capability: ShareCapability;
  granter: string;
  granterKeyFpr: Uint8Array;
  effectiveFromUnix: number;
  authEpoch: number;
}): Uint8Array {
  return grantBytes({
    organisation: f.organisation,
    rootPubkeyFpr: f.rootPubkeyFpr,
    scope: f.scope,
    subject: f.subject,
    subjectKeyFpr: f.subjectKeyFpr,
    capability: f.capability,
    granter: f.granter,
    granterKeyFpr: f.granterKeyFpr,
    effectiveFromUnix: f.effectiveFromUnix,
    expiresAtUnix: 0,
    soleSteward: false,
    authEpoch: f.authEpoch,
  });
}

/** A proposal must name this browser's own key as the granter's, or nothing is signed. */
function requireOwnGranterKey(proposal: Record<string, unknown>, granterKeyFpr: Uint8Array): void {
  if (text(proposal, 'granter_key_fpr') !== toHex(granterKeyFpr)) {
    throw new Error('The server proposed a grant signed by a key that is not this browser’s, so it was not signed.');
  }
}

/** How long a Steward grant may last (`grants::STEWARD_GRANT_LIFETIME_SECONDS`) and the
 * sole-steward delay it must outlast (`grants::SOLE_STEWARD_DELAY_SECONDS`). */
export const STEWARD_LIFETIME_SECONDS = 365 * 24 * 60 * 60;
const SOLE_STEWARD_DELAY_SECONDS = 24 * 60 * 60;
/** How far the server's clock may be from this browser's for a time it asks us to sign. */
const SKEW_SECONDS = 300;

/** What making someone a Steward came to. */
export interface StewardMade {
  /** Another Steward must second it before it counts (Waiting for you). */
  needsSecond: boolean;
  /** When it starts: a day from now when you are the only Steward. */
  effectiveFromUnix: number;
}

/**
 * Make an existing member a Steward of `scope`, or of the whole organisation with `scope`
 * null (#50). The server picks the expiry (a year) and whether this is the sole-steward path
 * (a day's wait); the bytes are rebuilt here from the person, the place and those two
 * values, each checked, and nothing is signed unless they match.
 */
export async function makeSteward(
  organisation: string,
  scope: string | null,
  person: string,
  expectSole: boolean | null = null,
  nowUnix: number = Math.floor(Date.now() / 1000),
): Promise<StewardMade> {
  const key = await signingKey();
  const granter = getSession()?.accountId;
  if (!granter) throw new NoSigningKeyHere();
  const granterKeyFpr = await ownKeyFingerprint();
  const org = `/organisations/${encodeURIComponent(organisation)}`;
  const proposal = parseJson(
    await signedFetch('POST', `${org}/stewards/propose`, concatBytes(lp(utf8(toHex(granterKeyFpr))), lp(utf8(person)), lp(utf8(scope ?? '')))),
    'proposal',
  );
  requireOwnGranterKey(proposal, granterKeyFpr);
  const effectiveFromUnix = Number(text(proposal, 'effective_from_unix'));
  const authEpoch = Number(text(proposal, 'auth_epoch'));
  const expiresAtUnix = Number(text(proposal, 'expires_at_unix'));
  const sole = proposal.sole_steward_appointment === true;
  const refuse = (why: string): never => {
    throw new Error(`The server proposed a Steward grant that is not the one you chose (${why}), so it was not signed.`);
  };
  if (text(proposal, 'subject') !== person) refuse('another person');
  if (text(proposal, 'capability') !== 'steward') refuse('not a Steward');
  if (![effectiveFromUnix, authEpoch, expiresAtUnix].every(Number.isSafeInteger)) refuse('unreadable numbers');
  if (expiresAtUnix > nowUnix + STEWARD_LIFETIME_SECONDS + SKEW_SECONDS || expiresAtUnix <= nowUnix + SOLE_STEWARD_DELAY_SECONDS) refuse('an expiry outside a year');
  // The wait is what stands in for a second Steward, so its start is checked as closely as the
  // flag: a sole appointment starts a day from now, any other now. Without this a server could
  // propose a sole appointment that starts at once, and one signature would make a Steward.
  const startsIn = effectiveFromUnix - nowUnix;
  if (sole ? Math.abs(startsIn - SOLE_STEWARD_DELAY_SECONDS) > SKEW_SECONDS : Math.abs(startsIn) > SKEW_SECONDS) refuse('a start that skips the wait');
  // What the page told the person before they pressed sign: a day's wait, or a second Steward.
  if (expectSole !== null && expectSole !== sole) {
    throw new Error(
      sole
        ? 'The Stewards here changed since this page loaded: this now waits 24 hours instead of a second Steward. Nothing was signed; open the page again.'
        : 'The Stewards here changed since this page loaded: this now needs a second Steward instead of waiting 24 hours. Nothing was signed; open the page again.',
    );
  }
  const local = grantBytes({
    organisation,
    rootPubkeyFpr: fromHex(text(proposal, 'root_pubkey_fpr')),
    scope: scope ?? '',
    subject: person,
    subjectKeyFpr: fromHex(text(proposal, 'subject_key_fpr')),
    capability: 'steward',
    granter,
    granterKeyFpr,
    effectiveFromUnix,
    expiresAtUnix,
    soleSteward: sole,
    authEpoch,
  });
  if (!sameBytes(local, fromHex(text(proposal, 'bytes')))) refuse('different bytes');
  const signature = await signMessage(key, local);
  const answer = parseJson(
    await signedFetch(
      'POST',
      `${org}/stewards/sign`,
      concatBytes(
        lp(utf8(person)),
        lp(utf8(scope ?? '')),
        lp(utf8(String(effectiveFromUnix))),
        lp(utf8(String(authEpoch))),
        ...['granter_key_fpr', 'subject_key_fpr', 'root_pubkey_fpr'].map((f) => lp(utf8(text(proposal, f)))),
        lp(utf8(String(expiresAtUnix))),
        lp(utf8(sole ? '1' : '0')),
        lp(utf8(toHex(signature))),
      ),
    ),
    'steward',
  );
  return { needsSecond: answer.needs_second === true, effectiveFromUnix };
}

/** Give `person` View (`read`) or Draw at the scope: propose, sign, send. The
 * bytes signed are rebuilt here from the steward's own choice; a proposal whose
 * bytes differ is refused. */
export async function shareWith(
  organisation: string,
  scope: string,
  person: string,
  capability: ShareCapability,
): Promise<void> {
  const key = await signingKey();
  const granter = getSession()?.accountId;
  if (!granter) throw new NoSigningKeyHere();
  // Name this browser's own key: someone signed in on two browsers has a key in
  // each, and only this one can sign here.
  const granterKeyFpr = await ownKeyFingerprint();
  const proposal = parseJson(
    await signedFetch(
      'POST',
      `${base(organisation, scope)}/grants/propose`,
      concatBytes(lp(utf8(toHex(granterKeyFpr))), lp(utf8(person)), lp(utf8(capability))),
    ),
    'proposal',
  );
  requireOwnGranterKey(proposal, granterKeyFpr);
  const effectiveFromUnix = Number(text(proposal, 'effective_from_unix'));
  const authEpoch = Number(text(proposal, 'auth_epoch'));
  const local = shareGrantBytes({
    organisation,
    rootPubkeyFpr: fromHex(text(proposal, 'root_pubkey_fpr')),
    scope,
    subject: person,
    subjectKeyFpr: fromHex(text(proposal, 'subject_key_fpr')),
    capability,
    granter,
    granterKeyFpr: fromHex(text(proposal, 'granter_key_fpr')),
    effectiveFromUnix,
    authEpoch,
  });
  if (!Number.isSafeInteger(effectiveFromUnix) || !Number.isSafeInteger(authEpoch) || !sameBytes(local, fromHex(text(proposal, 'bytes')))) {
    throw new Error('The server proposed a grant that is not the one you chose, so it was not signed.');
  }
  const signature = await signMessage(key, local);
  await signedFetch(
    'POST',
    `${base(organisation, scope)}/grants/sign`,
    concatBytes(
      lp(utf8(person)),
      lp(utf8(capability)),
      lp(utf8(String(effectiveFromUnix))),
      lp(utf8(String(authEpoch))),
      ...['granter_key_fpr', 'subject_key_fpr', 'root_pubkey_fpr'].map((f) => lp(utf8(text(proposal, f)))),
      lp(utf8(toHex(signature))),
    ),
  );
}

/** Take back one grant made at this scope, or with `scope` null one made to the whole
 * organisation (#50). The bytes to sign must be a revocation of this grant, in this
 * organisation, at the time being sent. */
export async function stopSharing(
  organisation: string,
  scope: string | null,
  grant: string,
): Promise<{ takesEffectAtUnix: number | null; delayed: boolean }> {
  const key = await signingKey();
  const where = scope === null ? `/organisations/${encodeURIComponent(organisation)}` : base(organisation, scope);
  const path = `${where}/grants/${encodeURIComponent(grant)}/revoke`;
  const prepared = parseJson(await signedFetch('GET', path), 'revoke');
  const at = Number(text(prepared, 'at'));
  const bytes = fromHex(text(prepared, 'bytes'));
  // LP(tag) ‖ LP(organisation) ‖ LP(grant) ‖ LP(H(grant bytes), 32 bytes) ‖ u64(at): only the
  // hash is the server's to fill in, and `at` must be now, so a revocation cannot be backdated.
  const head = concatBytes(lp(utf8('fathom/grant/revoke/v1')), lp(utf8(organisation)), lp(utf8(grant)), u32LE(32));
  const tail = u64LE(at);
  const nowUnix = Math.floor(Date.now() / 1000);
  if (
    !Number.isSafeInteger(at) ||
    Math.abs(at - nowUnix) > SKEW_SECONDS ||
    bytes.length !== head.length + 32 + tail.length ||
    !sameBytes(bytes.subarray(0, head.length), head) ||
    !sameBytes(bytes.subarray(bytes.length - tail.length), tail)
  ) {
    throw new Error('The server asked for a signature on something other than this revocation, so it was not signed.');
  }
  const signature = await signMessage(key, bytes);
  const answer = parseJson(await signedFetch('POST', path, concatBytes(lp(utf8(String(at))), lp(utf8(toHex(signature))))), 'revoke');
  // Revoking another steward is signed now and takes effect a day later.
  return {
    takesEffectAtUnix: typeof answer.takes_effect_at_unix === 'number' ? answer.takes_effect_at_unix : null,
    delayed: answer.delayed === true,
  };
}

/** Make `person`'s own grants here exactly `choice`: drop the ones that differ, add the missing one. */
export async function setShare(organisation: string, scope: string, person: AccessPerson, choice: ShareChoice): Promise<void> {
  for (const g of person.direct) {
    if (g.capability !== choice) await stopSharing(organisation, scope, g.grant);
  }
  if (choice !== 'none' && !person.direct.some((g) => g.capability === choice)) {
    await shareWith(organisation, scope, person.account, choice);
  }
}
