import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { ClosetView, EditorActions } from './contract';
import {
  EditorFor,
  addSketchPortChange,
  addSketchPortRangeChange,
  createShelfChange,
  createSurfaceChange,
  duplicateDeviceChange,
  moveToRackChange,
  moveToShelfChange,
  moveToSurfaceChange,
  removeSketchPortChange,
} from './Editor';

// Render-to-string smoke tests only, per the Popover precedent
// (`components/shell/Popover.render.test.ts`): no DOM testing library is
// installed, so interaction (the click-to-select, click-to-edit state
// machine `Editor.tsx`'s `EditableValue` holds) is not exercised, only
// markup shape — the idle state's rendered value, placeholder and marks.

const NOOP_ACTIONS: EditorActions = { onEdit: () => {} };

const VIEW: ClosetView = {
  premisesId: 'closet-1',
  unplaced: [], free: [], lines: [], labels: [],
  cables: [],
  rows: [],
  surfaces: [],
  racks: [
    {
      id: 'rack-1',
      label: 'A-04',
      heightU: 42,
      unitNumbering: 'bottom-up',
      row: null,
      bay: null,
      freeRuns: [{ fromU: 1, toU: 10 }],
      shelves: [],
      chassis: [
        {
          id: 'chassis-1',
          deviceId: 'device-1',
          hostname: 'core-01',
          model: 'EX4300-48P',
          vendor: 'juniper',
          positionU: 38,
          heightU: 1,
          face: 'front',
          ports: [
            {
              id: 'port-1',
              label: '0',
              connector: 'RJ45',
              row: 0,
              column: 0,
              role: null,
              face: 'front',
              uplink: false,
              cable: null,
              passThroughId: null,
            },
          ],
          role: 'switch',
          managementAddress: '10.10.0.2',
          serial: 'SN-0042',
          psuInlets: [],
          singleFed: false,
          oneFitted: false,
          placement: { kind: 'rack', rackId: 'rack-1', positionU: 38, face: 'front' },
          sketch: false,
        },
      ],
    },
  ],
};

const BARE_VIEW: ClosetView = {
  premisesId: 'closet-1',
  unplaced: [], free: [], lines: [], labels: [],
  cables: [],
  rows: [],
  surfaces: [],
  racks: [
    {
      id: 'rack-1',
      label: 'A-04',
      heightU: 42,
      unitNumbering: 'bottom-up',
      row: null,
      bay: null,
      freeRuns: [{ fromU: 1, toU: 10 }],
      shelves: [],
      chassis: [
        {
          id: 'chassis-1',
          deviceId: 'device-1',
          hostname: '',
          model: 'EX4300-48P',
          vendor: 'juniper',
          positionU: 38,
          heightU: 1,
          face: 'front',
          ports: [],
          role: null,
          managementAddress: null,
          serial: null,
          psuInlets: [],
          singleFed: false,
          oneFitted: false,
          placement: { kind: 'rack', rackId: 'rack-1', positionU: 38, face: 'front' },
          sketch: false,
        },
      ],
    },
  ],
};

const SKETCH_VIEW: ClosetView = {
  premisesId: 'closet-1',
  unplaced: [], free: [], lines: [], labels: [],
  cables: [],
  rows: [],
  surfaces: [
    { id: 'surface-1', label: 'West wall', form: 'wall', widthMm: 3000, heightMm: 2400, fixtures: [] },
  ],
  racks: [
    {
      id: 'rack-1',
      label: 'A-04',
      heightU: 42,
      unitNumbering: 'bottom-up',
      row: null,
      bay: null,
      freeRuns: [{ fromU: 1, toU: 42 }],
      shelves: [{ id: 'shelf-1', label: 'shelf-a01', positionU: 20, heightU: 2, occupants: [] }],
      chassis: [
        {
          id: 'chassis-2',
          deviceId: 'device-2',
          hostname: 'nuc-01',
          model: '',
          vendor: '',
          positionU: 30,
          heightU: 1,
          face: 'front',
          ports: [
            {
              id: 'port-2',
              label: 'eth0',
              connector: 'rj45',
              row: 0,
              column: 0,
              role: null,
              face: 'front',
              uplink: false,
              cable: null,
              passThroughId: null,
            },
          ],
          role: null,
          managementAddress: null,
          serial: null,
          psuInlets: [],
          singleFed: false,
          oneFitted: false,
          placement: { kind: 'rack', rackId: 'rack-1', positionU: 30, face: 'front' },
          sketch: true,
        },
      ],
    },
  ],
};

