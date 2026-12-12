// UI review r1 (ui-r1-editor-lens): Inventory's page for a device is the canvas panel at full width, with the
// same six tabs in the same order (Docs joined with #59); the name comes first and "Plugged into" heads the Ports tab.

import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { EditorActions } from '../drawing/contract';
import { ItemPage } from './ItemPage';
import { buildPlaceIndex } from './placeIndex';
import { buildEstate } from './testFixture';

const estate = buildEstate({
  racks: [{ label: 'R1' }],
  devices: [
    { name: 'sw-1', rack: 'R1', u: 10, ports: { prefix: 'p', first: 1, last: 4 } },
    { name: 'srv-1', rack: 'R1', u: 5, ports: { prefix: 'e', first: 1, last: 2 } },
  ],
  cables: [{ from: ['sw-1', 'p1'], to: ['srv-1', 'e1'], label: 'uplink' }],
});
const chassisId = estate.chassis['sw-1']!;
const actions: EditorActions = { notesOf: () => [] };

function render(tab: string) {
  return renderToStaticMarkup(
    createElement(ItemPage, {
      doc: estate.doc,
      view: estate.view,
      selection: { kind: 'chassis', id: chassisId },
      ownerId: null,
      title: 'sw-1',
      actions,
      palette: [],
      accountId: null,
      onShowOnCanvas: () => {},
      idx: buildPlaceIndex(estate.doc, estate.view),
      tab,
      onTab: () => {},
    }),
  );
}

const tabWords = (html: string) => [...html.matchAll(/role="tab"[^>]*>([A-Za-z]+)/g)].map((m) => m[1]);

describe("Inventory's device page is the canvas panel (ui-r1-editor-lens)", () => {
  it('has the same six tabs as the canvas panel, in the same order', () => {
    expect(tabWords(render(''))).toEqual(['Details', 'Ports', 'Logins', 'Notes', 'Docs', 'History']);
  });

  it('opens on Details from an empty address tab, and on the tab the address names', () => {
    expect(render('')).toMatch(/role="tab"[^>]*aria-selected="true"[^>]*>Details/);
    expect(render('ports')).toMatch(/role="tab"[^>]*aria-selected="true"[^>]*>Ports/);
    expect(render('history')).toMatch(/role="tab"[^>]*aria-selected="true"[^>]*>History/);
  });

  it('puts the name first and "Plugged into" inside the Ports tab, not above the device', () => {
    const html = render('');
    const name = html.indexOf('inv-page__title');
    const plugged = html.indexOf('Plugged into');
    const portsPanel = html.indexOf('-ports-panel"', html.indexOf('role="tabpanel"'));
    expect(name).toBeGreaterThan(-1);
    expect(plugged).toBeGreaterThan(name);
    expect(plugged).toBeGreaterThan(portsPanel);
  });

  it('counts the ports on the Ports tab', () => {
    expect(render('')).toMatch(/>Ports <span class="drawing-tabs__count">4<\/span>/);
  });
});
