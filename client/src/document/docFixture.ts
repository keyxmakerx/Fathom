// A small house for the device-docs tests (#59): sw-core in House › R1 at U5 with three cables and power.
import { connectPorts } from './cables';
import { addSketchPort, createRack, createSketchDevice, movePlacement } from './commands';
import { setDeviceField } from './edit';
import { asString, edgesOut, emptyDocument, fieldValue, formatNodeId, type Document } from './model';
import { newUlid } from './ulid';

let t = 1_700_000_000_000;
export const at = () => ({ now: (t += 1000), actor: '01ARZ3NDEKTSV4RRFFQ69G5FAV' });

export function device(doc: Document, hostname: string, ports: [string, string][]) {
  let d = createSketchDevice(doc, { hostname, ...at() });
  const id = d.nodes.find((n) => n.id.startsWith('device:') && asString(fieldValue(n.fields, 'Device.hostname')) === hostname)!.id;
  const chassis = edgesOut(d, id, 'HasChassis')[0]!.to;
  const out: Record<string, string> = {};
  for (const [label, connector] of ports) {
    d = addSketchPort(d, chassis, { label, connector, face: 'front' }, at());
    out[label] = edgesOut(d, chassis, 'HasPort')
      .map((e) => e.to)
      .find((p) => asString(fieldValue(d.nodes.find((n) => n.id === p)!.fields, 'PhysicalPort.label')) === label)!;
  }
  return { doc: d, id, chassis, ports: out };
}

/** sw-core in House › R1 at U5, Et1 to dock-01 eth0, Et49 to fw-01 igc1, and PSU1 to pdu-a outlet 3. */
export function house() {
  const premises = formatNodeId('Premises', newUlid(t));
  let doc: Document = {
    ...emptyDocument(),
    nodes: [{ id: premises, existence: newUlid(t), fields: { 'Premises.label': { presence: 'set', prov: 'x', value: 'House' } } }],
  };
  doc = createRack(doc, premises, { label: 'R1', heightU: 12, unitNumbering: 'ascending', ...at() });
  const rackId = edgesOut(doc, premises, 'HasRack')[0]!.to;
  const sw = device(doc, 'sw-core', [['Et1', 'rj45'], ['Et49', 'sfp'], ['Et2', 'rj45'], ['PSU1', 'c14']]);
  doc = movePlacement(sw.doc, sw.chassis, { kind: 'rack', rackId, positionU: 5, face: 'front' }, at());
  doc = setDeviceField(doc, sw.id, 'management_address', '10.0.10.2', at());
  const dock = device(doc, 'dock-01', [['eth0', 'rj45']]);
  const fw = device(dock.doc, 'fw-01', [['igc1', 'sfp']]);
  const pdu = device(fw.doc, 'pdu-a', [['3', 'c13']]);
  doc = setDeviceField(pdu.doc, pdu.id, 'role', 'pdu', at());
  doc = connectPorts(doc, sw.ports['Et1']!, dock.ports['eth0']!, {}, at());
  doc = connectPorts(doc, sw.ports['Et49']!, fw.ports['igc1']!, {}, at());
  doc = connectPorts(doc, pdu.ports['3']!, sw.ports['PSU1']!, {}, at());
  return { doc, sw, dock, fw, pdu, rackId };
}