// ADR-0051 §1/§2, A shelf occupant and a
// surface fixture (a board included), each with its own port, so
// `EditorFor`'s new `'occupant'`/`'fixture'` selection kinds — and a port
// selected on either place — have something real to render.
const PLACES_VIEW: ClosetView = {
  premisesId: 'closet-1',
  unplaced: [], free: [], lines: [], labels: [],
  cables: [],
  rows: [],
  surfaces: [
    {
      id: 'surface-1',
      label: 'West wall',
      form: 'wall',
      widthMm: 3000,
      heightMm: 2400,
      fixtures: [
        {
          id: 'outlet-1',
          kind: 'passive',
          label: 'outlet-w1',
          model: null,
          form: 'outlet',
          xMm: 300,
          yMm: 1200,
          ports: [
            { id: 'outlet-port-1', label: '1', connector: 'rj45', row: 0, column: 0, uplink: false, role: null, face: 'front', passThroughId: null, cable: null },
          ],
          psuInlets: [],
          fixtures: [],
        },
        {
          id: 'board-1',
          kind: 'passive',
          label: 'BOARD-W1',
          model: 'plywood 1200x900',
          form: 'board',
          xMm: 150,
          yMm: 900,
          ports: [],
          psuInlets: [],
          fixtures: [
            {
              id: 'nid-1',
              kind: 'passive',
              label: 'nid-01',
              model: 'carrier demarc',
              form: null,
              xMm: 100,
              yMm: 50,
              ports: [
                { id: 'nid-port-1', label: 'demarc', connector: 'lc', row: 0, column: 0, uplink: false, role: null, face: 'front', passThroughId: null, cable: null },
              ],
              psuInlets: [],
              fixtures: [],
            },
          ],
        },
      ],
    },
  ],
  racks: [
    {
      id: 'rack-1',
      label: 'A-01',
      heightU: 42,
      unitNumbering: 'bottom-up',
      row: null,
      bay: null,
      freeRuns: [{ fromU: 1, toU: 42 }],
      shelves: [
        {
          id: 'shelf-1',
          label: 'shelf-a01',
          positionU: 20,
          heightU: 2,
          occupants: [
            {
              id: 'nuc-1',
              kind: 'chassis',
              label: 'nuc-01',
              model: null,
              slot: 1,
              sketch: true,
              ports: [
                { id: 'nuc-port-1', label: 'eth0', connector: 'rj45', row: 0, column: 0, uplink: false, role: null, face: 'front', passThroughId: null, cable: null },
              ],
            },
          ],
        },
      ],
      chassis: [],
    },
  ],
};

