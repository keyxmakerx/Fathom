// The paste path against the REAL module (`bash scripts/build-wasm.sh` first),
// with secrets as long as a device will take (CLAUDE.md rule 2).
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { beforeAll, describe, expect, it } from 'vitest';

import { PasteCard } from './PasteCard';

import { captureOf } from '../../document/capture';
import { changesOf } from '../../document/change';
import { BOX_W, createFreeBox, moveFree } from '../../document/freeform';
import { edgesIn, emptyDocument, findNode, parseNodeId } from '../../document/model';
import { tiePlan } from '../../document/portTies';
import { haPairOf, viewOf } from '../../document/view';
import { setChassisField } from '../../document/edit';
import { writePlain } from '../../document/plain';
import { Engine } from '../../engine/engine';
import { Mirror } from '../../engine/mirror';
import { fileLoader } from '../../engine/wasm';
import { devicePlatform, interfacesOf, platformChoices, previewPaste, sameNamed, worthReading } from './pasteConfig';
import { treeDictionaries } from '../../engine/treeDictionaries';

const WASM_PATH = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../../public/engine/fathom_wasm.wasm');
if (!existsSync(WASM_PATH)) throw new Error(`${WASM_PATH} missing: run \`bash scripts/build-wasm.sh\` first.`);

// Real devices take long secrets: an IKE key to 128 chars, an SNMP community, an OSPF/BGP key.
const IKE = 'FATHOMPASTEike' + 'k7Qz'.repeat(30);
const SNMP = 'FATHOMPASTEsnmp' + 'Rw9x'.repeat(16);
const BGP = 'FATHOMPASTEbgp' + 'Hn3m'.repeat(12);
// Short ones too: the value-shape detector alone must not be what the test leans on.
const SHORT = ['hunter22', 'n0cR3ad', 'bgpK3y1', 'Rt8pass'];
const SECRETS = [IKE, SNMP, BGP, ...SHORT];

const CONFIG = (host: string) => `set system host-name ${host}
set interfaces ge-0/0/0 unit 0 family inet address 203.0.113.2/30
set interfaces xe-0/0/1 unit 0 family inet address 10.0.0.1/24
set interfaces st0 unit 0 family inet address 10.255.0.1/30
set security ike policy ike-pol pre-shared-key ascii-text ${IKE}
set snmp community ${SNMP} authorization read-only
set protocols bgp group ISP neighbor 203.0.113.1 authentication-key ${BGP}
set protocols bgp group ISP neighbor 203.0.113.9 authentication-key bgpK3y1
set protocols ospf area 0.0.0.0 interface ge-0/0/0.0 authentication simple-password n0cR3ad
set system root-authentication plain-text-password-value Rt8pass
set security ike policy ike-two pre-shared-key ascii-text hunter22
`;

function bytesInclude(hay: Uint8Array, needle: string): boolean {
  const n = new TextEncoder().encode(needle);
  outer: for (let i = 0; i + n.length <= hay.length; i++) {
    for (let j = 0; j < n.length; j++) if (hay[i + j] !== n[j]) continue outer;
    return true;
  }
  return false;
}

let mirror: Mirror;
beforeAll(async () => {
  mirror = new Mirror(await Engine.init(fileLoader(WASM_PATH), treeDictionaries()));
});

