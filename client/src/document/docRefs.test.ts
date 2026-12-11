import { describe, expect, it } from 'vitest';

import { connectPorts } from './cables';
import { addSketchPort, createRack, createSketchDevice, movePlacement } from './commands';
import { devicePageBody, startDevicePage } from './devicePage';
import { factBlock } from './docFacts';
import { docVersions, restoreDocVersion } from './docHistory';
import { factsOfLine, linkTargets, linksIn, mentionsOf, openLinkBefore, refLabel, refsIn } from './docRefs';
import { addDoc, devicePageOf, docView, editDoc } from './docs';
import { setDeviceField } from './edit';
import { asString, edgesIn, edgesOut, emptyDocument, fieldValue, formatNodeId, type Document } from './model';
import { diffLines } from './textDiff';
import { undo } from './undo';
import { newUlid } from './ulid';

let t = 1_700_000_000_000;
const at = () => ({ now: (t += 1000), actor: '01ARZ3NDEKTSV4RRFFQ69G5FAV' });

function device(doc: Document, hostname: string, ports: [string, string][]) {
  let d = createSketchDevice(doc, { hostname, ...at() });
  const id = d.nodes.find((n) => n.id.startsWith('device:') && asString(fieldValue(n.fields, 'Device.hostname')) === hostname)!.id;
  const chassis = edgesOut(d, id, 'HasChassis')[0]!.to;
  const out: Record<string, string> = {};
  for (const [label, connector] of ports) {
    d = addSketchPort(d, chassis, { label, connector, face: 'front' }, at());
    out[label] = edgesOut(d, chassis, 'HasPort')
      .map((e) => e.to)
      .find((p) => asString(fieldValue(d.nodes.find((n) => n.id === p)!.fields, 'PhysicalPort.label')) === label)!;
  }
  return { doc: d, id, chassis, ports: out };
}

/** sw-core in House › R1 at U5, Et1 to dock-01 eth0, Et49 to fw-01 igc1, and PSU1 to pdu-a outlet 3. */
function house() {
  const premises = formatNodeId('Premises', newUlid(t));
  let doc: Document = {
    ...emptyDocument(),
    nodes: [{ id: premises, existence: newUlid(t), fields: { 'Premises.label': { presence: 'set', prov: 'x', value: 'House' } } }],
  };
  doc = createRack(doc, premises, { label: 'R1', heightU: 12, unitNumbering: 'ascending', ...at() });
  const rackId = edgesOut(doc, premises, 'HasRack')[0]!.to;
  const sw = device(doc, 'sw-core', [['Et1', 'rj45'], ['Et49', 'sfp'], ['Et2', 'rj45'], ['PSU1', 'c14']]);
  doc = movePlacement(sw.doc, sw.chassis, { kind: 'rack', rackId, positionU: 5, face: 'front' }, at());
  doc = setDeviceField(doc, sw.id, 'management_address', '10.0.10.2', at());
  const dock = device(doc, 'dock-01', [['eth0', 'rj45']]);
  const fw = device(dock.doc, 'fw-01', [['igc1', 'sfp']]);
  const pdu = device(fw.doc, 'pdu-a', [['3', 'c13']]);
  doc = setDeviceField(pdu.doc, pdu.id, 'role', 'pdu', at());
  doc = connectPorts(doc, sw.ports['Et1']!, dock.ports['eth0']!, {}, at());
  doc = connectPorts(doc, sw.ports['Et49']!, fw.ports['igc1']!, {}, at());
  doc = connectPorts(doc, pdu.ports['3']!, sw.ports['PSU1']!, {}, at());
  return { doc, sw, dock, fw, pdu, rackId };
}

const noLogins = () => null;

