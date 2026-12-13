// The Admin console rework's calls (ADR-0108; crates/fathom-server/src/admin_console.rs).
//
// - `GET  /admin/pending`: operator requests and settings changes still open, and new admins
//   whose setup code is waiting to be handed over.
// - Signing as the second admin goes through the routes that already existed
//   (`/admin/operators/{id}/second`, `/admin/settings/{id}/second`), each with an assertion by
//   this browser's operator key over the bytes `operators.rs` defines.
// - `POST /admin/operators/{id}/cancel` and `POST /admin/operators/{operator}/setup-code`.

import { concatBytes, fromHex, lp, utf8 } from '../crypto/bytes';
import { parseInvitationAnswer, type Invitation } from './console';
import { arrayOf, asRec, bool, int, jsonObject, optStr, str } from './json';
import { deploymentId, signOperatorAssertion } from './placement';
import { signedFetch } from './signedFetch';

export interface PendingOperator {
  id: string;
  displayName: string;
  address: string;
  requestedBy: string;
  requestedAtUnix: number;
  effectiveAtUnix: number;
  secondedBy: string | null;
  /** Nothing happens until a second admin signs. */
  needsSecond: boolean;
  /** This admin may sign it now (the server's answer, from the seconder rule). */
  youMaySign: boolean;
}

export interface PendingSetting {
  id: string;
  key: string;
  requestedBy: string;
  effectiveAtUnix: number;
  secondedBy: string | null;
  needsSecond: boolean;
  youMaySign: boolean;
  valueDigest: Uint8Array;
  /** What it sets, in words, without its secret. Empty when the server has no reader for it. */
  summary: string;
}

export interface WaitingSeat {
  operator: string;
  displayName: string;
  address: string;
  requestedBy: string;
  youMayHandOver: boolean;
}

export interface ConsolePending {
  operators: PendingOperator[];
  settings: PendingSetting[];
  seats: WaitingSeat[];
}

const WHAT = 'pending';

export function parsePending(bytes: Uint8Array): ConsolePending {
  const root = jsonObject(bytes, WHAT);
  return {
    operators: arrayOf(root, 'operators', WHAT).map((v) => {
      const r = asRec(v, WHAT);
      return {
        id: str(r, 'id', WHAT),
        displayName: str(r, 'displayName', WHAT),
        address: str(r, 'address', WHAT),
        requestedBy: str(r, 'requestedBy', WHAT),
        requestedAtUnix: int(r, 'requestedAt', WHAT),
        effectiveAtUnix: int(r, 'effectiveAt', WHAT),
        secondedBy: optStr(r, 'secondedBy', WHAT),
        needsSecond: bool(r, 'needsSecond', WHAT),
        youMaySign: bool(r, 'youMaySign', WHAT),
      };
    }),
    settings: arrayOf(root, 'settings', WHAT).map((v) => {
      const r = asRec(v, WHAT);
      return {
        id: str(r, 'id', WHAT),
        key: str(r, 'key', WHAT),
        requestedBy: str(r, 'requestedBy', WHAT),
        effectiveAtUnix: int(r, 'effectiveAt', WHAT),
        secondedBy: optStr(r, 'secondedBy', WHAT),
        needsSecond: bool(r, 'needsSecond', WHAT),
        youMaySign: bool(r, 'youMaySign', WHAT),
        valueDigest: fromHex(str(r, 'valueDigest', WHAT)),
        summary: str(r, 'summary', WHAT),
      };
    }),
    seats: arrayOf(root, 'seats', WHAT).map((v) => {
      const r = asRec(v, WHAT);
      return {
        operator: str(r, 'operator', WHAT),
        displayName: str(r, 'displayName', WHAT),
        address: str(r, 'address', WHAT),
        requestedBy: str(r, 'requestedBy', WHAT),
        youMayHandOver: bool(r, 'youMayHandOver', WHAT),
      };
    }),
  };
}

export async function fetchPending(): Promise<ConsolePending> {
  return parsePending(await signedFetch('GET', '/admin/pending'));
}

/** `operators::operator_second_bytes`: `LP(tag) ‖ LP(deployment) ‖ LP(operator) ‖ LP(request) ‖
 * LP(display_name)`. */
export function operatorSecondBytes(deployment: string, operator: string, requestId: string, displayName: string): Uint8Array {
  return concatBytes(
    lp(utf8('fathom/site/operator/second/v1')),
    lp(utf8(deployment)),
    lp(utf8(operator)),
    lp(utf8(requestId)),
    lp(utf8(displayName)),
  );
}

/** `operators::setting_second_bytes`: `LP(tag) ‖ LP(deployment) ‖ LP(operator) ‖ LP(change) ‖
 * LP(key) ‖ LP(value_digest)`. */
export function settingSecondBytes(
  deployment: string,
  operator: string,
  changeId: string,
  key: string,
  valueDigest: Uint8Array,
): Uint8Array {
  return concatBytes(
    lp(utf8('fathom/site/setting/second/v1')),
    lp(utf8(deployment)),
    lp(utf8(operator)),
    lp(utf8(changeId)),
    lp(utf8(key)),
    lp(valueDigest),
  );
}

export async function signOperatorRequest(actingOperatorId: string, request: PendingOperator): Promise<void> {
  const deployment = await deploymentId(actingOperatorId);
  const assertion = await signOperatorAssertion(
    actingOperatorId,
    operatorSecondBytes(deployment, actingOperatorId, request.id, request.displayName),
  );
  await signedFetch('POST', `/admin/operators/${encodeURIComponent(request.id)}/second`, lp(assertion));
}

export async function signSettingChange(actingOperatorId: string, change: PendingSetting): Promise<void> {
  const deployment = await deploymentId(actingOperatorId);
  const assertion = await signOperatorAssertion(
    actingOperatorId,
    settingSecondBytes(deployment, actingOperatorId, change.id, change.key, change.valueDigest),
  );
  await signedFetch('POST', `/admin/settings/${encodeURIComponent(change.id)}/second`, lp(assertion));
}

export async function cancelOperatorRequest(requestId: string): Promise<void> {
  await signedFetch('POST', `/admin/operators/${encodeURIComponent(requestId)}/cancel`);
}

export async function cancelSettingChange(changeId: string): Promise<void> {
  await signedFetch('POST', `/admin/settings/${encodeURIComponent(changeId)}/cancel`);
}

/** A new admin's setup code, answered once (`admin::invitation_response`'s shape). */
export async function handOverSetupCode(operator: string): Promise<Invitation> {
  return parseInvitationAnswer(await signedFetch('POST', `/admin/operators/${encodeURIComponent(operator)}/setup-code`));
}
