// A small rack with power cabled, for the power-chain tests and the Power section's render test (MOD-7).
import { connectPorts } from './cables';
import { addSketchPort, createSketchDevice } from './commands';
import { setDeviceField } from './edit';
import { asString, edgesOut, emptyDocument, fieldValue, type Document } from './model';

let t = 1_700_000_000_000;
export const at = () => ({ now: (t += 1000) });

export function device(doc: Document, hostname: string, role: string | null, ports: [string, string][]): { doc: Document; id: string; ports: Record<string, string> } {
  let d = createSketchDevice(doc, { hostname, ...at() });
  const id = d.nodes.filter((n) => n.id.startsWith('device:') && asString(fieldValue(n.fields, 'Device.hostname')) === hostname)[0]!.id;
  if (role != null) d = setDeviceField(d, id, 'role', role, at());
  const chassis = edgesOut(d, id, 'HasChassis')[0]!.to;
  const out: Record<string, string> = {};
  for (const [label, connector] of ports) {
    d = addSketchPort(d, chassis, { label, connector, face: 'rear' }, at());
    out[label] = edgesOut(d, chassis, 'HasPort').map((e) => e.to).find((p) => asString(fieldValue(d.nodes.find((n) => n.id === p)!.fields, 'PhysicalPort.label')) === label)!;
  }
  return { doc: d, id, ports: out };
}

/** UPS-1 feeds PDU-A from outlet 1; PDU-A feeds core-sw1's PSU1 from outlet 3; core-sw1's PSU2 is not cabled;
 * nas-1 sits on UPS-1 outlet 2 directly; lamp is cabled to nothing. */
export function rack() {
  let doc: Document = emptyDocument();
  const ups = device(doc, 'UPS-1', 'ups', [['1', 'c13'], ['2', 'c13'], ['IN', 'nema515p']]);
  doc = ups.doc;
  const pdu = device(doc, 'PDU-A', 'pdu', [['IN', 'c14'], ['3', 'c13'], ['4', 'c13']]);
  doc = pdu.doc;
  const sw = device(doc, 'core-sw1', 'switch', [['PSU1', 'c14'], ['PSU2', 'c14'], ['ge-0/0/0', 'rj45']]);
  doc = sw.doc;
  const nas = device(doc, 'nas-1', 'server', [['PSU', 'c14']]);
  doc = nas.doc;
  doc = connectPorts(doc, ups.ports['1']!, pdu.ports['IN']!, {}, at());
  doc = connectPorts(doc, pdu.ports['3']!, sw.ports['PSU1']!, {}, at());
  doc = connectPorts(doc, ups.ports['2']!, nas.ports['PSU']!, {}, at());
  return { doc, ups, pdu, sw, nas };
}

