// What the face editor (d62, ADR-0101) puts on a face and how big each thing is, in millimetres.
// Pure: the editor, its palette, its presets and the tests all read these.

import type { PortFace } from '../../../document/compat';
import {
  connectorMm,
  defaultMarkSize,
  faceSizeMm,
  markBounds,
  portCentresMm,
  type BoxKind,
  type FaceMarkView,
  type MarkShape,
} from '../../../document/faceMarks';
import type { ChassisView, PortView } from '../../../document/view';
import type { SnapRect } from './faceSnap';

/** One palette entry: a connector (a port), a bay, a mark or an outline shape. */
export type PaletteThing =
  | { kind: 'port'; key: string; label: string; connector: string; service?: string; prefix: string }
  | { kind: 'mark'; key: string; label: string; shape: MarkShape };

export const PALETTE: Array<{ heading: string; things: PaletteThing[] }> = [
  {
    heading: 'Connectors',
    things: [
      { kind: 'port', key: 'rj45', label: 'RJ45', connector: 'rj45', prefix: '' },
      { kind: 'port', key: 'sfp_plus', label: 'SFP+', connector: 'sfp_plus', prefix: 'sfp' },
      { kind: 'port', key: 'qsfp28', label: 'QSFP28', connector: 'qsfp28', prefix: 'qsfp' },
      { kind: 'port', key: 'usb', label: 'USB', connector: 'usb', prefix: 'usb' },
      { kind: 'port', key: 'console', label: 'Console', connector: 'rj45', service: 'console', prefix: 'con' },
      { kind: 'port', key: 'c14', label: 'Power C14', connector: 'c14', service: 'power', prefix: 'psu' },
    ],
  },
  {
    heading: 'Slots',
    things: [
      { kind: 'mark', key: 'psu_bay', label: 'PSU bay', shape: 'psu_bay' },
      { kind: 'mark', key: 'card_bay', label: 'Card slot', shape: 'card_bay' },
      { kind: 'mark', key: 'drive_bay', label: 'Drive bay', shape: 'drive_bay' },
    ],
  },
  {
    heading: 'Marks',
    things: [
      { kind: 'mark', key: 'light', label: 'Status light', shape: 'light' },
      { kind: 'mark', key: 'fan', label: 'Fan grille', shape: 'fan' },
      { kind: 'mark', key: 'label', label: 'Label', shape: 'label' },
    ],
  },
  {
    heading: 'Outline',
    things: [
      { kind: 'mark', key: 'rect', label: 'Rectangle', shape: 'rect' },
      { kind: 'mark', key: 'rounded', label: 'Rounded', shape: 'rounded' },
      { kind: 'mark', key: 'line', label: 'Line', shape: 'line' },
      { kind: 'mark', key: 'polyline', label: 'Polyline', shape: 'polyline' },
    ],
  },
];

export function paletteThing(key: string): PaletteThing | undefined {
  for (const g of PALETTE) for (const t of g.things) if (t.key === key) return t;
  return undefined;
}

/** The face editor's own drag type, so a plate's port drop (jot mode's tray) leaves it alone. */
export const FACE_DRAG_MIME = 'application/x-fathom-face-thing';

export function boxKindOf(chassis: Pick<ChassisView, 'placement'>): BoxKind {
  return chassis.placement.kind === 'rack' ? 'rack' : 'free';
}

/** The faces the editor offers. Rack gear has a front and a rear only. */
export const EDITOR_FACES: readonly PortFace[] = ['front', 'rear', 'left', 'right'];

/** The face switcher's names. */
export const FACE_NAMES: Record<PortFace, string> = { front: 'Front', rear: 'Rear', left: 'Left', right: 'Right', top: 'Top' };

export function faceOffered(kind: BoxKind, face: PortFace): boolean {
  return kind === 'free' || face === 'front' || face === 'rear';
}

export function faceSizeOf(chassis: ChassisView, face: PortFace): { w: number; h: number } {
  return faceSizeMm(boxKindOf(chassis), chassis.heightU, face, chassis.marks ?? []);
}

/** The size a thing from the palette is dropped at. */
export function thingSize(t: PaletteThing): { w: number; h: number } {
  return t.kind === 'port' ? connectorMm(t.connector) : defaultMarkSize(t.shape);
}

export interface PortRect extends SnapRect {
  port: PortView;
}

/** Every port on one face as a rectangle in millimetres: where it was placed, else flowed along the
 * middle (`portCentresMm`, the one answer a saved drawing and every face edit read too). */
export function portRects(chassis: ChassisView, face: PortFace): PortRect[] {
  const size = faceSizeOf(chassis, face);
  const ports = chassis.ports.filter((p) => p.face === face && p.rowKind === undefined);
  const centres = portCentresMm(ports.map((p) => ({ id: p.id, label: p.label, connector: p.connector, plate: p.plate ?? null })), size);
  return ports.map((port) => {
    const fp = connectorMm(port.connector);
    const c = centres.get(port.id)!;
    return { id: port.id, port, x: c.x - fp.w / 2, y: c.y - fp.h / 2, w: fp.w, h: fp.h };
  });
}

export function markRects(marks: readonly FaceMarkView[], face: PortFace): Array<SnapRect & { mark: FaceMarkView }> {
  return marks.filter((m) => m.face === face).map((m) => ({ id: m.id, mark: m, ...markBounds(m) }));
}

/** The next free label for a port from the palette: `con`, `usb`, `usb2`; plain numbers for RJ45. */
export function nextLabel(taken: ReadonlySet<string>, prefix: string): string {
  if (prefix !== '' && !taken.has(prefix)) return prefix;
  for (let n = prefix === '' ? 1 : 2; ; n += 1) {
    const l = `${prefix}${n}`;
    if (!taken.has(l)) return l;
  }
}

/** A short count of a face's ports, "8 RJ45 · 4 SFP+ · con · usb", for the panel's Faces list. */
export function faceSummary(ports: ReadonlyArray<Pick<PortView, 'label' | 'connector' | 'service'>>, names: (connector: string) => string): string {
  const named: string[] = [];
  const counts = new Map<string, number>();
  for (const p of ports) {
    if (p.service === 'console' || p.connector === 'usb') named.push(p.label);
    else counts.set(p.connector, (counts.get(p.connector) ?? 0) + 1);
  }
  return [...[...counts].map(([c, n]) => `${n} ${names(c)}`), ...named].join(' · ');
}