describe('EditorFor', () => {
  it('lists the ids a panel holds on its root, so a live notice lands only on the right device', () => {
    const chassis = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-1' }, VIEW, NOOP_ACTIONS) as never);
    expect(chassis).toMatch(/data-elements="chassis-1 device-1[^"]*"/);
    const rack = renderToStaticMarkup(EditorFor({ kind: 'rack', id: 'rack-1' }, VIEW, NOOP_ACTIONS) as never);
    expect(rack).toContain('data-elements="rack-1"');
  });

  it('returns null for no selection', () => {
    expect(EditorFor(null, VIEW, NOOP_ACTIONS)).toBeNull();
  });

  it('returns null for a selection this view does not carry', () => {
    expect(EditorFor({ kind: 'rack', id: 'nope' }, VIEW, NOOP_ACTIONS)).toBeNull();
  });

  it('renders the rack fields', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'rack', id: 'rack-1' }, VIEW, NOOP_ACTIONS) as never);
    expect(markup).toContain('A-04');
    expect(markup).toContain('42U');
    expect(markup).toContain('1 of 42U');
  });

  it('renders the chassis fields and the cabled count', () => {
    const markup = renderToStaticMarkup(
      EditorFor({ kind: 'chassis', id: 'chassis-1' }, VIEW, NOOP_ACTIONS) as never,
    );
    expect(markup).toContain('core-01');
    expect(markup).toContain('EX4300-48P');
    expect(markup).toContain('U38');
    // UI review r1 (polish): the count is said once, under the faceplate, not again on the Ports tab.
    expect(markup).toContain('<b>0</b> of 1 ports cabled');
    expect(markup).not.toContain('0 of 1 cabled');
  });

  it('renders the editable role, management address and serial, each marked stored as typed', () => {
    const markup = renderToStaticMarkup(
      EditorFor({ kind: 'chassis', id: 'chassis-1' }, VIEW, NOOP_ACTIONS) as never,
    );
    expect(markup).toContain('switch');
    expect(markup).toContain('10.10.0.2');
    expect(markup).toContain('SN-0042');
    expect(markup).toContain('Stored as typed.');
    expect(markup).toContain(
      'Fathom does not redact what you type, only what you paste, so it is saved and exported exactly as written.',
    );
  });

  // The two words alone told a new person nothing, so the first mark a panel shows says why (ADR-0041's sentence).
  it('says why beside the first "Stored as typed." of a panel, and only there', () => {
    const WHY = 'Stored as typed.</strong> Fathom does not redact what you type, only what you paste.';
    const count = (markup: string, part: string) => markup.split(part).length - 1;
    const device = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-1' }, VIEW, NOOP_ACTIONS) as never);
    expect(count(device, WHY)).toBe(1);

    const rackWith = (row: string | null, bay: number | null): ClosetView => ({ ...VIEW, racks: [{ ...VIEW.racks[0]!, row, bay }] });
    const both = renderToStaticMarkup(EditorFor({ kind: 'rack', id: 'rack-1' }, rackWith('A', 4), NOOP_ACTIONS) as never);
    expect(count(both, 'Stored as typed.')).toBe(2);
    expect(count(both, WHY)).toBe(1);
    expect(both.indexOf(WHY)).toBe(both.indexOf('Stored as typed.</strong>'));
    const bayOnly = renderToStaticMarkup(EditorFor({ kind: 'rack', id: 'rack-1' }, rackWith(null, 4), NOOP_ACTIONS) as never);
    expect(count(bayOnly, 'Stored as typed.')).toBe(1);
    expect(count(bayOnly, WHY)).toBe(1);
  });

  it('renders absence as absence — no invented values, no typed mark', () => {
    const markup = renderToStaticMarkup(
      EditorFor({ kind: 'chassis', id: 'chassis-1' }, BARE_VIEW, NOOP_ACTIONS) as never,
    );
    expect(markup).toContain('unnamed');
    expect(markup).not.toContain('Stored as typed.');
    // Absent fields fall back to the shared dash mark — present at least
    // once per absent field (role, mgmt address, serial), never a blank.
    expect((markup.match(/—/g) ?? []).length).toBeGreaterThanOrEqual(3);
  });

  it('renders the port fields', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'port', id: 'port-1' }, VIEW, NOOP_ACTIONS) as never);
    expect(markup).toContain('RJ45');
    expect(markup).toContain('core-01');
  });

  // ADR-0051 §1 — "PLACED ON", a sketch's typed
  // ports, and a rack's "+ add a shelf".

  it('renders the rack fields with "+ add a shelf"', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'rack', id: 'rack-1' }, VIEW, NOOP_ACTIONS) as never);
    expect(markup).toContain('+ add a shelf');
  });

  it('renders "PLACED ON" with Rack marked current for a rack-mounted chassis', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-1' }, VIEW, NOOP_ACTIONS) as never);
    expect(markup).toContain('Placed on');
    expect(markup).toContain('Rack');
    expect(markup).toContain('Shelf');
    expect(markup).toContain('Surface');
  });

  it('renders "Duplicate" on a rack-mounted chassis\'s own panel for a writer, absent for a reader', () => {
    const writerMarkup = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-1' }, VIEW, NOOP_ACTIONS) as never);
    expect(writerMarkup).toContain('Duplicate');

    const readerMarkup = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-1' }, VIEW, {}) as never);
    expect(readerMarkup).not.toContain('Duplicate');
  });

  it('renders a sketch chassis with "no catalogue model", its typed ports and "+ add a port" — a catalogued chassis shows neither', () => {
    const sketchMarkup = renderToStaticMarkup(
      EditorFor({ kind: 'chassis', id: 'chassis-2' }, SKETCH_VIEW, NOOP_ACTIONS) as never,
    );
    // ADR-0051 §1: it still says its ports are typed by hand. The tag names what the box lacks, once.
    expect(sketchMarkup).toContain('<span class="dev-tag">No catalogue model</span>');
    expect(sketchMarkup).toContain('Its ports are typed by hand.');
    expect(sketchMarkup).not.toContain('No catalogue model.');
    expect(sketchMarkup).toContain('eth0');
    expect(sketchMarkup).toContain('typed');
    expect(sketchMarkup).toContain('+ Add a port');

    const catalogued = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-1' }, VIEW, NOOP_ACTIONS) as never);
    expect(catalogued).not.toContain('No catalogue model');
    expect(catalogued).not.toContain('typed by hand');
    expect(catalogued).not.toContain('+ Add a port');
  });

  // ADR-0051 §1/§2 — occupant and fixture
  // selection kinds.

  it('returns null for an occupant/fixture id this view does not carry', () => {
    expect(EditorFor({ kind: 'occupant', id: 'nope' }, PLACES_VIEW, NOOP_ACTIONS)).toBeNull();
    expect(EditorFor({ kind: 'fixture', id: 'nope' }, PLACES_VIEW, NOOP_ACTIONS)).toBeNull();
  });

  it('renders a shelf occupant: label, sketch mark, shelf/slot, typed ports and "+ add a port", and PLACED ON', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'occupant', id: 'nuc-1' }, PLACES_VIEW, NOOP_ACTIONS) as never);
    expect(markup).toContain('nuc-01');
    expect(markup).toContain('No catalogue model.');
    expect(markup).toContain('shelf-a01');
    expect(markup).toContain('A-01');
    expect(markup).toContain('eth0');
    expect(markup).toContain('+ Add a port');
    expect(markup).toContain('Placed on');
    expect(markup).toContain('Shelf');
  });

  it("gives a device on a shelf or a wall a racked device's whole panel: its name to rename, the ⋯ menu, its tabs and the foot", () => {
    const racked = VIEW.racks[0]!.chassis[0]!;
    const chassis = { ...racked, id: 'nuc-1', placement: { kind: 'shelf' as const, shelfId: 'shelf-a01', slot: 1 } };
    const rack = PLACES_VIEW.racks[0]!;
    const shelf = rack.shelves![0]!;
    const view: ClosetView = {
      ...PLACES_VIEW,
      racks: [{ ...rack, shelves: [{ ...shelf, occupants: [{ ...shelf.occupants[0]!, chassis }] }] }],
    };
    const foot = createElement('button', { type: 'button' }, 'Open inside');
    for (const kind of ['occupant', 'chassis'] as const) {
      const markup = renderToStaticMarkup(EditorFor({ kind, id: 'nuc-1' }, view, NOOP_ACTIONS, [], foot, []) as never);
      expect(markup).toContain('drawing-editor__panel--device');
      expect(markup).toContain('device-more');
      expect(markup).toContain(`${shelf.label}, slot 1`);
      expect(markup).toContain('Notes');
      expect(markup).toContain('Open inside');
    }
  });

  it('renders a surface fixture straight on the wall: label, position, ports, and PLACED ON', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'fixture', id: 'outlet-1' }, PLACES_VIEW, NOOP_ACTIONS) as never);
    expect(markup).toContain('outlet-w1');
    expect(markup).toContain('West wall');
    expect(markup).toContain('300mm, 1200mm');
    expect(markup).toContain('Placed on');
    expect(markup).toContain('Surface');
  });

  it('renders a fixture nested under a board, and the board fixture itself', () => {
    const nested = renderToStaticMarkup(EditorFor({ kind: 'fixture', id: 'nid-1' }, PLACES_VIEW, NOOP_ACTIONS) as never);
    expect(nested).toContain('nid-01');
    expect(nested).toContain('carrier demarc');

    const board = renderToStaticMarkup(EditorFor({ kind: 'fixture', id: 'board-1' }, PLACES_VIEW, NOOP_ACTIONS) as never);
    expect(board).toContain('BOARD-W1');
    expect(board).toContain('board');
  });

  it('renders a port on a shelf occupant', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'port', id: 'nuc-port-1' }, PLACES_VIEW, NOOP_ACTIONS) as never);
    expect(markup).toContain('eth0');
    expect(markup).toContain('nuc-01');
    expect(markup).toContain('shelf-a01');
  });

  it('renders a port on a surface fixture', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'port', id: 'outlet-port-1' }, PLACES_VIEW, NOOP_ACTIONS) as never);
    expect(markup).toContain('outlet-w1');
    expect(markup).toContain('West wall');
  });

  // A shelf itself: its own editable
  // name, and its occupants listed by slot, each a link that selects the
  // occupant.
  it('returns null for a shelf id this view does not carry', () => {
    expect(EditorFor({ kind: 'shelf', id: 'nope' }, PLACES_VIEW, NOOP_ACTIONS)).toBeNull();
  });

  it('renders a shelf: its own name, rack/unit/height, and its occupants by slot', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'shelf', id: 'shelf-1' }, PLACES_VIEW, NOOP_ACTIONS) as never);
    expect(markup).toContain('shelf-a01');
    expect(markup).toContain('A-01');
    expect(markup).toContain('U20');
    expect(markup).toContain('Height (U)');
    expect(markup).toContain('Slots');
    expect(markup).toContain('Occupants');
    expect(markup).toContain('nuc-01');
  });

  it('an occupant link is a real link only when the caller supplies onSelect', () => {
    const noLink = renderToStaticMarkup(EditorFor({ kind: 'shelf', id: 'shelf-1' }, PLACES_VIEW, NOOP_ACTIONS) as never);
    expect(noLink).not.toContain('nuc-01</button>');

    const withSelect: EditorActions = { onEdit: () => {}, onSelect: () => {} };
    const withLink = renderToStaticMarkup(EditorFor({ kind: 'shelf', id: 'shelf-1' }, PLACES_VIEW, withSelect) as never);
    expect(withLink).toContain('nuc-01</button>');
  });

  // A chicken-and-egg fix: a device with no
  // catalogue model and ZERO ports (exactly what `createSketchDevice`
  // mints, before its first port is typed) must still show "+ add a port",
  // not just one that already carries a port (`chassis.sketch`'s own
  // ports.length > 0 gate, `document/view.ts`, is right for the box on the
  // plate but wrong for this).
  it('a chassis with no model and zero ports still shows "+ add a port"', () => {
    const view: ClosetView = {
      ...VIEW,
      racks: [
        {
          ...VIEW.racks[0],
          chassis: [
            {
              ...VIEW.racks[0].chassis[0],
              id: 'chassis-3',
              model: '',
              vendor: '',
              ports: [],
              sketch: false,
            },
          ],
        },
      ],
    };
    const markup = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-3' }, view, NOOP_ACTIONS) as never);
    expect(markup).toContain('<span class="dev-tag">No catalogue model</span>');
    expect(markup).toContain('Its ports are typed by hand.');
    expect(markup).toContain('+ Add a port');
  });

  it('a shelf occupant with no model and zero ports still shows "+ add a port"', () => {
    const view: ClosetView = {
      ...PLACES_VIEW,
      racks: [
        {
          ...PLACES_VIEW.racks[0],
          shelves: [
            {
              ...PLACES_VIEW.racks[0].shelves[0],
              occupants: [{ ...PLACES_VIEW.racks[0].shelves[0].occupants[0], id: 'nuc-2', ports: [], sketch: false }],
            },
          ],
        },
      ],
    };
    const markup = renderToStaticMarkup(EditorFor({ kind: 'occupant', id: 'nuc-2' }, view, NOOP_ACTIONS) as never);
    expect(markup).toContain('No catalogue model.');
    expect(markup).toContain('+ Add a port');
  });
});

