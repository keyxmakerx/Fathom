import { afterEach, describe, expect, it, vi } from 'vitest';

import * as signed from './signedFetch';
import { addScan, decideCount, fetchCount, fetchCounts, fetchVerified, finishCount, startCount } from './counts';

const reply = (value: unknown): Uint8Array => new TextEncoder().encode(JSON.stringify(value));
const text = (call: unknown[] | undefined): string => new TextDecoder().decode(call![2] as Uint8Array);
const count = {
  id: '01JCOUNT000000000000000AA', designId: 'd', scope: 'rack:01JQZ0000000000000000000R1', scopeKind: 'rack', note: 'IDF-2',
  startedBy: 's', startedByName: 'Ann', createdAt: 5, state: 'open', finishedAt: null, decidedBy: null, decidedAt: null,
  version: 1, scanCount: 0,
};
const scan = {
  id: '01JSCAN0000000000000000AAA', countId: count.id, bucket: 'found', node: 'chassis:01JQZ0000000000000000000C1',
  read: 'FOC2145X0AB', scannedBy: 's', scannedByName: 'Ann', createdAt: 6,
};

afterEach(() => vi.restoreAllMocks());

describe('the counts API', () => {
  it('reads a list and refuses a malformed row', async () => {
    const spy = vi.spyOn(signed, 'signedFetch').mockResolvedValueOnce(reply([count]));
    const list = await fetchCounts('o', 'd');
    expect(list[0]).toMatchObject({ scopeKind: 'rack', note: 'IDF-2', startedByName: 'Ann', decidedBy: null, finishedAt: null });
    expect(list[0]!.scans).toBeUndefined();
    expect(spy).toHaveBeenCalledWith('GET', '/organisations/o/designs/d/counts');
    for (const bad of [{ ...count, scopeKind: 'floor' }, { ...count, state: 'reopened' }, { ...count, version: '1' }]) {
      vi.spyOn(signed, 'signedFetch').mockResolvedValueOnce(reply([bad]));
      await expect(fetchCounts('o', 'd')).rejects.toThrow(/malformed/);
    }
    vi.spyOn(signed, 'signedFetch').mockResolvedValueOnce(reply({ not: 'a list' }));
    await expect(fetchCounts('o', 'd')).rejects.toThrow(/malformed/);
  });

  it('reads one count with its scans and refuses a malformed scan', async () => {
    const spy = vi.spyOn(signed, 'signedFetch').mockResolvedValueOnce(
      reply({ ...count, scanCount: 2, scans: [scan, { ...scan, id: 'x', bucket: 'unknown', node: null, read: '7XK9Q53' }] }),
    );
    const one = await fetchCount('o', 'd', count.id);
    expect(spy).toHaveBeenCalledWith('GET', `/organisations/o/designs/d/counts/${count.id}`);
    expect(one.scans).toHaveLength(2);
    expect(one.scans![1]).toMatchObject({ bucket: 'unknown', node: null, read: '7XK9Q53' });
    vi.spyOn(signed, 'signedFetch').mockResolvedValueOnce(reply({ ...count, scans: [{ ...scan, bucket: 'missing' }] }));
    await expect(fetchCount('o', 'd', count.id)).rejects.toThrow(/malformed/);
    vi.spyOn(signed, 'signedFetch').mockResolvedValueOnce(reply({ ...count, scans: 'none' }));
    await expect(fetchCount('o', 'd', count.id)).rejects.toThrow(/malformed/);
  });

  it('starts a count with canonical JSON, and sends no note when there is none', async () => {
    const spy = vi.spyOn(signed, 'signedFetch').mockResolvedValue(reply(count));
    await startCount('o', 'd', { scopeKind: 'rack', scope: count.scope });
    expect(spy.mock.calls[0]![0]).toBe('POST');
    expect(spy.mock.calls[0]![1]).toBe('/organisations/o/designs/d/counts');
    expect(text(spy.mock.calls[0])).toBe(`{"scope":"${count.scope}","scopeKind":"rack"}\n`);
    await startCount('o', 'd', { scopeKind: 'site', scope: 'premises:01JQZ0000000000000000000P1', note: 'Quarterly' });
    expect(text(spy.mock.calls[1])).toBe('{"note":"Quarterly","scope":"premises:01JQZ0000000000000000000P1","scopeKind":"site"}\n');
  });

  it('adds a scan, leaving the node out for one that matched nothing', async () => {
    const spy = vi.spyOn(signed, 'signedFetch').mockResolvedValue(reply(scan));
    const made = await addScan('o', 'd', count.id, { read: 'FOC2145X0AB', bucket: 'found', node: scan.node });
    expect(made).toMatchObject({ bucket: 'found', node: scan.node, read: 'FOC2145X0AB' });
    expect(spy.mock.calls[0]![1]).toBe(`/organisations/o/designs/d/counts/${count.id}/scans`);
    expect(text(spy.mock.calls[0])).toBe(`{"bucket":"found","node":"${scan.node}","read":"FOC2145X0AB"}\n`);
    await addScan('o', 'd', count.id, { read: '7XK9Q53', bucket: 'unknown' });
    expect(text(spy.mock.calls[1])).toBe('{"bucket":"unknown","read":"7XK9Q53"}\n');
  });

  it('finishes, accepts and dismisses with the version it read', async () => {
    const spy = vi.spyOn(signed, 'signedFetch').mockResolvedValue(reply({ ...count, state: 'finished', version: 2 }));
    const done = await finishCount('o', 'd', { id: count.id, version: 1 });
    expect(done.state).toBe('finished');
    expect(spy.mock.calls[0]![1]).toBe(`/organisations/o/designs/d/counts/${count.id}/finish`);
    expect(text(spy.mock.calls[0])).toBe('{"ifVersion":1}\n');
    spy.mockResolvedValue(reply({ ...count, state: 'accepted', version: 3, decidedBy: 'd', decidedAt: 9 }));
    const accepted = await decideCount('o', 'd', { id: count.id, version: 2 }, 'accept');
    expect(accepted).toMatchObject({ state: 'accepted', decidedBy: 'd', decidedAt: 9 });
    expect(spy.mock.calls[1]![1]).toBe(`/organisations/o/designs/d/counts/${count.id}/accept`);
    expect(text(spy.mock.calls[1])).toBe('{"ifVersion":2}\n');
    await decideCount('o', 'd', { id: count.id, version: 2 }, 'dismiss');
    expect(spy.mock.calls[2]![1]).toBe(`/organisations/o/designs/d/counts/${count.id}/dismiss`);
  });

  it('reads last verified and refuses a malformed entry', async () => {
    const spy = vi.spyOn(signed, 'signedFetch').mockResolvedValueOnce(reply([{ node: scan.node, at: 7, by: 's', byName: 'Ann' }]));
    expect(await fetchVerified('o', 'd')).toEqual([{ node: scan.node, at: 7, by: 's', byName: 'Ann' }]);
    expect(spy).toHaveBeenCalledWith('GET', '/organisations/o/designs/d/verified');
    vi.spyOn(signed, 'signedFetch').mockResolvedValueOnce(reply([{ node: scan.node, at: '7', by: 's' }]));
    await expect(fetchVerified('o', 'd')).rejects.toThrow(/malformed/);
  });

  it('puts an id into the path escaped', async () => {
    const spy = vi.spyOn(signed, 'signedFetch').mockResolvedValue(reply(count));
    await fetchCount('o', 'd', 'a/b');
    expect(spy.mock.calls[0]![1]).toBe('/organisations/o/designs/d/counts/a%2Fb');
  });
});
