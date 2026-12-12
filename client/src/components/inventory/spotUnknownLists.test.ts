// #295: a device in a known rack at an unknown unit still shows everywhere a rack's devices are listed:
// the Parts list, the cut sheet and the rack print.
import { describe, expect, it } from 'vitest';

import type { CatalogueModel } from '../../api/catalogue';
import { fitCard } from '../../document/cards';
import { createRack, mountSpotUnknown, placeChassis } from '../../document/commands';
import { edgesIn, emptyDocument, formatNodeId, type Document } from '../../document/model';
import { newUlid } from '../../document/ulid';
import { viewOf } from '../../document/view';
import { buildCutSheet } from '../../print/cutSheet';
import { buildPrintJob } from '../../print/printJob';
import { partRows } from './kinds';
import { buildPlaceIndex } from './placeIndex';

const NOW = 1_700_000_000_000;

const MODEL: CatalogueModel = {
  vendor: 'juniper',
  model: 'MX204',
  rackUnits: 1,
  reviewedBy: 'reviewer',
  source: { cite: 'cite', readOn: '2026-09-14' },
  psuSlots: [],
  faceplates: [{ face: 'front', portCount: 1, ports: [{ kind: 'SFP+', number: 0, uplink: false, row: 'single', column: 0, groupGapBefore: false }] }],
};

/** R1 with one device at U12 and one whose spot is unknown, each with a card. */
function estate(): Document {
  const premisesId = formatNodeId('Premises', newUlid(NOW));
  const base: Document = {
    ...emptyDocument(),
    nodes: [{ id: premisesId, existence: newUlid(NOW), fields: { 'Premises.label': { presence: 'set', prov: newUlid(NOW), value: 'HQ' } } }],
  };
  const withRack = createRack(base, premisesId, { label: 'R1', heightU: 42, unitNumbering: 'ascending', now: NOW });
  const rackId = withRack.nodes.find((n) => n.id !== premisesId)!.id;
  let doc = placeChassis(withRack, rackId, MODEL, 12, 'front', { now: NOW });
  const known = edgesIn(doc, rackId, 'MountedIn')[0]!.from;
  doc = placeChassis(doc, rackId, MODEL, 20, 'front', { now: NOW + 1 });
  const lost = edgesIn(doc, rackId, 'MountedIn').find((e) => e.from !== known && e.absentSince === undefined)!.from;
  doc = mountSpotUnknown(doc, lost, rackId, 1, { now: NOW + 2 });
  doc = fitCard(doc, known, '0', { model: 'MPC-10G', serial: 'CARD-KNOWN' });
  doc = fitCard(doc, lost, '0', { model: 'MPC-10G', serial: 'CARD-LOST' });
  return doc;
}

describe('a spot-unknown device in the lists (#295)', () => {
  it('its card is in the Parts list, in its rack with no unit', () => {
    const doc = estate();
    const view = viewOf(doc, [MODEL]);
    expect(view.racks[0]!.spotUnknown).toHaveLength(1);
    const rows = partRows(doc, view, buildPlaceIndex(doc, view));
    const lost = rows.find((r) => r.cells.serial === 'CARD-LOST');
    expect(lost).toBeDefined();
    expect(lost!.cells.where).toContain('R1');
    expect(lost!.cells.where).not.toMatch(/U\d/);
    expect(rows.some((r) => r.cells.serial === 'CARD-KNOWN')).toBe(true);
  });

  it('is on the cut sheet, its place saying spot unknown', () => {
    const doc = estate();
    const devices = buildCutSheet(doc, viewOf(doc, [MODEL]));
    expect(devices.map((d) => d.placement)).toEqual(['Rack R1 · U12', 'Rack R1 · spot unknown']);
  });

  it('is a row of the rack print, last, and counted in its heading', () => {
    const doc = estate();
    const view = viewOf(doc, [MODEL]);
    const job = buildPrintJob({
      sections: new Set(['racks']),
      extra: {},
      racks: view.racks,
      cables: [],
      cutSheetDevices: [],
      options: { rackScope: 'all', paper: 'A4', cables: 'none', hideSensitive: false, blackAndWhite: false },
      meta: { designName: 'D', path: 'HQ', printedBy: 'Sam', printedAt: new Date(NOW) },
    });
    const sheet = job.sheets[0]!;
    if (sheet.kind !== 'rack') throw new Error('expected a rack sheet');
    const filled = sheet.deviceRows.filter((r) => r.model !== '—' || r.name !== '—');
    expect(filled.at(-1)!.unit).toBe('spot unknown');
    expect(sheet.heading.detail).toContain('2 devices');
    // The elevation draws only devices at a unit.
    expect(sheet.chassis).toHaveLength(1);
  });
});
