// Serials against the real redaction gate: what it does to a pasted list decides what the serial
// box may keep.

import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { beforeAll, describe, expect, it } from 'vitest';

import { Engine } from '../../engine/engine';
import { treeDictionaries } from '../../engine/treeDictionaries';
import { fileLoader } from '../../engine/wasm';
import { gatePastedTable } from '../inventory/paste';
import { applyPlan, planSlip, readTable } from './pasteLines';
import { newSlipDraft, serialsOf } from './receiving';
import { takeRead } from './ScanLine';

const WASM = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../../public/engine/fathom_wasm.wasm');
const HASH = '$1$mERr$hx5rVt7rPNoS4wqbXKX7m0';

let engine: Engine;
beforeAll(async () => {
  if (!existsSync(WASM)) throw new Error(`run scripts/build-wasm.sh first: ${WASM} is missing`);
  engine = await Engine.init(fileLoader(WASM), treeDictionaries());
});
const gated = (text: string) => engine.redactText(text).text;

describe('serials through the gate', () => {
  it('keeps serials of the shapes suppliers print', () => {
    for (const s of ['DEMO-SW-0201', 'FOC1234X5YZ', 'JW0219AF0123', '123456789012', 'CZ3618AB12']) expect(gated(s), s).toBe(s);
    expect(serialsOf(gated('DEMO-SW-0201\nDEMO-SW-0202'))).toEqual({ serials: ['DEMO-SW-0201', 'DEMO-SW-0202'], dropped: 0 });
  });

  it('keeps nothing of a configuration line pasted among them, and says so', () => {
    const got = serialsOf(gated(`DEMO-SW-0201\nenable secret 5 ${HASH}`));
    expect(got.serials).toEqual(['DEMO-SW-0201']);
    expect(got.dropped).toBeGreaterThan(0);
  });

  it('refuses a read the gate changed', () => {
    const read = `enable secret 5 ${HASH}`;
    expect('refused' in takeRead(read, gated(read), [])).toBe(true);
  });
});

describe('pasted lines through the gate', () => {
  const pasted = async (text: string, skipSplit = true) => {
    const found = readTable(text)!;
    const gate = await gatePastedTable(found.table, async (t) => gated(t));
    const skip = new Set(skipSplit ? gate.splitRows : []);
    const draft = newSlipDraft('R', '2026-12-19', true);
    const plan = planSlip(found.table[0]!, gate.clean, found.above, skip, draft, []);
    return { gate, plan, filled: applyPlan(draft, plan) };
  };

  it('leaves made-up part numbers and serials as they are', async () => {
    const { gate, filled } = await pasted(
      'Line\tPart number\tDescription\tCondition\tQty shipped\tBack order\tSerial numbers\n10\tEX4100-48P\tSwitch, 48 port\tNew\t4\t2\tFOC1234X5YZ JW0219AF0123 123456789012 CZ3618AB12',
    );
    expect(gate.redactedRows).toBe(0);
    expect(filled.items[0]).toMatchObject({ number: '10', part: 'EX4100-48P', description: 'Switch, 48 port', count: '4', toCome: '2', serials: 'FOC1234X5YZ\nJW0219AF0123\n123456789012\nCZ3618AB12' });
  });

  it('keeps no secret from a cell, a serials cell or a row split across cells', async () => {
    const inCell = await pasted(`Part,Description,Qty,Serial\nEX4100-48P,enable secret 5 ${HASH},1,DEMO-SW-0201\nEX2300-24P,Switch,1,enable secret 5 ${HASH}`);
    expect(JSON.stringify([inCell.plan, inCell.filled])).not.toContain('hx5rVt7rPNoS4wqbXKX7m0');
    const split = 'Part\tDescription\tModel\tQty\nEX4100-48P\tenable secret\tSup3rS3cret!\t1';
    for (const skip of [true, false]) {
      const { gate, plan, filled } = await pasted(split, skip);
      expect(gate.splitRows).toContain(1);
      expect(JSON.stringify([plan, filled])).not.toContain('Sup3rS3cret!');
    }
  });
});
