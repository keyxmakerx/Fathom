// What the plan panel asks the server beside the design: what open orders hold (ADR-0084 decision 18), and open work
// in other designs on the plan's devices (sign-off r105 part 2). Without an organisation, neither is asked.
import { useMemo } from 'react';

import { closeFirmwareWindow, listFirmwareWindows, openFirmwareWindow } from '../../api/firmware';
import { fetchOrderHolds, type OrderHold } from '../../api/orders';
import { fetchPlanClashesElsewhere, type ClashesAnswer } from '../../api/workClashes';

/** A maintenance's firmware window (migration 0307): Start opens it, Done closes it. Every call is best effort. */
export interface FirmwareWindowCalls {
  open(planId: string): Promise<void>;
  close(planId: string): Promise<void>;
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

function firmwareWindowCalls(organisationId: string, designId: string): FirmwareWindowCalls {
  return {
    // A server with firmware off, or a person without `firmware` here, refuses: that is not a failure of Start.
    open: (planId) => openFirmwareWindow(organisationId, designId, planId).then(() => undefined, () => undefined),
    close: (planId) => closeFirmwareWindow(organisationId, designId, planId).then(() => undefined, () => undefined),
    closesAt: (planId) => listFirmwareWindows(organisationId, designId).then((all) => all.find((w) => w.plan === planId)?.expiresAtUnix ?? null, () => null),
  };
}
