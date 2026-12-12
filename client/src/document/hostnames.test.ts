// MOD-11 hostname commands. The guards are the REAL Rust ones (`bash scripts/build-wasm.sh` first); this file proves the
// commands build one undoable change each, that the engine accepts what they write, that a name the scalar refuses is
// refused in the Rust words (no rule is copied here), and that the panel reads what was written.
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { beforeAll, describe, expect, it } from 'vitest';

import { Engine } from '../engine/engine';
import { Mirror } from '../engine/mirror';
import { fileLoader } from '../engine/wasm';
import { applyChange, changeOf, readChange, writeChange } from './change';
import { createSketchDevice, removeChassis } from './commands';
import { addContainer, addPublishedPort, containersOnDevice, removeContainer } from './docker';
import { setDeviceField } from './edit';
import { checkedDocument } from './guards';
import {
  HostnameRefusalError,
  addHostname,
  checkedHostnameChange,
  containerHostnames,
  hostnames,
  hostnamesOfDevice,
  proxyChoices,
  removeHostname,
  routedCount,
  setHostnameFields,
  setRoutedVia,
  setServedBy,
  setTls,
  storedName,
  updateHostname,
} from './hostnames';
import { edgesIn, edgesOut, emptyDocument, findNode, parseNodeId, type Document } from './model';
import { undo } from './undo';

const WASM_PATH = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../public/engine/fathom_wasm.wasm');
if (!existsSync(WASM_PATH)) throw new Error(`${WASM_PATH} missing: run \`bash scripts/build-wasm.sh\` first.`);

const NOW = 1_700_000_000_000;
const ME = '01HF7YAT000000000000000007';
let tick = 0;
const at = () => ({ actor: ME, now: NOW + ++tick });

interface Fixture {
  doc: Document;
  host: string;
  fw: string;
  immich: string;
  caddy: string;
  port: string;
}

/** A Docker host with `immich` (publishing 2283) and `caddy`, and a second device (a firewall). */
function fixture(): Fixture {
  let doc = createSketchDevice(emptyDocument(), at());
  doc = createSketchDevice(doc, at());
  const [host, fw] = doc.nodes.filter((n) => parseNodeId(n.id).kind === 'Device').map((n) => n.id);
  doc = setDeviceField(doc, host, 'hostname', 'dockerhost', at());
  doc = setDeviceField(doc, fw, 'hostname', 'fw1', at());
  doc = addContainer(doc, { hostDeviceId: host, name: 'immich' }, at());
  doc = addContainer(doc, { hostDeviceId: host, name: 'caddy' }, at());
  const [immich, caddy] = ['immich', 'caddy'].map((n) => containersOnDevice(doc, host).find((c) => c.name === n)!.id);
  doc = addPublishedPort(doc, { containerId: immich, protocol: 'tcp', containerPort: 2283, hostPort: 2283 }, at());
  const port = edgesOut(doc, immich, 'HasPublishedPort')[0].to;
  return { doc, host, fw, immich, caddy, port };
}

let mirror: Mirror;
beforeAll(async () => {
  mirror = new Mirror(await Engine.init(fileLoader(WASM_PATH)));
});

const live = (doc: Document, id: string) => findNode(doc, id)?.absentSince === undefined;

