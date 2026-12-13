import { describe, expect, it } from 'vitest';

import { connectPorts } from '../../document/cables';
import { addSketchPort, createSketchDevice } from '../../document/commands';
import { addContainer, addContainerNetwork, attachContainerToNetwork } from '../../document/docker';
import { emptyDocument, parseNodeId, type Document } from '../../document/model';
import { addVlan, attachTargetForPort, attachToVlan } from '../../document/networks';
import { deriveNetworks } from '../../document/networks-derive';
import { arrangementSpots, placeInArrangement } from '../../document/arrangement';
import { BOX_H, BOX_W, type DiagramBox } from './diagram';
import { layoutNetworks, looseLines, type NetLayout } from './networkLayout';

const NOW = 1_700_000_000_000;

/** fw-01 with one port on two VLANs (20 and 30) and an access port (VLAN 10); nas-01 on VLAN 10; dock-01 with one
 * Docker network and a container on it. */
function fixture(): { doc: Document; fw: string; nas: string; dock: string; container: string } {
  let doc = emptyDocument();
  const device = (hostname: string, ports: string[]) => {
    const before = new Set(doc.nodes.map((n) => n.id));
    doc = createSketchDevice(doc, { now: NOW, hostname });
    const deviceId = doc.nodes.find((n) => !before.has(n.id) && parseNodeId(n.id).kind === 'Device')!.id;
    const chassisId = doc.nodes.find((n) => !before.has(n.id) && parseNodeId(n.id).kind === 'Chassis')!.id;
    const portIds = ports.map((label) => {
      const had = new Set(doc.nodes.map((n) => n.id));
      doc = addSketchPort(doc, chassisId, { label, connector: 'rj45', face: 'front' }, { now: NOW });
      return doc.nodes.find((n) => !had.has(n.id) && parseNodeId(n.id).kind === 'PhysicalPort')!.id;
    });
    return { deviceId, chassisId, portIds };
  };
  const fw = device('fw-01', ['igc0', 'igc1']);
  const nas = device('nas-01', ['eth0']);
  const dock = device('dock-01', []);
  // Cabled, so VLAN 10 on both ends is one joined network.
  doc = connectPorts(doc, fw.portIds[0]!, nas.portIds[0]!, {}, { now: NOW });
  doc = addVlan(doc, { vlanId: 10, name: 'Servers', attach: [{ target: attachTargetForPort(doc, fw.portIds[0]!, 'igc0') }] }, { now: NOW });
  doc = attachToVlan(doc, { vlanId: 10, target: attachTargetForPort(doc, nas.portIds[0]!, 'eth0') }, { now: NOW });
  // Router on a stick: igc1 carries a sub-interface per VLAN, so one interface on two bands.
  doc = addVlan(doc, { vlanId: 20, name: 'Clients', attach: [{ target: attachTargetForPort(doc, fw.portIds[1]!, 'igc1'), gateway: true }], subnet: '10.0.20.0/24', gatewayAddress: '10.0.20.1/24' }, { now: NOW });
  doc = addVlan(doc, { vlanId: 30, name: 'IoT', attach: [{ target: attachTargetForPort(doc, fw.portIds[1]!, 'igc1'), gateway: true }], subnet: '10.0.30.0/24', gatewayAddress: '10.0.30.1/24' }, { now: NOW });
  doc = addContainerNetwork(doc, { hostDeviceId: dock.deviceId, name: 'app_net', driver: 'bridge', subnets: ['172.18.0.0/16'] }, { now: NOW });
  const net = doc.nodes.find((n) => parseNodeId(n.id).kind === 'ContainerNetwork')!.id;
  doc = addContainer(doc, { hostDeviceId: dock.deviceId, name: 'gitea' }, { now: NOW });
  const container = doc.nodes.find((n) => parseNodeId(n.id).kind === 'Container')!.id;
  doc = attachContainerToNetwork(doc, { networkId: net, container: { kind: 'existing', containerId: container }, address: '172.18.0.3/16' }, { now: NOW });
  return { doc, fw: fw.chassisId, nas: nas.chassisId, dock: dock.chassisId, container };
}

function boxesOf(doc: Document): DiagramBox[] {
  return doc.nodes
    .filter((n) => parseNodeId(n.id).kind === 'Chassis')
    .map((n) => ({ id: n.id, hostname: n.id, rackLabel: null, role: null, x: 0, y: 0, w: BOX_W, h: BOX_H }));
}

function lay(doc: Document): NetLayout {
  return layoutNetworks({ doc, diagramBoxes: boxesOf(doc), derived: deriveNetworks(doc), overlays: [], spots: arrangementSpots(doc, 'by_network'), hostnameOf: () => 'dock-01' });
}

describe('By network (ADR-0095)', () => {
  it('draws a band per VLAN and per Docker network, and hangs each box from the bands it is on', () => {
    const { doc, fw, nas, dock, container } = fixture();
    const layout = lay(doc);
    const titles = layout.bands.map((b) => b.title);
    expect(titles.slice(0, 3)).toEqual(['VLAN 10 · Servers', 'VLAN 20 · Clients', 'VLAN 30 · IoT']);
    expect(titles).toContain('app_net · dock-01');
    const vlan10 = layout.bands.find((b) => b.vlanId === 10)!;
    expect([...layout.members.get(vlan10.key)!].sort()).toEqual([fw, nas].sort());
    const docker = layout.bands.find((b) => b.kind === 'docker')!;
    expect(layout.members.get(docker.key)).toEqual(new Set([dock, container]));
  });

  it('draws a trunk as one line through each of its bands, a dot on each', () => {
    const { doc, fw } = fixture();
    const layout = lay(doc);
    const fwLines = layout.lines.filter((l) => l.ownerId === fw);
    expect(fwLines).toHaveLength(2);
    const trunk = fwLines.find((l) => l.dots.length === 2)!;
    expect(trunk.vlanIds.sort()).toEqual([20, 30]);
  });

  it('passes the line check: every line starts on its box and ends on a dot on a band', () => {
    expect(looseLines(lay(fixture().doc))).toEqual([]);
  });

  it('keeps a box where a person put it in this arrangement, and the lines follow it', () => {
    const { doc, nas } = fixture();
    const moved = placeInArrangement(doc, 'by_network', [{ id: nas, x: 801, y: -203 }], { now: NOW });
    expect(moved.batches.length).toBe(doc.batches.length + 1);
    expect(arrangementSpots(moved, 'by_network').get(nas)).toEqual({ x: 800, y: -204 });
    // Moving it again edits the same pin; the Canvas's LayoutPin is never written.
    const again = placeInArrangement(moved, 'by_network', [{ id: nas, x: 40, y: 400 }], { now: NOW });
    expect(again.nodes.filter((n) => parseNodeId(n.id).kind === 'ArrangementPin')).toHaveLength(1);
    expect(again.nodes.some((n) => parseNodeId(n.id).kind === 'LayoutPin')).toBe(false);
    const layout = lay(again);
    expect(layout.boxes.find((b) => b.id === nas)).toMatchObject({ x: 40, y: 400, placed: true });
    expect(looseLines(layout)).toEqual([]);
    // Placed above the bands, its line runs down from its bottom edge.
    const above = lay(moved);
    expect(above.lines.find((l) => l.ownerId === nas)!.y0).toBe(-204 + BOX_H);
    expect(looseLines(above)).toEqual([]);
  });
});
