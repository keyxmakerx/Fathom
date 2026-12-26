import { describe, expect, it } from 'vitest';

import type { CatalogueModel } from '../api/catalogue';
import { connectPorts } from './cables';
import { addSketchPort, createRack, createShelf, createSurface, fixTo, movePlacement, placeChassis, placeOnShelf } from './commands';
import { PlainError, PLAIN_WARNING, readPlain, writePlain } from './plain';
import { edgesIn, edgesOut, emptyDocument, formatEdgeId, formatNodeId, type Document } from './model';
import { removeSupply } from './supplies';
import { newUlid } from './ulid';

// WO-05 §4.4's pinned vector, copied byte for byte from
// `crates/fathom-workspace/tests/plain_face.rs`'s `PINNED` constant — a
// Rust-authored fixture, the cross-language vector this module is proved
// against, standing in for `client/src/document/vectors/`, which did
// not exist when this was written. `minimal_estate_matches_the_pinned_vector` and
// `worked_example_round_trips_byte_identical` are that file's own proof that
// these bytes are exactly what `write_plain` produces for the graph its
// `minimal_estate()` builds.
const PINNED =
  'fathom-plain 1\n' +
  'THIS FILE IS PLAINTEXT. EVERY PROTECTION THE WORKSPACE HAS ENDS HERE.\n' +
  'schema 0.56\n' +
  '\n' +
  '{"batches":[{"id":"00000000000000000000000002","label":"seed","ops":[{"add_node":{"node":"device:00000000000000000000000001","prov":"00000000000000000000000003"}}]}],"edges":[],"history":[],"nodes":[{"existence":"00000000000000000000000003","fields":{},"id":"device:00000000000000000000000001"}],"provenance":[{"asserted_at":0,"asserted_by":{"user":"00000000000000000000000004"},"confidence":"asserted","id":"00000000000000000000000003","origin":"hand"}]}\n';

function bytesOf(s: string): Uint8Array {
  return new TextEncoder().encode(s);
}

function toHex(bytes: Uint8Array): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

describe('readPlain against the Rust-authored PINNED vector', () => {
  it('reads it, and re-writes it byte-identical', () => {
    const doc = readPlain(bytesOf(PINNED));
    const rewritten = writePlain(doc);
    if (new TextDecoder().decode(rewritten) !== PINNED) {
      throw new Error(`byte mismatch\n got: ${toHex(rewritten)}\nwant: ${toHex(bytesOf(PINNED))}`);
    }
    expect(new TextDecoder().decode(rewritten)).toBe(PINNED);
  });

  it('parses the one node, one batch, one provenance record it carries', () => {
    const doc = readPlain(bytesOf(PINNED));
    expect(doc.nodes).toHaveLength(1);
    expect(doc.nodes[0].id).toBe('device:00000000000000000000000001');
    expect(doc.provenance).toHaveLength(1);
    expect(doc.provenance[0].origin).toEqual({ kind: 'hand' });
    expect(doc.batches[0].ops).toEqual([
      { type: 'add_node', node: 'device:00000000000000000000000001', prov: '00000000000000000000000003' },
    ]);
  });
});