describe('addHostname', () => {
  it('is one batch: the Site when the design has none, the name, its fields, what answers it and the proxy with its TLS', () => {
    const { doc, immich, caddy } = fixture();
    const before = doc.batches.length;
    const next = addHostname(doc, { name: 'photos.example.net', public: true, note: 'family', servedBy: immich, routedVia: caddy, tls: 'terminates' }, at());
    expect(next.batches.length).toBe(before + 1);
    const [h] = hostnames(next);
    expect(h).toMatchObject({ name: 'photos.example.net', public: true, note: 'family', tls: 'terminates' });
    expect(h.servedBy).toMatchObject({ id: immich, kind: 'Container', label: 'immich' });
    expect(h.routedVia).toMatchObject({ id: caddy, kind: 'Container', label: 'caddy' });
    const sites = next.nodes.filter((n) => parseNodeId(n.id).kind === 'Site');
    expect(sites).toHaveLength(1);
    expect(edgesOut(next, sites[0].id, 'HasHostname').map((e) => e.to)).toEqual([h.id]);
    expect(next.batches.at(-1)!.label).toBe('add hostname photos.example.net');
  });

  it('puts a second name on the same Site, and undo takes the whole thing back', () => {
    const { doc, immich, caddy } = fixture();
    const one = addHostname(doc, { name: 'a.example.net', servedBy: immich }, at());
    const two = addHostname(one, { name: 'b.example.net', routedVia: caddy }, at());
    expect(two.nodes.filter((n) => parseNodeId(n.id).kind === 'Site')).toHaveLength(1);
    const undone = undo(two, two.batches.at(-1)!.id, at());
    expect(hostnames(undone).map((h) => h.name)).toEqual(['a.example.net']);
    // Undoing the first one takes the Site it made with it, in the same step.
    const none = undo(one, one.batches.at(-1)!.id, at());
    expect(hostnames(none)).toEqual([]);
  });

  it('takes the Site of the device that answers it, not just the first', () => {
    const { doc, host, fw, immich } = fixture();
    // Give `fw` a Site of its own by adding a hostname there first, then check the container's host keeps its own.
    const one = addHostname(doc, { name: 'fw.example.net', servedBy: fw }, at());
    const site = edgesIn(one, hostnames(one)[0].id, 'HasHostname')[0].from;
    expect(edgesOut(one, site, 'HasDevice').length).toBe(0); // sketch devices hang on no Site: the first Site is used
    const two = addHostname(one, { name: 'photos.example.net', servedBy: immich }, at());
    expect(edgesIn(two, hostnames(two).find((h) => h.name === 'photos.example.net')!.id, 'HasHostname')[0].from).toBe(site);
    expect(host).toBeTruthy();
  });

  it('writes the name the way the scalar stores it', () => {
    const { doc, immich } = fixture();
    expect(storedName('  Photos.Example.NET ')).toBe('photos.example.net');
    const one = addHostname(doc, { name: '  Photos.Example.NET ', servedBy: immich }, at());
    expect(hostnames(one)[0].name).toBe('photos.example.net');
  });

  it('refuses a thing that is not there, the wrong kind, and TLS with no proxy', () => {
    const { doc, immich, port } = fixture();
    const gone = 'container:01HF7YAT00000000000000NONE';
    expect(() => addHostname(doc, { name: 'a.example.net', servedBy: gone }, at())).toThrow(HostnameRefusalError);
    expect(() => addHostname(doc, { name: 'a.example.net', servedBy: immich, routedVia: port }, at())).toThrow(/cannot be a proxy/);
    expect(() => addHostname(doc, { name: 'a.example.net', servedBy: immich, tls: 'terminates' }, at())).toThrow(/setting of the proxy/);
    expect(hostnames(doc)).toEqual([]);
  });

  it('can be answered by a published port, and by a plain device, and routed by a device', () => {
    const { doc, fw, port, immich } = fixture();
    const a = addHostname(doc, { name: 'a.example.net', servedBy: port }, at());
    expect(hostnames(a)[0].servedBy).toMatchObject({ kind: 'PublishedPort', label: 'immich port 2283→2283/tcp', port: '2283→2283/tcp' });
    const b = addHostname(a, { name: 'b.example.net', servedBy: fw }, at());
    const c = addHostname(b, { name: 'c.example.net', servedBy: immich, routedVia: fw, tls: 'passes_through' }, at());
    expect(hostnames(c).find((h) => h.name === 'c.example.net')).toMatchObject({ tls: 'passes_through', routedVia: { kind: 'Device', label: 'fw1' } });
  });
});

