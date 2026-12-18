import { describe, expect, it } from 'vitest';

import { addSketchPort, createSketchDevice } from '../../document/commands';
import { addEdge, addNode, begin, finish } from '../../document/freeform';
import { edgesIn, emptyDocument, identifier, parseNodeId, type Document } from '../../document/model';
import { addSubnet } from '../../document/networks';
import { addRoute } from '../../document/routes';
import { ADDRESS_CABLE_LABEL, acceptAddressCable, addressLinkFindings, addressLinks } from './addressLinks';

let tick = 0;
const at = () => ({ now: 1_700_000_000_000 + (tick += 1) * 1000 });

function device(doc: Document, hostname: string): { doc: Document; id: string } {
  const before = new Set(doc.nodes.map((x) => x.id));
  const next = createSketchDevice(doc, { hostname, ...at() });
  const id = next.nodes.find((x) => !before.has(x.id) && parseNodeId(x.id).kind === 'Device')!.id;
  return { doc: next, id };
}

/** A port on the device's chassis carrying one address on an interface of the port's name. */
function address(doc: Document, deviceId: string, port: string, value: string, prefix: string, connector = 'rj45'): { doc: Document; portId: string } {
  const chassis = doc.nodes.find((x) => parseNodeId(x.id).kind === 'Chassis' && edgesIn(doc, x.id, 'HasChassis')[0]?.from === deviceId)!.id;
  const before = new Set(doc.nodes.map((x) => x.id));
  let next = addSketchPort(doc, chassis, { label: port, connector, face: 'front' }, at());
  const portId = next.nodes.find((x) => !before.has(x.id) && parseNodeId(x.id).kind === 'PhysicalPort')!.id;
  next = addSubnet(next, { prefix, attach: [{ target: { kind: 'port', portId, interfaceName: port }, address: value }] }, at());
  return { doc: next, portId };
}

/** Two routers on a /31, as two separately pasted configs would leave them. */
function pair(): { doc: Document; edge: string; core: string; edgePort: string; corePort: string } {
  let doc = emptyDocument();
  const e = device(doc, 'edge-fw');
  const c = device(e.doc, 'core-rt');
  doc = c.doc;
  const a = address(doc, e.id, 'ge-0/0/1', '10.255.0.0/31', '10.255.0.0/31');
  const b = address(a.doc, c.id, 'xe-0/0/0', '10.255.0.1/31', '10.255.0.0/31');
  return { doc: b.doc, edge: e.id, core: c.id, edgePort: a.portId, corePort: b.portId };
}

