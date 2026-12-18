// The Docs and Maintenance kinds (#375): their rows, built only from what the design holds, and where a row opens.
// A doc opens in the Docs panel beside the list, as the panel's own list opens it; a plan opens in its plan panel
// on the canvas, as the Work tab opens one.

import { useContext, useMemo } from 'react';
import type { Document } from '../../document/model';
import { DocsContext } from '../docs/context';
import type { Mirror } from '../../engine/mirror';
import { WorkPlaceContext, useDesignWork } from '../work/WorkFields';
import { docsRows, type NameOf } from './docsRows';
import type { InvRow, Kind } from './kinds';
import { maintenanceRows } from './planRows';
import type { PlaceIndex } from './placeIndex';
import { placesFinder } from './thingPlaces';
import { usePlanClashes } from './usePlanClashes';

export interface WorkKinds {
  docs: InvRow[];
  maintenance: InvRow[];
  /** Opens the row where it lives; false when this kind's rows open as Inventory pages. */
  open: (kind: Kind, row: InvRow) => boolean;
}

export function useWorkKinds(opts: {
  doc: Document | null;
  placeIdx: PlaceIndex;
  kind: Kind;
  withMirror: () => Promise<Mirror>;
  onOpenPlan?: (planId: string) => void;
  /** Names for things the design leaves unnamed (an unlabelled cable). */
  nameOf?: NameOf;
}): WorkKinds {
  const { doc, placeIdx, kind, withMirror, onOpenPlan, nameOf } = opts;
  const docsApi = useContext(DocsContext);
  const workPlace = useContext(WorkPlaceContext);
  const shown = kind === 'maintenance';
  // Names for "Assigned to" come from the server; asked only while the list is shown.
  const { work } = useDesignWork(shown ? workPlace : null, null);
  const clashes = usePlanClashes(withMirror, doc, shown);
  const placesOf = useMemo(() => (doc ? placesFinder(doc, placeIdx) : null), [doc, placeIdx]);
  const docs = useMemo(() => (doc && placesOf ? docsRows(doc, placesOf, nameOf) : []), [doc, placesOf, nameOf]);
  const people = work?.people ?? null;
  const maintenance = useMemo(() => (doc && placesOf ? maintenanceRows(doc, { placesOf, people, clashes }) : []), [doc, placesOf, people, clashes]);
  const open = (k: Kind, row: InvRow): boolean => {
    if (k === 'docs' && docsApi) {
      docsApi.open({ kind: 'doc', id: row.key, from: 'list' });
      return true;
    }
    if (k === 'maintenance' && onOpenPlan) {
      onOpenPlan(row.key);
      return true;
    }
    return false;
  };
  return { docs, maintenance, open };
}
