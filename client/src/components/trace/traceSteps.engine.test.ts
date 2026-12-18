// Step through over the real engine: a pool member that is itself another load balancer's virtual address. The
// engine follows one load balancer's pool, not a chain (ADR-0093), so that member's walk stops at the inner one,
// and its last step is where the walk stops, with the engine's reason.
//
// client 172.16.0.50 --- lb-outer 1.1 172.16.0.5 | 1.2 10.50.0.5 --- lb-inner 1.1 10.50.0.30 (VIP 10.50.0.40)
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';

import { beforeAll, describe, expect, it } from 'vitest';

import { connectPorts } from '../../document/cables';
import { addVirtualServer } from '../../document/loadBalancers';
import { emptyDocument } from '../../document/model';
import { Engine, type TraceResult } from '../../engine/engine';
import { Mirror } from '../../engine/mirror';
import { addDevice, address } from '../../engine/traceFixture';
import { fileLoader } from '../../engine/wasm';
import { TracePanel } from './TracePanel';
import { VERDICT_WORDS } from './traceModel';
import { createTraceStore } from './traceStore';
import { stepHeading, stepsOf, stepSubject } from './traceSteps';
import type { TraceController } from './useTraceController';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const WASM_PATH = path.resolve(__dirname, '../../../public/engine/fathom_wasm.wasm');
if (!existsSync(WASM_PATH)) throw new Error(`${WASM_PATH} does not exist. Run \`bash scripts/build-wasm.sh\` first.`);

let engine: Engine;
beforeAll(async () => {
  engine = await Engine.init(fileLoader(WASM_PATH));
});

function chained(): { result: TraceResult } {
  const c = addDevice(emptyDocument(), ['eth0']);
  const outer = addDevice(c.doc, ['1.1', '1.2']);
  const inner = addDevice(outer.doc, ['1.1']);
  let doc = connectPorts(inner.doc, c.portIds[0], outer.portIds[0], { sheath: 'grey' });
  doc = connectPorts(doc, outer.portIds[1], inner.portIds[0], { sheath: 'grey' });
  doc = address(doc, c.deviceId, 'eth0', '172.16.0.50/24');
  doc = address(doc, outer.deviceId, '1.1', '172.16.0.5/24');
  doc = address(doc, outer.deviceId, '1.2', '10.50.0.5/24');
  doc = address(doc, inner.deviceId, '1.1', '10.50.0.30/24');
  doc = addVirtualServer(doc, outer.deviceId, { name: 'web-443', address: '172.16.0.10', port: '443', protocol: 'tcp', enabled: true, translation: 'automap', members: '10.50.0.40:443' }).doc;
  doc = addVirtualServer(doc, inner.deviceId, { name: 'inner-443', address: '10.50.0.40', port: '443', protocol: 'tcp', enabled: true, translation: 'automap', members: '10.50.0.21:443' }).doc;
  const mirror = new Mirror(engine);
  mirror.load(doc);
  return { result: mirror.trace(c.deviceId, '172.16.0.10', { protocol: 6, port: 443 }) };
}

const controller = (r: TraceResult, member: number, position: number): TraceController => {
  const steps = stepsOf(r, member);
  return {
    open: true,
    pending: false,
    store: createTraceStore(),
    from: { deviceId: r.from, label: 'client' },
    query: '172.16.0.10',
    target: null,
    flowText: 'TCP 443',
    flowBad: false,
    suggestions: [],
    result: r,
    error: '',
    openFrom: () => {},
    openBetween: () => {},
    ask: () => {},
    openWith: () => {},
    close: () => {},
    setQuery: () => {},
    pick: () => {},
    setFlowText: () => {},
    replay: () => {},
    stepping: { steps, at: { member, position }, step: steps[position]!, modes: new Map() },
    startSteps: () => {},
    nextStep: () => {},
    backStep: () => {},
    walkMember: () => {},
    stopSteps: () => {},
  };
};

describe('a load balancer behind another', () => {
  it('ends the member’s steps where its walk stops, with the engine’s reason', () => {
    const { result } = chained();
    expect(result.hops.at(-1)!.kind).toBe('pool');
    expect(result.members).toHaveLength(1);
    const m = result.members[0]!;
    expect(m.to.stopped).toContain('behind another');

    const steps = stepsOf(result, 0);
    const last = steps[steps.length - 1]!;
    // The member's walk comes after the trace's hops and ends the steps at its stop: no reply is walked after it,
    // and the walk carries no members of its own (TraceWalk has none).
    expect(steps.filter((s) => s.leg === 'to').length).toBe(m.to.hops.length);
    expect(steps.some((s) => s.leg === 'back')).toBe(false);
    expect(last.leg).toBe('to');
    expect(last.hop.kind).toBe('stop');
    expect(stepHeading(result, last)).toMatch(/the walk to it · where the walk stops$/);
    // The inner load balancer's hop, if the walk shows it, links no explainer: none is written for a pool yet.
    for (const s of steps.filter((x) => x.leg === 'to' && x.hop.kind === 'pool')) expect(stepSubject(s.hop, new Map())).toBeNull();

    const out = renderToStaticMarkup(createElement(TracePanel, { controller: controller(result, 0, steps.length - 1) }));
    expect(out).toContain('where the walk stops');
    expect(out).toContain('behind another one');
    expect(out).toContain('Could not establish: ');
    expect(out).toContain('>Done</button>');
    for (const w of VERDICT_WORDS) expect(out.toLowerCase()).not.toContain(w);
  });
});
