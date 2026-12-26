// INV-4 (#377): a spare's firmware. The On hand row, the model page and the check
// (`stock.spare.behind-chosen-version`) must say "behind" about the same spares (`bash scripts/build-wasm.sh` first).
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { beforeAll, describe, expect, it } from 'vitest';

import { Engine } from '../../engine/engine';
import { Mirror } from '../../engine/mirror';
import { fileLoader } from '../../engine/wasm';
import { modelRows, schemeOfModel, setTarget, spareFirmwareWords, spareStateOf, sparesBehind } from '../../document/firmware';
import { NOW, estate } from '../../document/firmwareFixture';
import { readFacts } from '../../document/facts';
import { StockRefusal, addStock, readStockRows, writeOff, setStockItem, stockFromFacts, stockItem } from '../../document/stock';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const WASM_PATH = path.resolve(__dirname, '../../../public/engine/fathom_wasm.wasm');
if (!existsSync(WASM_PATH)) throw new Error(`${WASM_PATH} does not exist. Run \`bash scripts/build-wasm.sh\` first.`);

let engine: Engine;
beforeAll(async () => {
  engine = await Engine.init(fileLoader(WASM_PATH));
});

/** sw1 to sw4 are ex4300-48t on junos-ex; the model's chosen version is typed, so it has no platform. */
function withSpares() {
  const { doc } = estate();
  let d = setTarget(doc, 'ex4300-48t', { version: '22.1R1' }, { now: NOW + 1 });
  const added = addStock(
    d,
    [
      { part: 'device', model: 'ex4300-48t', serial: 'NX0001', version: '21.4R3-S5' },
      { part: 'device', model: 'ex4300-48t', serial: 'NX0002', version: '22.1R1' },
      { part: 'device', model: 'ex4300-48t', serial: 'NX0003' },
      { part: 'device', model: 'ex4300-48t', serial: 'NX0004', version: '21.4R3', state: 'retired' },
      { part: 'device', model: 'qfx5120', serial: 'NX0005', version: '21.4R3' },
    ],
    { now: NOW + 2 },
  );
  d = added.doc;
  return { doc: d, ids: added.ids };
}

describe('a spare carries a firmware version', () => {
  it('fills its scheme from a device of the model when the chosen version has none', () => {
    const { doc, ids } = withSpares();
    expect(schemeOfModel(doc, 'ex4300-48t')).toBe('junos-ex');
    expect(stockItem(doc, ids[0]!)).toMatchObject({ version: '21.4R3-S5', platform: 'junos-ex' });
    // No version, no scheme; a model nobody runs has no scheme to fill.
    expect(stockItem(doc, ids[2]!)).toMatchObject({ version: null, platform: null });
    expect(stockItem(doc, ids[4]!)).toMatchObject({ version: '21.4R3', platform: null });
  });

  it("takes the chosen version's own scheme first, and clears both when the version is cleared", () => {
    const { doc } = estate();
    let d = setTarget(doc, 'srx300', { version: '22.4R1', platform: 'junos-srx' }, { now: NOW + 1 });
    const { doc: d2, ids } = addStock(d, { part: 'device', model: 'srx300', serial: 'SRX1', version: '21.4R3' }, { now: NOW + 2 });
    expect(stockItem(d2, ids[0]!)!.platform).toBe('junos-srx');
    d = setStockItem(d2, ids[0]!, { version: null }, { now: NOW + 3 });
    expect(stockItem(d, ids[0]!)).toMatchObject({ version: null, platform: null });
  });

  it('refuses a version with a space, as a device does', () => {
    const { doc } = estate();
    expect(() => addStock(doc, { part: 'device', model: 'ex4300-48t', version: '21.4 R3' })).toThrow(StockRefusal);
  });

  it('reads behind, up to date, not known and retired the way the check does', () => {
    const { doc, ids } = withSpares();
    const row = modelRows(doc).find((r) => r.model === 'ex4300-48t')!;
    expect(row.spares.map((l) => [l.spare.serial, l.state])).toEqual([
      ['NX0001', 'behind'],
      ['NX0002', 'current'],
      ['NX0003', 'not-recorded'],
    ]);
    expect(row.sparesBehind).toBe(1);
    // A model with no device and no chosen version makes no row of its own.
    expect(modelRows(doc).some((r) => r.model === 'qfx5120')).toBe(false);
    expect(sparesBehind(doc).map((l) => l.spare.serial)).toEqual(['NX0001']);
    expect(spareFirmwareWords(doc, stockItem(doc, ids[0]!)!)).toEqual({ state: 'behind', words: 'Firmware 21.4R3-S5, behind 22.1R1' });
    expect(spareFirmwareWords(doc, stockItem(doc, ids[2]!)!)!.words).toBe('Firmware not known');
    expect(spareFirmwareWords(doc, stockItem(doc, ids[4]!)!)!.words).toBe('Firmware 21.4R3');
    expect(spareStateOf({ version: '21.4R3', platform: '' }, { version: '22.1R1' })).toBe('unclear');

    const mirror = new Mirror(engine);
    mirror.load(doc);
    const flagged = mirror
      .checks()
      .findings.filter((f) => f.rule === 'stock.spare.behind-chosen-version')
      .flatMap((f) => f.elements.map((e) => e.id));
    expect(flagged.length).toBe(1);
    expect(flagged[0]!.includes(ids[0]!) || ids[0]!.includes(flagged[0]!)).toBe(true);
  });

  it('stops flagging once it is upgraded on the bench, or retired', () => {
    const { doc, ids } = withSpares();
    const upgraded = setStockItem(doc, ids[0]!, { version: '22.1R1' }, { now: NOW + 5 });
    expect(sparesBehind(upgraded)).toEqual([]);
    const retired = writeOff(doc, ids[0]!, { reason: 'broken' }, { now: NOW + 5 });
    expect(sparesBehind(retired)).toEqual([]);
    for (const d of [upgraded, retired]) {
      const mirror = new Mirror(engine);
      mirror.load(d);
      expect(mirror.checks().findings.filter((f) => f.rule === 'stock.spare.behind-chosen-version')).toEqual([]);
    }
  });
});

describe('a spare’s version from a paste', () => {
  it('reads a Firmware or Version column', () => {
    const { rows } = readStockRows('Model,Serial,Firmware\nex4300-48t,NX9,21.4R3-S5\nex4300-48t,NX10,not sure\n');
    expect(rows.map((r) => [r.serial, r.version])).toEqual([
      ['NX9', '21.4R3-S5'],
      ['NX10', undefined],
    ]);
  });

  it("makes the box itself a spare device with its version from Junos `show version`", () => {
    const facts = readFacts('Hostname: lab-sw\nModel: ex4300-48t\nJunos: 21.4R3-S5\n');
    const rows = stockFromFacts(facts!);
    expect(rows).toEqual([{ part: 'device', model: 'ex4300-48t', serial: undefined, name: 'lab-sw', version: '21.4R3-S5' }]);
  });
});
