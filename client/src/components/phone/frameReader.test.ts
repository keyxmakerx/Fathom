import { describe, expect, it } from 'vitest';

import { band, browserReader } from './frameReader';

describe('the band of the camera frame Fathom reads', () => {
  it('is the middle half of the frame, no wider than 1280', () => {
    expect(band(1920, 1080)).toEqual({ sx: 0, sy: 270, sw: 1920, sh: 540, w: 1280, h: 360 });
    expect(band(720, 1280)).toEqual({ sx: 0, sy: 320, sw: 720, sh: 640, w: 720, h: 640 });
  });

  it('stays at least one pixel for a frame that is not ready', () => {
    const b = band(0, 0);
    expect(b.w).toBeGreaterThanOrEqual(1);
    expect(b.h).toBeGreaterThanOrEqual(1);
  });
});

describe('the browser reader', () => {
  it('is absent where the browser has no Barcode Detection API, so Fathom reads instead', async () => {
    expect(await browserReader()).toBeNull();
  });

  it('is absent where the browser reads none of the formats wanted', async () => {
    const g = globalThis as { BarcodeDetector?: unknown };
    g.BarcodeDetector = class {
      static getSupportedFormats = async () => ['aztec'];
      detect = async () => [];
    };
    try {
      expect(await browserReader()).toBeNull();
    } finally {
      delete g.BarcodeDetector;
    }
  });
});
