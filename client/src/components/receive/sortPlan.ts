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
// - A row from a purchase (ADR-0111 decision 7) is a device or a stock item made with the id the server
//   claimed for it. Only its model or part number, serial and condition go in, with the store and bin chosen
//   here: never a supplier, a PO number, a slip number, a price or a purchase id (decision 6). Where the person
//   said it is something already drawn as on order or in transit, that item ends in the same step and its
//   place, name and note come over (7.9).
//
// - A row that came in against an order (VER-6: Shipments' "Scan serials as they come off") is that order
//   arriving, through Shipments' own verbs (ADR-0096): `arriveAsDevice` for a device to place, `receiveStock`
//   for a spare or part, one off the order with its serial, into the store and bin. The order's model and
//   part go with it. A row whose order has already all arrived, or was removed, is made as any other row.

import { foldIntoOneBatch } from '../../document/bulk';
import { addDoc, addDocFile, PHOTO_TITLE } from '../../document/docs';
import { createSketchDevice } from '../../document/commands';
import { setChassisField, setDeviceField } from '../../document/edit';
import { addNote } from '../../document/notes';
import {
  addStock,
  arriveAsDevice,
  describeBox,
  endOrdered,
  listStock,
  receiveStock,
  setStockItem,
  stockItem,
  type Condition,
  type NewStock,
  type StockItemView,
  type StockPart,
} from '../../document/stock';
import { viewOf } from '../../document/view';
import type { Document } from '../../document/model';
import { addThing } from '../inventory/kinds';
import { openCanvasSpots, pinOnCanvas } from '../racks/canvasSpots';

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
  /** The order it came in against, a `stock-item:` id, or null. */
  order?: string | null;
  /** Set for a unit from a purchase. */
  purchase?: RowPurchase;
}

export interface RowPurchase {
  /** The id the server claimed: the stock item's, or the chassis of a device. */
  node: string;
  /** The model and the supplier's part number, as the line has them. Either may be empty. */
  model: string;
  part: string;
  condition: Condition | null;
  /** What sort of part, when the row is a part. */
  sort?: Exclude<StockPart, 'device'>;
  /** The drawn item on order or in transit that the person said this is, or null. */
  ordered: string | null;
}

/** The label of a change that placed something from a purchase, so that undoing it can be told apart. */
export const placingLabel = (n: number): string => (n === 1 ? 'place from a purchase' : `place ${n} from a purchase`);
export const isPlacingLabel = (label: string): boolean => /^place( \d+)? from a purchase$/.test(label);

const ONE_WORD = /^[\x21-\x7e]{1,120}$/;

/** A line's words as the design can hold them: a model is one word, and words that are not go in the name. */
export function modelWords(p: { model: string; part: string }): { model?: string; name?: string } {
  const [model, part] = [p.model.trim(), p.part.trim()];
  if (ONE_WORD.test(model)) return { model };
  if (ONE_WORD.test(part)) return { model: part };
  const words = (model || part).slice(0, 120).trim();
  return words ? { name: words } : {};
}

export class SortRefusal extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'SortRefusal';
  }
}

