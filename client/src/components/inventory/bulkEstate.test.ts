import { describe, expect, it } from 'vitest';

import { edgeKindOf, fieldValue } from '../../document/model';
import { viewOf } from '../../document/view';
import { bulkEstate } from './bulkEstate';
import { cableRows, deviceRows, portRows, rackRows } from './kinds';
import { buildPlaceIndex } from './placeIndex';

describe('the made-up estate', () => {
  it('reads back through the closet view with the counts it reports', () => {
    const e = bulkEstate({ scale: 0.05 });
    const view = viewOf(e.doc, []);
    const idx = buildPlaceIndex(e.doc, view);
    const devices = deviceRows(e.doc, view, [], idx);
    const ports = portRows(e.doc, view, idx, []);
    const cables = cableRows(e.doc, view, idx, []);
    const racks = rackRows(e.doc, view, [], idx);
    expect(devices.length).toBe(e.stats.devices);
    expect(ports.length).toBe(e.stats.ports);
    expect(cables.length).toBe(e.stats.cables);
    expect(racks.length).toBe(e.stats.racks);
    expect(devices.some((d) => d.cells.serial === e.known.serial)).toBe(true);
  });

  it('is repeatable', () => {
    const a = bulkEstate({ scale: 0.02, seed: 3 });
    const b = bulkEstate({ scale: 0.02, seed: 3 });
    expect(a.stats).toEqual(b.stats);
    expect(a.doc.nodes.length).toBe(b.doc.nodes.length);
  });
});

describe('one data hall per design (ADR-0074; #72, i72 plan fix 6)', () => {
  it('LON1 alone is one design of its own, still over the 800 devices where the canvas draws only what is on screen', () => {
    const hall = bulkEstate({ scale: 1.04, sites: ['LON1'] });
    expect(hall.stats.devices).toBeGreaterThan(800);
    expect(hall.stats.devices).toBeLessThan(bulkEstate({ scale: 1.04 }).stats.devices / 2);
    const said = JSON.stringify(hall.doc.nodes);
    expect(said).toContain('LON1-A01');
    for (const other of ['LON2-', 'MAN1-', 'BRS1-', 'EDI1-']) expect(said).not.toContain(other);
  });
});

describe('the made-up estate is clean data (#72): its own Checks find nothing wrong with it', () => {
  it('no port has more than one cable on it, at the bench size', () => {
    const e = bulkEstate({ scale: 1.04 });
    const ends = new Map<string, number>();
    for (const edge of e.doc.edges) if (edgeKindOf(edge.id) === 'Terminates') ends.set(edge.to, (ends.get(edge.to) ?? 0) + 1);
    expect(ends.size).toBeGreaterThan(5000);
    expect([...ends].filter(([, n]) => n > 1).length).toBe(0);
  });

  it('no fibre or direct-attach cable is plugged into an RJ45 port', () => {
    const e = bulkEstate({ scale: 1.04 });
    const said = (fields: Parameters<typeof fieldValue>[0], name: string) => JSON.stringify(fieldValue(fields, name) ?? null);
    const rj45 = new Set(e.doc.nodes.filter((n) => said(n.fields, 'PhysicalPort.connector').includes('rj45')).map((n) => n.id));
    const glass = new Set(e.doc.nodes.filter((n) => /mmf|smf|twinax/.test(said(n.fields, 'Cable.media'))).map((n) => n.id));
    expect(rj45.size).toBeGreaterThan(1000);
    expect(glass.size).toBeGreaterThan(500);
    const wrong = e.doc.edges.filter((edge) => edgeKindOf(edge.id) === 'Terminates' && glass.has(edge.from) && rj45.has(edge.to));
    expect(wrong.length).toBe(0);
  });
});
