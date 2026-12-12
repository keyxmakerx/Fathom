// MOD-10 Wi-Fi commands. The guards are the REAL Rust ones (`bash scripts/build-wasm.sh` first); this file proves the
// commands build one undoable change each, that the engine accepts what they write, and that the guards' words come
// back untouched.
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { beforeAll, describe, expect, it } from 'vitest';

import { Engine } from '../engine/engine';
import { Mirror } from '../engine/mirror';
import { fileLoader } from '../engine/wasm';
import { applyChange, changeOf, readChange, writeChange } from './change';
import { createSketchDevice } from './commands';
import { edgesIn, edgesOut, emptyDocument, findNode, parseNodeId, type Document } from './model';
import { undo } from './undo';
import {
  WifiRefusalError,
  addWifiNetwork,
  bandsWords,
  broadcastWifi,
  broadcastsOf,
  checkedWifiChange,
  removeWifiNetwork,
  setWifiFields,
  stopBroadcasting,
  wifiNetworks,
  wifiOfDevice,
} from './wifi';

const WASM_PATH = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../public/engine/fathom_wasm.wasm');
if (!existsSync(WASM_PATH)) throw new Error(`${WASM_PATH} missing: run \`bash scripts/build-wasm.sh\` first.`);

const NOW = 1_700_000_000_000;
const ME = '01HF7YAT000000000000000007';
let tick = 0;
const at = () => ({ actor: ME, now: NOW + ++tick });

function twoAccessPoints(): { doc: Document; ap1: string; ap2: string; chassis1: string } {
  let doc = createSketchDevice(emptyDocument(), at());
  doc = createSketchDevice(doc, at());
  const devices = doc.nodes.filter((n) => parseNodeId(n.id).kind === 'Device').map((n) => n.id);
  const chassis1 = edgesOut(doc, devices[0], 'HasChassis')[0].to;
  return { doc, ap1: devices[0], ap2: devices[1], chassis1 };
}

let mirror: Mirror;
beforeAll(async () => {
  mirror = new Mirror(await Engine.init(fileLoader(WASM_PATH)));
});

describe('batch labels', () => {
  it('are cut to the 60 bytes the engine takes, so a name too long for the guard is refused by the guard, in words', () => {
    const { doc, ap1 } = twoAccessPoints();
    mirror.sync(doc);
    const ssid = 'w'.repeat(80);
    const added = addWifiNetwork(doc, { ssid, broadcastFrom: ap1 }, at());
    expect(new TextEncoder().encode(added.batches.at(-1)!.label).length).toBeLessThanOrEqual(60);
    expect(checkedWifiChange(mirror, doc, { kind: 'add', deviceId: ap1, fields: { ssid } }, at())).toMatchObject({ refused: expect.stringContaining('at most 32 octets') });
    const ok = addWifiNetwork(doc, { ssid: 'w'.repeat(32), broadcastFrom: ap1 }, at());
    const id = wifiNetworks(ok)[0].id;
    const renamed = setWifiFields(ok, id, { ssid }, at());
    expect(new TextEncoder().encode(renamed.batches.at(-1)!.label).length).toBeLessThanOrEqual(60);
  });
});

