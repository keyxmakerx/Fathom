import { createElement, type ReactNode } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { afterEach, describe, expect, it } from 'vitest';

import type { DeviceReading, ReadingPanel } from '../../api/deviceRead';
import type { VaultEntry } from '../../api/vault';
import { setDeviceField } from '../../document/edit';
import { createIssue } from '../../document/issues';
import { edgesOut, emptyDocument, type Document } from '../../document/model';
import { TYPED_AS_WRITTEN, addStep, createPlan, startPlan } from '../../document/plans';
import { addBox, eth, tick } from '../troubleshoot/fixtures';
import { ReadDialogHost, ReadLine, ReadNow, ReadingChip, ReadingsTab, usableLogins, when, whyOff } from './Reading';
import { ReadingContext, resetReadingStore, seedReading, type ReadingPlace } from './store';

const ORG = 'org1';
const DESIGN = 'design1';
const on: DeviceReading = { server: true, reader: true, on: true, usable: true, ranges: [{ cidr: '10.20.0.0/24', snmpPort: 161, sshPort: 22, login: null }], setBy: null, setAt: null };

function estate(): { doc: Document; device: string } {
  let doc = emptyDocument();
  const a = addBox(doc, 'access-sw3', eth(48));
  doc = a.doc;
  doc = addBox(doc, 'dist-sw2', eth(4)).doc;
  doc = setDeviceField(doc, a.box.device, 'management_address', '10.20.0.14', tick());
  doc = setDeviceField(doc, a.box.device, 'os_version', '17.9.4', tick());
  return { doc, device: a.box.device };
}

const reading = {
  system: { name: 'access-sw3' },
  inventory: [{ index: 1, class: 3, containedIn: 0, serial: 'JAE24410ABC', softwareRev: '17.12.3' }],
  interfaces: [{ index: 48, name: 'Gi1/0/48', type: 6, operStatus: 1 }],
  lldp: { local: [{ portNum: 48, portId: 'Gi1/0/48' }], remote: [{ localPortNum: 48, sysName: 'dist-sw2', portId: 'Te1/1/3' }] },
};

function chassisOf(doc: Document, device: string): string {
  return edgesOut(doc, device, 'HasChassis')[0]!.to;
}

function panel(over: Partial<ReadingPanel> = {}): ReadingPanel {
  return {
    readings: [
      { id: 'r2', readBy: 'a', readByName: 'Key Maker', readAt: Date.now(), durationMs: 4200, incomplete: [], failed: [], macLeftOut: null, withheld: 0, hostKey: null, platform: null, certificate: null, reading },
      { id: 'r1', readBy: 'b', readByName: 'Sam Ortiz', readAt: 1_790_000_000_000, durationMs: 3000, incomplete: [], failed: [], macLeftOut: null, withheld: 0, hostKey: null, platform: null, certificate: null, reading: null },
    ],
    configs: [],
    proxmox: [],
    macArp: null,
    macArpChanges: null,
    dismissed: [],
    ...over,
  };
}

function render(place: ReadingPlace, node: ReactNode): string {
  return renderToStaticMarkup(createElement(ReadingContext.Provider, { value: place }, node));
}

afterEach(resetReadingStore);