describe('writePlain / readPlain own round trip', () => {
  it('round trips the empty document', () => {
    const empty = emptyDocument();
    const bytes = writePlain(empty);
    const reloaded = readPlain(bytes);
    expect(writePlain(reloaded)).toEqual(bytes);
  });

  it('round trips a document with a node of a kind this session does not draw', () => {
    // `Site` — carried through untouched, the walkthrough's own guarantee.
    const doc: Document = {
      ...emptyDocument(),
      nodes: [
        {
          id: 'site:01ARZ3NDEKTSV4RRFFQ69G5FAV',
          existence: '01ARZ3NDEKTSV4RRFFQ69G5FAW',
          fields: {
            'Site.name': { presence: 'set', prov: '01ARZ3NDEKTSV4RRFFQ69G5FAW', value: 'Site A' },
          },
        },
      ],
      provenance: [
        {
          id: '01ARZ3NDEKTSV4RRFFQ69G5FAW',
          origin: { kind: 'hand' },
          assertedAt: 1_700_000_000_000,
          assertedBy: '00000000000000000000000000',
          confidence: 'asserted',
        },
      ],
    };
    const bytes = writePlain(doc);
    const reloaded = readPlain(bytes);
    expect(reloaded).toEqual(doc);
    expect(writePlain(reloaded)).toEqual(bytes);
  });

  it('round trips a chassis with one PSU slot fitted and one removed (ADR-0050 §4)', () => {
    const now = 1_700_000_000_000;
    const premisesId = formatNodeId('Premises', newUlid(now));
    const base: Document = {
      ...emptyDocument(),
      nodes: [
        {
          id: premisesId,
          existence: newUlid(now),
          fields: { 'Premises.label': { presence: 'set', prov: newUlid(now), value: 'Riverside CO' } },
        },
      ],
    };
    const model: CatalogueModel = {
      vendor: 'juniper',
      model: 'EX4300-48P',
      rackUnits: 1,
      reviewedBy: 'reviewer',
      source: { cite: 'cite', readOn: '2026-09-14' },
      psuSlots: [
        { name: 'PSU0', hotSwap: true, face: 'rear', position: { row: 'single', column: 0 } },
        { name: 'PSU1', hotSwap: true, face: 'rear', position: { row: 'single', column: 1 } },
      ],
      faceplates: [
        { face: 'front', portCount: 1, ports: [{ kind: 'RJ45', number: 0, uplink: false, row: 'single', column: 0, groupGapBefore: false }] },
      ],
    };
    const withRack = createRack(base, premisesId, { label: 'R1', heightU: 42, unitNumbering: 'ascending', now });
    const rackId = withRack.nodes.find((n) => n.id !== premisesId)!.id;
    const placed = placeChassis(withRack, rackId, model, 12, 'front', { now });
    const supplyId = placed.nodes.find((n) => n.id.startsWith('power-supply:'))!.id;
    const doc = removeSupply(placed, supplyId, { now });
    // Sanity: one PowerSupply node is now tombstoned, the other is live.
    expect(doc.nodes.filter((n) => n.id.startsWith('power-supply:'))).toHaveLength(2);
    expect(doc.nodes.find((n) => n.id === supplyId)!.absentSince).toBe(now);

    const bytes = writePlain(doc);
    const reloaded = readPlain(bytes);
    expect(reloaded).toEqual(doc);
    expect(writePlain(reloaded)).toEqual(bytes);
  });
});

