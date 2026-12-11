// Turning Unsorted entries into things in the design (ADR-0094 decision 10; VER-5). Pure: the design in,
// the design out, as ONE undo step, through the ordinary document functions, so nothing new learns how
// to make a device or a spare (ADR-0046: one editor).
//
// - A device to place is Inventory's own "add a device" (`addThing`): a device on the canvas in no rack,
//   waiting to be placed; its chassis takes the serial. Its model is picked when it is placed, as for
//   any device added by name.
// - A spare (a whole device on the shelf) or a part (a card, optic, power supply, lead or other) is a
//   stock item (`addStock`), state spare, with its model, serial, store and bin. Many of the same model
//   are one call.
// - Each photo becomes a file on the thing's own "Photo" doc, as a device photo is (`useDocsApi.addPhoto`).
//   The bytes were already copied into the design's sealed files by the caller.
// - What a person typed on the phone (the entry's note) goes with it: a note on the device, the stock
//   item's own note field.
//
// When INV-3 lands (shipments), its `arriveAsDevice` and `receiveStock` take over the two halves here.

import { foldIntoOneBatch } from '../../document/bulk';
import { addDoc, addDocFile, PHOTO_TITLE } from '../../document/docs';
import { setChassisField } from '../../document/edit';
import { addNote } from '../../document/notes';
import { addStock, type StockPart } from '../../document/stock';
import type { Document } from '../../document/model';
import { addThing } from '../inventory/kinds';
import { pinOnCanvas } from '../racks/canvasSpots';

export type SortKind = 'device' | 'spare' | 'part';

/** What each kind is made with. A sort may mix kinds: three boxes can become one device and two spares
 * in one step. Store and bin are shared by the spares and parts. */
export interface SortTargets {
  device: { name: string };
  spare: { model: string };
  part: { part: Exclude<StockPart, 'device'>; model: string };
  storeId: string | null;
  bin: string;
}

/** A photo already stored in the design's sealed files. */
export interface StoredPhoto {
  name: string;
  size: number;
  fileId: string;
  sha256: string;
}

export interface SortRow {
  entryId: string;
  kind: SortKind;
  serial: string;
  note: string;
  photos: readonly StoredPhoto[];
}

export class SortRefusal extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'SortRefusal';
  }
}

/** The name for the i-th of n devices made at once: "edge" alone, or "edge-1", "edge-2"... */
export function nthName(name: string, i: number, n: number): string {
  const clean = name.trim();
  return n === 1 ? clean : `${clean}-${i + 1}`;
}

function addPhotos(doc: Document, ownerId: string, photos: readonly StoredPhoto[], actor: { actor?: string } | undefined): Document {
  if (photos.length === 0) return doc;
  const made = addDoc(doc, { kind: 'thing', id: ownerId }, { title: PHOTO_TITLE, body: '', how: 'typed' }, actor);
  let next = made.doc;
  for (const p of photos) {
    next = addDocFile(next, made.id, { name: p.name, size: p.size, media: 'image', checked: 'unread', removed: 0, fileId: p.fileId, sha256: p.sha256 }, actor);
  }
  return next;
}

/**
 * Makes one thing per row, each of its row's kind, as one undo step. Returns the design and, for each
 * entry, the node it became (a `device:` for a device to place, a `stock-item:` for a spare or part).
 * Throws a refusal in words.
 */
export function planSort(
  doc: Document,
  targets: SortTargets,
  rows: readonly SortRow[],
  premisesId: string | null,
  opts?: { actor?: string },
): { doc: Document; became: Map<string, string> } {
  if (rows.length === 0) throw new SortRefusal('Choose something to sort.');
  const actor = opts?.actor ? { actor: opts.actor } : undefined;
  const from = doc.batches.length;
  const became = new Map<string, string>();
  let next = doc;

  const devices = rows.filter((r) => r.kind === 'device');
  if (devices.length > 0) {
    if (targets.device.name.trim() === '') throw new SortRefusal('Give the device a name.');
    const chassis: string[] = [];
    devices.forEach((row, i) => {
      const made = addThing(next, 'devices', nthName(targets.device.name, i, devices.length), premisesId, { catalogue: [], defs: [], ...actor });
      next = made.doc;
      const { deviceId, chassisId } = made.row.ids;
      if (!deviceId || !chassisId) throw new SortRefusal('The device could not be made.');
      chassis.push(chassisId);
      if (row.serial.trim() !== '') next = setChassisField(next, chassisId, 'serial', row.serial.trim(), actor);
      if (row.note.trim() !== '') next = addNote(next, deviceId, { text: row.note.trim(), how: 'typed', ...actor });
      next = addPhotos(next, deviceId, row.photos, actor);
      became.set(row.entryId, deviceId);
    });
    // addThing already stood each on the canvas; this is a no-op for those, kept for any it could not.
    next = pinOnCanvas(next, chassis, actor);
  }

  const stock = rows.filter((r) => r.kind !== 'device');
  if (stock.length > 0) {
    const made = addStock(
      next,
      stock.map((row) => {
        const model = (row.kind === 'spare' ? targets.spare.model : targets.part.model).trim();
        return {
          part: row.kind === 'spare' ? ('device' as const) : targets.part.part,
          state: 'spare' as const,
          ...(model ? { model } : {}),
          ...(row.serial.trim() ? { serial: row.serial.trim() } : {}),
          ...(row.note.trim() ? { note: row.note.trim() } : {}),
          storeId: targets.storeId,
          ...(targets.bin.trim() ? { bin: targets.bin.trim() } : {}),
        };
      }),
      actor,
    );
    next = made.doc;
    stock.forEach((row, i) => {
      const id = made.ids[i]!;
      next = addPhotos(next, id, row.photos, actor);
      became.set(row.entryId, id);
    });
  }
  const label = rows.length === 1 ? 'sort from Unsorted' : `sort ${rows.length} from Unsorted`;
  return { doc: foldIntoOneBatch(next, from, label), became };
}
