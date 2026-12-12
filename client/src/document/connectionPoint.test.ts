import { describe, expect, it } from 'vitest';

import { addSketchPort, createSketchDevice } from './commands';
import { FieldValueError, setPortConnectionField } from './edit';
import { emptyDocument, findNode, parseNodeId, readPhysicalPortFields } from './model';

const NOW = 1_700_000_000_000;

function port() {
  let doc = createSketchDevice(emptyDocument(), { now: NOW, hostname: 'olt-2' });
  const chassis = doc.nodes.find((n) => parseNodeId(n.id).kind === 'Chassis')!.id;
  doc = addSketchPort(doc, chassis, { label: 'PON 1/4', connector: 'sc', face: 'front' }, { now: NOW });
  return { doc, id: doc.nodes.find((n) => parseNodeId(n.id).kind === 'PhysicalPort')!.id };
}

describe('a port as a connection point (schema 0.43, ADR-0095 decision 8)', () => {
  it('keeps its kind, circuit and carrier, and clears each', () => {
    const { doc, id } = port();
    let next = setPortConnectionField(doc, id, 'connection_point', 'customer_handoff', { now: NOW });
    next = setPortConnectionField(next, id, 'circuit', '  CUST-0193 ', { now: NOW });
    next = setPortConnectionField(next, id, 'carrier', 'FibreCo', { now: NOW });
    expect(readPhysicalPortFields(findNode(next, id)!)).toMatchObject({ connectionPoint: 'customer_handoff', circuit: 'CUST-0193', carrier: 'FibreCo' });
    next = setPortConnectionField(next, id, 'circuit', null, { now: NOW });
    expect(readPhysicalPortFields(findNode(next, id)!).circuit).toBeUndefined();
  });

  it('refuses a kind the schema does not name, and a circuit that is a paragraph', () => {
    const { doc, id } = port();
    expect(() => setPortConnectionField(doc, id, 'connection_point', 'wormhole')).toThrow(FieldValueError);
    expect(() => setPortConnectionField(doc, id, 'circuit', 'x'.repeat(121))).toThrow(FieldValueError);
  });
});
