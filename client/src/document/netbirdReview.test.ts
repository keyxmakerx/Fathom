import { describe, expect, it } from 'vitest';

import { NOW, estate } from './firmwareFixture';
import { addGroup, addPolicy, readNetBird } from './netbird';
import { acceptNetBird, matchPeer, readNetBirdReading, reviewNetBird, type NetBirdReading } from './netbirdReview';
import { addOverlay, overlayById } from './overlays';
import { undo } from './undo';

const by = { actor: '01ARZ3NDEKTSV4RRFFQ69G5FAV' };
let t = NOW + 1000;
const at = () => ({ ...by, now: (t += 10) });

function network(members: 'none' | 'both' = 'both') {
  const { doc, ids } = estate();
  const made = addOverlay(
    doc,
    {
      name: 'Office',
      provider: 'netbird',
      range: '100.64.0.0/10',
      members: members === 'both' ? [{ deviceId: ids.sw1!, address: '100.64.0.2' }, { deviceId: ids.fw1!, address: '100.64.0.3' }] : [],
    },
    at(),
  );
  return { doc: made.doc, vpn: made.id, ids: ids as Record<string, string> };
}

/** A reading in the shape the reader writes (helpers/reader/src/netbird.rs). */
function reading(over: Record<string, unknown> = {}): NetBirdReading {
  const raw = {
    peers: [
      { id: 'p1', name: 'sw1', hostname: 'sw1', ip: '100.64.0.2', groups: ['staff'] },
      { id: 'p2', name: 'fw1', hostname: 'fw1', ip: '100.64.0.3', groups: ['servers'] },
      { id: 'p3', name: 'ghost', hostname: 'ghost', ip: '100.64.0.9', groups: [] },
    ],
    groups: [
      { id: 'g1', name: 'staff', peers: ['p1'], resources: [] },
      { id: 'g2', name: 'servers', peers: ['p2'], resources: ['r1'] },
    ],
    policies: [
      {
        name: 'staff-ssh',
        enabled: true,
        rules: [{ enabled: true, bidirectional: false, protocol: 'tcp', ports: ['22'], portRanges: [[8000, 8100]], sources: ['staff'], destinations: ['servers'], destinationResource: null }],
      },
    ],
    networks: [
      {
        id: 'n1',
        name: 'office',
        resources: [{ id: 'r1', name: 'lan', type: 'subnet', address: '10.20.0.0/24', enabled: true, groups: ['servers'] }],
        routers: [{ peer: 'p2', peerGroups: [], metric: 100, masquerade: true, enabled: true }],
      },
    ],
    services: [
      {
        domain: 'wiki.example.com',
        mode: 'http',
        enabled: true,
        ssoOn: true,
        passwordOn: false,
        pinOn: false,
        linkOn: false,
        headerOn: true,
        restrictedOn: false,
        targets: [{ id: 'r1', type: 'subnet', host: '10.20.0.5', port: 8080, enabled: true }],
      },
    ],
    routes: null,
    ...over,
  };
  const r = readNetBirdReading(raw);
  if (!r) throw new Error('the fixture is not a reading');
  return r;
}

const state = (rows: ReturnType<typeof reviewNetBird>, key: string) => rows.find((r) => r.key === key)?.state;

