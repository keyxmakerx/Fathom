// A drawn network traced past its first hop (sign-off r96, round 1): a host typed by hand reaches
// only its own network until Inventory › Routes gives it a gateway; then the trace crosses the router.
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { beforeAll, describe, expect, it } from 'vitest';

import { connectPorts } from '../document/cables';
import { emptyDocument } from '../document/model';
import { addRoute } from '../document/routes';
import { Engine } from './engine';
import { addDevice, address } from './traceFixture';
import { Mirror } from './mirror';
import { fileLoader } from './wasm';
import { treeDictionaries } from './treeDictionaries';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const WASM_PATH = path.resolve(__dirname, '../../public/engine/fathom_wasm.wasm');
if (!existsSync(WASM_PATH)) throw new Error(`${WASM_PATH} does not exist. Run \`bash scripts/build-wasm.sh\` first.`);

let engine: Engine;
beforeAll(async () => {
  engine = await Engine.init(fileLoader(WASM_PATH), treeDictionaries());
});



describe('a gateway typed by hand', () => {
  it('takes a drawn host past its own network', () => {
    const a = addDevice(emptyDocument(), ['eth0']);
    const r = addDevice(a.doc, ['0', '1']);
    const b = addDevice(r.doc, ['eth0']);
    let doc = connectPorts(b.doc, a.portIds[0], r.portIds[0], { sheath: 'grey' });
    doc = connectPorts(doc, r.portIds[1], b.portIds[0], { sheath: 'grey' });
    doc = address(doc, a.deviceId, 'eth0', '10.0.1.10/24');
    doc = address(doc, r.deviceId, '0', '10.0.1.1/24');
    doc = address(doc, r.deviceId, '1', '10.0.2.1/24');
    doc = address(doc, b.deviceId, 'eth0', '10.0.2.10/24');

    const mirror = new Mirror(engine);
    mirror.load(doc);
    expect(mirror.trace(a.deviceId, '10.0.2.10').stopped).toContain('no connected or static route');

    doc = addRoute(doc, { deviceId: a.deviceId, destination: 'default', via: '10.0.1.1' }).doc;
    mirror.load(doc);
    const t = mirror.trace(a.deviceId, '10.0.2.10');
    expect(t.stopped).toBe('');
    expect(t.hops[1]!.detail).toContain('static route 0.0.0.0/0 via 10.0.1.1');
    expect(t.hops.at(-1)!.kind).toBe('end');
    expect(t.hops.at(-1)!.nodes[0]).toBe(b.deviceId);
  });
});