describe('device reading in the device panel (sign-off r100)', () => {
  it('lists what differs, offers Accept all, and counts it on the chip', () => {
    const { doc, device } = estate();
    seedReading(DESIGN, device, { panel: { status: 'ready', value: panel() } }, ORG, on);
    const place: ReadingPlace = { organisation: ORG, design: DESIGN, doc, canDraw: true, onEdit: () => undefined };
    const tab = render(place, createElement(ReadingsTab, { deviceId: device }));
    expect(tab).toContain('Differs from the drawing · 3');
    expect(tab).toContain('JAE24410ABC');
    expect(tab).toContain('Add cable');
    expect(tab).toContain('Accept all 3');
    expect(tab).toContain('by <b>Key Maker</b>');
    expect(tab).toContain('Took 4.2 s. 1 ports up, 0 down.');
    expect(tab).toContain('Earlier readings');
    expect(tab).toContain('by Sam Ortiz');
    expect(tab).toContain('Read MAC and ARP');
    expect(render(place, createElement(ReadingChip, { deviceId: device }))).toContain('3 differ from drawing');
    expect(render(place, createElement(ReadLine, { deviceId: device }))).toContain('Read <b>today at');
  });

  it('says a plan under way and an open issue, marks the row a plan sets, and leaves it out of Accept all (r106)', () => {
    let { doc, device } = estate();
    const gate = TYPED_AS_WRITTEN;
    const p = createPlan(doc, { title: 'Swap the chassis', gate, ...tick() });
    doc = addStep(p.doc, p.id, { kind: 'other', change: 'Record the serial', edit: { t: 'field', id: chassisOf(doc, device), key: 'Chassis.serial', value: 'FOC99' }, gate, ...tick() }).doc;
    doc = startPlan(doc, p.id, tick());
    doc = createIssue(doc, { deviceId: device, title: 'Uplink flapping', steps: [{ topic: 'link', question: 'Is the uplink up?' }], gate, ...tick() }).doc;
    seedReading(DESIGN, device, { panel: { status: 'ready', value: panel() } }, ORG, on);
    const place: ReadingPlace = { organisation: ORG, design: DESIGN, doc, canDraw: true, onEdit: () => undefined };
    const tab = render(place, createElement(ReadingsTab, { deviceId: device }));
    expect(tab).toContain('Plan “Swap the chassis” is under way on this device. Read now still reads');
    expect(tab).toContain('“Uplink flapping” is open on this device');
    expect(tab).toContain('The plan “Swap the chassis”, under way now, sets this to FOC99. Accepting it here would put back what the plan changes.');
    expect(tab).toContain('Accept all 2');
    expect(tab).toContain('Leaves out 1 a plan changes.');
    expect(render(place, createElement(ReadLine, { deviceId: device }))).toContain('Plan “Swap the chassis” under way');
  });

  it('shows a reader nothing to press, and a dismissed difference not at all', () => {
    const { doc, device } = estate();
    seedReading(DESIGN, device, { panel: { status: 'ready', value: panel({ dismissed: [{ field: 'serial', value: 'JAE24410ABC' }] }) } }, ORG, on);
    const place: ReadingPlace = { organisation: ORG, design: DESIGN, doc, canDraw: false, onEdit: () => undefined };
    const tab = render(place, createElement(ReadingsTab, { deviceId: device }));
    expect(tab).toContain('Differs from the drawing · 2');
    expect(tab).not.toContain('JAE24410ABC');
    expect(tab).not.toContain('Accept');
    expect(tab).not.toContain('Dismiss');
    expect(render(place, createElement(ReadNow, { deviceId: device }))).toBe('');
  });

  it('says never read, and shows nothing where the server does not read devices', () => {
    const { doc, device } = estate();
    seedReading(DESIGN, device, { panel: { status: 'ready', value: panel({ readings: [] }) } }, ORG, on);
    const place: ReadingPlace = { organisation: ORG, design: DESIGN, doc, canDraw: true, onEdit: () => undefined };
    expect(render(place, createElement(ReadingsTab, { deviceId: device }))).toContain('Never read.');
    expect(render(place, createElement(ReadLine, { deviceId: device }))).toContain('Never read');
    // Read now is there, held until the logins have loaded.
    expect(render(place, createElement(ReadNow, { deviceId: device }))).toMatch(/<button[^>]*disabled=""[^>]*data-testid="read-now"/);
    resetReadingStore();
    seedReading(DESIGN, device, { panel: { status: 'ready', value: panel() } }, ORG, { ...on, server: false });
    expect(render(place, createElement(ReadingsTab, { deviceId: device }))).toBe('');
    expect(render(place, createElement(ReadingChip, { deviceId: device }))).toBe('');
  });

  it('says a refusal once, in words, with what to do', () => {
    const { doc, device } = estate();
    const halt = { kind: 'failed' as const, code: 'engine_changed', message: 'x', identity: { protocol: 'snmp' as const, value: '800000090300AAAA91A2B3C4', keyType: null }, previous: '8000000903001C2B3D4E5F60', read: 'device' as const };
    seedReading(DESIGN, device, { panel: { status: 'ready', value: panel() }, halt }, ORG, on);
    const place: ReadingPlace = { organisation: ORG, design: DESIGN, doc, canDraw: true, onEdit: () => undefined };
    const tab = render(place, createElement(ReadingsTab, { deviceId: device }));
    expect(tab).toContain("this isn&#x27;t the device Fathom read before");
    expect(tab).toContain('from …3D4E5F60 to …91A2B3C4');
    expect(tab).toContain('Confirm the new one');
  });
});

