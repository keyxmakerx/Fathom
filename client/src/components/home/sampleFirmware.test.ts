import { describe, expect, it } from 'vitest';

import { deviceFirmware } from '../../document/firmware';
import { buildSample, sample, type SampleSpec } from './sampleNetwork';

// ADR-0117: a sample device may carry made-up firmware versions for a lesson, and nothing else
// (no window, no image).

const spec = (firmware: NonNullable<SampleSpec['devices'][number]['firmware']>): SampleSpec => {
  const base = sample('maintenance-lab');
  return { ...base, devices: base.devices.map((d) => (d.hostname === 'switch-1' ? { ...d, firmware } : d)) };
};

describe('a sample device with firmware', () => {
  it('records the platform and the running version, and the chosen one only when given', () => {
    const built = buildSample(sample('maintenance-lab'), new Map());
    const fw = deviceFirmware(built.doc, built.devices.get('switch-1')!)!;
    expect([fw.platform, fw.osVersion, fw.ownTarget]).toEqual(['junos-ex', '22.4R3-S2', '']);

    const chosen = buildSample(spec({ platform: 'junos-ex', running: '22.4R3-S2', chosen: '23.4R2-S3' }), new Map());
    expect(deviceFirmware(chosen.doc, chosen.devices.get('switch-1')!)!.ownTarget).toBe('23.4R2-S3');
  });

  it('leaves the others without any', () => {
    const built = buildSample(sample('maintenance-lab'), new Map());
    const fw = deviceFirmware(built.doc, built.devices.get('web-1')!)!;
    expect([fw.platform, fw.osVersion]).toEqual(['', '']);
  });

  it('refuses a platform Fathom cannot order versions on', () => {
    expect(() => buildSample(spec({ platform: 'junos-xx', running: '1.0' }), new Map())).toThrow(/unknown platform "junos-xx"/);
  });
});
