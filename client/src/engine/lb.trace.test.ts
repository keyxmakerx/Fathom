// ADR-0093: a virtual address typed on a load balancer's panel, traced through the real engine to each pool member.
//
// client (172.16.0.50) --- lb 1.1 172.16.0.5 | 1.2 10.50.0.5 --- web-1 10.50.0.21
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { beforeAll, describe, expect, it } from 'vitest';

import { connectPorts } from '../document/cables';
import { addVirtualServer, editVirtualServer } from '../document/loadBalancers';
import { emptyDocument } from '../document/model';
import { Engine } from './engine';
import { Mirror } from './mirror';
import { addDevice, address } from './traceFixture';
import { fileLoader } from './wasm';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const WASM_PATH = path.resolve(__dirname, '../../public/engine/fathom_wasm.wasm');
if (!existsSync(WASM_PATH)) throw new Error(`${WASM_PATH} does not exist. Run \`bash scripts/build-wasm.sh\` first.`);

let engine: Engine;
beforeAll(async () => {
  engine = await Engine.init(fileLoader(WASM_PATH));
});

describe('a virtual address typed by hand', () => {
  it('hands the trace to each member, with the reply to the balancer under automap', () => {
    const c = addDevice(emptyDocument(), ['eth0']);
    const lb = addDevice(c.doc, ['1.1', '1.2']);
    const w = addDevice(lb.doc, ['eth0']);
    let doc = connectPorts(w.doc, c.portIds[0], lb.portIds[0], { sheath: 'grey' });
    doc = connectPorts(doc, lb.portIds[1], w.portIds[0], { sheath: 'grey' });
    doc = address(doc, c.deviceId, 'eth0', '172.16.0.50/24');
    doc = address(doc, lb.deviceId, '1.1', '172.16.0.5/24');
    doc = address(doc, lb.deviceId, '1.2', '10.50.0.5/24');
    doc = address(doc, w.deviceId, 'eth0', '10.50.0.21/24');
    const made = addVirtualServer(doc, lb.deviceId, { name: 'web-443', address: '172.16.0.10', port: '443', protocol: 'tcp', enabled: true, translation: 'automap', members: '10.50.0.21:443' });

    const mirror = new Mirror(engine);
    mirror.load(made.doc);
    const t = mirror.trace(c.deviceId, '172.16.0.10', { protocol: 6, port: 443 });
    expect(t.stopped).toBe('');
    expect(t.hops.at(-1)!.kind).toBe('pool');
    expect(t.hops.at(-1)!.detail).toContain('virtual address 172.16.0.10 port 443 (TCP)');
    expect(t.members).toHaveLength(1);
    const [m] = t.members;
    expect(m!.label).toMatch(/^10\.50\.0\.21:443/);
    expect(m!.to.stopped).toBe('');
    expect(m!.to.hops.at(-1)!.nodes[0]).toBe(w.deviceId);
    expect(m!.back.stopped).toBe('');
    expect(m!.back.hops.at(-1)!.detail.at(-1)).toBe('holds 10.50.0.5');
    expect(m!.backNote).toContain('automap');

    // Disabled, it says so and walks no member.
    mirror.load(editVirtualServer(made.doc, made.id, { name: 'web-443', address: '172.16.0.10', port: '443', protocol: 'tcp', enabled: false, translation: 'automap', members: '10.50.0.21:443' }));
    const off = mirror.trace(c.deviceId, '172.16.0.10', { protocol: 6, port: 443 });
    expect(off.stopped).toContain('disabled in the design');
    expect(off.members).toEqual([]);
  });
});