describe('previewPaste', () => {
  it('reads hostname, interfaces and addresses; reports destroyed values by kind, never the values', () => {
    const p = previewPaste(mirror, emptyDocument(), CONFIG('srx-new'), { x: 0, y: 0 });
    expect(p.hostname).toBe('srx-new');
    expect(p.platform).toBe('junos-srx');
    const ge = p.interfaces.find((i) => i.name === 'ge-0/0/0');
    expect(ge?.addresses).toEqual(['203.0.113.2/30']);
    expect(p.destroyed.length).toBeGreaterThan(0);
    expect(p.destroyed.reduce((n, d) => n + d.count, 0)).toBeGreaterThanOrEqual(3);
    expect(p.match).toBeNull();
    expect(p.attachDoc).toBeNull();
    for (const s of SECRETS) {
      expect(JSON.stringify(p)).not.toContain(s);
      expect(bytesInclude(writePlain(p.addDoc), s)).toBe(false);
    }
  });

  it('adds a box with the hostname, a port per physical interface and the capture attached', () => {
    const p = previewPaste(mirror, emptyDocument(), CONFIG('srx-new'), { x: 40, y: 80 });
    const device = p.addDoc.nodes.find((n) => parseNodeId(n.id).kind === 'Device')!;
    expect(device.fields['Device.hostname']?.value).toBe('srx-new');
    const labels = p.addDoc.nodes
      .filter((n) => parseNodeId(n.id).kind === 'PhysicalPort')
      .map((n) => n.fields['PhysicalPort.label']?.value)
      .sort();
    expect(labels).toEqual(['ge-0/0/0', 'xe-0/0/1']);
    const cap = captureOf(p.addDoc, device.id);
    expect(cap).not.toBeNull();
    for (const s of SECRETS) expect(cap!.lines.map((l) => l.text).join('\n')).not.toContain(s);
    expect(interfacesOf(p.addDoc, device.id).map((i) => i.name)).toEqual(expect.arrayContaining(['ge-0/0/0', 'xe-0/0/1']));
    // Each port made from the config is tied to the interface it was made for, in the same undo step.
    for (const port of p.addDoc.nodes.filter((n) => parseNodeId(n.id).kind === 'PhysicalPort')) {
      const tie = edgesIn(p.addDoc, port.id, 'Occupies');
      expect(tie.length).toBe(1);
      expect(findNode(p.addDoc, tie[0].from)!.fields['Interface.name']?.value).toBe(port.fields['PhysicalPort.label']?.value);
    }
    const untied = tiePlan(p.addDoc, device.id, [])!.rows.map((r) => r.name);
    expect(untied).not.toContain('ge-0/0/0');
    expect(untied).not.toContain('xe-0/0/1');
  });

  // #518: BIG-IP names a port by slot and port (`1.1`) and its management port `mgmt` (F5 tmsh reference 17.0.0,
  // net interface, read 2026-12-20). The dot there is part of the port's name, not a unit as elsewhere, and a self IP
  // or a trunk is no port at all. A SYNTHETIC config, as the reader's own tests use.
  it('adds a port for each BIG-IP interface, 1.1 and mgmt included, and none for a self IP or a trunk', () => {
    const BIGIP = `#TMSH-VERSION: 17.1.1
net interface 1.1 {
    media-active 10000SFPCU-FD
}
net interface 1.2 { }
net interface mgmt { }
net trunk /Common/uplinks {
    interfaces { 1.1 1.2 }
}
net vlan /Common/internal {
    interfaces {
        1.2 { }
        uplinks { tagged }
    }
    tag 20
}
net self /Common/self_internal {
    address 10.1.20.2/24
    vlan /Common/internal
}
sys global-settings {
    hostname bigip-lab.example.net
}
`;
    const p = previewPaste(mirror, emptyDocument(), BIGIP, { x: 40, y: 80 });
    expect(p.platform).toBe('bigip');
    const device = p.addDoc.nodes.find((n) => parseNodeId(n.id).kind === 'Device')!;
    const ports = p.addDoc.nodes.filter((n) => parseNodeId(n.id).kind === 'PhysicalPort');
    expect(ports.map((n) => n.fields['PhysicalPort.label']?.value).sort()).toEqual(['1.1', '1.2', 'mgmt']);
    // `1.1` says nothing about the optic in it, so no connector is claimed.
    expect(ports.map((n) => n.fields['PhysicalPort.connector'])).toEqual([undefined, undefined, undefined]);
    for (const port of ports) {
      const tie = edgesIn(p.addDoc, port.id, 'Occupies');
      expect(tie.length).toBe(1);
      expect(findNode(p.addDoc, tie[0].from)!.fields['Interface.name']?.value).toBe(port.fields['PhysicalPort.label']?.value);
    }
    expect(tiePlan(p.addDoc, device.id, [])!.rows.map((r) => r.name)).toEqual([]);
  });

  it('adds a port for each VIPRION blade interface, 1/1.2 and 1/mgmt included', () => {
    // VIPRION 2200 platform guide (techdocs.f5.com pg-viprion-2200, read 2026-12-20): "interface 1/1.2 (slot 1,
    // interface 1.2)", and "1/mgmt" in its example output.
    const VIPRION = `#TMSH-VERSION: 17.1.1
net interface 1/1.1 { }
net interface 1/1.2 { }
net interface 2/1.1 { }
net interface 1/mgmt { }
sys global-settings {
    hostname viprion-lab.example.net
}
`;
    const p = previewPaste(mirror, emptyDocument(), VIPRION, { x: 40, y: 80 });
    expect(p.platform).toBe('bigip');
    const labels = p.addDoc.nodes.filter((n) => parseNodeId(n.id).kind === 'PhysicalPort').map((n) => n.fields['PhysicalPort.label']?.value);
    expect(labels.sort()).toEqual(['1/1.1', '1/1.2', '1/mgmt', '2/1.1']);
  });

  it('still reads a dot as a unit on every other platform', () => {
    const p = previewPaste(mirror, emptyDocument(), `${CONFIG('srx-dots')}set interfaces ge-0/0/2 unit 5 family inet address 10.9.0.1/24\n`, { x: 40, y: 80 });
    const labels = p.addDoc.nodes.filter((n) => parseNodeId(n.id).kind === 'PhysicalPort').map((n) => n.fields['PhysicalPort.label']?.value);
    expect(labels.some((l) => typeof l === 'string' && l.includes('.'))).toBe(false);
  });

  it('offers to attach to the same-named device, in either letter case, without touching the original', () => {
    const base = createFreeBox(emptyDocument(), { x: 0, y: 0, hostname: 'srx-old' }).doc;
    const p = previewPaste(mirror, base, CONFIG('SRX-OLD'), { x: 200, y: 0 });
    expect(p.match?.hostname).toBe('srx-old');
    expect(p.match?.hasCapture).toBe(false);
    expect(p.attachDoc).not.toBeNull();
    expect(captureOf(p.attachDoc!, p.match!.deviceId)).not.toBeNull();
    expect(captureOf(base, p.match!.deviceId)).toBeNull();
    for (const s of SECRETS) expect(bytesInclude(writePlain(p.attachDoc!), s)).toBe(false);
  });

  it('cannot attach to a device that already carries a capture', () => {
    const first = previewPaste(mirror, emptyDocument(), CONFIG('srx-old'), { x: 0, y: 0 });
    const p = previewPaste(mirror, first.addDoc, CONFIG('srx-old'), { x: 200, y: 0 });
    expect(p.match?.hasCapture).toBe(true);
    expect(p.attachDoc).toBeNull();
    expect(sameNamed(first.addDoc, 'srx-old')?.hasCapture).toBe(true);
  });

  it('a refusal quotes no secret from the first line', () => {
    let message = '';
    try {
      previewPaste(mirror, emptyDocument(), 'enable secret 0 hunter22\nsnmp-server community n0cR3ad RO\n', { x: 0, y: 0 });
    } catch (e) {
      message = e instanceof Error ? e.message + (e as { detail?: string }).detail : String(e);
    }
    expect(message).not.toBe('');
    for (const s of SHORT) expect(message).not.toContain(s);
  });

  it('does not offer Attach when two devices share the name', () => {
    const one = createFreeBox(emptyDocument(), { x: 0, y: 0, hostname: 'dup' }).doc;
    const two = createFreeBox(one, { x: 200, y: 0, hostname: 'dup' }).doc;
    const p = previewPaste(mirror, two, CONFIG('dup'), { x: 400, y: 0 });
    expect(p.match?.ambiguous).toBe(true);
    expect(p.attachDoc).toBeNull();
  });

  it('refuses text the dictionary reads nothing from', () => {
    expect(() => previewPaste(mirror, emptyDocument(), 'hello\nworld\nthis is not a config\n', { x: 0, y: 0 })).toThrow();
  });
});