// A device Inventory's "Unplaced" group opens (`document/view.ts`'s
// `ClosetView.unplaced`) — the same `'chassis'` selection kind a rack-mounted
// device uses, but found nowhere in `view.racks` (issue: the editor rendered
// nothing at all for one).
describe('EditorFor — the device panel as the r31 pictures', () => {
  const rack = VIEW.racks[0]!;
  const core = rack.chassis[0]!;
  const CABLED: ClosetView = {
    ...VIEW,
    cables: [{ id: 'cable-1', kind: 'copper', media: 'cat6', sheath: 'blue', label: 'core run', ends: [] }],
    racks: [
      {
        ...rack,
        chassis: [
          { ...core, ports: [{ ...core.ports[0]!, cable: { cableId: 'cable-1', farPortId: 'port-9', farChassisId: 'chassis-2', outsideCloset: false } }] },
          {
            ...core,
            id: 'chassis-2',
            deviceId: 'device-2',
            hostname: 'edge-01',
            positionU: 36,
            ports: [{ ...core.ports[0]!, id: 'port-9', label: 'eth0', cable: { cableId: 'cable-1', farPortId: 'port-1', farChassisId: 'chassis-1', outsideCloset: false } }],
          },
        ],
      },
    ],
  };

  it('says what and where in one line, and what the device carries under its name', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-1' }, CABLED, NOOP_ACTIONS) as never);
    expect(markup).toContain('switch · A-04, U38');
    expect(markup).toContain('Juniper EX4300-48P · 1 × RJ45');
    expect(markup).toContain('data-testid="device-face"');
  });

  it('lists each connection with the far device and port', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-1' }, CABLED, { ...NOOP_ACTIONS, onSelect: () => {} }) as never);
    expect(markup).toContain('Connections · 1');
    expect(markup).toContain('edge-01');
    expect(markup).toContain(' · eth0');
    expect(markup).toContain('core run');
    expect(markup).toContain('var(--sheath-blue)');
  });

  it('keeps Duplicate and Remove device in the ⋯ menu, and the caller\'s ways on at the foot', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-1' }, CABLED, NOOP_ACTIONS, [], 'Open inside') as never);
    const menu = markup.slice(markup.indexOf('data-testid="device-more"'));
    expect(menu).toContain('Duplicate');
    expect(menu).toContain('Remove device');
    expect(markup).toMatch(/dev-panel__foot[^>]*>Open inside/);
  });

  it('shows no ⋯ menu to a reader with nothing to add', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-1' }, CABLED, {}) as never);
    expect(markup).not.toContain('device-more');
  });
});