describe('links from addresses', () => {
  it('suggests a cable for two devices alone in a /31, and adds it as one undo step', () => {
    const { doc, edgePort, corePort } = pair();
    const links = addressLinks(doc).filter((l) => l.kind === 'point-to-point');
    expect(links).toHaveLength(1);
    expect(links[0]).toMatchObject({ network: '10.255.0.0/31', a: { deviceName: 'core-rt', where: 'xe-0/0/0' }, b: { deviceName: 'edge-fw', where: 'ge-0/0/1' }, state: 'ready' });

    const [finding] = addressLinkFindings(doc, links, () => {});
    expect(finding).toMatchObject({ rule: 'address-link.point-to-point', severity: 'idea', title: 'core-rt xe-0/0/0 and edge-fw ge-0/0/1 are probably cabled' });
    expect(finding!.actions?.map((a) => a.label)).toEqual(['Add the cable']);

    const next = acceptAddressCable(doc, links[0]!, at());
    expect(next.batches.length).toBe(doc.batches.length + 1);
    expect(next.batches.at(-1)!.label).toBe(ADDRESS_CABLE_LABEL);
    const cable = edgesIn(next, edgePort, 'Terminates')[0]!.from;
    expect(edgesIn(next, corePort, 'Terminates').some((x) => x.from === cable)).toBe(true);
    // Once cabled it says nothing more.
    expect(addressLinkFindings(next, addressLinks(next))).toEqual([]);
  });

  it('offers no button where it cannot write, and says why a cable is left', () => {
    const { doc } = pair();
    const links = addressLinks(doc);
    expect(addressLinkFindings(doc, links)[0]!.actions).toBeUndefined();

    // Different plugs: an SFP cage on one end, RJ45 on the other.
    let d = emptyDocument();
    const x = device(d, 'a');
    const y = device(x.doc, 'b');
    d = address(y.doc, x.id, 'p1', '192.0.2.1/30', '192.0.2.0/30').doc;
    d = address(d, y.id, 'p2', '192.0.2.2/30', '192.0.2.0/30', 'sfp').doc;
    const [l] = addressLinks(d);
    expect(l).toMatchObject({ kind: 'point-to-point', state: 'clash' });
    expect(addressLinkFindings(d, [l!], () => {})[0]!.actions).toBeUndefined();
  });

  it('says nothing for a wider network, for one device, or for three in one /30', () => {
    let doc = emptyDocument();
    const a = device(doc, 'a');
    const b = device(a.doc, 'b');
    const c = device(b.doc, 'c');
    doc = address(c.doc, a.id, 'p1', '10.1.1.1/24', '10.1.1.0/24').doc;
    doc = address(doc, b.id, 'p1', '10.1.1.2/24', '10.1.1.0/24').doc;
    expect(addressLinks(doc)).toEqual([]);
    doc = address(doc, a.id, 'p2', '10.2.0.1/30', '10.2.0.0/30').doc;
    doc = address(doc, a.id, 'p3', '10.2.0.2/30', '10.2.0.0/30').doc;
    expect(addressLinks(doc)).toEqual([]);
    doc = address(doc, c.id, 'p1', '10.3.0.1/30', '10.3.0.0/30').doc;
    doc = address(doc, a.id, 'p4', '10.3.0.2/30', '10.3.0.0/30').doc;
    doc = address(doc, b.id, 'p4', '10.3.0.3/30', '10.3.0.0/30').doc;
    expect(addressLinks(doc).filter((l) => l.kind === 'point-to-point')).toEqual([]);
  });

  it('warns when one address is on two devices', () => {
    let doc = emptyDocument();
    const a = device(doc, 'sw1');
    const b = device(a.doc, 'sw2');
    doc = address(b.doc, a.id, 'vlan10', '10.9.0.1/24', '10.9.0.0/24').doc;
    doc = address(doc, b.id, 'vlan10', '10.9.0.1/24', '10.9.0.0/24').doc;
    const found = addressLinkFindings(doc, addressLinks(doc));
    expect(found).toHaveLength(1);
    expect(found[0]).toMatchObject({ rule: 'address-link.same-address', severity: 'warn', title: '10.9.0.1 is on 2 devices' });
  });

  it('names the device a static route goes through', () => {
    const p = pair();
    const doc = addRoute(p.doc, { deviceId: p.edge, destination: '10.20.0.0/16', via: '10.255.0.1' }, at()).doc;
    const hop = addressLinkFindings(doc, addressLinks(doc)).find((f) => f.rule === 'address-link.next-hop');
    expect(hop).toMatchObject({ title: 'edge-fw routes 10.20.0.0/16 through core-rt' });
    expect(hop!.why).toContain('core-rt xe-0/0/0');
  });

  it('pairs two IKE gateways that point at each other, and flags one that does not point back', () => {
    let doc = emptyDocument();
    const hq = device(doc, 'hq-fw');
    const br = device(hq.doc, 'branch-fw');
    doc = address(br.doc, hq.id, 'ge-0/0/0', '203.0.113.1/24', '203.0.113.0/24').doc;
    doc = address(doc, br.id, 'ge-0/0/0', '198.51.100.7/24', '198.51.100.0/24').doc;
    const gateway = (d: Document, owner: string, name: string, peer: string): Document => {
      const b = begin(d, at());
      const g = addNode(b, 'IkeGateway', { 'IkeGateway.name': identifier(name), 'IkeGateway.peer': { address: peer } });
      addEdge(b, 'HasIkeGateway', owner, g);
      return finish(b, 'add gateway');
    };
    doc = gateway(doc, hq.id, 'to-branch', '198.51.100.7');
    let vpn = addressLinkFindings(doc, addressLinks(doc)).filter((f) => f.rule === 'address-link.vpn-peer');
    expect(vpn.map((f) => f.title)).toEqual(["hq-fw's VPN to-branch ends on branch-fw"]);
    expect(vpn[0]!.fix).toContain('no gateway pointing back');

    doc = gateway(doc, br.id, 'to-hq', '203.0.113.1');
    vpn = addressLinkFindings(doc, addressLinks(doc)).filter((f) => f.rule === 'address-link.vpn-peer');
    expect(vpn.map((f) => f.title)).toEqual(['branch-fw and hq-fw are the two ends of one VPN']);
  });
});
