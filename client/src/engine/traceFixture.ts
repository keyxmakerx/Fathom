// Drawn devices for the engine's trace tests: a sketch device with named ports, and an address on one of them.
import { addSketchPort, createSketchDevice } from '../document/commands';
import { addAddress, interfaceChoices } from '../document/ipam-write';
import { parseNodeId, type Document } from '../document/model';

export function addDevice(doc: Document, ports: string[]): { doc: Document; deviceId: string; portIds: string[] } {
  const before = new Set(doc.nodes.map((n) => n.id));
  let next = createSketchDevice(doc);
  const fresh = next.nodes.filter((n) => !before.has(n.id));
  const deviceId = fresh.find((n) => parseNodeId(n.id).kind === 'Device')!.id;
  const chassisId = fresh.find((n) => parseNodeId(n.id).kind === 'Chassis')!.id;
  const portIds: string[] = [];
  for (const label of ports) {
    const had = new Set(next.nodes.map((n) => n.id));
    next = addSketchPort(next, chassisId, { label, connector: 'rj45', face: 'front' });
    portIds.push(next.nodes.find((n) => !had.has(n.id))!.id);
  }
  return { doc: next, deviceId, portIds };
}

export function address(doc: Document, deviceId: string, label: string, cidr: string): Document {
  const owner = interfaceChoices(doc, deviceId).find((c) => c.label.startsWith(label))!;
  return addAddress(doc, { address: cidr, owner }, undefined);
}
