// ADR-0093 decision 5: a load balancer's virtual addresses, by hand, one undo step each.
import { describe, expect, it } from 'vitest';

import { NOW, estate } from './firmwareFixture';
import { LbRefusal, addVirtualServer, addressWords, editVirtualServer, parseMembers, removeVirtualServer, virtualServersOf, type VirtualServerInput } from './loadBalancers';
import { readPlain, writePlain } from './plain';
import { undo } from './undo';

const by = { actor: '01ARZ3NDEKTSV4RRFFQ69G5FAV' };
const web: VirtualServerInput = { name: 'web-443', address: '10.1.1.10', port: '443', protocol: 'tcp', enabled: true, translation: 'automap', members: '10.50.0.21:443\n10.50.0.22:443' };

describe('virtual addresses by hand', () => {
  it('adds a virtual server, its pool and members as one undo step, and survives the wire', () => {
    const { doc, ids } = estate();
    const made = addVirtualServer(doc, ids.fw1, web, { ...by, now: NOW + 100 });
    const [v] = virtualServersOf(made.doc, ids.fw1);
    expect(v).toEqual(
      expect.objectContaining({ id: made.id, name: 'web-443', address: '10.1.1.10', port: 443, protocol: 'tcp', enabled: true, translation: 'automap', pool: 'web-443', pasted: false }),
    );
    expect(v!.members.map((m) => `${m.address}:${m.port}`)).toEqual(['10.50.0.21:443', '10.50.0.22:443']);
    expect(addressWords(v!)).toBe('10.1.1.10 port 443 (TCP)');
    expect(made.doc.batches.at(-1)!.label).toBe('add virtual address');
    expect(virtualServersOf(readPlain(writePlain(made.doc)), ids.fw1)).toEqual(virtualServersOf(made.doc, ids.fw1));
    const back = undo(made.doc, made.doc.batches.at(-1)!.id, { ...by, now: NOW + 200 });
    expect(virtualServersOf(back, ids.fw1)).toEqual([]);
  });

  it('edits the fields and the members in one step, keeping members that stay', () => {
    const { doc, ids } = estate();
    const made = addVirtualServer(doc, ids.fw1, web, { ...by, now: NOW + 100 });
    const before = virtualServersOf(made.doc, ids.fw1)[0]!;
    const next = editVirtualServer(made.doc, made.id, { ...web, port: '', protocol: 'any', enabled: false, translation: 'none', members: '10.50.0.22:443, 10.50.0.23' }, { ...by, now: NOW + 101 });
    const v = virtualServersOf(next, ids.fw1)[0]!;
    expect([v.port, v.protocol, v.enabled, v.translation]).toEqual([null, 'any', false, 'none']);
    expect(v.members.map((m) => `${m.address}:${m.port ?? ''}`)).toEqual(['10.50.0.22:443', '10.50.0.23:']);
    expect(v.members.find((m) => m.address === '10.50.0.22')!.id).toBe(before.members.find((m) => m.address === '10.50.0.22')!.id);
    expect(next.batches.length).toBe(made.doc.batches.length + 1);
    expect(addressWords(v)).toBe('10.1.1.10 any port');
  });

  it('removes the virtual server with its pool and members', () => {
    const { doc, ids } = estate();
    const made = addVirtualServer(doc, ids.fw1, web, { ...by, now: NOW + 100 });
    const gone = removeVirtualServer(made.doc, made.id, { ...by, now: NOW + 101 });
    expect(virtualServersOf(gone, ids.fw1)).toEqual([]);
    const live = (k: string) => gone.nodes.filter((n) => n.id.startsWith(k) && n.absentSince === undefined).length;
    expect([live('lb-pool:'), live('lb-pool-member:')]).toEqual([0, 0]);
  });

  it('refuses in plain words: no name, a bad address or port, a member twice, the same address and port twice', () => {
    const { doc, ids } = estate();
    expect(() => addVirtualServer(doc, ids.fw1, { ...web, name: ' ' })).toThrow(LbRefusal);
    expect(() => addVirtualServer(doc, ids.fw1, { ...web, address: '10.1.1' })).toThrow(/not an address/);
    expect(() => addVirtualServer(doc, ids.fw1, { ...web, port: '70000' })).toThrow(/not a port/);
    expect(() => parseMembers('10.0.0.1:80\n10.0.0.1:80')).toThrow(/twice/);
    expect(() => parseMembers('web-1')).toThrow(/not a member/);
    const made = addVirtualServer(doc, ids.fw1, web);
    expect(() => addVirtualServer(made.doc, ids.fw1, { ...web, name: 'other' })).toThrow(/already takes 10.1.1.10 port 443/);
    expect(() => addVirtualServer(made.doc, ids.fw1, { ...web, port: '80' })).toThrow(/already has a virtual server named web-443/);
  });
});
