// Serials against the real redaction gate: what it does to a pasted list decides what the serial
// box may keep.

import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { beforeAll, describe, expect, it } from 'vitest';

import { Engine } from '../../engine/engine';
import { treeDictionaries } from '../../engine/treeDictionaries';
import { fileLoader } from '../../engine/wasm';
import { serialsOf } from './receiving';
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
