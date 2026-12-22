import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiRefusal } from '../../api/errors';

const api = vi.hoisted(() => ({ openFirmwareWindow: vi.fn(), closeFirmwareWindow: vi.fn(), listFirmwareWindows: vi.fn() }));
vi.mock('../../api/firmware', () => api);

import { firmwareWindowCalls } from './usePlanLoaders';

describe('the firmware window calls', () => {
  beforeEach(() => vi.resetAllMocks());

  it('say so when a person without firmware access presses Done, instead of swallowing the refusal', async () => {
    api.closeFirmwareWindow.mockRejectedValue(new ApiRefusal(403, 'forbidden', null));
    const note = await firmwareWindowCalls('org', 'design').close('plan');
    expect(note).toMatch(/could not be closed/);
    expect(note).toMatch(/stays open/);
  });

  it('say a server error or a lost connection too, where a window might stay open', async () => {
    api.closeFirmwareWindow.mockRejectedValueOnce(new ApiRefusal(500, 'boom', null));
    expect(await firmwareWindowCalls('org', 'design').close('plan')).toMatch(/server had a problem/);
    api.closeFirmwareWindow.mockRejectedValueOnce(new TypeError('network'));
    expect(await firmwareWindowCalls('org', 'design').close('plan')).toMatch(/could not be reached/);
  });

  it('say so when opening is refused, and say nothing when it worked or the server keeps no windows', async () => {
    api.openFirmwareWindow.mockRejectedValueOnce(new ApiRefusal(403, 'forbidden', null));
    expect(await firmwareWindowCalls('org', 'design').open('plan')).toMatch(/could not be opened/);
    api.openFirmwareWindow.mockResolvedValueOnce({});
    expect(await firmwareWindowCalls('org', 'design').open('plan')).toBeNull();
    api.closeFirmwareWindow.mockRejectedValueOnce(new ApiRefusal(404, 'not found', null));
    expect(await firmwareWindowCalls('org', 'design').close('plan')).toBeNull();
  });

  it('say "unknown" when the windows cannot be read, not "none"', async () => {
    api.listFirmwareWindows.mockRejectedValueOnce(new ApiRefusal(500, 'boom', null));
    expect(await firmwareWindowCalls('org', 'design').closesAt('plan')).toBe('unknown');
    api.listFirmwareWindows.mockRejectedValueOnce(new ApiRefusal(404, 'off', null));
    expect(await firmwareWindowCalls('org', 'design').closesAt('plan')).toBeNull();
    api.listFirmwareWindows.mockResolvedValueOnce([{ window: 'w', plan: 'plan', expiresAtUnix: 7 }]);
    expect(await firmwareWindowCalls('org', 'design').closesAt('plan')).toBe(7);
  });
});
