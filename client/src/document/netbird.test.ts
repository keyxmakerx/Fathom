import { describe, expect, it } from 'vitest';

import { NOW, estate } from './firmwareFixture';
import { addOverlay, listOverlays, removeOverlay } from './overlays';
import {
  NetBirdRefusal,
  addGroup,
  addPolicy,
  addResource,
  addService,
  cleanDomain,
  cleanPorts,
  cleanResourceAddress,
  readNetBird,
  removeNetBirdItem,
  setGroupMember,
  setPolicy,
  setRoutingPeer,
  setService,
  setServiceTarget,
} from './netbird';
import { readPlain, writePlain } from './plain';
import { undo } from './undo';

const by = { actor: '01ARZ3NDEKTSV4RRFFQ69G5FAV' };
let t = NOW + 1000;
const at = () => ({ ...by, now: (t += 10) });

function network() {
  const { doc, ids } = estate();
  const made = addOverlay(doc, { name: 'Office', provider: 'netbird', range: '100.64.0.0/10', members: [{ deviceId: ids.sw1, address: '100.64.0.2' }, { deviceId: ids.fw1, address: '100.64.0.3' }] }, at());
  return { doc: made.doc, vpn: made.id, ids };
}

describe('NetBird records', () => {
  it('enters groups, a resource with its routing peer, a policy and a service, each one undo step', () => {
    let { doc, vpn, ids } = network();
    const staff = addGroup(doc, vpn, 'staff', at());
    doc = staff.doc;
    const servers = addGroup(doc, vpn, 'servers', at());
    doc = servers.doc;
    doc = setGroupMember(doc, staff.id, ids.sw1, true, at());
    const lan = addResource(doc, vpn, { name: 'lan', address: '10.20.0.0/24' }, at());
    doc = lan.doc;
    doc = setGroupMember(doc, servers.id, lan.id, true, at());
    doc = setRoutingPeer(doc, lan.id, ids.fw1, { metric: 100, masquerade: true }, at());
    const pol = addPolicy(doc, vpn, { name: 'staff-ssh', protocol: 'tcp', ports: '22, 8000-8100', fromIds: [staff.id], toIds: [servers.id] }, at());
    doc = pol.doc;
    const svc = addService(doc, vpn, { name: 'wiki', domain: 'Wiki.Example.com', mode: 'http', sso: true }, at());
    doc = setServiceTarget(svc.doc, svc.id, lan.id, 8080, at());

    const v = readNetBird(doc, vpn);
    expect(v.groups.map((g) => [g.name, g.memberIds.length])).toEqual([['servers', 1], ['staff', 1]]);
    expect(v.resources[0]).toMatchObject({ name: 'lan', address: '10.20.0.0/24', groupIds: [servers.id] });
    expect(v.resources[0].peers.map((p) => [p.hostname, p.metric, p.masquerade])).toEqual([['fw1', 100, true]]);
    expect(v.policies[0]).toMatchObject({ name: 'staff-ssh', protocol: 'tcp', ports: '22\n8000-8100', bidirectional: false, fromIds: [staff.id], toIds: [servers.id] });
    expect(v.services[0]).toMatchObject({ domain: 'wiki.example.com', mode: 'http', sso: true, password: false, pin: false });
    expect(v.services[0].targets).toMatchObject([{ targetId: lan.id, port: 8080 }]);

    // Undo takes the last step back and nothing else.
    const back = undo(doc, doc.batches.at(-1)!.id, at());
    expect(readNetBird(back, vpn).services[0].targets).toEqual([]);
    // The design survives a save and a reload.
    const reloaded = readPlain(writePlain(doc));
    expect(readNetBird(reloaded, vpn)).toEqual(v);
  });

  it('changes a policy, swapping its groups and clearing its ports', () => {
    let { doc, vpn } = network();
    const a = addGroup(doc, vpn, 'a', at());
    const b = addGroup(a.doc, vpn, 'b', at());
    const p = addPolicy(b.doc, vpn, { name: 'p', protocol: 'tcp', ports: '443', fromIds: [a.id], toIds: [b.id] }, at());
    doc = setPolicy(p.doc, p.id, { protocol: 'all', ports: '', bidirectional: true, fromIds: [b.id], toIds: [a.id] }, at());
    expect(readNetBird(doc, vpn).policies[0]).toMatchObject({ protocol: 'all', ports: '', bidirectional: true, fromIds: [b.id], toIds: [a.id] });
  });

  it('removing a group drops its memberships, and removing the VPN takes every record with it', () => {
    let { doc, vpn, ids } = network();
    const g = addGroup(doc, vpn, 'staff', at());
    doc = setGroupMember(g.doc, g.id, ids.sw1, true, at());
    const p = addPolicy(doc, vpn, { name: 'p', protocol: 'all', fromIds: [g.id], toIds: [g.id] }, at());
    doc = removeNetBirdItem(p.doc, g.id, at());
    const v = readNetBird(doc, vpn);
    expect(v.groups).toEqual([]);
    expect(v.policies[0]).toMatchObject({ fromIds: [], toIds: [] });
    const gone = removeOverlay(doc, vpn, at());
    expect(listOverlays(gone)).toEqual([]);
    expect(readNetBird(gone, vpn)).toEqual({ groups: [], policies: [], resources: [], services: [] });
  });

  it('refuses what is not a port, a domain or an address, and anything that is not in the design', () => {
    expect(cleanPorts('22, 8000 - 8100\n22')).toBe('22\n8000-8100\n22');
    expect(() => cleanPorts('0')).toThrow(NetBirdRefusal);
    expect(() => cleanPorts('9000-80')).toThrow(NetBirdRefusal);
    expect(() => cleanPorts('PrivateKey')).toThrow(NetBirdRefusal);
    expect(cleanResourceAddress('10.20.0.5')).toBe('10.20.0.5');
    expect(cleanResourceAddress('Files.Example.com')).toBe('files.example.com');
    expect(() => cleanResourceAddress('10.20.0.5/24')).toThrow(NetBirdRefusal);
    expect(() => cleanResourceAddress('not a name')).toThrow(NetBirdRefusal);
    const { doc, vpn } = network();
    expect(() => addService(doc, vpn, { name: 's', domain: 'user:pw@host', mode: 'http' }, at())).toThrow(NetBirdRefusal);
    expect(() => addPolicy(doc, vpn, { name: 'p', protocol: 'all', fromIds: ['overlay-group:01ARZ3NDEKTSV4RRFFQ69G5FAV'] }, at())).toThrow(NetBirdRefusal);
    expect(() => addGroup(doc, 'overlay-network:01ARZ3NDEKTSV4RRFFQ69G5FAV', 'x', at())).toThrow(NetBirdRefusal);
  });

  it('keeps only whether each sign-in is on', () => {
    const { doc, vpn } = network();
    const s = addService(doc, vpn, { name: 'wiki', domain: 'wiki.example.com', mode: 'tcp', password: true, pin: true }, at());
    const v = readNetBird(setService(s.doc, s.id, { pin: false }, at()), vpn).services[0];
    expect([v.sso, v.password, v.pin]).toEqual([false, true, false]);
    const fields = s.doc.nodes.find((n) => n.id === s.id)!.fields;
    expect(Object.keys(fields).sort()).toEqual(['OverlayService.domain', 'OverlayService.mode', 'OverlayService.name', 'OverlayService.password_on', 'OverlayService.pin_on']);
  });

  it('never repeats a refused value back, because it may be a key someone pasted in the wrong box', () => {
    const key = '2WF+k/FE9kbKAlAY1+B/UTfUyDHuo2ufDyiYu17aQ+U=';
    for (const f of [() => cleanPorts(key), () => cleanDomain(key), () => cleanResourceAddress(key), () => cleanResourceAddress(`${key}/24`)]) {
      let message = '';
      try {
        f();
      } catch (e) {
        message = (e as Error).message;
      }
      expect(message).not.toBe('');
      expect(message).not.toContain('2WF');
    }
    expect(() => cleanPorts(key)).toThrow('That is not a port. Write a number from 1 to 65535, or a range like 8000-8100.');
  });
});