describe('the configuration, read over SSH (ADR-0082 §4.1)', () => {
  const FP = 'SHA256:/d1tvcieVX3qdA57VhyjGjMJOESBaYv/AxSs54GFg+0';
  const config = {
    id: 'c1',
    readBy: 'a',
    readByName: 'Key Maker',
    readAt: Date.now(),
    durationMs: 900,
    incomplete: [],
    failed: [],
    macLeftOut: null,
    withheld: 0,
    hostKey: FP,
    certificate: null,
    platform: 'junos-srx',
    reading: {
      outputs: [
        {
          command: 'show configuration | display set',
          text: 'set system host-name srx-lab\nset system root-authentication encrypted-password <REDACTED:password>\n',
          drops: 2,
          incomplete: false,
          exit: 0,
        },
      ],
    },
  };

  // A device drawn by hand says no platform; the person chose Juniper SRX for this read.
  const srx = estate;
  const chosen = { sshPlatform: 'junos-srx' };

  it('shows what was read, under which host key, with what the gate removed', () => {
    const { doc, device } = srx();
    seedReading(DESIGN, device, { ...chosen, panel: { status: 'ready', value: panel({ configs: [config, { ...config, id: 'c0', readAt: 1_790_000_000_000, reading: null }] }) } }, ORG, on);
    const place: ReadingPlace = { organisation: ORG, design: DESIGN, doc, canDraw: true, onEdit: () => undefined };
    const tab = render(place, createElement(ReadingsTab, { deviceId: device }));
    expect(tab).toContain('over SSH <span class="read-ro">(read-only)</span>');
    expect(tab).toContain('host key <span class="m">…s54GFg+0</span>');
    expect(tab).toContain('2 passwords removed before it left the reader.');
    expect(tab).toContain('show configuration | display set');
    expect(tab).toContain('set system host-name srx-lab');
    expect(tab).toContain('Compare with the drawing');
    expect(tab).toContain('Read before');
  });

  it('counts a configuration read in the head and the tab, when the details were never read', () => {
    const { doc, device } = srx();
    seedReading(DESIGN, device, { panel: { status: 'ready', value: panel({ readings: [], configs: [config] }) } }, ORG, on);
    const place: ReadingPlace = { organisation: ORG, design: DESIGN, doc, canDraw: true, onEdit: () => undefined };
    const line = render(place, createElement(ReadLine, { deviceId: device }));
    expect(line).not.toContain('Never read');
    expect(line).toContain('by <b>Key Maker</b>');
    const tab = render(place, createElement(ReadingsTab, { deviceId: device }));
    expect(tab).not.toContain('Never read');
    expect(tab).toContain('Its details haven&#x27;t been read yet.');
  });

  it('asks what a hand-drawn device is, then says which command runs before the first read', () => {
    const { doc, device } = srx();
    seedReading(DESIGN, device, { panel: { status: 'ready', value: panel() } }, ORG, on);
    const place: ReadingPlace = { organisation: ORG, design: DESIGN, doc, canDraw: true, onEdit: () => undefined };
    const ask = render(place, createElement(ReadingsTab, { deviceId: device }));
    expect(ask).toContain('What is it?');
    expect(ask).toContain('Juniper SRX');
    expect(ask).toContain('Arista EOS');
    expect(ask).not.toContain('data-testid="read-config"');

    resetReadingStore();
    seedReading(DESIGN, device, { ...chosen, panel: { status: 'ready', value: panel() } }, ORG, on);
    const tab = render(place, createElement(ReadingsTab, { deviceId: device }));
    expect(tab).toContain('runs only “show configuration | display set”');
    // Held until the logins have loaded.
    expect(tab).toMatch(/<button[^>]*disabled=""[^>]*data-testid="read-config"/);

    // Someone who can't draw is not asked.
    resetReadingStore();
    seedReading(DESIGN, device, { panel: { status: 'ready', value: panel() } }, ORG, on);
    const reader = render({ ...place, canDraw: false }, createElement(ReadingsTab, { deviceId: device }));
    expect(reader).not.toContain('What is it?');
    expect(reader).toContain('doesn&#x27;t say which it is yet');
  });

  it('says a changed host key, in its own case, and offers to confirm it', () => {
    const { doc, device } = srx();
    const halt = {
      kind: 'failed' as const,
      code: 'host_key_changed',
      message: 'x',
      identity: { protocol: 'ssh' as const, value: 'SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAbC9', keyType: 'ssh-ed25519' },
      previous: FP,
      read: 'config' as const,
    };
    seedReading(DESIGN, device, { ...chosen, panel: { status: 'ready', value: panel() }, halt }, ORG, on);
    const place: ReadingPlace = { organisation: ORG, design: DESIGN, doc, canDraw: true, onEdit: () => undefined };
    const tab = render(place, createElement(ReadingsTab, { deviceId: device }));
    expect(tab).toContain('Its SSH host key changed from …s54GFg+0 to …AAAAAbC9');
    expect(tab).toContain('Confirm the new one');
  });

  it('says a refused login waits, and while it waits offers the login, not Try again (r117)', () => {
    const { doc, device } = srx();
    const place: ReadingPlace = { organisation: ORG, design: DESIGN, doc, canDraw: true, onEdit: () => undefined };
    const retryAt = Date.UTC(2026, 10, 12, 14, 5);
    const at = new Date(retryAt).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    const refused = { kind: 'failed' as const, code: 'login_refused', message: 'x', identity: null, previous: null, read: 'config' as const, retryAt };
    seedReading(DESIGN, device, { ...chosen, panel: { status: 'ready', value: panel() }, halt: refused }, ORG, on);
    const first = render(place, createElement(ReadingsTab, { deviceId: device }));
    expect(first).toContain('Not read: the login was refused');
    expect(first).toContain(`cannot lock the device’s account, Fathom sends this login to it again after ${at}`);
    expect(first).toContain('Try again');

    resetReadingStore();
    const message = 'The device refused this login 2 times in a row. Fathom waits 15 minutes before it sends it again.';
    const cooling = { ...refused, code: 'cooling_down', message };
    seedReading(DESIGN, device, { ...chosen, panel: { status: 'ready', value: panel() }, halt: cooling }, ORG, on);
    const waiting = render(place, createElement(ReadingsTab, { deviceId: device }));
    expect(waiting).toContain('Not read: waiting after a refused login');
    expect(waiting).toContain(message);
    expect(waiting).toContain(`Nothing was sent. Fathom sends this login to it again after ${at}.`);
    expect(waiting).toContain('Open the login');
    expect(waiting).not.toContain('Try again');
  });

  it('offers only read-only logins over SSH, never an SNMP one', () => {
    const e = (over: Partial<VaultEntry>): VaultEntry =>
      ({ id: 'L1', name: 'srx-ro', kind: 'login', readOnly: true, snmpAuth: null, fathom: { state: 'on' }, usedOn: [{ design: DESIGN, element: 'dev' }], ...over }) as VaultEntry;
    const list = usableLogins([e({}), e({ id: 'L2', kind: 'snmp', snmpAuth: 'sha256' }), e({ id: 'L3', readOnly: false })], DESIGN, 'dev', null, 'ssh');
    expect(list.map((l) => l.entry.id)).toEqual(['L1']);
    expect(usableLogins([e({})], DESIGN, 'dev', null).length).toBe(0);
  });
});

