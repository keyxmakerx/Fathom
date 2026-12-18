import { beforeEach, describe, expect, it, vi } from 'vitest';

const pinEngine = vi.fn();
vi.mock('../../api/engines', () => ({ pinEngine: (...args: unknown[]) => pinEngine(...args) }));

import type { DesignEngine } from '../../api/engines';
import type { Engine } from '../../engine/engine';
import type { Mirror } from '../../engine/mirror';
import { onReadFor, pinAfterReading, readFreshWith } from './useDesignEngine';

// ADR-0044 Rule 4: the first paste a design reads with an engine pins the version it read with, once.

const where = { organisationId: 'org', designId: 'design' };

function fakeEngine(pinned: number | null, moved: string | null = null): Engine {
  const facts = { engine: 'juniper', version: 2, newest: 2, pinned, held: false, moved } as DesignEngine;
  return {
    dictionaries: [
      { platform: 'junos-srx', engine: 'juniper', version: 2 },
      { platform: 'eos', engine: 'arista', floor: true },
    ],
    designEngines: { engines: [facts], dictionaries: [], steward: false },
  } as unknown as Engine;
}

beforeEach(() => {
  pinEngine.mockReset();
  pinEngine.mockResolvedValue({ engine: 'juniper', version: 2, from: null, why: 'read' });
});

describe('pinAfterReading', () => {
  it('pins the version a first paste read with, and asks once while the answer is on its way', async () => {
    const engine = fakeEngine(null);
    pinAfterReading(engine, where, 'junos-srx');
    pinAfterReading(engine, where, 'junos-srx');
    expect(pinEngine).toHaveBeenCalledTimes(1);
    expect(pinEngine).toHaveBeenCalledWith('org', 'design', 'juniper', 2, 'read');
    await vi.waitFor(() => expect(engine.designEngines?.engines[0].pinned).toBe(2));
    pinAfterReading(engine, where, 'junos-srx');
    expect(pinEngine).toHaveBeenCalledTimes(1);
  });

  it('follows the version served when the pinned one is not, and never pins the image’s own dictionary', () => {
    pinAfterReading(fakeEngine(2), where, 'junos-srx');
    expect(pinEngine).not.toHaveBeenCalled();
    pinAfterReading(fakeEngine(1, 'version 2 destroys secrets version 1 does not'), where, 'junos-srx');
    expect(pinEngine).toHaveBeenCalledTimes(1);
    pinAfterReading(fakeEngine(null), where, 'eos');
    pinAfterReading(fakeEngine(null), where, 'pfsense');
    expect(pinEngine).toHaveBeenCalledTimes(1);
  });
});

/** A tab booted with version `v` of Juniper for a design pinned to it. */
function tabOn(v: number, pinned: number | null): Engine {
  const facts = { engine: 'juniper', version: v, newest: v, pinned, held: false, moved: null } as DesignEngine;
  return {
    dictionaries: [{ platform: 'junos-srx', engine: 'juniper', version: v }],
    designEngines: { stamp: `v${v}`, engines: [facts], dictionaries: [], steward: false },
  } as unknown as Engine;
}

describe('a tab that holds an old version when a newer one is installed', () => {
  it('reads again with what is served when its pin comes back stale, before anything is kept', async () => {
    // Version 3 was installed while this tab held version 1; the stamp call failed, so the read went ahead.
    let booted = tabOn(1, null);
    booted.onRead = onReadFor(booted, where);
    const reboot = vi.fn(() => {
      booted = tabOn(3, 1);
      booted.onRead = onReadFor(booted, where);
    });
    pinEngine.mockImplementation((_o: string, _d: string, _e: string, version: number) =>
      version === 1 ? Promise.reject(Object.assign(new Error('this design reads with version 3 now'), { status: 409 })) : Promise.resolve({ why: 'followed' }),
    );
    const readWith: number[] = [];
    const out = await readFreshWith(
      { ensureFresh: async () => {}, mirror: async () => ({}) as Mirror, engine: () => booted, reboot },
      () => {
        const v = booted.dictionaries[0].version!;
        readWith.push(v);
        booted.onRead?.('junos-srx');
        return `read with ${v}`;
      },
    );
    expect(reboot).toHaveBeenCalledTimes(1);
    expect(readWith).toEqual([1, 3]);
    expect(out).toBe('read with 3');
    expect(pinEngine).toHaveBeenLastCalledWith('org', 'design', 'juniper', 3, 'read');
  });

  it('boots again before reading when the stamp says the served dictionaries changed', async () => {
    let booted = tabOn(1, 1);
    const reboot = vi.fn(() => {
      booted = tabOn(3, 1);
    });
    const ensureFresh = async () => {
      if (booted.designEngines?.stamp !== 'v3') reboot();
    };
    const out = await readFreshWith({ ensureFresh, mirror: async () => ({}) as Mirror, engine: () => booted, reboot }, () => booted.dictionaries[0].version);
    expect(out).toBe(3);
    expect(reboot).toHaveBeenCalledTimes(1);
  });
});