describe('addWifiNetwork', () => {
  it('is one batch: the Site (when the design has none), the network, its fields and the access point', () => {
    const { doc, ap1 } = twoAccessPoints();
    const next = addWifiNetwork(doc, { ssid: 'HomeNet', vlan: 30, bands: ['ghz6', 'ghz5'], security: 'wpa3_personal', hidden: true, broadcastFrom: ap1 }, at());
    expect(next.batches.length).toBe(doc.batches.length + 1);
    const [net] = wifiNetworks(next);
    expect(net).toMatchObject({ ssid: 'HomeNet', vlan: 30, bands: ['ghz5', 'ghz6'], security: 'wpa3_personal', hidden: true, deviceIds: [ap1] });
    const site = next.nodes.find((n) => parseNodeId(n.id).kind === 'Site')!;
    expect(edgesOut(next, site.id, 'HasWifiNetwork').map((e) => e.to)).toEqual([net.id]);
    expect(next.batches.at(-1)!.label).toBe('add Wi-Fi network HomeNet');
  });

  it('puts a second network on the same Site, and undo takes the whole thing back', () => {
    const { doc, ap1, ap2 } = twoAccessPoints();
    const one = addWifiNetwork(doc, { ssid: 'HomeNet', broadcastFrom: ap1 }, at());
    const two = addWifiNetwork(one, { ssid: 'Guest', broadcastFrom: ap2 }, at());
    expect(two.nodes.filter((n) => parseNodeId(n.id).kind === 'Site')).toHaveLength(1);
    const undone = undo(two, two.batches.at(-1)!.id, at());
    expect(wifiNetworks(undone).map((w) => w.ssid)).toEqual(['HomeNet']);
    expect(wifiNetworks(undone)[0].deviceIds).toEqual([ap1]);
  });

  it('refuses a name this design has, and a device that is not there', () => {
    const { doc, ap1 } = twoAccessPoints();
    const one = addWifiNetwork(doc, { ssid: 'HomeNet', broadcastFrom: ap1 }, at());
    expect(() => addWifiNetwork(one, { ssid: 'HomeNet' }, at())).toThrow(/already has a network named/);
    expect(() => addWifiNetwork(doc, { ssid: 'X', broadcastFrom: 'device:01HF7YAT00000000000000NONE' }, at())).toThrow(WifiRefusalError);
    expect(() => addWifiNetwork(doc, { ssid: 'X', vlan: 5000 }, at())).toThrow(/1 to 4094/);
    expect(() => addWifiNetwork(doc, { ssid: 'X', bands: ['ghz9'] }, at())).toThrow(/not a band/);
  });

  it('has no field for a passphrase', () => {
    const { doc, ap1 } = twoAccessPoints();
    const next = addWifiNetwork(doc, { ssid: 'HomeNet', broadcastFrom: ap1, ...({ passphrase: 'hunter2-hunter2' } as object) }, at());
    expect(JSON.stringify(next)).not.toContain('hunter2');
  });
});

describe('setWifiFields', () => {
  it('sets and clears fields as one change, and writes nothing for a clear of what is clear', () => {
    const { doc, ap1 } = twoAccessPoints();
    const one = addWifiNetwork(doc, { ssid: 'HomeNet', vlan: 30, broadcastFrom: ap1 }, at());
    const id = wifiNetworks(one)[0].id;
    const two = setWifiFields(one, id, { vlan: null, security: 'wpa2_personal', bands: ['ghz24'], note: 'upstairs' }, at());
    expect(two.batches.length).toBe(one.batches.length + 1);
    expect(wifiNetworks(two)[0]).toMatchObject({ vlan: null, security: 'wpa2_personal', bands: ['ghz24'], note: 'upstairs' });
    expect(() => setWifiFields(two, id, { hidden: null }, at())).toThrow(/Nothing was changed/);
    expect(setWifiFields(two, id, { bands: null }, at()).nodes.find((n) => n.id === id)!.fields['WifiNetwork.bands'].presence).toBe('absent');
  });

  it('refuses a rename to a name another network here has', () => {
    const { doc, ap1 } = twoAccessPoints();
    const one = addWifiNetwork(addWifiNetwork(doc, { ssid: 'A', broadcastFrom: ap1 }, at()), { ssid: 'B', broadcastFrom: ap1 }, at());
    const b = wifiNetworks(one).find((w) => w.ssid === 'B')!;
    expect(() => setWifiFields(one, b.id, { ssid: 'A' }, at())).toThrow(/already has a network named/);
  });
});

describe('broadcasting', () => {
  it('links a second access point, and stopping takes only that link away', () => {
    const { doc, ap1, ap2 } = twoAccessPoints();
    const one = addWifiNetwork(doc, { ssid: 'HomeNet', broadcastFrom: ap1 }, at());
    const id = wifiNetworks(one)[0].id;
    const both = broadcastWifi(one, ap2, id, at());
    expect(wifiNetworks(both)[0].deviceIds.sort()).toEqual([ap1, ap2].sort());
    expect(() => broadcastWifi(both, ap2, id, at())).toThrow(/already broadcasts/);
    const stopped = stopBroadcasting(both, ap1, id, at());
    expect(wifiNetworks(stopped)[0].deviceIds).toEqual([ap2]);
    expect(broadcastsOf(stopped, ap1).size).toBe(0);
    expect(() => stopBroadcasting(stopped, ap1, id, at())).toThrow(/does not broadcast/);
    expect(broadcastsOf(broadcastWifi(stopped, ap1, id, at()), ap1).has(id)).toBe(true);
  });

  it('removing the network drops every link to it and leaves the devices', () => {
    const { doc, ap1, ap2 } = twoAccessPoints();
    const added = addWifiNetwork(doc, { ssid: 'HomeNet', broadcastFrom: ap1 }, at());
    const id = wifiNetworks(added)[0].id;
    const both = broadcastWifi(added, ap2, id, at());
    const gone = removeWifiNetwork(both, id, at());
    expect(wifiNetworks(gone)).toEqual([]);
    expect(edgesIn(gone, id, 'Broadcasts').every((e) => e.absentSince !== undefined)).toBe(true);
    expect(findNode(gone, ap1)!.absentSince).toBeUndefined();
    expect(broadcastsOf(gone, ap1).size).toBe(0);
  });
});