describe('EditorFor — a chassis with no placement at all', () => {
  const UNPLACED_VIEW: ClosetView = {
    ...VIEW,
    racks: [],
    unplaced: [{ ...VIEW.racks[0].chassis[0], id: 'chassis-unplaced', placement: { kind: 'none' } }],
  };

  it('opens the same panel a placed device gets', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-unplaced' }, UNPLACED_VIEW, NOOP_ACTIONS) as never);
    expect(markup).toContain('core-01');
    expect(markup).toContain('EX4300-48P');
    expect(markup).toContain('switch');
    expect(markup).toContain('10.10.0.2');
    expect(markup).toContain('SN-0042');
  });

  it('leaves out the rack-only fields', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-unplaced' }, UNPLACED_VIEW, NOOP_ACTIONS) as never);
    expect(markup).not.toContain('U38');
    expect(markup).not.toContain('Duplicate');
  });

  it('still offers "Placed on" and "Remove device"', () => {
    const markup = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-unplaced' }, UNPLACED_VIEW, NOOP_ACTIONS) as never);
    expect(markup).toContain('Placed on');
    expect(markup).toContain('Remove device');
  });

  it('is null for an id in neither `racks` nor `unplaced`', () => {
    expect(EditorFor({ kind: 'chassis', id: 'nope' }, UNPLACED_VIEW, NOOP_ACTIONS)).toBeNull();
  });
});

