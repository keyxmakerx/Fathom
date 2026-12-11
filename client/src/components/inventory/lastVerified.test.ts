import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { VerifiedView } from '../../api/counts';
import { closet } from '../verify/fixture';
import { allColumns, defaultColumnKeys, deviceRows, rackRows, type InvRow } from './kinds';
import { NEVER, verifiedMap, verifiedText, withVerified } from './lastVerified';
import { buildPlaceIndex } from './placeIndex';
import { filterRows, schemaFor } from './rowQuery';
import { sortRows } from './sorting';
import { StockPanel } from './StockPanel';
import { viewOfAll } from '../../document/view';

const c = closet();
const view = viewOfAll(c.doc, []);
const idx = buildPlaceIndex(c.doc, view);
const D = (iso: string): number => Date.parse(`${iso}T09:30:00Z`);

const seen = (node: string, iso: string, byName = 'Ann'): VerifiedView => ({ node, at: D(iso), by: `acct-${byName}`, byName });

const rowsOf = (map: ReturnType<typeof verifiedMap> | null) =>
  withVerified({ devices: deviceRows(c.doc, view, [], idx), racks: rackRows(c.doc, view, [], idx), cables: [] }, map);
const names = (rows: readonly InvRow[]) => rows.map((r) => r.cells.name).sort();
const devSchema = schemaFor('devices', allColumns('devices', []));
const rackSchema = schemaFor('racks', allColumns('racks', []));

describe('the Last verified column', () => {
  it('is offered on devices and racks, and is not a default column', () => {
    expect(allColumns('devices', []).map((x) => x.key)).toContain('verified');
    expect(allColumns('racks', []).map((x) => x.key)).toContain('verified');
    expect(allColumns('cables', []).map((x) => x.key)).not.toContain('verified');
    expect(defaultColumnKeys('devices', 'physical' as never)).not.toContain('verified');
    expect(allColumns('devices', []).find((x) => x.key === 'verified')).toMatchObject({ label: 'Last verified', editable: false, type: 'date' });
  });

  it('says the date and who for a device counted by its chassis, and Never for the rest', () => {
    const rows = rowsOf(verifiedMap([seen(c.chassis.a, '2026-11-30', 'Ann Alder')])).devices!;
    const cell = (name: string) => rows.find((r) => r.cells.name === name)!.cells.verified;
    expect(cell('sw-a')).toBe('2026-11-30 · Ann Alder');
    expect(cell('sw-b')).toBe('Never');
    expect(cell('fw-c')).toBe('Never');
  });

  it("a rack's own label counts for the rack", () => {
    const rows = rowsOf(verifiedMap([seen(c.racks.r1, '2026-11-02')])).racks!;
    expect(rows.find((r) => r.cells.name === 'R1')!.cells.verified).toBe('2026-11-02 · Ann');
    expect(rows.find((r) => r.cells.name === 'R2')!.cells.verified).toBe('Never');
  });

  it('is not laid over anything until the counts have loaded', () => {
    const before = rowsOf(null);
    expect(before.devices!.every((r) => r.cells.verified === undefined)).toBe(true);
    // A blank cell is not "never": with nothing read, verified:never lists nothing.
    expect(filterRows(before.devices!, devSchema, 'verified:never').rows).toEqual([]);
  });

  it('leaves the rows it is given alone', () => {
    const base = deviceRows(c.doc, view, [], idx);
    withVerified({ devices: base }, verifiedMap([seen(c.chassis.a, '2026-11-30')]));
    expect(base.every((r) => r.cells.verified === undefined)).toBe(true);
  });

  it('sorts never-verified first, then oldest to newest', () => {
    const rows = rowsOf(verifiedMap([seen(c.chassis.a, '2026-11-30'), seen(c.chassis.b, '2026-06-01')])).devices!;
    expect(sortRows(rows, [{ key: 'verified', dir: 'asc' }]).map((r) => r.cells.name)).toEqual(['fw-c', 'sw-b', 'sw-a']);
    expect(sortRows(rows, [{ key: 'verified', dir: 'desc' }]).map((r) => r.cells.name)).toEqual(['sw-a', 'sw-b', 'fw-c']);
  });
});

