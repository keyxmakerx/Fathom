// Fathom's own barcode reader for the scan sheet (VER-R, #400), for a browser with no reader of its
// own: Safari on iPhone keeps the Barcode Detection API off (caniuse "mdn-api_barcodedetector",
// copy dated 10 Dec 2026, read 11 Dec 2026). The engine module reads Code 128, Code 39, EAN-13 and
// UPC-A in the phone, from the middle band of the camera frame; the frame never leaves it. QR is
// not read here: Fathom's labels open from the phone's own Camera app.

import type { Engine } from '../../engine/engine';

/** What the scan sheet asks of any reader: the text in view, or null. */
export interface FrameReader {
  read(video: HTMLVideoElement): Promise<string | null>;
}

/** The slice of the Barcode Detection API used (not in TypeScript's DOM library). */
interface DetectedBarcode {
  rawValue: string;
}
interface BarcodeDetectorLike {
  detect(source: CanvasImageSource): Promise<DetectedBarcode[]>;
}
interface BarcodeDetectorCtor {
  new (opts?: { formats?: string[] }): BarcodeDetectorLike;
  getSupportedFormats?(): Promise<string[]>;
}

/** QR for Fathom's own labels; the 1D and 2D codes serials come in on optics, PSUs and boxes. */
const WANTED = ['qr_code', 'code_128', 'code_39', 'data_matrix', 'ean_13', 'upc_a'];

/** The browser's own reader (ADR-0075 decision 3; no package, OPEN-QUESTIONS A3), where it has one
 * that reads any of the formats wanted; null otherwise. */
export async function browserReader(): Promise<FrameReader | null> {
  const Ctor = (globalThis as { BarcodeDetector?: BarcodeDetectorCtor }).BarcodeDetector;
  if (typeof Ctor !== 'function') return null;
  let formats = WANTED;
  try {
    const have = (await Ctor.getSupportedFormats?.()) ?? WANTED;
    formats = WANTED.filter((f) => have.includes(f));
  } catch {
    // keep the wanted list; the constructor refuses what it cannot read
  }
  if (formats.length === 0) return null;
  let detector: BarcodeDetectorLike;
  try {
    detector = new Ctor({ formats });
  } catch {
    return null;
  }
  return {
    async read(video) {
      const found = await detector.detect(video);
      return found.map((b) => b.rawValue.trim()).find((t) => t !== '') ?? null;
    },
  };
}

/** The widest frame handed to the module; a serial's bars need about two pixels each. */
const MAX_WIDTH = 1280;
/** The share of the frame's height read, around the middle, where the sheet's box is drawn. */
const BAND = 0.5;

let engine: Promise<Engine> | null = null;

function readingEngine(): Promise<Engine> {
  engine ??= import('../../engine/engine').then((m) => m.Engine.forReading());
  // A failed load is tried again next time the sheet opens, not cached.
  engine.catch(() => {
    engine = null;
  });
  return engine;
}

/** The band of the frame the module reads: `[sx, sy, sw, sh]` in the video and the canvas size. */
export function band(videoWidth: number, videoHeight: number): { sx: number; sy: number; sw: number; sh: number; w: number; h: number } {
  const sh = Math.max(1, Math.round(videoHeight * BAND));
  const sy = Math.round((videoHeight - sh) / 2);
  const scale = Math.min(1, MAX_WIDTH / Math.max(1, videoWidth));
  return {
    sx: 0,
    sy,
    sw: videoWidth,
    sh,
    w: Math.max(1, Math.round(videoWidth * scale)),
    h: Math.max(1, Math.round(sh * scale)),
  };
}

/** Fathom's reader, once the engine module has loaded; null where it cannot load. */
export async function engineReader(): Promise<FrameReader | null> {
  let loaded: Engine;
  try {
    loaded = await readingEngine();
  } catch {
    return null;
  }
  const canvas = document.createElement('canvas');
  const ctx = canvas.getContext('2d', { willReadFrequently: true });
  if (!ctx) return null;
  return {
    async read(video) {
      if (video.readyState < 2 || video.videoWidth === 0 || video.videoHeight === 0) return null;
      const b = band(video.videoWidth, video.videoHeight);
      if (canvas.width !== b.w || canvas.height !== b.h) {
        canvas.width = b.w;
        canvas.height = b.h;
      }
      ctx.drawImage(video, b.sx, b.sy, b.sw, b.sh, 0, 0, b.w, b.h);
      const image = ctx.getImageData(0, 0, b.w, b.h);
      return loaded.readBarcode(b.w, b.h, image.data)?.text.trim() || null;
    },
  };
}
