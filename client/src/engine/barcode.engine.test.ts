// `OP_BARCODE` through the real module (VER-R, #400): the page hands it a canvas's RGBA frame and
// gets the text back, with no dictionaries loaded.

import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { beforeAll, describe, expect, it } from 'vitest';

import { Engine, EngineError } from './engine';
import { fileLoader } from './wasm';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const WASM_PATH = path.resolve(__dirname, '../../public/engine/fathom_wasm.wasm');

// Code 128 "SN-4300-0001", its modules as zxing-cpp 3.2.2's encoder writes them.
const CODE128 =
  '110100100001101110100010111000110100110111001011101111010110001110110110011001011110111010011011100101110111101101100110011001101100111001101001100011101011';

/** A grey RGBA frame of a module string, `px` pixels a module, 12 modules of quiet each side. */
function frame(modules: string, px: number, rows = 40): { width: number; height: number; rgba: Uint8Array } {
  const line: number[] = [];
  const quiet = () => line.push(...Array<number>(12 * px).fill(230));
  quiet();
  for (const m of modules) line.push(...Array<number>(px).fill(m === '1' ? 25 : 230));
  quiet();
  const width = line.length;
  const rgba = new Uint8Array(width * rows * 4);
  for (let y = 0; y < rows; y++) {
    line.forEach((v, x) => rgba.set([v, v, v, 255], (y * width + x) * 4));
  }
  return { width, height: rows, rgba };
}

let engine: Engine;
beforeAll(async () => {
  if (!existsSync(WASM_PATH)) throw new Error(`run scripts/build-wasm.sh first: ${WASM_PATH} is missing`);
  engine = await Engine.forReading(fileLoader(WASM_PATH));
});

describe('OP_BARCODE', () => {
  it('reads a serial off a frame, with no dictionaries loaded', () => {
    const { width, height, rgba } = frame(CODE128, 2);
    expect(engine.readBarcode(width, height, rgba)).toEqual({ format: 'code_128', text: 'SN-4300-0001' });
  });

  it('answers null for a frame with nothing in it', () => {
    expect(engine.readBarcode(64, 16, new Uint8Array(64 * 16 * 4).fill(200))).toBeNull();
  });

  it('refuses a frame of the wrong size rather than reading past it', () => {
    expect(() => engine.readBarcode(64, 16, new Uint8Array(10))).toThrow(EngineError);
    expect(() => engine.readBarcode(5000, 1, new Uint8Array(20000))).toThrow(EngineError);
  });
});