describe('filtering by Last verified', () => {
  const map = verifiedMap([seen(c.chassis.a, '2026-11-30'), seen(c.chassis.b, '2026-05-20')]);
  const devices = rowsOf(map).devices!;
  const ask = (q: string) => filterRows(devices, devSchema, q);

  it('verified:never lists exactly the devices no accepted count has seen', () => {
    expect(names(ask('verified:never').rows)).toEqual(['fw-c']);
    expect(ask('verified:never').parsed.errors).toEqual([]);
    expect(names(ask('-verified:never').rows)).toEqual(['sw-a', 'sw-b']);
    expect(names(ask('verified!=never').rows)).toEqual(['sw-a', 'sw-b']);
    expect(NEVER).toBe('never');
  });

  it('every device is either verified:never or seen, and nothing is both', () => {
    expect(names(ask('verified:never').rows).length + names(ask('verified!=never').rows).length).toBe(devices.length);
  });

  it('compares dates with the same operators as any date field', () => {
    expect(names(ask('verified<2026-06-01').rows)).toEqual(['sw-b']);
    expect(names(ask('verified<=2026-05-20').rows)).toEqual(['sw-b']);
    expect(names(ask('verified<2026-05-20').rows)).toEqual([]);
    expect(names(ask('verified>2026-06-01').rows)).toEqual(['sw-a']);
    expect(names(ask('verified>=2026-11-30').rows)).toEqual(['sw-a']);
    expect(names(ask('verified>=2026-05-01 verified<2026-12-01').rows)).toEqual(['sw-a', 'sw-b']);
  });

  it('a device never counted is neither before nor after a date; ask for both', () => {
    expect(names(ask('verified<2027-01-01').rows)).toEqual(['sw-a', 'sw-b']);
    expect(names(ask('(verified<2026-06-01 | verified:never)').rows)).toEqual(['fw-c', 'sw-b']);
  });

  it('takes a day, or part of one, with : and ~', () => {
    expect(names(ask('verified:2026-11-30').rows)).toEqual(['sw-a']);
    expect(names(ask('verified~2026-05').rows)).toEqual(['sw-b']);
  });

  it('turns a date that is not a date away by name, and keeps the rest', () => {
    const bad = ask('verified<last-week role:switch');
    expect(bad.parsed.errors[0]!.message).toMatch(/not a date/);
    expect(names(bad.rows)).toEqual(['sw-a', 'sw-b']);
    expect(ask('verified<2026-13-40').parsed.errors).toHaveLength(1);
    expect(ask('verified<5').parsed.errors).toHaveLength(1);
  });

  it('works on racks, and the time of day does not move the date', () => {
    const racks = rowsOf(verifiedMap([{ node: c.racks.r2, at: Date.parse('2026-11-30T23:59:59Z'), by: 'a', byName: 'Ann' }])).racks!;
    expect(names(filterRows(racks, rackSchema, 'verified:never').rows)).toEqual(['R1']);
    expect(names(filterRows(racks, rackSchema, 'verified>=2026-11-30 verified<2026-12-01').rows)).toEqual(['R2']);
  });

  it('is on the ? field list, with a date example', () => {
    const f = devSchema.fields.find((x) => x.key === 'verified');
    expect(f).toMatchObject({ label: 'Last verified', date: true });
  });
});

describe('verifiedText', () => {
  it('is the day in UTC and the name', () => {
    expect(verifiedText({ at: Date.parse('2026-11-30T23:30:00Z'), byName: 'Ann' })).toBe('2026-11-30 · Ann');
    expect(verifiedText(undefined)).toBe('Never');
  });
});

describe('stock items', () => {
  const panel = (verified: ReturnType<typeof verifiedMap> | null | undefined) =>
    renderToStaticMarkup(createElement(StockPanel, { doc: c.doc, canDraw: false, applyDocChange: () => undefined, redact: async (t: string) => t, verified }));

  it('say when and who beside each item, or Never', () => {
    const out = panel(verifiedMap([seen(c.stock.optic, '2026-11-30', 'Ann')]));
    expect(out).toContain('2026-11-30 · Ann');
    expect(out).toContain('Never');
    expect(out.match(/data-testid="stock-verified"/g)!.length).toBeGreaterThanOrEqual(2);
  });

  it('say nothing before the counts have loaded', () => {
    expect(panel(null)).not.toContain('stock-verified');
    expect(panel(undefined)).not.toContain('Never');
  });
});