describe('links and fact blocks in a doc body', () => {
  const id = 'device:01ARZ3NDEKTSV4RRFFQ69G5FAV';
  it('reads links and fact blocks by id', () => {
    const body = `See [[${id}]] and [[doc:01ARZ3NDEKTSV4RRFFQ69G5FAW]].\n[[facts ${id}]]\n[[facts:ports ${id}]]`;
    expect(refsIn(body)).toEqual([id, 'doc:01ARZ3NDEKTSV4RRFFQ69G5FAW']);
    expect(linksIn(`[[facts ${id}]]`)).toEqual([]);
    expect(factsOfLine(`  [[facts:ports ${id}]] `)).toEqual({ id, set: 'ports' });
    expect(factsOfLine(`text [[facts ${id}]]`)).toBeNull();
  });

  it('finds the [[ being typed before the caret', () => {
    expect(openLinkBefore('Check [[sw', 10)).toEqual({ start: 6, query: 'sw' });
    expect(openLinkBefore(`Check [[${id}]] then`, `Check [[${id}]] th`.length)).toBeNull();
  });
});

describe('a device page', () => {
  it('starts with live fact blocks and two empty headings, kind Device page', () => {
    const h = house();
    const made = startDevicePage(h.doc, h.sw.id, at());
    const page = docView(made.doc, made.id)!;
    expect(page.kind).toBe('device_page');
    expect(page.title).toBe('sw-core');
    expect(page.body).toBe(devicePageBody(h.sw.id));
    expect(page.body).toContain('## What it does');
    expect(page.body).toContain('## If it goes down');
    expect(devicePageOf(made.doc, h.sw.id)?.id).toBe(made.id);
    expect(() => startDevicePage(made.doc, h.sw.id, at())).toThrow(/already has a page/);
    // One undo takes the whole draft away.
    expect(devicePageOf(undo(made.doc, made.doc.batches[made.doc.batches.length - 1]!.id, at()), h.sw.id)).toBeNull();
  });

  it('draws the facts from the design, and draws them again after the design changes', () => {
    const h = house();
    const block = factBlock(h.doc, h.sw.id, 'summary', () => ['admin']);
    const row = (label: string, b = block) => b.rows.find((r) => r.label === label)?.value;
    expect(row('Where')).toBe('House › R1 · U5');
    expect(row('Manage')).toBe('10.0.10.2');
    expect(row('Power')).toBe('PSU1 pdu-a outlet 3');
    expect(row('Logins')).toBe('admin (in the vault)');
    const ports = factBlock(h.doc, h.sw.id, 'ports', noLogins);
    expect(ports.rows.map((r) => r.value)).toEqual(['Et1 → dock-01 eth0', 'Et49 → fw-01 igc1']);

    // A rename, a new address and a new cable show the next time the page is drawn.
    let next = setDeviceField(h.doc, h.dock.id, 'hostname', 'dock-kitchen', at());
    next = setDeviceField(next, h.sw.id, 'management_address', '10.0.10.3', at());
    const more = device(next, 'nas-01', [['eth0', 'rj45']]);
    next = connectPorts(more.doc, h.sw.ports['Et2']!, more.ports['eth0']!, {}, at());
    expect(row('Manage', factBlock(next, h.sw.id, 'summary', noLogins))).toBe('10.0.10.3');
    expect(factBlock(next, h.sw.id, 'ports', noLogins).rows.map((r) => r.value)).toEqual([
      'Et1 → dock-kitchen eth0',
      'Et2 → nas-01 eth0',
      'Et49 → fw-01 igc1',
    ]);
  });

  it('never says more about a login than its name', () => {
    const h = house();
    const block = factBlock(h.doc, h.sw.id, 'summary', noLogins);
    expect(block.rows.find((r) => r.label === 'Logins')?.value).toBe('Kept in the vault; open the Logins tab to see them');
    expect(factBlock(h.doc, h.sw.id, 'summary', () => []).rows.find((r) => r.label === 'Logins')?.value).toBe('None in the vault');
  });

  it('says so when the thing is gone', () => {
    const h = house();
    expect(factBlock(h.doc, 'device:01ARZ3NDEKTSV4RRFFQ69G5FAV', 'summary', noLogins).missing).toMatch(/removed/);
    expect(factBlock(h.doc, h.rackId, 'summary', noLogins).rows.find((r) => r.label === 'Holds')?.value).toBe('1 thing');
  });
});