describe('a places round trip (ADR-0051 §1, item 8)', () => {
  it('writes and reads back equal: a shelf and two occupants, a wall board carrying an outlet, a floor UPS, a sketched mini PC, and a cable from the sketch to the outlet\'s front', () => {
    const now = 1_700_000_000_000;
    const premisesId = formatNodeId('Premises', newUlid(now));
    let doc: Document = {
      ...emptyDocument(),
      nodes: [
        {
          id: premisesId,
          existence: newUlid(now),
          fields: { 'Premises.label': { presence: 'set', prov: newUlid(now), value: 'Riverside CO' } },
        },
      ],
    };

    doc = createRack(doc, premisesId, { label: 'A-01', heightU: 42, unitNumbering: 'ascending', now });
    const rackId = doc.nodes.find((n) => n.id !== premisesId)!.id;

    // A shelf, U20, and two occupants: a catalogue-sourced desktop switch
    // (placed in the rack, then moved to the shelf — `movePlacement`) and a
    // sketched mini PC (no catalogue model, one port typed by hand).
    doc = createShelf(doc, rackId, { label: 'Shelf', positionU: 20, now });
    const shelfMounted = edgesIn(doc, rackId, 'MountedIn')[0];
    const shelfId = shelfMounted.from;

    const SWITCH: CatalogueModel = {
      vendor: 'ubiquiti',
      model: 'USW-8',
      rackUnits: 1,
      reviewedBy: 'reviewer',
      source: { cite: 'cite', readOn: '2026-09-18' },
      psuSlots: [],
      faceplates: [
        { face: 'front', portCount: 1, ports: [{ kind: 'RJ45', number: 0, uplink: false, row: 'single', column: 0, groupGapBefore: false }] },
      ],
    };
    doc = placeChassis(doc, rackId, SWITCH, 1, 'front', { now });
    const switchChassisId = edgesIn(doc, rackId, 'MountedIn').find((e) => e.id !== shelfMounted.id)!.from;
    doc = movePlacement(doc, switchChassisId, { kind: 'shelf', shelfId, slot: 1 }, { now });

    const sketchDeviceId = formatNodeId('Device', newUlid(now));
    const sketchChassisId = formatNodeId('Chassis', newUlid(now));
    doc = {
      ...doc,
      nodes: [
        ...doc.nodes,
        { id: sketchDeviceId, existence: newUlid(now), fields: {} },
        { id: sketchChassisId, existence: newUlid(now), fields: {} },
      ],
      edges: [
        ...doc.edges,
        { id: formatEdgeId('HasChassis', newUlid(now)), from: sketchDeviceId, to: sketchChassisId, prov: newUlid(now), fields: {} },
      ],
    };
    doc = addSketchPort(doc, sketchChassisId, { label: 'eth0', connector: 'rj45', face: 'front' }, { now });
    doc = placeOnShelf(doc, sketchChassisId, shelfId, 2, { now });

    // A wall, a board fixed to it, and an outlet fixed to the board — a
    // backboard's own occupants measure from the board's edges, not the
    // wall's (`FixedTo`'s own schema doc).
    doc = createSurface(doc, premisesId, { label: 'North wall', form: 'wall', now });
    const wallId = edgesOut(doc, premisesId, 'HasSurface')[0].to;

    const boardId = formatNodeId('PassiveNode', newUlid(now));
    doc = {
      ...doc,
      nodes: [
        ...doc.nodes,
        {
          id: boardId,
          existence: newUlid(now),
          fields: {
            'PassiveNode.form': { presence: 'set', prov: newUlid(now), value: 'board' },
            'PassiveNode.label': { presence: 'set', prov: newUlid(now), value: 'Backboard' },
          },
        },
      ],
    };
    doc = fixTo(doc, boardId, wallId, {}, { now });

    const outletId = formatNodeId('PassiveNode', newUlid(now));
    doc = {
      ...doc,
      nodes: [
        ...doc.nodes,
        {
          id: outletId,
          existence: newUlid(now),
          fields: {
            'PassiveNode.form': { presence: 'set', prov: newUlid(now), value: 'outlet' },
            'PassiveNode.label': { presence: 'set', prov: newUlid(now), value: 'outlet-w1' },
          },
        },
      ],
    };
    doc = fixTo(doc, outletId, boardId, { xMm: 100, yMm: 200 }, { now });

    const outletPortId = formatNodeId('PhysicalPort', newUlid(now));
    doc = {
      ...doc,
      nodes: [
        ...doc.nodes,
        {
          id: outletPortId,
          existence: newUlid(now),
          fields: {
            'PhysicalPort.label': { presence: 'set', prov: newUlid(now), value: '1' },
            'PhysicalPort.connector': { presence: 'set', prov: newUlid(now), value: 'rj45' },
            'PhysicalPort.face': { presence: 'set', prov: newUlid(now), value: 'front' },
          },
        },
      ],
      edges: [
        ...doc.edges,
        { id: formatEdgeId('HasPort', newUlid(now)), from: outletId, to: outletPortId, prov: newUlid(now), fields: {} },
      ],
    };

    // A floor, and a floor-standing UPS — placed in the rack (so
    // `placeChassis` builds its ports/inlets), then moved to the floor.
    doc = createSurface(doc, premisesId, { label: 'Riser closet floor', form: 'floor', now });
    const floorId = edgesOut(doc, premisesId, 'HasSurface').find((e) => e.to !== wallId)!.to;

    const UPS: CatalogueModel = {
      vendor: 'apc',
      model: 'SMT1500',
      rackUnits: 2,
      reviewedBy: 'reviewer',
      source: { cite: 'cite', readOn: '2026-09-18' },
      psuSlots: [],
      faceplates: [
        { face: 'rear', portCount: 1, ports: [{ kind: 'NEMA5-15R', number: 0, uplink: false, row: 'single', column: 0, groupGapBefore: false }] },
      ],
    };
    doc = placeChassis(doc, rackId, UPS, 30, 'front', { now });
    const upsChassisId = edgesIn(doc, rackId, 'MountedIn').find((e) => e.id !== shelfMounted.id)!.from;
    doc = movePlacement(doc, upsChassisId, { kind: 'surface', surfaceId: floorId, xMm: null, yMm: null }, { now });

    // A cable from the sketch's port to the outlet's front.
    const sketchPortId = edgesOut(doc, sketchChassisId, 'HasPort')[0].to;
    doc = connectPorts(doc, sketchPortId, outletPortId, {}, { now });

    const bytes = writePlain(doc);
    const reloaded = readPlain(bytes);
    expect(reloaded).toEqual(doc);
    expect(writePlain(reloaded)).toEqual(bytes);
  });
});

