/**
 * `POST /session/challenge`: one place for the exchange every sign-in path makes.
 *
 * Body `LP(principal_kind) ‖ LP(principal) ‖ LP(session_pubkey)`; answer
 * `LP(nonce) ‖ LP(deployment_id)`. A refused challenge throws the server's
 * refusal (`errors.ts`). Used by `auth.ts` (sign-in), `credentials.ts` (fresh
 * evidence for a browser key) and `placement.ts` (the operator plane).
 */
import { concatBytes, lp, readLp, utf8 } from '../crypto/bytes';
import { refusalFrom } from './errors';

export interface IssuedChallenge {
  readonly nonce: Uint8Array;
  readonly deploymentId: string;
}

export async function requestChallenge(
  kind: string,
  principal: string,
  sessionPubkey: Uint8Array,
): Promise<IssuedChallenge> {
  const body = concatBytes(lp(utf8(kind)), lp(utf8(principal)), lp(sessionPubkey));
  const response = await fetch('/session/challenge', { method: 'POST', body: body as BodyInit });
  if (!response.ok) {
    throw await refusalFrom(response);
  }
  const bytes = new Uint8Array(await response.arrayBuffer());
  const { value: nonce, rest } = readLp(bytes);
  const { value: deployment } = readLp(rest);
  return { nonce, deploymentId: new TextDecoder().decode(deployment) };
}