// The server refuses a change whose provenance names anyone but the signed-in account (`WrongAuthor`,
// `fathom-workspace`'s `check_shape`). The module stamps a paste `UserId::LOCAL`; `previewPaste` is handed the
// account (`opts.actor`) and must hand back documents that carry it, on every record and op the paste added.
describe('previewPaste: who the paste names (ADR-0053)', () => {
  const ME = '01ARZ3NDEKTSV4RRFFQ69G5FAV';

  /** What the server's change check reads: every record a change carries, and every authored op in it. */
  function authorsOfChange(before: ReturnType<typeof emptyDocument>, after: ReturnType<typeof emptyDocument>): string[] {
    const named: string[] = [];
    for (const c of changesOf(before, after)) {
      for (const r of c.provenance) named.push(r.assertedBy);
      for (const op of c.batch.ops) if (op.type === 'tombstone' || op.type === 'revive') named.push(op.by);
    }
    return named;
  }

  it('Add as a new device: every record the change carries names the signed-in account', () => {
    const base = emptyDocument();
    const p = previewPaste(mirror, base, CONFIG('srx-who'), { x: 0, y: 0 }, { actor: ME });
    const named = authorsOfChange(base, p.addDoc);
    expect(named.length).toBeGreaterThan(10);
    expect(new Set(named)).toEqual(new Set([ME]));
  });

  it('Attach: the same, and the design it was attached to is not rewritten', () => {
    const base = createFreeBox(emptyDocument(), { x: 0, y: 0, hostname: 'srx-who', actor: ME }).doc;
    const p = previewPaste(mirror, base, CONFIG('srx-who'), { x: 200, y: 0 }, { actor: ME });
    expect(p.attachDoc).not.toBeNull();
    const named = authorsOfChange(base, p.attachDoc!);
    expect(named.length).toBeGreaterThan(10);
    expect(new Set(named)).toEqual(new Set([ME]));
    expect(p.attachDoc!.provenance.slice(0, base.provenance.length)).toEqual(base.provenance);
  });

  it('leaves records that were already in the design as they were, whoever they name', () => {
    const base = createFreeBox(emptyDocument(), { x: 0, y: 0, hostname: 'srx-old' }).doc;
    expect(new Set(base.provenance.map((r) => r.assertedBy))).toEqual(new Set(['00000000000000000000000000']));
    const p = previewPaste(mirror, base, CONFIG('srx-old'), { x: 200, y: 0 }, { actor: ME });
    expect(p.attachDoc!.provenance.slice(0, base.provenance.length)).toEqual(base.provenance);
    expect(authorsOfChange(base, p.attachDoc!).every((a) => a === ME)).toBe(true);
  });

  it('with no account (a local, signed-out use) the module\'s own author stands', () => {
    const p = previewPaste(mirror, emptyDocument(), CONFIG('srx-local'), { x: 0, y: 0 });
    expect(new Set(authorsOfChange(emptyDocument(), p.addDoc))).toEqual(new Set(['00000000000000000000000000']));
  });
});