// The pure change-builders `Editor.tsx` uses internally (module header:
// this project's tests have no DOM environment to drive a click through,
// so the shape of what a click WOULD raise is tested directly here, the
// same way `RacksPlace.edit.test.ts` tests `refusalFor` — the pure half of
// what a click leads to — rather than simulating one).
describe('the PLACED ON / sketch-port / add-shelf / add-surface change shapes', () => {
  it('moveToRackChange builds a rack Placement', () => {
    expect(moveToRackChange('chassis:1', 'rack:2', 12)).toEqual({
      kind: 'move-placement',
      itemId: 'chassis:1',
      placement: { kind: 'rack', rackId: 'rack:2', positionU: 12, face: 'front' },
    });
  });

  it('moveToShelfChange builds a shelf Placement', () => {
    expect(moveToShelfChange('chassis:1', 'passive-node:shelf', 2)).toEqual({
      kind: 'move-placement',
      itemId: 'chassis:1',
      placement: { kind: 'shelf', shelfId: 'passive-node:shelf', slot: 2 },
    });
  });

  it('moveToSurfaceChange builds a surface Placement for a surface target', () => {
    expect(moveToSurfaceChange('chassis:1', { id: 'surface:1', kind: 'surface' }, 100, 200)).toEqual({
      kind: 'move-placement',
      itemId: 'chassis:1',
      placement: { kind: 'surface', surfaceId: 'surface:1', xMm: 100, yMm: 200 },
    });
  });

  it('moveToSurfaceChange builds a board Placement for a board target, position optional', () => {
    expect(moveToSurfaceChange('chassis:1', { id: 'passive-node:board', kind: 'board' }, null, null)).toEqual({
      kind: 'move-placement',
      itemId: 'chassis:1',
      placement: { kind: 'board', boardId: 'passive-node:board', xMm: null, yMm: null },
    });
  });

  it('addSketchPortChange carries a null service when left blank', () => {
    expect(addSketchPortChange('chassis:1', 'eth0', 'rj45', null, 'front')).toEqual({
      kind: 'add-sketch-port',
      chassisId: 'chassis:1',
      label: 'eth0',
      connector: 'rj45',
      service: null,
      face: 'front',
    });
  });

  it('removeSketchPortChange names the chassis and the port', () => {
    expect(removeSketchPortChange('chassis:1', 'physical-port:2')).toEqual({
      kind: 'remove-sketch-port',
      chassisId: 'chassis:1',
      portId: 'physical-port:2',
    });
  });

  it('addSketchPortRangeChange carries the prefix, first, last and a null service when left blank', () => {
    expect(addSketchPortRangeChange('chassis:1', 'ge-0/0/', 0, 47, 'rj45', null, 'front')).toEqual({
      kind: 'add-sketch-port-range',
      chassisId: 'chassis:1',
      labelPrefix: 'ge-0/0/',
      first: 0,
      last: 47,
      connector: 'rj45',
      service: null,
      face: 'front',
    });
  });

  it('duplicateDeviceChange names the chassis', () => {
    expect(duplicateDeviceChange('chassis:1')).toEqual({ kind: 'duplicate-device', chassisId: 'chassis:1' });
  });

  it('createShelfChange carries a null model when none was chosen', () => {
    expect(createShelfChange('rack:1', 20, 'Mini PC shelf', null)).toEqual({
      kind: 'create-shelf',
      rackId: 'rack:1',
      positionU: 20,
      label: 'Mini PC shelf',
      model: null,
    });
  });

  it('createShelfChange carries the chosen catalogue model', () => {
    expect(createShelfChange('rack:1', 20, 'Mini PC shelf', { vendor: 'acme', model: 'shelf-1u' })).toEqual({
      kind: 'create-shelf',
      rackId: 'rack:1',
      positionU: 20,
      label: 'Mini PC shelf',
      model: { vendor: 'acme', model: 'shelf-1u' },
    });
  });

  it('createSurfaceChange carries the raw form text unvalidated — the caller validates it', () => {
    expect(createSurfaceChange('premises:1', 'West wall', 'wall')).toEqual({
      kind: 'create-surface',
      premisesId: 'premises:1',
      label: 'West wall',
      form: 'wall',
    });
  });

  it('renders an area with its words and size, a text label without a size, and a line with what it joins', () => {
    const view: ClosetView = {
      ...VIEW,
      free: [
        { id: 'chassis:a', hostname: 'router-1', role: 'router', model: '', x: 0, y: 0, portCount: 0 },
        { id: 'chassis:b', hostname: 'switch-1', role: 'switch', model: '', x: 200, y: 0, portCount: 0 },
      ],
      labels: [
        { id: 'label:1', text: 'Office', form: 'area', x: 0, y: 0, w: 240, h: 160 },
        { id: 'label:2', text: 'Uplink', form: 'text', x: 0, y: 0, w: 240, h: 160 },
      ],
      lines: [{ id: 'line:1', aId: 'chassis:a', bId: 'chassis:b', label: 'trunk' }],
    };
    const area = renderToStaticMarkup(EditorFor({ kind: 'label', id: 'label:1' }, view, NOOP_ACTIONS) as never);
    expect(area).toContain('Office');
    expect(area).toContain('Width');
    expect(area).toContain('Remove area');
    const text = renderToStaticMarkup(EditorFor({ kind: 'label', id: 'label:2' }, view, NOOP_ACTIONS) as never);
    expect(text).toContain('Uplink');
    expect(text).not.toContain('Width');
    const line = renderToStaticMarkup(EditorFor({ kind: 'line', id: 'line:1' }, view, NOOP_ACTIONS) as never);
    expect(line).toContain('router-1 and switch-1');
    expect(line).toContain('trunk');
    expect(line).toContain('Remove line');
  });

  it('offers "Swap model…" to a writer when the catalogue has another model, and nothing to a reader', () => {
    const palette = [
      { vendor: 'juniper', model: 'EX4300-48P', rackUnits: 1, summary: '' },
      { vendor: 'juniper', model: 'EX4400-48P', rackUnits: 1, summary: '' },
    ];
    const writer = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-1' }, VIEW, NOOP_ACTIONS, palette) as never);
    expect(writer).toContain('Swap model…');
    const reader = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-1' }, VIEW, {}, palette) as never);
    expect(reader).not.toContain('Swap model');
    const onlyItself = renderToStaticMarkup(EditorFor({ kind: 'chassis', id: 'chassis-1' }, VIEW, NOOP_ACTIONS, palette.slice(0, 1)) as never);
    expect(onlyItself).not.toContain('Swap model');
  });
});