describe('a NetBird reading against the design', () => {
  it('is New for what the design lacks, Differs for peers it has but did not tie by id, and never guesses a stranger', () => {
    const { doc, vpn } = network();
    const rows = reviewNetBird(doc, vpn, reading());
    expect(state(rows, 'peer:p1')).toBe('differ');
    expect(state(rows, 'peer:p3')).toBe('unmatched');
    expect(state(rows, 'group:staff')).toBe('new');
    expect(state(rows, 'resource:lan')).toBe('new');
    expect(state(rows, 'policy:staff-ssh')).toBe('new');
    expect(state(rows, 'service:wiki.example.com')).toBe('new');
    // The policy waits for the two groups it runs between.
    expect(rows.find((r) => r.key === 'policy:staff-ssh')!.needs.sort()).toEqual(['group:servers', 'group:staff']);
    // An unmatched peer writes nothing and offers nothing to tick.
    expect(rows.find((r) => r.key === 'peer:p3')).toMatchObject({ writes: false, ticked: false });
  });

  it('writes the ticked rows as one undo step, and a second read of the same estate has nothing left to change', () => {
    const { doc, vpn, ids } = network();
    const rd = reading();
    const rows = reviewNetBird(doc, vpn, rd);
    const keys = rows.filter((r) => r.writes && r.ticked).map((r) => r.key);
    const before = doc.batches.length;
    const next = acceptNetBird(doc, vpn, rd, keys, [], at());
    expect(next.batches.length).toBe(before + 1);

    const v = readNetBird(next, vpn);
    expect(v.groups.map((g) => g.name).sort()).toEqual(['servers', 'staff']);
    expect(v.groups.find((g) => g.name === 'staff')!.memberIds).toEqual([ids.sw1]);
    const lan = v.resources.find((r) => r.name === 'lan')!;
    expect(lan).toMatchObject({ address: '10.20.0.0/24' });
    expect(lan.peers.map((p) => [p.deviceId, p.metric, p.masquerade])).toEqual([[ids.fw1, 100, true]]);
    expect(v.groups.find((g) => g.name === 'servers')!.memberIds.sort()).toEqual([ids.fw1, lan.id].sort());
    expect(v.policies[0]).toMatchObject({ name: 'staff-ssh', protocol: 'tcp', ports: '22\n8000-8100' });
    expect(v.services[0]).toMatchObject({ domain: 'wiki.example.com', sso: true, header: true, password: false });
    expect(v.services[0]!.targets).toMatchObject([{ targetId: lan.id, port: 8080 }]);
    // The peer id is stored, so a later read does not have to match by name.
    expect(overlayById(next, vpn)!.members.map((m) => m.peerId).sort()).toEqual(['p1', 'p2']);

    const again = reviewNetBird(next, vpn, rd);
    expect(again.filter((r) => r.writes)).toEqual([]);
    expect(state(again, 'peer:p1')).toBe('match');

    // One undo takes the whole read back.
    expect(readNetBird(undo(next, next.batches.at(-1)!.id, at()), vpn).groups).toEqual([]);
  });

  it('leaves out a row whose group was not ticked, rather than write a policy between nothing', () => {
    const { doc, vpn } = network();
    const rd = reading();
    const next = acceptNetBird(doc, vpn, rd, ['policy:staff-ssh', 'group:staff'], [], at());
    expect(readNetBird(next, vpn).policies).toEqual([]);
  });

  it('marks what NetBird no longer lists Gone, never ticks it, and says nothing is gone from a list that was cut short', () => {
    const made = network();
    let doc = made.doc;
    const vpn = made.vpn;
    const old = addGroup(doc, vpn, 'retired', at());
    doc = old.doc;
    const pol = addPolicy(doc, vpn, { name: 'old-rule', protocol: 'all' }, at());
    doc = pol.doc;
    // The design's VPN has to be the one the group hangs from; rebuild on the same document.
    const rows = reviewNetBird(doc, vpn, reading());
    const gone = rows.filter((r) => r.state === 'gone');
    expect(gone.map((r) => r.thing).sort()).toEqual(['old-rule', 'retired']);
    expect(gone.every((r) => r.writes && !r.ticked)).toBe(true);
    const cut = reviewNetBird(doc, vpn, reading({ services: [] }), ['services']);
    expect(cut.some((r) => r.kind === 'service' && r.state === 'gone')).toBe(false);
  });

  it('matches a peer by its stored id first, then its address, then a whole hostname that names one device, and never by a part', () => {
    const { doc, vpn, ids } = network();
    const members = overlayById(doc, vpn)!.members.map((m) => ({ ...m }));
    const devices = [
      { id: ids.sw1!, hostname: 'sw1' },
      { id: ids.sw2!, hostname: 'sw2' },
      { id: 'twin', hostname: 'SW2' },
    ];
    const peer = { id: 'p', name: null, hostname: 'sw1', ip: null, groups: [] };
    expect(matchPeer(peer, members, devices)).toBe(ids.sw1);
    expect(matchPeer({ ...peer, hostname: 'sw', ip: '100.64.0.3' }, members, devices)).toBe(ids.fw1);
    expect(matchPeer({ ...peer, hostname: 'sw' }, members, devices)).toBeNull();
    expect(matchPeer({ ...peer, hostname: 'sw2' }, members, devices)).toBeNull();
    members[0]!.peerId = 'p';
    expect(matchPeer({ ...peer, hostname: 'zzz', ip: '1.2.3.4' }, members, devices)).toBe(members[0]!.deviceId);
  });

  it('does not draw a policy that is off or goes straight to one resource, and says why', () => {
    const { doc, vpn } = network();
    const rule = { enabled: true, bidirectional: false, protocol: 'all', ports: [], portRanges: [], sources: ['staff'], destinations: [], destinationResource: null };
    const rd = reading({
      policies: [
        { name: 'off', enabled: false, rules: [rule] },
        { name: 'to-one', enabled: true, rules: [{ ...rule, destinationResource: 'r1' }] },
      ],
    });
    const rows = reviewNetBird(doc, vpn, rd);
    expect(rows.find((r) => r.key === 'policy:off')).toMatchObject({ state: 'unmatched', writes: false });
    expect(rows.find((r) => r.key === 'policy:to-one')).toMatchObject({ state: 'unmatched', writes: false });
  });

  it('refuses what is not a reading', () => {
    expect(readNetBirdReading(null)).toBeNull();
    expect(readNetBirdReading({ peers: [] })).toBeNull();
    expect(readNetBirdReading({ peers: [], groups: [], policies: [], networks: [], services: [] })).not.toBeNull();
  });

  it('writes neither of two policies that would be drawn under one name', () => {
    const { doc, vpn } = network();
    const rule = (port: string) => ({ enabled: true, bidirectional: false, protocol: 'tcp', ports: [port], portRanges: [], sources: ['staff'], destinations: ['servers'], destinationResource: null });
    const rd = reading({
      policies: [
        { name: 'access', enabled: true, rules: [rule('22')] },
        { name: 'Access', enabled: true, rules: [rule('3389')] },
      ],
    });
    const rows = reviewNetBird(doc, vpn, rd, []);
    const mine = rows.filter((r) => r.kind === 'policy');
    expect(mine).toHaveLength(2);
    expect(mine.every((r) => r.state === 'unmatched' && !r.writes && !r.ticked)).toBe(true);
    expect(new Set(mine.map((r) => r.key)).size).toBe(2);
    const keys = rows.filter((r) => r.writes && r.ticked).map((r) => r.key);
    const next = acceptNetBird(doc, vpn, rd, keys, [], at());
    expect(readNetBird(next, vpn).policies.map((p) => p.name)).not.toContain('access');
  });

  it('leaves a member\'s address alone when NetBird lists the peer with none', () => {
    const { doc, vpn } = network();
    const rd = reading({ peers: [{ id: 'p1', name: 'sw1', hostname: 'sw1', ip: null, groups: [] }] });
    const rows = reviewNetBird(doc, vpn, rd, []);
    const row = rows.find((r) => r.key === 'peer:p1');
    expect(row?.state).toBe('differ');
    const next = acceptNetBird(doc, vpn, rd, ['peer:p1'], [], at());
    const m = overlayById(next, vpn)?.members.find((x) => x.address === '100.64.0.2');
    expect(m?.peerId).toBe('p1');
  });
});