/** A part from a purchase never takes a sort nobody said. */
function boughtSort(bought: RowPurchase): Exclude<StockPart, 'device'> {
  if (bought.sort === undefined) throw new SortRefusal('Say what part it is.');
  return bought.sort;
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

  // An order still waiting for this row: on order or in transit, with one left for it.
  const ordered = (row: SortRow, device: boolean): string | null => {
    if (row.purchase || !row.order) return null;
    const item = stockItem(next, row.order);
    if (!item || (item.state !== 'on_order' && item.state !== 'in_transit')) return null;
    return device && item.part !== 'device' ? null : item.id;
  };

  // What was drawn as coming and is one of these ends first, so that its serial is free. Its words are read
  // before it goes.
  const drawn = new Map<string, StockItemView>();
  const ends = new Map<string, number>();
  for (const row of rows) {
    const ordered = row.purchase?.ordered;
    if (!ordered) continue;
    const item = stockItem(doc, ordered);
    if (!item || (item.state !== 'on_order' && item.state !== 'in_transit') || (row.kind === 'device' && item.part !== 'device')) {
      throw new SortRefusal('What was on order has changed. Answer again whether this is it.');
    }
    drawn.set(row.entryId, item);
    ends.set(item.id, (ends.get(item.id) ?? 0) + 1);
  }
  for (const [item, n] of ends) next = endOrdered(next, item, n, actor);

  const devices = rows.filter((r) => r.kind === 'device');
  if (devices.length > 0) {
    if (targets.device.name.trim() === '') throw new SortRefusal('Give the device a name.');
    const chassis: string[] = [];
    devices.forEach((row, i) => {
      const name = nthName(targets.device.name, i, devices.length);
      const order = ordered(row, true);
      const bought = row.purchase;
      let deviceId: string | undefined;
      let chassisId: string | undefined;
      if (bought) {
        const had = new Set(next.nodes.map((n) => n.id));
        next = createSketchDevice(next, { hostname: name, chassisId: bought.node, ...actor });
        deviceId = next.nodes.find((n) => !had.has(n.id) && n.id.startsWith('device:'))?.id;
        chassisId = bought.node;
        const was = drawn.get(row.entryId);
        next = describeBox(next, chassisId, { model: modelWords(bought).model, condition: bought.condition, warrantyEnd: was?.warrantyEnd }, actor);
        if (was?.note && deviceId) next = addNote(next, deviceId, { text: was.note, how: 'typed', ...actor });
      } else if (order) {
        const spot = openCanvasSpots(viewOf(next, []), 1)[0] ?? { x: 0, y: 0 };
        const arrived = arriveAsDevice(next, order, spot, actor);
        next = setDeviceField(arrived.doc, arrived.deviceId, 'hostname', name, actor);
        ({ deviceId, chassisId } = arrived);
      } else {
        const made = addThing(next, 'devices', name, premisesId, { catalogue: [], defs: [], ...actor });
        next = made.doc;
        ({ deviceId, chassisId } = made.row.ids);
      }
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

  // Rows from an order arrive one at a time off it, with their serial; the rest are added below.
  const fromOrder = rows.filter((r) => r.kind !== 'device' && ordered(r, false) !== null);
  for (const row of fromOrder) {
    const order = ordered(row, false);
    if (!order) continue; // that order ran out on an earlier row
    const had = new Set(listStock(next).map((i) => i.id));
    next = receiveStock(next, order, { storeId: targets.storeId, bin: targets.bin.trim() || null, count: 1, ...(row.serial.trim() ? { serial: row.serial.trim() } : {}) }, actor);
    const id = listStock(next).find((i) => !had.has(i.id))?.id ?? order;
    if (row.note.trim() !== '') next = setStockItem(next, id, { note: row.note.trim() }, actor);
    next = addPhotos(next, id, row.photos, actor);
    became.set(row.entryId, id);
  }

  const stock = rows.filter((r) => r.kind !== 'device' && !became.has(r.entryId));
  if (stock.length > 0) {
    const made = addStock(
      next,
      stock.map((row): NewStock => {
        const bought = row.purchase;
        const was = drawn.get(row.entryId);
        const typed = (row.kind === 'spare' ? targets.spare.model : targets.part.model).trim();
        const words = bought ? modelWords(bought) : {};
        const model = words.model ?? (words.name ? '' : typed);
        const name = was?.name ?? words.name;
        const storeId = was?.storeId ?? targets.storeId;
        const bin = was?.bin ?? targets.bin.trim();
        const note = was?.note ?? row.note.trim();
        return {
          ...(bought ? { id: bought.node } : {}),
          part: was?.part ?? (row.kind === 'spare' ? ('device' as const) : bought ? boughtSort(bought) : targets.part.part),
          state: 'spare',
          ...(model ? { model } : was?.model ? { model: was.model } : {}),
          ...(name ? { name } : {}),
          ...(row.serial.trim() ? { serial: row.serial.trim() } : {}),
          ...(bought?.condition ? { condition: bought.condition } : {}),
          ...(was?.optic ? { optic: was.optic } : {}),
          ...(was?.warrantyEnd ? { warrantyEnd: was.warrantyEnd } : {}),
          ...(note ? { note } : {}),
          storeId,
          ...(bin ? { bin } : {}),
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
  const label = rows.some((r) => r.purchase)
    ? placingLabel(rows.length)
    : rows.length === 1
      ? 'sort from Unsorted'
      : `sort ${rows.length} from Unsorted`;
  return { doc: foldIntoOneBatch(next, from, label), became };
}