describe('when Read now can be pressed', () => {
  const entry = (over: Partial<VaultEntry>): VaultEntry =>
    ({ id: 'L1', name: 'core-ro', kind: 'snmp', readOnly: true, snmpAuth: 'sha256', fathom: { state: 'on' }, usedOn: [], ...over }) as VaultEntry;

  it('offers logins marked on the device or set for its range, read-only SNMP with a copy for Fathom', () => {
    const range = { cidr: '10.20.0.0/24', snmpPort: 161, sshPort: 22, login: 'L2' };
    const list = usableLogins(
      [
        entry({ usedOn: [{ design: DESIGN, element: 'dev' }] }),
        entry({ id: 'L2', name: 'range-ro' }),
        entry({ id: 'L3', usedOn: [{ design: DESIGN, element: 'dev' }], readOnly: false }),
        entry({ id: 'L4', usedOn: [{ design: DESIGN, element: 'dev' }], fathom: null }),
      ],
      DESIGN,
      'dev',
      range,
    );
    expect(list.map((l) => [l.entry.id, l.from])).toEqual([
      ['L1', 'Marked on this device'],
      ['L2', 'Set for the range 10.20.0.0/24'],
    ]);
  });

  it('gives the first reason it cannot', () => {
    const one = [{ entry: entry({}), from: '' }];
    expect(whyOff({ ...on, on: false }, '10.20.0.14', one)?.head).toBe('Reading is off');
    expect(whyOff(on, null, one)?.head).toBe('No management address');
    expect(whyOff(on, '10.40.1.9', one)?.todo).toBe("10.40.1.9 isn't in a range a Steward has listed.");
    expect(whyOff(on, '10.20.0.14', [])?.head).toBe('No read-only login');
    expect(whyOff({ ...on, reader: false }, '10.20.0.14', one)?.head).toBe("The reader isn't answering");
    expect(whyOff(on, '10.20.0.14', one)).toBeNull();
  });

  it('says when in words a person reads', () => {
    const now = new Date(2026, 10, 2, 21, 0).getTime();
    expect(when(new Date(2026, 10, 2, 20, 14).getTime(), now)).toBe('today at 20:14');
    expect(when(new Date(2026, 10, 1, 9, 2).getTime(), now)).toBe('yesterday at 09:02');
    expect(when(new Date(2026, 9, 28, 16, 40).getTime(), now)).toBe('28 Oct at 16:40');
  });
});

