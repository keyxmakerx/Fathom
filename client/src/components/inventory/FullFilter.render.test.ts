import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { deriveNetworks } from '../../document/networks-derive';
import { viewOfAll } from '../../document/view';
import { buildSample, sample } from '../home/sampleNetwork';
import { VERDICT_WORDS } from '../trace/traceModel';
import { FullFilter } from './FullFilter';
import { FACETS, allColumns, deviceRows } from './kinds';
import { buildPlaceIndex } from './placeIndex';
import { buildRelateGraph } from './relate';
import { schemaFor } from './rowQuery';

const doc = buildSample(sample('home-lab'), new Map()).doc;
const view = viewOfAll(doc, []);
const idx = buildPlaceIndex(doc, view);
const devices = deviceRows(doc, view, [], idx);
const graph = buildRelateGraph({ view, idx, devices, networks: () => deriveNetworks(doc) });
const schema = schemaFor('devices', allColumns('devices', []), FACETS.devices ?? []);
const noop = () => {};

const render = (initial: string, canShareDesign = true) =>
  renderToStaticMarkup(
    createElement(FullFilter, { initial, graph, idx, schema, allowed: new Set(devices.map((d) => d.key)), canShareDesign, onClose: noop, onOpen: noop, onShowOnCanvas: noop, onSave: noop }),
  );

describe('the full-screen filter (d48)', () => {
  const html = render('path-to:192.168.30.21 role:switch group:rack');

  it('shows the start, the relation, the condition and the words', () => {
    expect(html).toContain('value="192.168.30.21"');
    expect(html).toContain('everything with a drawn path to it');
    expect(html).toContain('value="role"');
    expect(html).toContain('value="path-to:192.168.30.21 role:switch group:rack"');
  });

  it('lists the results grouped, with how the path runs and hops', () => {
    expect(html).toContain('2 devices</b> with a drawn path to 192.168.30.21 (camera-1)');
    expect(html).toContain('Rack 1 · 1');
    expect(html).toContain('No rack · 1');
    expect(html).toContain('1 → switch-1 → camera-1');
  });

  it('says policy is not judged, and never uses a verdict word as a conclusion', () => {
    expect(html).toContain('Firewall policy is not judged');
    const shown = html.replace(/Fathom never says permitted or denied/g, '').replace(/<[^>]+>/g, ' ');
    for (const w of VERDICT_WORDS) expect(shown.toLowerCase()).not.toMatch(new RegExp(`\\b${w}\\b`));
  });

  it('asks for a start when there is none', () => {
    expect(render('')).toContain('Start from an address, a VLAN, a device or a tag.');
  });
});
