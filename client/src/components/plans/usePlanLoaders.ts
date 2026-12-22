// What the plan panel asks the server beside the design: what open orders hold (ADR-0084 decision 18), and open work
// in other designs on the plan's devices (sign-off r105 part 2). Without an organisation, neither is asked.
import { useMemo } from 'react';

import { ApiRefusal } from '../../api/errors';
import { closeFirmwareWindow, listFirmwareWindows, openFirmwareWindow } from '../../api/firmware';
import { fetchOrderHolds, type OrderHold } from '../../api/orders';
import { fetchPlanClashesElsewhere, type ClashesAnswer } from '../../api/workClashes';

/** A maintenance's firmware window (migration 0307): Start opens it, Done closes it. A refusal for lack of access is said, never swallowed. */
export interface FirmwareWindowCalls {
  /** Null when it worked or the server keeps no windows; else a sentence saying why a person's call was refused. */
  open(planId: string): Promise<string | null>;
  close(planId: string): Promise<string | null>;
  /** When the plan's window closes (unix seconds), or null when it is not open. */
  /** `'unknown'` when the server could not be read, which is not the same as no window. */
  closesAt(planId: string): Promise<number | null | 'unknown'>;
}

export interface PlanLoaders {
  firmwareWindow?: FirmwareWindowCalls;
  loadHolds?: () => Promise<readonly OrderHold[]>;
  loadElsewhere?: (planId: string) => Promise<ClashesAnswer>;
}

/** What Done says when some SCP/SFTP access would not end at once (its file will not go): nothing else is held up. */
export function stillEndingWords(count: number): string | null {
  if (count <= 0) return null;
  return `Done, and every link is void. SCP/SFTP access for ${count} ${count === 1 ? 'grant is' : 'grants are'} still ending: it is retried, and the plan keeps showing it with a button to try again.`;
}

export function usePlanLoaders(organisationId: string | null | undefined, designId: string | null | undefined): PlanLoaders {
  return useMemo(
    () =>
      organisationId
        ? {
            firmwareWindow: designId ? firmwareWindowCalls(organisationId, designId) : undefined,
            loadHolds: () => fetchOrderHolds(organisationId),
            loadElsewhere: designId ? (planId: string) => fetchPlanClashesElsewhere(organisationId, designId, planId) : undefined,
          }
        : {},
    [organisationId, designId],
  );
}

/** Said whenever the server did not do it, because a window left open stays open: lack of firmware access
 * (403), a server error or a lost connection. Only a 404 (a server with firmware off) is silent. */
function refusalWords(e: unknown, what: 'open' | 'close'): string | null {
  if (e instanceof ApiRefusal && e.status === 404) return null;
  const why =
    e instanceof ApiRefusal && e.status === 403
      ? 'you need firmware access on this folder'
      : e instanceof ApiRefusal && e.status >= 500
        ? 'the server had a problem'
        : e instanceof ApiRefusal
          ? 'the server refused it'
          : 'the server could not be reached';
  return what === 'close'
    ? `The firmware window could not be closed: ${why}. It stays open until it ends. Close it from the line above once that is fixed, or ask someone with access.`
    : `The firmware window could not be opened: ${why}. No firmware link can be given until it is open.`;
}

export function firmwareWindowCalls(organisationId: string, designId: string): FirmwareWindowCalls {
  return {
    open: (planId) => openFirmwareWindow(organisationId, designId, planId).then(() => null, (e: unknown) => refusalWords(e, 'open')),
    close: (planId) => closeFirmwareWindow(organisationId, designId, planId).then(
      (done) => stillEndingWords(done.sshStillEnding),
      (e: unknown) => refusalWords(e, 'close'),
    ),
    closesAt: (planId) =>
      listFirmwareWindows(organisationId, designId).then(
        (all) => all.find((w) => w.plan === planId)?.expiresAtUnix ?? null,
        // A server with firmware off has no windows; any other failure is "could not read", not "none".
        (e: unknown) => (e instanceof ApiRefusal && e.status === 404 ? null : ('unknown' as const)),
      ),
  };
}
