import { readPref, writePref } from '../../prefs';
/** The diagram style (ADR-0060 decision 3): how the Diagram look draws a device.
 * Boxes (default) or Icons; Faceplates is the Rack look. Per account and design,
 * kept in this browser — never a document field, so switching changes no byte of
 * the design. */

export const DIAGRAM_STYLES = ['boxes', 'icons'] as const;

export type DiagramStyle = (typeof DIAGRAM_STYLES)[number];

export const DIAGRAM_STYLE_LABEL: Record<DiagramStyle, string> = { boxes: 'Boxes', icons: 'Icons' };

export const DEFAULT_DIAGRAM_STYLE: DiagramStyle = 'boxes';

export function isDiagramStyle(raw: unknown): raw is DiagramStyle {
  return typeof raw === 'string' && (DIAGRAM_STYLES as readonly string[]).includes(raw);
}

function keyFor(accountId: string | null, designId: string | undefined, what = 'diagramStyle'): string {
  return `fathom.${what}.${accountId ?? 'anon'}.${designId ?? 'unsaved'}`;
}

/** Best effort: private mode or a blocked store gives the default. */
export function loadDiagramStyle(accountId: string | null, designId: string | undefined): DiagramStyle {
  const raw = readPref(keyFor(accountId, designId));
  return isDiagramStyle(raw) ? raw : DEFAULT_DIAGRAM_STYLE;
}

export function saveDiagramStyle(accountId: string | null, designId: string | undefined, style: DiagramStyle): void {
  writePref(keyFor(accountId, designId), style);
}

/** The Diagram view's arrangement (ADR-0095 decision 1): By cable (default) or By network. Kept in this browser, per
 * account and design, like the style; where a box sits in By network is the design's (`ArrangementPin`). */
export const DIAGRAM_ARRANGEMENTS = ['by_cable', 'by_network'] as const;

export type DiagramArrangement = (typeof DIAGRAM_ARRANGEMENTS)[number];

export const DIAGRAM_ARRANGEMENT_LABEL: Record<DiagramArrangement, string> = { by_cable: 'By cable', by_network: 'By network' };

export function loadDiagramArrangement(accountId: string | null, designId: string | undefined): DiagramArrangement {
  const raw = readPref(keyFor(accountId, designId, 'diagramArrangement'));
  return typeof raw === 'string' && (DIAGRAM_ARRANGEMENTS as readonly string[]).includes(raw) ? (raw as DiagramArrangement) : 'by_cable';
}

export function saveDiagramArrangement(accountId: string | null, designId: string | undefined, arrangement: DiagramArrangement): void {
  writePref(keyFor(accountId, designId, 'diagramArrangement'), arrangement);
}
