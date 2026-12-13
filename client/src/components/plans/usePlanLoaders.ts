// What the plan panel asks the server beside the design: what open orders hold (ADR-0084 decision 18), and open work
// in other designs on the plan's devices (sign-off r105 part 2). Without an organisation, neither is asked.
import { useMemo } from 'react';

import { fetchOrderHolds, type OrderHold } from '../../api/orders';
import { fetchPlanClashesElsewhere, type ClashesAnswer } from '../../api/workClashes';

export interface PlanLoaders {
  loadHolds?: () => Promise<readonly OrderHold[]>;
  loadElsewhere?: (planId: string) => Promise<ClashesAnswer>;
}

export function usePlanLoaders(organisationId: string | null | undefined, designId: string | null | undefined): PlanLoaders {
  return useMemo(
    () =>
      organisationId
        ? {
            loadHolds: () => fetchOrderHolds(organisationId),
            loadElsewhere: designId ? (planId: string) => fetchPlanClashesElsewhere(organisationId, designId, planId) : undefined,
          }
        : {},
    [organisationId, designId],
  );
}