describe('which device is this from', () => {
  const VAGUE = 'set system host-name sw-vague\nset interfaces ge-0/0/1 description uplink\n';

  it('surfaces the candidates when the engine cannot tell, and obeys the answer', () => {
    let choices: ReturnType<typeof platformChoices> = null;
    try {
      previewPaste(mirror, emptyDocument(), VAGUE, { x: 0, y: 0 });
    } catch (e) {
      choices = platformChoices(e);
    }
    expect(choices).not.toBeNull();
    expect(choices).toContain('junos-ex');
    const p = previewPaste(mirror, emptyDocument(), VAGUE, { x: 0, y: 0 }, undefined, 'junos-ex');
    expect(p.platform).toBe('junos-ex');
    expect(p.hostname).toBe('sw-vague');
  });

  it('is not a choice for any other error', () => {
    expect(platformChoices(new Error('no'))).toBeNull();
  });

  it('reads a placed device\'s own platform for the attach path', () => {
    const doc = emptyDocument();
    expect(devicePlatform(doc, 'device:missing')).toBeNull();
  });
});

describe('worthReading', () => {
  it('leaves a single line alone', () => {
    expect(worthReading('hello')).toBe(false);
    expect(worthReading('a\nb')).toBe(true);
  });
});

// #444: a BIG-IP HA pair. Each unit pastes its own config; the second joins the first's device.
const UNIT = (host: string, own: string, secret: string) => `sys global-settings {
    hostname ${host}
}
cm device-group /Common/lb-pair1 {
    devices {
        /Common/bigip-a.example.net { }
        /Common/bigip-b.example.net { }
    }
    type sync-failover
}
cm traffic-group /Common/traffic-group-1 {
    unit-id 1
}
net vlan /Common/internal {
    tag 20
}
net self /Common/self_${host.slice(0, 7)} {
    address ${own}/24
    traffic-group /Common/traffic-group-local-only
    vlan internal
}
net self /Common/self_float {
    address 10.20.0.10/24
    traffic-group /Common/traffic-group-1
    vlan internal
}
ltm monitor http /Common/m1 {
    password ${secret}
}
`;

