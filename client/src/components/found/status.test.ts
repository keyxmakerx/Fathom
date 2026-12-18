import type { Node } from '@xyflow/react';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { parseStatus, type StatusAnswer } from '../../api/discovery';
import { createSketchDevice } from '../../document/commands';
import { setDeviceField } from '../../document/edit';
import { edgesOut, emptyDocument, parseNodeId } from '../../document/model';
import { applyStatus } from '../drawing/statusMarks';
import { dotsByChassis, dotWords, POLL_MS, staleAfter } from './status';
import { StatusLine } from './StatusLine';
import { StatusDotsContext } from './useFound';

const OPTS = { now: 1_700_000_000_000, actor: 'test' };
const NOW = 1_800_000_000_000;

function device(doc = emptyDocument(), hostname: string, ip: string | null) {
  const had = new Set(doc.nodes.map((n) => n.id));
  let d = createSketchDevice(doc, { ...OPTS, hostname });
  const deviceId = d.nodes.find((n) => !had.has(n.id) && parseNodeId(n.id).kind === 'Device')!.id;
  if (ip) d = setDeviceField(d, deviceId, 'management_address', ip, OPTS);
  return { doc: d, deviceId, chassisId: edgesOut(d, deviceId, 'HasChassis')[0]!.to };
}

function answer(readAt: number): StatusAnswer {
  return parseStatus(
    new TextEncoder().encode(
      JSON.stringify({
        hosts: [
          { hostid: '1', host: 'core-sw1', name: 'Core', monitored: true, interfaces: [{ ip: '10.20.0.1', available: 1 }] },
          { hostid: '2', host: 'edge-fw.example.net', name: 'Firewall', monitored: true, interfaces: [{ ip: '10.20.0.9', available: 2, since: 1_799_999_760, error: 'Timeout while connecting' }, { ip: '10.20.0.9', available: 1 }] },
          { hostid: '3', host: 'ups-1', name: 'UPS', monitored: true, interfaces: [{ ip: '10.20.0.30', available: 0 }] },
        ],
        source: 'SRC',
        sourceName: 'Zabbix, head office',
        system: 'zabbix',
        freshForMs: 120_000,
        readAt,
      }),
    ),
  );
}

describe('up or down, as the monitor says (#58)', () => {
  const a = device(undefined, 'core-sw1', '10.20.0.1');
  const b = device(a.doc, 'edge-fw', null); // matched by name: the drawing has no address
  const c = device(b.doc, 'ups-1', '10.20.0.30');
  const d = device(c.doc, 'not-monitored', '10.20.0.99');
  const doc = d.doc;

  it('matches by management address, then by name, and says down when any interface is unavailable', () => {
    const dots = dotsByChassis(doc, answer(NOW - 60_000), NOW);
    expect(dots.get(a.chassisId)?.state).toBe('up');
    expect(dots.get(b.chassisId)?.state).toBe('down');
    expect(dots.get(b.chassisId)?.since).toBe(1_799_999_760_000);
    expect(dots.get(b.chassisId)?.error).toBe('Timeout while connecting');
    expect(dots.get(c.chassisId)?.state).toBe('unknown');
    expect(dots.has(d.chassisId)).toBe(false);
    expect(dotWords(dots.get(b.chassisId)!, NOW)).toBe('down, 1 min ago, from Zabbix');
  });

  it('greys an old read out and never calls it up', () => {
    const old = NOW - staleAfter(120_000) - 1;
    const dot = dotsByChassis(doc, answer(old), NOW).get(a.chassisId)!;
    expect(dot.stale).toBe(true);
    expect(dotWords(dot, NOW)).not.toMatch(/\bup\b/);
    expect(dotWords(dot, NOW)).toContain('no recent status');
    expect(POLL_MS).toBe(180_000);
  });

  it('says nothing when the monitor did not answer', () => {
    expect(dotsByChassis(doc, { outcome: 'failed', code: 'timeout', message: 'x' }, NOW).size).toBe(0);
    expect(dotsByChassis(doc, null, NOW).size).toBe(0);
    expect(parseStatus(new TextEncoder().encode('{"outcome":"failed","failure":{"code":"login_refused","message":"No."}}'))).toEqual({ outcome: 'failed', code: 'login_refused', message: 'No.' });
  });

  it('marks the canvas boxes in ink: filled for up, a word for down, grey for old', () => {
    const dots = dotsByChassis(doc, answer(NOW - 60_000), NOW);
    const nodes: Node[] = [
      { id: `free:${a.chassisId}`, type: 'freeBox', position: { x: 0, y: 0 }, data: {} },
      { id: `free:${b.chassisId}`, type: 'freeBox', position: { x: 0, y: 0 }, data: {} },
      { id: `free:${c.chassisId}`, type: 'freeBox', position: { x: 0, y: 0 }, data: {} },
      { id: 'free:other', type: 'freeBox', position: { x: 0, y: 0 }, data: {} },
    ];
    const out = applyStatus(nodes, dots);
    expect(out[0]!.className).toBe('status-dot status-dot--up');
    expect(out[1]!.className).toBe('status-dot status-dot--down');
    expect((out[1]!.style as Record<string, string>)['--status-word']).toBe('"DOWN"');
    expect(out[2]!.className).toBe('status-dot status-dot--grey');
    expect(out[3]).toBe(nodes[3]);
    expect(applyStatus(nodes, null)).toBe(nodes);
  });

  it('says it in the device panel, with the monitor’s reason', () => {
    const dots = dotsByChassis(doc, answer(NOW - 4 * 60_000), NOW);
    const html = renderToStaticMarkup(createElement(StatusDotsContext.Provider, { value: dots }, createElement(StatusLine, { chassisId: b.chassisId, now: NOW })));
    expect(html).toContain('down, 4 min ago, from Zabbix');
    expect(html).toContain('Timeout while connecting');
    expect(renderToStaticMarkup(createElement(StatusLine, { chassisId: b.chassisId, now: NOW }))).toBe('');
  });
});