describe('updateHostname and its single-purpose commands', () => {
  function withOne() {
    const f = fixture();
    const doc = addHostname(f.doc, { name: 'photos.example.net', public: true, servedBy: f.immich, routedVia: f.caddy, tls: 'terminates' }, at());
    return { ...f, doc, id: hostnames(doc)[0].id };
  }

  it('sets and clears fields as one change, and writes nothing for what is the same', () => {
    const { doc, id } = withOne();
    const next = setHostnameFields(doc, id, { public: false, note: 'inside now' }, at());
    expect(next.batches.length).toBe(doc.batches.length + 1);
    expect(hostnames(next)[0]).toMatchObject({ public: false, note: 'inside now' });
    expect(() => setHostnameFields(next, id, { public: false }, at())).toThrow(/Nothing was changed/);
    const cleared = setHostnameFields(next, id, { public: null, note: null }, at());
    expect(hostnames(cleared)[0]).toMatchObject({ public: null, note: '' });
    const ops = next.batches.at(-1)!.ops;
    expect(ops.map((o) => o.type)).toEqual(['set_field', 'set_field']);
  });

  it('a rename that is only a capital letter away from itself writes nothing; to another name here is the guards to refuse', () => {
    const { doc, id, immich } = withOne();
    expect(() => setHostnameFields(doc, id, { name: 'Photos.Example.net' }, at())).toThrow(/Nothing was changed/);
    const two = addHostname(doc, { name: 'b.example.net', servedBy: immich }, at());
    mirror.sync(two);
    const onto = checkedHostnameChange(mirror, two, { kind: 'update', id, patch: { name: 'B.example.net' }, links: {} }, at());
    expect(onto).toMatchObject({ refused: expect.stringContaining('already has a hostname "b.example.net"') });
    const free = checkedHostnameChange(mirror, two, { kind: 'update', id, patch: { name: 'c.example.net' }, links: {} }, at());
    if (!('doc' in free)) throw new Error(free.refused);
    expect(hostnames(free.doc).map((h) => h.name)).toEqual(['b.example.net', 'c.example.net']);
  });

  it('moves what answers it: the old link goes and the new one comes in the same change', () => {
    const { doc, id, immich, port, fw } = withOne();
    const toPort = setServedBy(doc, id, port, at());
    expect(hostnames(toPort)[0].servedBy?.id).toBe(port);
    expect(edgesOut(toPort, id, 'ServedBy').filter((e) => e.absentSince === undefined)).toHaveLength(1);
    expect(toPort.batches.length).toBe(doc.batches.length + 1);
    expect(() => setServedBy(toPort, id, port, at())).toThrow(/Nothing was changed/);
    expect(hostnames(setServedBy(toPort, id, fw, at()))[0].servedBy?.kind).toBe('Device');
    // Clearing it keeps the proxy as its anchor.
    expect(hostnames(setServedBy(doc, id, null, at()))[0].servedBy).toBeNull();
    expect(immich).toBeTruthy();
  });

  it('the guards refuse to leave a name with neither an answer nor a proxy, and not when a second anchor is kept', () => {
    const { doc, id } = withOne();
    mirror.sync(doc);
    const noServed = checkedHostnameChange(mirror, doc, { kind: 'update', id, patch: {}, links: { servedBy: null } }, at());
    if (!('doc' in noServed)) throw new Error(noServed.refused);
    mirror.sync(noServed.doc);
    expect(checkedHostnameChange(mirror, noServed.doc, { kind: 'update', id, patch: {}, links: { routedVia: null } }, at())).toMatchObject({
      refused: expect.stringContaining('Say what answers this name'),
    });
    // The same change from a name with only a proxy, written by hand, is the guards' to refuse, not a thrown error here.
    expect(() => setRoutedVia(noServed.doc, id, null, undefined, at())).not.toThrow();
  });

  it('sets, moves and clears the proxy and its TLS', () => {
    const { doc, id, fw, caddy } = withOne();
    const passes = setTls(doc, id, 'passes_through', at());
    expect(hostnames(passes)[0]).toMatchObject({ tls: 'passes_through', routedVia: { id: caddy } });
    // Only the edge's field is written: no edge is dropped or added.
    expect(passes.batches.at(-1)!.ops.map((o) => o.type)).toEqual(['set_field']);
    expect(() => setTls(passes, id, 'passes_through', at())).toThrow(/Nothing was changed/);
    expect(hostnames(setTls(passes, id, null, at()))[0].tls).toBeNull();
    // A new proxy starts with the TLS it is given, not the old one's.
    const moved = setRoutedVia(passes, id, fw, 'terminates', at());
    expect(hostnames(moved)[0]).toMatchObject({ tls: 'terminates', routedVia: { id: fw, kind: 'Device' } });
    expect(hostnames(setRoutedVia(passes, id, fw, undefined, at()))[0].tls).toBeNull();
    const cleared = setRoutedVia(passes, id, null, undefined, at());
    expect(hostnames(cleared)[0]).toMatchObject({ routedVia: null, tls: null });
    expect(() => setTls(cleared, id, 'terminates', at())).toThrow(/setting of the proxy/);
    expect(() => setRoutedVia(passes, id, fw, 'tls13' as never, at())).toThrow(/not one of/);
  });

  it('a form save is one batch however much it changes, and one undo puts it all back', () => {
    const { doc, id, fw } = withOne();
    const next = updateHostname(doc, id, { name: 'pics.example.net', public: false }, { servedBy: fw, routedVia: null }, at());
    expect(next.batches.length).toBe(doc.batches.length + 1);
    expect(hostnames(next)[0]).toMatchObject({ name: 'pics.example.net', public: false, routedVia: null });
    const back = undo(next, next.batches.at(-1)!.id, at());
    expect(hostnames(back)[0]).toMatchObject({ name: 'photos.example.net', public: true, tls: 'terminates' });
    expect(hostnames(back)[0].routedVia?.label).toBe('caddy');
  });
});