describe('links follow the thing by id', () => {
  it('keeps a link and its backlink through a rename', () => {
    const h = house();
    const made = addDoc(h.doc, { kind: 'design' }, { title: 'Core switch swap', body: `1. Move the trunk from [[${h.sw.id}]] Et49.`, how: 'typed', kind: 'runbook' }, at());
    expect(refLabel(made.doc, h.sw.id)).toBe('sw-core');
    expect(mentionsOf(made.doc, h.sw.id).map((d) => d.id)).toEqual([made.id]);
    const renamed = setDeviceField(made.doc, h.sw.id, 'hostname', 'sw-main', at());
    expect(refLabel(renamed, h.sw.id)).toBe('sw-main');
    expect(mentionsOf(renamed, h.sw.id).map((d) => d.id)).toEqual([made.id]);
    expect(docView(renamed, made.id)!.body).toContain(`[[${h.sw.id}]]`);
  });

  it('does not count a device page as a mention of its own device', () => {
    const h = house();
    const made = startDevicePage(h.doc, h.sw.id, at());
    expect(mentionsOf(made.doc, h.sw.id)).toEqual([]);
  });

  it('offers devices, racks and docs to the picker, by their words', () => {
    const h = house();
    const made = addDoc(h.doc, { kind: 'design' }, { title: 'The house network', body: '', how: 'typed', kind: 'overview' }, at());
    // A device whose name starts with the words comes first; an unlabelled cable reads as its two ends.
    expect(linkTargets(made.doc, 'sw').map((x) => x.label)).toEqual([
      'sw-core',
      'the cable from pdu-a to sw-core',
      'the cable from sw-core to dock-01',
      'the cable from sw-core to fw-01',
    ]);
    expect(linkTargets(made.doc, 'house').map((x) => x.what)).toEqual(['doc']);
    expect(linkTargets(made.doc, 'R1').map((x) => x.what)).toEqual(['rack']);
    expect(refLabel(made.doc, made.id)).toBe('Overview · The house network');
  });
});

describe('a doc kind', () => {
  it('reads absent as a note and changes by edit', () => {
    const made = addDoc(emptyDocument(), { kind: 'design' }, { title: 'x', body: '', how: 'typed' }, at());
    expect(docView(made.doc, made.id)!.kind).toBe('note');
    const n = made.doc.nodes.find((x) => x.id === made.id)!;
    expect(n.fields['Doc.kind']).toBeUndefined();
    const next = editDoc(made.doc, made.id, { kind: 'incident' }, at());
    expect(docView(next, made.id)!.kind).toBe('incident');
  });
});

describe('doc history', () => {
  it('lists every save, and Restore adds a version without erasing any', () => {
    let doc = addDoc(emptyDocument(), { kind: 'design' }, { title: 'Swap', body: 'one', how: 'typed', kind: 'runbook' }, at());
    const id = doc.id;
    let d = editDoc(doc.doc, id, { body: 'one\ntwo' }, at());
    d = editDoc(d, id, { title: 'Core switch swap', body: 'one\nthree' }, at());
    const { versions } = docVersions(d, id);
    expect(versions.map((v) => [v.n, v.title, v.body])).toEqual([
      [1, 'Swap', 'one'],
      [2, 'Swap', 'one\ntwo'],
      [3, 'Core switch swap', 'one\nthree'],
    ]);
    const restored = restoreDocVersion(d, id, 2, at());
    const after = docVersions(restored, id).versions;
    expect(after).toHaveLength(4);
    expect(after[3]).toMatchObject({ n: 4, title: 'Swap', body: 'one\ntwo' });
    expect(after.slice(0, 3).map((v) => v.body)).toEqual(['one', 'one\ntwo', 'one\nthree']);
    expect(restored.batches[restored.batches.length - 1]!.label).toBe('restore doc version 2');
    doc = { doc: restored, id };
    expect(edgesIn(doc.doc, id, 'DocOn')).toEqual([]);
  });

  it('compares two versions line by line', () => {
    expect(diffLines('a\nb\nc', 'a\nc\nd')).toEqual([
      { kind: 'same', text: 'a' },
      { kind: 'gone', text: 'b' },
      { kind: 'same', text: 'c' },
      { kind: 'added', text: 'd' },
    ]);
    expect(diffLines('same', 'same')).toEqual([{ kind: 'same', text: 'same' }]);
  });
});