describe('how an identity is shown for typing', () => {
  it('ends a host key on two whole groups of four, the 8 a person types', async () => {
    const { identityGroups, lastEight, typedEight } = await import('../../api/deviceRead');
    const fp = { protocol: 'ssh' as const, value: 'SHA256:/d1tvcieVX3qdA57VhyjGjMJOESBaYv/AxSs54GFg+0', keyType: 'ssh-ed25519' };
    const g = identityGroups(fp);
    expect(g.slice(-2).join('')).toBe(lastEight('ssh', fp.value));
    expect(g.slice(1).join('')).toBe(fp.value.slice(7));
    expect(typedEight('ssh', 's54G Fg+0')).toBe('s54GFg+0');
    expect(typedEight('snmp', '3d4e 5f60')).toBe('3D4E5F60');
    const engine = identityGroups({ protocol: 'snmp', value: '8000000903001c2b3d4e5f60', keyType: null });
    expect(engine.slice(-4).join('')).toBe('3D4E5F60');
  });
});

describe('a Proxmox host, read over its API (ADR-0103, card d57)', () => {
  const CERT = '7B:22:0A:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:3C:D9:E1';
  const kept = {
    id: 'p1',
    readBy: 'a',
    readByName: 'Key Maker',
    readAt: Date.now(),
    durationMs: 1200,
    incomplete: [],
    failed: [],
    macLeftOut: null,
    withheld: 0,
    hostKey: null,
    platform: null,
    certificate: CERT,
    drops: 2,
    unread: 14,
    reading: {
      version: '9.0.3',
      cluster: { name: 'lab' },
      nodes: [
        { name: 'access-sw3', online: true, local: true, interfaces: [] },
        { name: 'pve-02', online: true, local: false, interfaces: [] },
      ],
      guests: [{ vmid: 104, node: 'access-sw3', type: 'qemu', status: 'running', template: false, name: 'gitea', tags: [], nics: [] }],
    },
  };

  it('says what the newest reading found, under which certificate, and what the reader dropped', () => {
    const { doc, device } = estate();
    seedReading(DESIGN, device, { panel: { status: 'ready', value: panel({ proxmox: [kept] }) } }, ORG, on);
    const place: ReadingPlace = { organisation: ORG, design: DESIGN, doc, canDraw: true, onEdit: () => undefined };
    const tab = render(place, createElement(ReadingsTab, { deviceId: device }));
    expect(tab).toContain('over the Proxmox API <span class="read-ro">(read-only)</span>: cluster “lab”, 2 nodes, 1 guest');
    expect(tab).toContain('certificate <span class="m">…66778899AA3CD9E1</span>');
    expect(tab).toContain('2 values that looked like a password were dropped in the reader.');
    expect(tab).toContain('Review what it found');
    // A Proxmox host's tab is about Proxmox: no SNMP warning, and no MAC and ARP or Configuration part never read.
    expect(tab).not.toContain('why-off');
    expect(tab).not.toContain('MAC and ARP');
    expect(tab).not.toContain('Configuration');
    // A Proxmox read counts in the head's line when nothing else was ever read.
    seedReading(DESIGN, device, { panel: { status: 'ready', value: panel({ readings: [], proxmox: [kept] }) } }, ORG, on);
    const line = render(place, createElement(ReadLine, { deviceId: device }));
    expect(line).not.toContain('Never read');
    expect(line).toContain('by <b>Key Maker</b>');
  });

  it('asks to pin the certificate on first contact, with the three commands for a read-only token', () => {
    const { doc, device } = estate();
    seedReading(
      DESIGN,
      device,
      {
        dialog: 'proxmox',
        halt: { kind: 'confirm', identity: { protocol: 'proxmox', value: CERT, keyType: null }, state: 'seen', previous: null },
        panel: { status: 'ready', value: panel() },
      },
      ORG,
      on,
    );
    const place: ReadingPlace = { organisation: ORG, design: DESIGN, doc, canDraw: true, onEdit: () => undefined };
    const dialog = render(place, createElement(ReadDialogHost, { deviceId: device }));
    expect(dialog).toContain('Read access-sw3 over the Proxmox API');
    expect(dialog).toContain('https://10.20.0.14:8006');
    expect(dialog).toContain('a certificate whose SHA-256 is');
    expect(dialog).toContain('<mark>66 77 88 99 AA 3C D9 E1</mark>');
    expect(dialog).toContain('Type its last 16 characters to confirm');
    expect(dialog).toContain('No token was sent and nothing was read.');
    expect(dialog).toContain('pveum user token add fathom@pve reader -privsep 1 -expire &lt;unix time&gt;');
    expect(dialog).toContain("pveum acl modify / -token &#x27;fathom@pve!reader&#x27; -role PVEAuditor");
    expect(dialog).toContain('the reader beside the server');
  });

  it('offers only read-only API logins for it', () => {
    const entry = (over: Partial<VaultEntry>): VaultEntry =>
      ({ id: 'T1', name: 'pve-reader', kind: 'api', readOnly: true, snmpAuth: null, fathom: { state: 'on' }, usedOn: [{ design: DESIGN, element: 'dev' }], ...over }) as VaultEntry;
    const api = entry({});
    const login = entry({ id: 'L1', kind: 'login' });
    expect(usableLogins([api, login], DESIGN, 'dev', null, 'proxmox').map((l) => l.entry.kind)).toEqual(['api']);
    expect(usableLogins([{ ...api, readOnly: false }], DESIGN, 'dev', null, 'proxmox')).toEqual([]);
    expect(whyOff(on, '10.20.0.14', [], 'proxmox')?.todo).toContain('fathom@pve!reader');
  });
});
