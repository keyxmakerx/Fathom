import { beforeEach, describe, expect, it, vi } from 'vitest';

const pinEngine = vi.fn();
vi.mock('../../api/engines', () => ({ pinEngine: (...args: unknown[]) => pinEngine(...args) }));

import type { DesignEngine } from '../../api/engines';
import type { Engine } from '../../engine/engine';
import { pinAfterReading } from './useDesignEngine';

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
