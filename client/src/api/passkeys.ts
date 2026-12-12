/**
 * Passkeys beside the app code (ADR-0100): the Account page's list, add and remove, and the
 * sign-in step's assertion.
 *
 * The browser does the ceremony (`navigator.credentials`); the server checks every byte
 * (`webauthn.rs`). Nothing here parses CBOR or trusts `getPublicKey()`: the attestation object
 * goes up whole.
 */
import { concatBytes, fromBase64Url, lp, readLp, readU32LE, readU64LE, utf8 } from '../crypto/bytes';
import { signedFetch } from './signedFetch';

const decoder = new TextDecoder();

/** One passkey as the Account page lists it. */
export interface PasskeySummary {
  id: string;
  name: string;
  createdAtUnix: number;
  /** 0 when never used to sign in. */
  lastUsedAtUnix: number;
  /** A password manager may copy it to the owner's other devices (BE). */
  syncable: boolean;
  /** It is copied to other devices now (BS). */
  synced: boolean;
  userVerified: boolean;
}

export interface PasskeyList {
  /** Where passkeys are scoped; empty when the server has them off. */
  rpId: string;
  passkeys: PasskeySummary[];
}

/** Whether this browser can make and use passkeys at all. */
export function passkeysSupported(): boolean {
  return (
    typeof window !== 'undefined' &&
    typeof window.PublicKeyCredential !== 'undefined' &&
    typeof navigator !== 'undefined' &&
    typeof navigator.credentials?.create === 'function'
  );
}

/** `GET /credentials/passkeys`'s answer. Exported for its test. */
export function parsePasskeyList(bytes: Uint8Array): PasskeyList {
  const { value: rp, rest: afterRp } = readLp(bytes);
  const count = readU32LE(afterRp);
  let rest: Uint8Array = afterRp.slice(4);
  const passkeys: PasskeySummary[] = [];
  for (let i = 0; i < count; i += 1) {
    const { value: id, rest: a } = readLp(rest);
    const { value: name, rest: b } = readLp(a);
    const created = Number(readU64LE(b));
    const lastUsed = Number(readU64LE(b.slice(8)));
    const flags = readU32LE(b.slice(16));
    rest = b.slice(20);
    passkeys.push({
      id: decoder.decode(id),
      name: decoder.decode(name),
      createdAtUnix: created,
      lastUsedAtUnix: lastUsed,
      syncable: (flags & 1) !== 0,
      synced: (flags & 2) !== 0,
      userVerified: (flags & 4) !== 0,
    });
  }
  if (rest.length !== 0) throw new Error('malformed response: trailing bytes after the passkey list');
  return { rpId: decoder.decode(rp), passkeys };
}

export async function listPasskeys(): Promise<PasskeyList> {
  return parsePasskeyList(await signedFetch('GET', '/credentials/passkeys'));
}

interface Begun {
  challenge: Uint8Array;
  rpId: string;
  userHandle: Uint8Array;
  userName: string;
  exclude: Uint8Array[];
}

/** `POST /credentials/passkeys/begin`'s answer. Exported for its test. */
export function parseBegun(bytes: Uint8Array): Begun {
  const { value: challenge, rest: a } = readLp(bytes);
  const { value: rp, rest: b } = readLp(a);
  const { value: userHandle, rest: c } = readLp(b);
  const { value: userName, rest: d } = readLp(c);
  const count = readU32LE(d);
  let rest: Uint8Array = d.slice(4);
  const exclude: Uint8Array[] = [];
  for (let i = 0; i < count; i += 1) {
    const read = readLp(rest);
    exclude.push(read.value);
    rest = read.rest;
  }
  return { challenge, rpId: decoder.decode(rp), userHandle, userName: decoder.decode(userName), exclude };
}

/**
 * Add a passkey: the current password and code open the request (a new factor is asked for as
 * a new authenticator app is), the browser makes the credential, the server checks and keeps it
 * and signs out the account's other browsers. Throws the browser's own error when the person
 * cancels.
 */
export async function addPasskey(password: string, code: string, name: string): Promise<void> {
  const begun = parseBegun(
    await signedFetch(
      'POST',
      '/credentials/passkeys/begin',
      concatBytes(lp(utf8(password)), lp(utf8(code.trim()))),
    ),
  );
  const credential = (await navigator.credentials.create({
    publicKey: {
      challenge: begun.challenge as BufferSource,
      rp: { id: begun.rpId, name: 'Fathom' },
      user: { id: begun.userHandle as BufferSource, name: begun.userName, displayName: begun.userName },
      // ES256 only (admin design §15.4).
      pubKeyCredParams: [{ type: 'public-key', alg: -7 }],
      excludeCredentials: begun.exclude.map((id) => ({ type: 'public-key' as const, id: id as BufferSource })),
      authenticatorSelection: { residentKey: 'preferred', userVerification: 'preferred' },
      attestation: 'none',
      timeout: 300_000,
    },
  })) as PublicKeyCredential | null;
  if (!credential) throw new Error('No passkey was made.');
  const response = credential.response as AuthenticatorAttestationResponse;
  await signedFetch(
    'POST',
    '/credentials/passkeys/finish',
    concatBytes(
      lp(begun.challenge),
      lp(new Uint8Array(response.clientDataJSON)),
      lp(new Uint8Array(response.attestationObject)),
      lp(utf8(name.trim())),
    ),
  );
}

export async function removePasskey(id: string, code: string): Promise<void> {
  await signedFetch('POST', '/credentials/passkeys/remove', concatBytes(lp(utf8(id)), lp(utf8(code.trim()))));
}

/**
 * The passkey ids the sign-in probe lists after `second factor needed`: a line
 * `passkeys <b64url>,<b64url>`. Empty when the account has none or the line is absent
 * (an older server). Unparseable entries are dropped, never guessed at.
 */
export function passkeyIdsFromProbe(message: string): Uint8Array[] {
  const line = message.split('\n').find((l) => l.startsWith('passkeys '));
  if (!line) return [];
  const ids: Uint8Array[] = [];
  for (const part of line.slice('passkeys '.length).split(',')) {
    const trimmed = part.trim();
    if (!/^[A-Za-z0-9_-]+$/.test(trimmed)) continue;
    try {
      ids.push(fromBase64Url(trimmed));
    } catch {
      // dropped
    }
  }
  return ids;
}

/**
 * Ask the browser for an assertion over `challenge` with one of `ids`, and frame it as the
 * sign-in body's tenth field: `LP(credential_id) ‖ LP(clientDataJSON) ‖
 * LP(authenticatorData) ‖ LP(signature)`.
 */
export async function passkeyAssertion(ids: Uint8Array[], challenge: Uint8Array): Promise<Uint8Array> {
  const credential = (await navigator.credentials.get({
    publicKey: {
      challenge: challenge as BufferSource,
      allowCredentials: ids.map((id) => ({ type: 'public-key' as const, id: id as BufferSource })),
      userVerification: 'preferred',
      timeout: 120_000,
    },
  })) as PublicKeyCredential | null;
  if (!credential) throw new Error('No passkey was used.');
  const response = credential.response as AuthenticatorAssertionResponse;
  return concatBytes(
    lp(new Uint8Array(credential.rawId)),
    lp(new Uint8Array(response.clientDataJSON)),
    lp(new Uint8Array(response.authenticatorData)),
    lp(new Uint8Array(response.signature)),
  );
}