describe('removeHostname', () => {
  it('drops the name and its links in one change and leaves the container and proxy', () => {
    const f = fixture();
    const doc = addHostname(f.doc, { name: 'photos.example.net', servedBy: f.immich, routedVia: f.caddy, tls: 'terminates' }, at());
    const id = hostnames(doc)[0].id;
    const gone = removeHostname(doc, id, at());
    expect(hostnames(gone)).toEqual([]);
    expect(gone.batches.length).toBe(doc.batches.length + 1);
    expect(live(gone, f.immich) && live(gone, f.caddy)).toBe(true);
    expect(routedCount(gone, f.caddy)).toBe(0);
    const back = undo(gone, gone.batches.at(-1)!.id, at());
    expect(hostnames(back)[0]).toMatchObject({ name: 'photos.example.net', tls: 'terminates' });
    expect(() => removeHostname(gone, id, at())).toThrow(HostnameRefusalError);
  });
});

describe('what the panel reads', () => {
  it("lists a container's names, with the ones its ports answer, and counts what a proxy routes", () => {
    const f = fixture();
    let doc = addHostname(f.doc, { name: 'photos.example.net', public: true, servedBy: f.immich, routedVia: f.caddy, tls: 'terminates' }, at());
    doc = addHostname(doc, { name: 'raw.example.net', public: false, servedBy: f.port }, at());
    doc = addHostname(doc, { name: 'only-routed.example.net', routedVia: f.caddy }, at());
    const immich = containerHostnames(doc, f.immich);
    expect(immich.hostnames.map((h) => h.name)).toEqual(['photos.example.net', 'raw.example.net']);
    expect(immich.routes).toBe(0);
    expect(immich.serves.map((s) => s.kind)).toEqual(['Container', 'PublishedPort']);
    const caddy = containerHostnames(doc, f.caddy);
    expect(caddy.routes).toBe(2);
    // A name nothing answers but this proxy routes is listed under it; one that is answered elsewhere is only counted.
    expect(caddy.hostnames.map((h) => h.name)).toEqual(['only-routed.example.net']);
    const read = hostnamesOfDevice(doc, f.host)!;
    expect(read.containers.map((c) => c.name)).toEqual(['caddy', 'immich']);
    expect(read.own).toEqual([]);
  });

  it('reads a device by its chassis, with the names it answers and the ones it routes', () => {
    const f = fixture();
    const chassis = edgesOut(f.doc, f.fw, 'HasChassis')[0].to;
    let doc = addHostname(f.doc, { name: 'fw.example.net', servedBy: f.fw }, at());
    doc = addHostname(doc, { name: 'app.example.net', servedBy: f.immich, routedVia: f.fw, tls: 'passes_through' }, at());
    const read = hostnamesOfDevice(doc, chassis)!;
    expect(read.deviceId).toBe(f.fw);
    expect(read.own.map((h) => h.name)).toEqual(['app.example.net', 'fw.example.net']);
    expect(read.routes).toBe(1);
    expect(hostnamesOfDevice(doc, 'chassis:01HF7YAT00000000000000NONE')).toBeNull();
  });

  it('offers every container (with its host) and device as a proxy', () => {
    const f = fixture();
    const choices = proxyChoices(f.doc);
    expect(choices.containers.map((c) => c.label)).toEqual(['caddy on dockerhost', 'immich on dockerhost']);
    expect(choices.devices.map((d) => d.label)).toEqual(['dockerhost', 'fw1']);
  });

  it('forgets a name whose container was removed from the host', () => {
    const f = fixture();
    const doc = addHostname(f.doc, { name: 'photos.example.net', servedBy: f.immich, routedVia: f.caddy }, at());
    const next = removeContainer(doc, f.immich, at());
    expect(hostnames(next)[0].servedBy).toBeNull();
    expect(hostnames(next)[0].routedVia?.id).toBe(f.caddy);
    // The engine takes that design, and the change the removal made.
    mirror.sync(doc);
    expect(() => mirror.sync(next)).not.toThrow();
    expect(applyChange(doc, readChange(writeChange(changeOf(doc, next)))).edges.length).toBe(next.edges.length);
    // Pointing it at something else drops the edge left behind, so it never has two.
    const again = setServedBy(next, hostnames(next)[0].id, f.caddy, at());
    expect(edgesOut(again, hostnames(again)[0].id, 'ServedBy').filter((e) => e.absentSince === undefined)).toHaveLength(1);
    expect(() => mirror.sync(again)).not.toThrow();
  });
});