describe('what the panel reads', () => {
  it('lists every network with a flag for this device, by device or by its chassis', () => {
    const { doc, ap1, ap2, chassis1 } = twoAccessPoints();
    const one = addWifiNetwork(addWifiNetwork(doc, { ssid: 'Guest', broadcastFrom: ap2 }, at()), { ssid: 'HomeNet', broadcastFrom: ap1 }, at());
    const read = wifiOfDevice(one, chassis1)!;
    expect(read.deviceId).toBe(ap1);
    expect(read.networks.map((n) => [n.ssid, n.here])).toEqual([['Guest', false], ['HomeNet', true]]);
    expect(wifiOfDevice(one, 'chassis:01HF7YAT00000000000000NONE')).toBeNull();
  });

  it('says bands in words', () => {
    expect(bandsWords(['ghz6', 'ghz24'])).toBe('2.4, 6 GHz');
    expect(bandsWords([])).toBe('');
  });
});

describe('checkedWifiChange, with the Rust guards', () => {
  it('refuses a name over 32 octets and a blank one in the guards own words, and changes nothing', () => {
    const { doc, ap1 } = twoAccessPoints();
    mirror.sync(doc);
    const long = checkedWifiChange(mirror, doc, { kind: 'add', deviceId: ap1, fields: { ssid: 'a'.repeat(33) } }, at());
    expect(long).toMatchObject({ refused: expect.stringContaining('at most 32 octets') });
    const blank = checkedWifiChange(mirror, doc, { kind: 'add', deviceId: ap1, fields: { ssid: '   ' } }, at());
    expect(blank).toMatchObject({ refused: expect.stringContaining('must not be blank') });
    expect(wifiNetworks(doc)).toEqual([]);
  });

  it('counts octets, not characters, and the engine takes what the commands write', () => {
    const { doc, ap1, ap2 } = twoAccessPoints();
    mirror.sync(doc);
    const made = checkedWifiChange(mirror, doc, { kind: 'add', deviceId: ap1, fields: { ssid: 'é'.repeat(16), vlan: 20, bands: ['ghz5'] } }, at());
    expect('doc' in made).toBe(true);
    if (!('doc' in made)) return;
    // The server reads the same change the browser sends.
    const change = changeOf(doc, made.doc);
    const wire = readChange(writeChange(change));
    expect(applyChange(doc, wire).nodes.length).toBe(made.doc.nodes.length);
    expect(() => mirror.sync(made.doc)).not.toThrow();
    const more = checkedWifiChange(mirror, made.doc, { kind: 'broadcast', deviceId: ap2, id: wifiNetworks(made.doc)[0].id }, at());
    expect('doc' in more).toBe(true);
    const wide = checkedWifiChange(mirror, made.doc, { kind: 'set', id: wifiNetworks(made.doc)[0].id, patch: { ssid: '€'.repeat(11) } }, at());
    expect(wide).toMatchObject({ refused: expect.stringContaining('at most 32 octets') });
  });

  it('words this modules own refusal the same way', () => {
    const { doc, ap1 } = twoAccessPoints();
    mirror.sync(doc);
    const one = addWifiNetwork(doc, { ssid: 'HomeNet', broadcastFrom: ap1 }, at());
    mirror.sync(one);
    expect(checkedWifiChange(mirror, one, { kind: 'add', deviceId: ap1, fields: { ssid: 'HomeNet' } }, at())).toMatchObject({ refused: expect.stringContaining('already has a network') });
  });
});
