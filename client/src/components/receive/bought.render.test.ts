// What a unit from a purchase is chosen as in the sort panel, and what it is then recorded as.
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { listStock } from '../../document/stock';
import { closet } from '../verify/fixture';
import { boughtKind } from './boughtKind';
import { SortPanel, type SortEntry } from './SortPanel';
import { planSort, type RowPurchase, type SortRow, type SortTargets } from './sortPlan';

const c = closet();
const catalogue = [{ model: 'EX4100-48P' }];
const bought = (id: string, model: string, part = ''): SortEntry => ({ id, read: `DEMO-${id}`, photos: 0, order: null, purchase: { model, part } });
const panel = (...entries: SortEntry[]) =>
  renderToStaticMarkup(createElement(SortPanel, { doc: c.doc, entries, catalogue, busy: false, onSort: () => {}, onCancel: () => {} }));
const selected = (html: string, label: string) => new RegExp(`aria-label="${label}"[^>]*>(?:(?!</select>).)*?<option value="([^"]*)"[^>]*selected=""`).exec(html)?.[1];
const button = (html: string) => /<button type="submit"[^>]*>[^<]*<\/button>/.exec(html)![0];
const checked = (html: string) => [...html.matchAll(/<input type="radio"[^>]*checked=""[^>]*value="([^"]*)"|<input type="radio"[^>]*value="([^"]*)"[^>]*checked=""/g)].map((m) => m[1] ?? m[2]);

describe('what a model is known to be', () => {
  it('a catalogue model or part number is a whole device; optics, supplies and leads are parts; the rest is not known', () => {
    expect(boughtKind({ model: 'ex4100-48p', part: '' }, catalogue)).toEqual({ kind: 'spare' });
    expect(boughtKind({ model: '', part: 'EX4100-48P' }, catalogue)).toEqual({ kind: 'spare' });
    expect(boughtKind({ model: 'SFP-10G-SR', part: '' }, catalogue)).toEqual({ kind: 'part', sort: 'optic' });
    expect(boughtKind({ model: 'PWR-715WAC', part: '' }, catalogue)).toEqual({ kind: 'part', sort: 'power_supply' });
    expect(boughtKind({ model: 'EX2300-24P', part: '' }, catalogue)).toBeNull();
    expect(boughtKind({ model: '', part: '' }, catalogue)).toBeNull();
  });
});

describe('the sort panel on units from a purchase', () => {
  it('chooses nothing for a model it does not know, and waits', () => {
    const html = panel(bought('a', 'EX2300-24P'));
    expect(checked(html)).toEqual([]);
    expect(html).toContain('Choose what it is.');
    expect(button(html)).toContain('disabled');
    expect(button(html)).toContain('Put it in');
  });

  it('chooses for each row only what it knows: a switch and an optic in one slip', () => {
    const html = panel(bought('a', 'EX4100-48P'), bought('b', 'SFP-10G-SR'), bought('c', 'EX2300-24P'));
    expect(selected(html, 'What EX4100-48P DEMO-a becomes')).toBe('spare');
    expect(selected(html, 'What SFP-10G-SR DEMO-b becomes')).toBe('part');
    expect(selected(html, 'What part SFP-10G-SR DEMO-b is')).toBe('optic');
    expect(selected(html, 'What EX2300-24P DEMO-c becomes')).toBe('');
    expect(button(html)).toContain('disabled');
  });

  it('is ready when it knows them all', () => {
    const html = panel(bought('a', 'SFP-10G-SR'));
    expect(checked(html)).toEqual(['part']);
    expect(button(html)).not.toContain('disabled');
    expect(button(html)).toContain('Add 1 part');
  });

  it('still starts anything else as a spare', () => {
    const html = panel({ id: 'e', read: 'FOC1', photos: 0, order: null });
    expect(checked(html)).toEqual(['spare']);
    expect(button(html)).not.toContain('disabled');
  });
});

describe('placing a part from a purchase', () => {
  const targets: SortTargets = { device: { name: '' }, spare: { model: '' }, part: { part: 'optic', model: '' }, storeId: null, bin: '' };
  const row = (sort?: RowPurchase['sort']): SortRow => ({
    entryId: 'u',
    kind: 'part',
    serial: 'DEMO-P1',
    note: '',
    photos: [],
    purchase: { node: `stock-item:${'0'.repeat(26)}`, model: 'PWR-715WAC', part: '', condition: null, ordered: null, ...(sort ? { sort } : {}) },
  });

  it('records the sort its row says, not the one for other parts', () => {
    const made = planSort(c.doc, targets, [row('power_supply')], c.premises);
    expect(listStock(made.doc).find((i) => i.serial === 'DEMO-P1')?.part).toBe('power_supply');
  });

  it('records none that nobody said', () => {
    expect(() => planSort(c.doc, targets, [row()], c.premises)).toThrow('Say what part it is.');
  });
});
