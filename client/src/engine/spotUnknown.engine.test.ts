// #295 through the real module: a device in a known rack at an unknown unit (MountedIn with no position_u,
// schema 0.47) loads through the Rust reader.

import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { beforeAll, describe, expect, it } from 'vitest';

import { Engine } from './engine';
import { fileLoader } from './wasm';
import { treeDictionaries } from './treeDictionaries';
import { mountSpotUnknown } from '../document/commands';
import { edgesOut } from '../document/model';
import { writePlain } from '../document/plain';
import { ACTOR, NOW, addDevice, docWithRack } from '../import/testkit';

const WASM_PATH = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../public/engine/fathom_wasm.wasm');
let engine: Engine;
beforeAll(async () => {
  if (!existsSync(WASM_PATH)) throw new Error(`${WASM_PATH} is missing; run bash scripts/build-wasm.sh first.`);
  engine = await Engine.init(fileLoader(WASM_PATH), treeDictionaries());
});

describe('spot unknown through the engine (#295)', () => {
  it('a rack holding a device at an unknown unit loads through the Rust reader', () => {
    const { doc: withRack, rackId } = docWithRack();
    const withNas = addDevice(withRack, 'nas-01');
    const deviceId = withNas.nodes.find((n) => n.id.startsWith('device:'))!.id;
    const chassis = edgesOut(withNas, deviceId, 'HasChassis')[0]!.to;
    const doc = mountSpotUnknown(withNas, chassis, rackId, 1, { actor: ACTOR, now: NOW + 1 });
    expect(edgesOut(doc, chassis, 'MountedIn')[0]!.fields['MountedIn.position_u']).toBeUndefined();
    expect(() => engine.loadPlain(writePlain(doc))).not.toThrow();
  });
});
