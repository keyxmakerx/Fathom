// Where a thing is, for lists whose rows are about things rather than being them (Docs, Maintenance; #375).
// Pure: it reads the place index the device, rack, cable and port lists are built from, so Where hides a doc or a
// plan exactly when it would hide the thing itself.

import type { Document } from '../../document/model';
import { canvasSelectionOf } from '../phone/scan';
import type { Place, PlaceIndex } from './placeIndex';

/** The places of a thing by its design id: a device, its chassis, a rack, a cable (both ends) or a port. Empty
 * when the thing is gone, unplaced, or not something with a place. */
export type PlacesOf = (id: string) => Place[];

export function placesFinder(doc: Document, idx: PlaceIndex): PlacesOf {
  let cableEnds: Map<string, Place[]> | null = null;
  const ofCable = (id: string): Place[] => {
    if (cableEnds === null) {
      cableEnds = new Map();
      for (const p of idx.ports) {
        if (p.cableId === null || p.place === null) continue;
        const list = cableEnds.get(p.cableId);
        if (list) list.push(p.place);
        else cableEnds.set(p.cableId, [p.place]);
      }
    }
    return cableEnds.get(id) ?? [];
  };
  return (id) => {
    const sel = canvasSelectionOf(doc, id);
    if (sel === null) return [];
    if (sel.kind === 'rack') {
      const p = idx.racks.get(sel.id);
      return p ? [p] : [];
    }
    if (sel.kind === 'cable') return ofCable(sel.id);
    if (sel.kind === 'port') {
      const p = idx.portById.get(sel.id)?.place;
      return p ? [p] : [];
    }
    const p = idx.hosts.get(sel.id);
    return p ? [p] : [];
  };
}

/** Each place once, by rack and unit. */
export function uniquePlaces(places: readonly Place[]): Place[] {
  const seen = new Map<string, Place>();
  for (const p of places) seen.set(`${p.site}\u0000${p.row}\u0000${p.rackId}\u0000${p.u ?? ''}`, p);
  return [...seen.values()];
}