describe('previewPaste, a second unit of an HA pair', () => {
  const A = 'Mq7vR2pX9kLwT4'; // a monitor password as long as a person types
  const B = 'Zt4nB8qY1cHsV6';
  const first = (): ReturnType<typeof previewPaste> => previewPaste(mirror, emptyDocument(), UNIT('bigip-a.example.net', '10.20.0.11', A), { x: 0, y: 0 });

  it('offers to join the pair, and the join holds neither unit\'s password', () => {
    const a = first();
    expect(a.pair).toBeNull();
    const second = previewPaste(mirror, a.addDoc, UNIT('bigip-b.example.net', '10.20.0.12', B), { x: 0, y: 0 });
    expect(second.pair).not.toBeNull();
    const pair = second.pair!;
    expect(pair.group).toBe('lb-pair1');
    expect(pair.firstUnit).toBe('bigip-a.example.net');
    expect(pair.rows.some((r) => r.outcome === 'own' && r.name.includes('self_bigip-b'))).toBe(true);
    expect(pair.rows.some((r) => r.outcome === 'agrees' && r.kind === 'Vlan')).toBe(true);
    expect(pair.joinDoc).not.toBeNull();
    const chassis = pair.joinDoc!.nodes.filter((n) => parseNodeId(n.id).kind === 'Chassis' && n.absentSince === undefined);
    expect(chassis.map((c) => c.fields['Chassis.hostname']?.value).sort()).toEqual(['bigip-a.example.net', 'bigip-b.example.net']);
    for (const s of [A, B]) {
      expect(JSON.stringify(second)).not.toContain(s);
      expect(bytesInclude(writePlain(pair.joinDoc!), s)).toBe(false);
    }
  });

  it('draws the joined unit beside the first on the canvas, not placed yet, until it is moved (sign-off f5-ha-join-look)', () => {
    const a = first();
    const pair = previewPaste(mirror, a.addDoc, UNIT('bigip-b.example.net', '10.20.0.12', B), { x: 0, y: 0 }).pair!;
    const view = viewOf(pair.joinDoc!, []);
    const [one, two] = [view.free.find((f) => f.pairOf === undefined)!, view.free.find((f) => f.pairOf !== undefined)!];
    expect(one.hostname).toBe('bigip-a.example.net');
    expect(two.hostname).toBe('bigip-b.example.net');
    expect(two.pairOf).toEqual({ id: one.id, name: 'bigip-a.example.net' });
    expect(two.x).toBe(one.x + BOX_W + 96);
    expect(two.y).toBe(one.y);
    // It is still not placed: Inventory lists both units under Not placed.
    expect(view.unplaced.map((c) => c.id).sort()).toEqual([one.id, two.id].sort());
    // A move pins it, and it is a plain box from then on.
    const moved = viewOf(moveFree(pair.joinDoc!, [{ id: two.id, x: 400, y: 200 }]), []);
    const placed = moved.free.find((f) => f.id === two.id)!;
    expect([placed.x, placed.y, placed.pairOf]).toEqual([400, 200, undefined]);
  });

  it('draws one band round the pair, named by its group, with its traffic group and floating address (#444 P3)', () => {
    const a = first();
    const pair = previewPaste(mirror, a.addDoc, UNIT('bigip-b.example.net', '10.20.0.12', B), { x: 0, y: 0 }).pair!;
    const view = viewOf(pair.joinDoc!, []);
    expect(view.pairs).toHaveLength(1);
    const band = view.pairs![0]!;
    expect(band.deviceId).toBe(pair.deviceId);
    expect(band.name).toBe('lb-pair1');
    expect(band.groups).toEqual(['traffic-group-1']);
    expect(band.floats).toEqual(['10.20.0.10']);
    expect(band.unitIds.sort()).toEqual(view.free.map((f) => f.id).sort());
    // One unit alone is no pair.
    expect(viewOf(a.addDoc, []).pairs).toEqual([]);
    // The trace's header names the pair the same way (a trace from either unit is from the pair).
    expect(haPairOf(pair.joinDoc!, pair.deviceId)?.name).toBe('lb-pair1');
    expect(haPairOf(a.addDoc, pair.deviceId)).toBeNull();
  });

  it('renames a unit on its own, never its pair\'s device (#444 P3)', () => {
    const a = first();
    const pair = previewPaste(mirror, a.addDoc, UNIT('bigip-b.example.net', '10.20.0.12', B), { x: 0, y: 0 }).pair!;
    const before = viewOf(pair.joinDoc!, []);
    const b = before.free.find((f) => f.hostname === 'bigip-b.example.net')!;
    expect(before.unplaced.find((c) => c.id === b.id)!.unitName).toBe(true);
    const renamed = viewOf(setChassisField(pair.joinDoc!, b.id, 'hostname', 'lb-west-b'), []);
    expect(renamed.free.map((f) => f.hostname).sort()).toEqual(['bigip-a.example.net', 'lb-west-b']);
    expect(findNode(pair.joinDoc!, pair.deviceId)!.fields['Device.hostname']?.value).toBe('bigip-a.example.net');
  });

  it('draws the join on the card: the pair, what agrees, what is the unit\'s own, and the gate line', () => {
    const a = first();
    const b = UNIT('bigip-b.example.net', '10.20.0.12', B).replace('    unit-id 1\n', '    unit-id 1\n    auto-failback-enabled enabled\n');
    const preview = previewPaste(mirror, a.addDoc, b, { x: 0, y: 0 });
    const html = renderToStaticMarkup(
      createElement(PasteCard, { state: { kind: 'card', preview, base: a.addDoc }, onText: () => {}, onPlatform: () => {}, onChoose: () => {}, onCancel: () => {} }),
    );
    expect(html).toContain('Join lb-pair1 as its second unit, beside bigip-a.example.net');
    expect(html).toContain('Same as bigip-a.example.net');
    expect(html).toContain('self_bigip-b');
    expect(html).toContain('Reads differently');
    expect(html).toContain('traffic-group-1');
    expect(html).toContain('The gate destroyed');
    expect(html).not.toContain(B);
    expect(html).not.toContain(A);
  });

  it('names no pair for a look-alike group', () => {
    const a = first();
    const other = UNIT('bigip-b.example.net', '10.20.0.12', B).replace('/Common/lb-pair1', '/Common/LB-Pair1');
    expect(previewPaste(mirror, a.addDoc, other, { x: 0, y: 0 }).pair).toBeNull();
  });
});
