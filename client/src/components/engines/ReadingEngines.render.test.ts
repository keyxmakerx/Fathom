import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { parseDesignEngines } from '../../api/engines';
import { ReadingEnginesView, readingLine, standing } from './ReadingEnginesSheet';

// Reading engines (ADR-0044 Rule 4, second half). The JSON is the shape `engine_pins.rs::page` answers.

const enc = new TextEncoder();
const bytes = (v: unknown) => enc.encode(JSON.stringify(v));

const juniper = {
  engine: 'juniper',
  name: 'Juniper Junos',
  version: 1,
  platforms: ['junos-srx', 'junos-ex'],
  trust: 'unsigned',
  author: null,
  fingerprint: null,
  newest: 2,
  pinned: 1,
  held: true,
  moved: null,
  offer: {
    reads_more: { count: 3, named: ['junos-srx: system ntp boot-server $', 'junos-ex: vlans $ vlan-id $', 'junos-ex: vlans $ description $'] },
    reads_fewer: { count: 0, named: [] },
  },
  pinned_by: 'Dee',
  pinned_at_unix: 1797000000,
};

const mikrotik = {
  engine: 'mikrotik',
  name: 'MikroTik RouterOS',
  version: 4,
  platforms: ['routeros'],
  trust: 'unsigned',
  author: null,
  fingerprint: null,
  newest: 4,
  pinned: 3,
  held: false,
  moved: 'version 4 destroys secrets version 3 does not, and a design never redacts less than the newest',
};

function page(steward: boolean, engines: unknown[] = [juniper, mikrotik]) {
  return parseDesignEngines(
    bytes({
      engines,
      dictionaries: [
        { platform: 'junos-srx', engine: 'juniper', version: 1, floor: false, files: [{ name: 'a.yaml', source: 'x' }] },
        { platform: 'routeros', engine: 'mikrotik', version: 4, floor: false, files: [{ name: 'a.yaml', source: 'x' }] },
        { platform: 'eos', engine: 'arista', floor: true, files: [{ name: 'a.yaml', source: 'x' }] },
      ],
      steward,
    }),
  );
}

function render(steward: boolean) {
  return renderToStaticMarkup(createElement(ReadingEnginesView, { page: page(steward), problem: null, busy: null, onMove: () => {} }));
}

describe('Reading engines', () => {
  it('reads the page, with each engine’s pin and the offer', () => {
    const p = page(true);
    expect(p.steward).toBe(true);
    expect(p.engines[0]).toMatchObject({ engine: 'juniper', version: 1, newest: 2, pinned: 1, held: true, pinnedBy: 'Dee' });
    expect(p.engines[0].offer?.readsMore.count).toBe(3);
    expect(p.engines[1]).toMatchObject({ held: false, offer: null });
    expect(p.dictionaries.map((d) => [d.platform, d.version, d.floor])).toEqual([
      ['junos-srx', 1, false],
      ['routeros', 4, false],
      ['eos', undefined, true],
    ]);
  });

  it('says where each engine stands', () => {
    const [held, moved] = page(false).engines;
    expect(standing(held)).toBe('Reads with version 1. Version 2 is installed.');
    expect(standing(moved)).toContain('It read with version 3 before: version 4 destroys secrets');
    expect(standing({ ...held, held: false, pinned: null, version: 2 })).toContain('Not pinned yet');
  });

  it('offers a Steward the newest, with what it would change, and tells anyone else who can', () => {
    const steward = render(true);
    expect(steward).toContain('Read with version 2');
    expect(steward).toContain('reads 3 kinds of statement this one does not');
    expect(steward).toContain('junos-ex: vlans $ vlan-id $');
    expect(steward).toContain('Set by Dee');
    const reader = render(false);
    expect(reader).not.toContain('Read with version 2');
    expect(reader).toContain('A Steward can move this design to version 2.');
  });

  it('says nothing more on the paste card unless the design is held or moving', () => {
    const p = page(false);
    expect(readingLine(p.dictionaries, p, 'junos-srx')).toContain('Read with Juniper Junos version 1, the version this design keeps');
    expect(readingLine(p.dictionaries, p, 'routeros')).toContain('read with version 3 before, and moves to 4 with this paste');
    expect(readingLine(p.dictionaries, p, 'eos')).toBeNull();
    const current = page(false, [{ ...juniper, version: 2, pinned: 2, held: false, offer: null }]);
    expect(readingLine(current.dictionaries, current, 'junos-srx')).toBeNull();
    expect(readingLine(p.dictionaries, null, 'junos-srx')).toBeNull();
  });
});