describe('checkedHostnameChange, with the Rust guards', () => {
  it('refuses a one-label name in the guards own words, and changes nothing', () => {
    const { doc, immich } = fixture();
    mirror.sync(doc);
    const r = checkedHostnameChange(mirror, doc, { kind: 'add', fields: { name: 'nas', servedBy: immich } }, at());
    expect(r).toMatchObject({ refused: expect.stringContaining('"nas" is a single label') });
    expect(hostnames(doc)).toEqual([]);
  });

  it('refuses every name the Fqdn scalar refuses, in plain words, by asking Rust', () => {
    const { doc, immich } = fixture();
    mirror.sync(doc);
    const refused = (name: string) => {
      const r = checkedHostnameChange(mirror, doc, { kind: 'add', fields: { name, servedBy: immich } }, at());
      return 'refused' in r ? r.refused : null;
    };
    expect(refused('café.example.net')).toMatch(/letters a to z/);
    expect(refused('photos..example.net')).toMatch(/no empty part/);
    expect(refused(`${'a'.repeat(64)}.example.net`)).toMatch(/at most 63/);
    expect(refused('-photos.example.net')).toMatch(/start or end with a hyphen/);
    expect(refused('photos-.example.net')).toMatch(/start or end with a hyphen/);
    expect(refused(`${Array(28).fill('abcdefghi').join('.')}.net`)).toMatch(/at most 253/);
    expect(refused('photos.example.net.')).toMatch(/no dot at the end/);
    expect(refused('photos_1.example.net')).toMatch(/letters a to z/);
    expect(refused('photos.example.net')).toBeNull();
  });

  it('holds no copy of the name rule: the numbers and the pattern are not in the module', () => {
    const source = readFileSync(path.resolve(path.dirname(fileURLToPath(import.meta.url)), 'hostnames.ts'), 'utf8');
    expect(source).not.toMatch(/\b(63|253)\b/);
    expect(source).not.toMatch(/a-z0-9/);
  });

  it('refuses a rename to a bad name the same way, and an old bad name is not written again by saving something else', () => {
    const { doc, immich } = fixture();
    mirror.sync(doc);
    const one = checkedHostnameChange(mirror, doc, { kind: 'add', fields: { name: 'photos.example.net', servedBy: immich } }, at());
    if (!('doc' in one)) throw new Error(one.refused);
    mirror.sync(one.doc);
    const id = hostnames(one.doc)[0].id;
    expect(checkedHostnameChange(mirror, one.doc, { kind: 'update', id, patch: { name: 'nas' }, links: {} }, at())).toMatchObject({ refused: expect.stringContaining('single label') });
    expect(checkedHostnameChange(mirror, one.doc, { kind: 'update', id, patch: { name: 'ça.example.net' }, links: {} }, at())).toMatchObject({ refused: expect.stringContaining('letters a to z') });
    const noted = checkedHostnameChange(mirror, one.doc, { kind: 'update', id, patch: { note: 'x' }, links: {} }, at());
    expect('doc' in noted).toBe(true);
  });

  it('the engine takes what the commands write, and the server reads the same change the browser sends', () => {
    const { doc, immich, caddy } = fixture();
    mirror.sync(doc);
    const made = checkedHostnameChange(mirror, doc, { kind: 'add', fields: { name: 'photos.example.net', public: true, servedBy: immich, routedVia: caddy, tls: 'terminates' } }, at());
    expect('doc' in made).toBe(true);
    if (!('doc' in made)) return;
    const wire = readChange(writeChange(changeOf(doc, made.doc)));
    expect(applyChange(doc, wire).nodes.length).toBe(made.doc.nodes.length);
    expect(() => mirror.sync(made.doc)).not.toThrow();
    const id = hostnames(made.doc)[0].id;
    const moved = checkedHostnameChange(mirror, made.doc, { kind: 'update', id, patch: {}, links: { tls: 'passes_through' } }, at());
    expect('doc' in moved).toBe(true);
    if ('doc' in moved) {
      expect(() => mirror.sync(moved.doc)).not.toThrow();
      const removed = checkedHostnameChange(mirror, moved.doc, { kind: 'remove', id }, at());
      expect('doc' in removed).toBe(true);
      if ('doc' in removed) expect(() => mirror.sync(removed.doc)).not.toThrow();
    }
  });

  it('a name of 253 characters can be added, renamed and removed: the batch label is cut to what the engine takes', () => {
    const long = (last: string) => `${'a'.repeat(63)}.${'b'.repeat(63)}.${'c'.repeat(63)}.${last.repeat(61)}`;
    expect(long('d')).toHaveLength(253);
    const { doc, immich } = fixture();
    mirror.sync(doc);
    const made = checkedHostnameChange(mirror, doc, { kind: 'add', fields: { name: long('d'), servedBy: immich } }, at());
    if (!('doc' in made)) throw new Error(made.refused);
    // The engine takes the batch (it refuses a label over 60 bytes), and the label still says what was done.
    expect(() => mirror.sync(made.doc)).not.toThrow();
    expect(new TextEncoder().encode(made.doc.batches.at(-1)!.label).length).toBeLessThanOrEqual(60);
    expect(made.doc.batches.at(-1)!.label).toMatch(/^add hostname aaaa/);
    expect(applyChange(doc, readChange(writeChange(changeOf(doc, made.doc)))).batches.length).toBe(doc.batches.length + 1);
    const id = hostnames(made.doc)[0].id;
    const renamed = checkedHostnameChange(mirror, made.doc, { kind: 'update', id, patch: { name: long('e') }, links: {} }, at());
    if (!('doc' in renamed)) throw new Error(renamed.refused);
    expect(() => mirror.sync(renamed.doc)).not.toThrow();
    expect(new TextEncoder().encode(renamed.doc.batches.at(-1)!.label).length).toBeLessThanOrEqual(60);
    expect(hostnames(renamed.doc)[0].name).toBe(long('e'));
    const removed = checkedHostnameChange(mirror, renamed.doc, { kind: 'remove', id }, at());
    if (!('doc' in removed)) throw new Error(removed.refused);
    expect(() => mirror.sync(removed.doc)).not.toThrow();
    expect(new TextEncoder().encode(removed.doc.batches.at(-1)!.label).length).toBeLessThanOrEqual(60);
    expect(hostnames(removed.doc)).toEqual([]);
  });

  it('refuses a repeat on the Site whatever its capitals, and a name with nothing to answer it, by asking Rust', () => {
    const { doc, immich } = fixture();
    mirror.sync(doc);
    const one = addHostname(doc, { name: 'photos.example.net', servedBy: immich }, at());
    mirror.sync(one);
    expect(checkedHostnameChange(mirror, one, { kind: 'add', fields: { name: 'Photos.example.net', servedBy: immich } }, at())).toMatchObject({ refused: expect.stringContaining('already has a hostname') });
    expect(checkedHostnameChange(mirror, one, { kind: 'add', fields: { name: 'PHOTOS.example.net', servedBy: immich } }, at())).toMatchObject({ refused: expect.stringContaining('already has a hostname') });
    expect(checkedHostnameChange(mirror, one, { kind: 'add', fields: { name: 'nas.example.net' } }, at())).toMatchObject({ refused: expect.stringContaining('Say what answers this name') });
    expect(hostnames(one)).toHaveLength(1);
  });

  it('holds no copy of either rule: no module code looks for a twin or an anchor', () => {
    const source = readFileSync(path.resolve(path.dirname(fileURLToPath(import.meta.url)), 'hostnames.ts'), 'utf8');
    expect(source).not.toMatch(/already has a hostname|Say what answers this name|namesOnSite|refuseDuplicate/);
  });

  it('removing what a name points at is never blocked by the name, and unlinking its only anchor is', () => {
    const { doc, host, fw, immich } = fixture();
    mirror.sync(doc);
    const made = checkedHostnameChange(mirror, doc, { kind: 'add', fields: { name: 'photos.example.net', servedBy: immich } }, at());
    if (!('doc' in made)) throw new Error(made.refused);
    const both = checkedHostnameChange(mirror, made.doc, { kind: 'add', fields: { name: 'fw.example.net', servedBy: fw } }, at());
    if (!('doc' in both)) throw new Error(both.refused);
    const one = both.doc;
    mirror.sync(one);
    // The container alone, and the whole device with the container and the edges that touch them.
    expect(checkedDocument(mirror, one, removeContainer(one, immich, at()))).toHaveProperty('doc');
    const chassisOf = (id: string) => edgesOut(one, id, 'HasChassis')[0].to;
    expect(checkedDocument(mirror, one, removeChassis(one, chassisOf(host), at()))).toHaveProperty('doc');
    expect(checkedDocument(mirror, one, removeChassis(one, chassisOf(fw), at()))).toHaveProperty('doc');
    // A person clearing the only anchor is refused, and the name is still there to fix.
    const id = hostnames(one).find((h) => h.name === 'photos.example.net')!.id;
    expect(checkedHostnameChange(mirror, one, { kind: 'update', id, patch: {}, links: { servedBy: null } }, at())).toMatchObject({ refused: expect.stringContaining('Say what answers this name') });
  });
});