describe('readPlain refusals', () => {
  it('refuses a wrong magic', () => {
    try {
      readPlain(bytesOf('not-fathom-plain 1\n\n\n\n{}\n'));
      throw new Error('expected a refusal');
    } catch (e) {
      expect(e).toBeInstanceOf(PlainError);
      expect((e as PlainError).reason.kind).toBe('not-plain-face');
    }
  });

  it('refuses an unsupported face version', () => {
    const bumped = PINNED.replace('fathom-plain 1', 'fathom-plain 2');
    try {
      readPlain(bytesOf(bumped));
      throw new Error('expected a refusal');
    } catch (e) {
      expect(e).toBeInstanceOf(PlainError);
      expect((e as PlainError).reason).toEqual({ kind: 'unsupported-face-version', found: '2' });
    }
  });

  it('refuses an edited warning line', () => {
    const stripped = PINNED.replace(PLAIN_WARNING, '# nothing to see here');
    try {
      readPlain(bytesOf(stripped));
      throw new Error('expected a refusal');
    } catch (e) {
      expect(e).toBeInstanceOf(PlainError);
      expect((e as PlainError).reason.kind).toBe('missing-plaintext-banner');
    }
  });

  it('refuses a mismatched schema version', () => {
    const bumped = PINNED.replace('schema 0.56', 'schema 0.1');
    try {
      readPlain(bytesOf(bumped));
      throw new Error('expected a refusal');
    } catch (e) {
      expect(e).toBeInstanceOf(PlainError);
      expect((e as PlainError).reason).toEqual({
        kind: 'schema-version-mismatch',
        found: '0.1',
        supported: '0.56',
      });
    }
  });

  // A design saved at 0.10 (ADR-0058) still keeps opening at 0.14 — there
  // is no migration chain, so nothing shipped since is allowed to narrow
  // what already opened.
  it('opens a 0.10 vector and writes it back at the current version', () => {
    const at010 = PINNED.replace('schema 0.56', 'schema 0.10');
    const doc = readPlain(bytesOf(at010));
    const rewritten = new TextDecoder().decode(writePlain(doc));
    expect(rewritten).toEqual(PINNED);
  });

  // ADR-0059 decision 9: a design saved at 0.11 keeps opening at 0.14, and
  // saving it again writes the current version, not the one it arrived at.
  it('opens a 0.11 vector and writes it back at the current version', () => {
    const at011 = PINNED.replace('schema 0.56', 'schema 0.11');
    const doc = readPlain(bytesOf(at011));
    const rewritten = new TextDecoder().decode(writePlain(doc));
    expect(rewritten).toEqual(PINNED);
  });

  it('opens a 0.12 vector and refuses a 0.12 header holding a 0.13-only kind', () => {
    const at012 = PINNED.replace('schema 0.56', 'schema 0.12');
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(at012))))).toEqual(PINNED);
    const doc = readPlain(bytesOf(PINNED));
    const withLabel: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId('Label', newUlid()), existence: newUlid(), fields: {} }] };
    const bad = new TextDecoder().decode(writePlain(withLabel)).replace('schema 0.56', 'schema 0.12');
    expect(() => readPlain(bytesOf(bad))).toThrow('Label does not exist in schema 0.12');
  });

  it('opens a 0.13 vector, holds a Label there, and refuses a Doc under a 0.13 header', () => {
    const at013 = PINNED.replace('schema 0.56', 'schema 0.13');
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(at013))))).toEqual(PINNED);
    const doc = readPlain(bytesOf(PINNED));
    const withLabel: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId('Label', newUlid()), existence: newUlid(), fields: {} }] };
    const label013 = new TextDecoder().decode(writePlain(withLabel)).replace('schema 0.56', 'schema 0.13');
    expect(() => readPlain(bytesOf(label013))).not.toThrow();
    const withDoc: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId('Doc', newUlid()), existence: newUlid(), fields: {} }] };
    const bad = new TextDecoder().decode(writePlain(withDoc)).replace('schema 0.56', 'schema 0.13');
    expect(() => readPlain(bytesOf(bad))).toThrow('Doc does not exist in schema 0.13');
  });

  it('opens a 0.14 vector and refuses a plan under a 0.14 header', () => {
    const at014 = PINNED.replace('schema 0.56', 'schema 0.14');
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(at014))))).toEqual(PINNED);
    const doc = readPlain(bytesOf(PINNED));
    const withPlan: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId('MaintenancePlan', newUlid()), existence: newUlid(), fields: {} }] };
    const bad = new TextDecoder().decode(writePlain(withPlan)).replace('schema 0.56', 'schema 0.14');
    expect(() => readPlain(bytesOf(bad))).toThrow('MaintenancePlan does not exist in schema 0.14');
  });

  it('opens 0.15 to 0.17 vectors, and refuses either header holding an issue', () => {
    const doc = readPlain(bytesOf(PINNED));
    const withIssue: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId('Issue', newUlid()), existence: newUlid(), fields: {} }] };
    for (const v of ['0.15', '0.16', '0.17']) {
      const older = PINNED.replace('schema 0.56', `schema ${v}`);
      expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
      const bad = new TextDecoder().decode(writePlain(withIssue)).replace('schema 0.56', `schema ${v}`);
      expect(() => readPlain(bytesOf(bad))).toThrow(`Issue does not exist in schema ${v}`);
    }
  });

  it('opens 0.15 to 0.18 vectors, and refuses any older header holding a firmware target', () => {
    const doc = readPlain(bytesOf(PINNED));
    const withTarget: Document = {
      ...doc,
      nodes: [...doc.nodes, { id: formatNodeId('FirmwareTarget', newUlid()), existence: newUlid(), fields: {} }],
    };
    for (const v of ['0.15', '0.16', '0.17', '0.18']) {
      const older = PINNED.replace('schema 0.56', `schema ${v}`);
      expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
      const bad = new TextDecoder().decode(writePlain(withTarget)).replace('schema 0.56', `schema ${v}`);
      expect(() => readPlain(bytesOf(bad))).toThrow(`FirmwareTarget does not exist in schema ${v}`);
    }
  });

  it('opens a 0.19 design, firmware targets included (0.20 added only fields and a label form)', () => {
    const doc = readPlain(bytesOf(PINNED));
    const withTarget: Document = {
      ...doc,
      nodes: [...doc.nodes, { id: formatNodeId('FirmwareTarget', newUlid()), existence: newUlid(), fields: {} }],
    };
    const older = new TextDecoder().decode(writePlain(withTarget)).replace('schema 0.56', 'schema 0.19');
    expect(readPlain(bytesOf(older)).nodes).toHaveLength(withTarget.nodes.length);
  });

  it('opens a 0.20 design (0.21 added only a port field)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.20');
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.21 design (0.22 added only port faces)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.21');
    expect(readPlain(bytesOf(older)).nodes).toHaveLength(1);
  });

  it('opens a 0.22 design (0.23 added only kinds), and refuses any older header holding a cable run or tie', () => {
    const doc = readPlain(bytesOf(PINNED));
    const older = PINNED.replace('schema 0.56', 'schema 0.22');
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
    for (const kind of ['CableRun', 'CableTie'] as const) {
      const withIt: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId(kind, newUlid()), existence: newUlid(), fields: {} }] };
      for (const v of ['0.20', '0.21', '0.22']) {
        const bad = new TextDecoder().decode(writePlain(withIt)).replace('schema 0.56', `schema ${v}`);
        expect(() => readPlain(bytesOf(bad))).toThrow(`${kind} does not exist in schema ${v}`);
      }
    }
  });

  it('opens a 0.23 design (0.24 added only Cable.needs_finishing) and it may hold a cable run', () => {
    const doc = readPlain(bytesOf(PINNED));
    const withRun: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId('CableRun', newUlid()), existence: newUlid(), fields: {} }] };
    const older = new TextDecoder().decode(writePlain(withRun)).replace('schema 0.56', 'schema 0.23');
    expect(readPlain(bytesOf(older)).nodes).toHaveLength(2);
  });

  it('opens a 0.25 design (0.26 added only kinds), and refuses any older header holding a VPN', () => {
    const doc = readPlain(bytesOf(PINNED));
    const older = PINNED.replace('schema 0.56', 'schema 0.25');
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
    const withIt: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId('OverlayNetwork', newUlid()), existence: newUlid(), fields: {} }] };
    for (const v of ['0.10', '0.23', '0.24', '0.25']) {
      const bad = new TextDecoder().decode(writePlain(withIt)).replace('schema 0.56', `schema ${v}`);
      expect(() => readPlain(bytesOf(bad))).toThrow(`OverlayNetwork does not exist in schema ${v}`);
    }
  });

  it('opens a 0.26 design (0.27 added only kinds), and refuses any older header holding a lesson', () => {
    const doc = readPlain(bytesOf(PINNED));
    const older = PINNED.replace('schema 0.56', 'schema 0.26');
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
    for (const kind of ['Lesson', 'LessonStep'] as const) {
      const withIt: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId(kind, newUlid()), existence: newUlid(), fields: {} }] };
      for (const v of ['0.24', '0.25', '0.26']) {
        const bad = new TextDecoder().decode(writePlain(withIt)).replace('schema 0.56', `schema ${v}`);
        expect(() => readPlain(bytesOf(bad))).toThrow(`${kind} does not exist in schema ${v}`);
      }
    }
  });

  it('opens a 0.27 design (0.28 added only kinds), and refuses any older header holding a card', () => {
    const doc = readPlain(bytesOf(PINNED));
    const older = PINNED.replace('schema 0.56', 'schema 0.27');
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
    const withIt: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId('Card', newUlid()), existence: newUlid(), fields: {} }] };
    for (const v of ['0.25', '0.26', '0.27']) {
      const bad = new TextDecoder().decode(writePlain(withIt)).replace('schema 0.56', `schema ${v}`);
      expect(() => readPlain(bytesOf(bad))).toThrow(`Card does not exist in schema ${v}`);
    }
  });

  it('opens a 0.28 design (0.29 added only kinds), and refuses any older header holding a room', () => {
    const doc = readPlain(bytesOf(PINNED));
    const older = PINNED.replace('schema 0.56', 'schema 0.28');
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
    const withIt: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId('Room', newUlid()), existence: newUlid(), fields: {} }] };
    for (const v of ['0.27', '0.28']) {
      const bad = new TextDecoder().decode(writePlain(withIt)).replace('schema 0.56', `schema ${v}`);
      expect(() => readPlain(bytesOf(bad))).toThrow(`Room does not exist in schema ${v}`);
    }
  });

  it('opens a 0.29 design (0.30 added only kinds), and refuses any older header holding a spare', () => {
    const doc = readPlain(bytesOf(PINNED));
    const older = PINNED.replace('schema 0.56', 'schema 0.29');
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
    for (const kind of ['Store', 'StockItem', 'StockLevel'] as const) {
      const withIt: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId(kind, newUlid()), existence: newUlid(), fields: {} }] };
      for (const v of ['0.27', '0.28', '0.29']) {
        const bad = new TextDecoder().decode(writePlain(withIt)).replace('schema 0.56', `schema ${v}`);
        expect(() => readPlain(bytesOf(bad))).toThrow(`${kind} does not exist in schema ${v}`);
      }
    }
  });

  it('opens a 0.30 design (0.31 added only a Device field)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.30');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.31 design (0.32 added only ExternalPeer fields)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.31');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.32 design (0.33 added only plan, step and issue fields)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.32');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.33 design (0.34 added only fields on PlanStep and PhysicalPort)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.33');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.34 design (0.35 added only work fields and widened Notable)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.34');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.35 design (0.36 added only the IP plan store, which no design holds)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.35');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.36 design (0.37 added only the called_off stage on a plan)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.36');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.37 design (0.38 added only a plan’s team)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.37');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.38 design (0.39 added NAT pools), and refuses any older header holding one', () => {
    const doc = readPlain(bytesOf(PINNED));
    const older = PINNED.replace('schema 0.56', 'schema 0.38');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
    const withIt: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId('NatPool', newUlid()), existence: newUlid(), fields: {} }] };
    for (const v of ['0.30', '0.38']) {
      const bad = new TextDecoder().decode(writePlain(withIt)).replace('schema 0.56', `schema ${v}`);
      expect(() => readPlain(bytesOf(bad))).toThrow(`NatPool does not exist in schema ${v}`);
    }
  });

  it('opens a 0.40 design (0.41 added only two SystemSettings fields)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.40');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.39 design (0.40 added only a SitsOn field)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.39');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.41 design (0.42 added only the ups and pdu roles)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.41');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.42 design (0.43 added only load balancer kinds)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.42');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.43 design (0.44 only let a doc point at a spare)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.43');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.44 design (0.45 added in_transit and a spare’s carrier and tracking)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.44');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.45 design (0.46 added only a doc’s kind)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.45');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.46 design (0.47 added Wi-Fi, hostnames and DNS), and refuses any older header holding one', () => {
    const doc = readPlain(bytesOf(PINNED));
    const older = PINNED.replace('schema 0.56', 'schema 0.46');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
    for (const kind of ['WifiNetwork', 'Hostname', 'DnsServer', 'DnsZone'] as const) {
      const withIt: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId(kind, newUlid()), existence: newUlid(), fields: {} }] };
      const bad = new TextDecoder().decode(writePlain(withIt)).replace('schema 0.56', 'schema 0.46');
      expect(() => readPlain(bytesOf(bad))).toThrow(`${kind} does not exist in schema 0.46`);
    }
  });

  it('opens a 0.47 design (0.48 added connection points and arrangement pins)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.47');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.48 design (0.49 added guests on a hypervisor), and refuses an older header holding a guest', () => {
    const doc = readPlain(bytesOf(PINNED));
    const older = PINNED.replace('schema 0.56', 'schema 0.48');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
    for (const kind of ['Guest', 'GuestNic'] as const) {
      const withIt: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId(kind, newUlid()), existence: newUlid(), fields: {} }] };
      const bad = new TextDecoder().decode(writePlain(withIt)).replace('schema 0.56', 'schema 0.48');
      expect(() => readPlain(bytesOf(bad))).toThrow(`${kind} does not exist in schema 0.48`);
    }
  });

  it('opens a 0.49 design (0.50 added drawn equipment faces)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.49');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.50 design (0.51 added a native VLAN on a trunk and an unknown rack spot)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.50');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.51 design (0.52 added whether a lesson trace step is walked)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.51');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.52 design (0.53 added a name on IP plan prefixes and ranges)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.52');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.53 design (0.54 added BIG-IP HA pairs: optional fields and reference edges)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.53');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.54 design (0.55 added missing and written off: optional fields and a variant)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.54');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('opens a 0.55 design (0.56 added the day a warranty ends: optional fields)', () => {
    const older = PINNED.replace('schema 0.56', 'schema 0.55');
    expect(older).not.toEqual(PINNED);
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(older))))).toEqual(PINNED);
  });

  it('refuses an IP plan store record inside a design, at the current version', () => {
    const doc = readPlain(bytesOf(PINNED));
    const withPrefix: Document = { ...doc, nodes: [...doc.nodes, { id: formatNodeId('IpamPrefix', newUlid()), existence: newUlid(), fields: {} }] };
    const bad = new TextDecoder().decode(writePlain(withPrefix));
    expect(() => readPlain(bytesOf(bad))).toThrow('IpamPrefix belongs to the IP plan store, not a design');
  });

  it('refuses an unlisted older version', () => {
    const at09 = PINNED.replace('schema 0.56', 'schema 0.9');
    try {
      readPlain(bytesOf(at09));
      throw new Error('expected a refusal');
    } catch (e) {
      expect(e).toBeInstanceOf(PlainError);
      expect((e as PlainError).reason.kind).toBe('schema-version-mismatch');
    }
  });

  it('refuses a 0.10 header holding a 0.11-only kind', () => {
    const doc = readPlain(bytesOf(PINNED));
    const withNetwork: Document = {
      ...doc,
      nodes: [
        ...doc.nodes,
        { id: formatNodeId('ContainerNetwork', newUlid()), existence: newUlid(), fields: {} },
      ],
    };
    const atCurrent = new TextDecoder().decode(writePlain(withNetwork));
    const at010 = atCurrent.replace('schema 0.56', 'schema 0.10');
    try {
      readPlain(bytesOf(at010));
      throw new Error('expected a refusal');
    } catch (e) {
      expect(e).toBeInstanceOf(PlainError);
      expect((e as PlainError).reason).toEqual({
        kind: 'kind-not-in-declared-version',
        declaredVersion: '0.10',
        elementKind: 'ContainerNetwork',
      });
      expect((e as PlainError).message).toBe('ContainerNetwork does not exist in schema 0.10');
    }
  });

  it('refuses a 0.10 header holding a 0.12-only kind', () => {
    const doc = readPlain(bytesOf(PINNED));
    const withTag: Document = {
      ...doc,
      nodes: [...doc.nodes, { id: formatNodeId('Tag', newUlid()), existence: newUlid(), fields: {} }],
    };
    const atCurrent = new TextDecoder().decode(writePlain(withTag));
    const at010 = atCurrent.replace('schema 0.56', 'schema 0.10');
    try {
      readPlain(bytesOf(at010));
      throw new Error('expected a refusal');
    } catch (e) {
      expect(e).toBeInstanceOf(PlainError);
      expect((e as PlainError).reason).toEqual({
        kind: 'kind-not-in-declared-version',
        declaredVersion: '0.10',
        elementKind: 'Tag',
      });
      expect((e as PlainError).message).toBe('Tag does not exist in schema 0.10');
    }
  });

  it('refuses a 0.11 header holding a 0.12-only kind', () => {
    const doc = readPlain(bytesOf(PINNED));
    const withTag: Document = {
      ...doc,
      nodes: [...doc.nodes, { id: formatNodeId('Tag', newUlid()), existence: newUlid(), fields: {} }],
    };
    const at012 = new TextDecoder().decode(writePlain(withTag));
    const at011 = at012.replace('schema 0.56', 'schema 0.11');
    try {
      readPlain(bytesOf(at011));
      throw new Error('expected a refusal');
    } catch (e) {
      expect(e).toBeInstanceOf(PlainError);
      expect((e as PlainError).reason).toEqual({
        kind: 'kind-not-in-declared-version',
        declaredVersion: '0.11',
        elementKind: 'Tag',
      });
      expect((e as PlainError).message).toBe('Tag does not exist in schema 0.11');
    }
  });

  it('opens a 0.12 vector and writes it back at the current version', () => {
    const at012 = PINNED.replace('schema 0.56', 'schema 0.12');
    const doc = readPlain(bytesOf(at012));
    const rewritten = new TextDecoder().decode(writePlain(doc));
    expect(rewritten).toEqual(PINNED);
  });

  it('opens a 0.13 vector and writes it back at the current version', () => {
    const at013 = PINNED.replace('schema 0.56', 'schema 0.13');
    const doc = readPlain(bytesOf(at013));
    const rewritten = new TextDecoder().decode(writePlain(doc));
    expect(rewritten).toEqual(PINNED);
  });

  it('refuses an older header holding a 0.16-only kind', () => {
    const doc = readPlain(bytesOf(PINNED));
    const withValue: Document = {
      ...doc,
      nodes: [...doc.nodes, { id: formatNodeId('FieldValue', newUlid()), existence: newUlid(), fields: {} }],
    };
    const at016 = new TextDecoder().decode(writePlain(withValue));
    // The same payload under the current header round-trips.
    expect(new TextDecoder().decode(writePlain(readPlain(bytesOf(at016))))).toEqual(at016);
    for (const old of ['0.12', '0.13', '0.14', '0.15']) {
      const atOld = at016.replace('schema 0.56', `schema ${old}`);
      try {
        readPlain(bytesOf(atOld));
        throw new Error('expected a refusal');
      } catch (e) {
        expect(e).toBeInstanceOf(PlainError);
        expect((e as PlainError).reason).toEqual({
          kind: 'kind-not-in-declared-version',
          declaredVersion: old,
          elementKind: 'FieldValue',
        });
      }
    }
  });
});
