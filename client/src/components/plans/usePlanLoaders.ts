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
  closesAt(planId: string): Promise<number | null>;
}

export interface PlanLoaders {
  firmwareWindow?: FirmwareWindowCalls;
  loadHolds?: () => Promise<readonly OrderHold[]>;
  loadElsewhere?: (planId: string) => Promise<ClashesAnswer>;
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

/** A person without `firmware` here is refused (403): that must be said, because a window left open stays open. */
function refusalWords(e: unknown, what: 'open' | 'close'): string | null {
  if (e instanceof ApiRefusal && e.status === 403) {
    return what === 'close'
      ? 'The firmware window could not be closed: you need firmware access on this folder. It stays open until it ends. Ask someone with access to close it.'
      : 'The firmware window could not be opened: you need firmware access on this folder. No firmware link can be given until someone with access opens it.';
  }
  // A server with firmware off answers 404; anything else is a failure to reach it, which the page already shows.
  return null;
}

export function firmwareWindowCalls(organisationId: string, designId: string): FirmwareWindowCalls {
  return {
    open: (planId) => openFirmwareWindow(organisationId, designId, planId).then(() => null, (e: unknown) => refusalWords(e, 'open')),
    close: (planId) => closeFirmwareWindow(organisationId, designId, planId).then(() => null, (e: unknown) => refusalWords(e, 'close')),
    closesAt: (planId) => listFirmwareWindows(organisationId, designId).then((all) => all.find((w) => w.plan === planId)?.expiresAtUnix ?? null, () => null),
  };
}
