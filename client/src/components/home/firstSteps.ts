// Getting started (r15-start, approved in round 10): five first steps that tick themselves as the person does them.
// Remembered per account in this browser only; it is a convenience, so a browser that refuses storage just shows the
// list unticked. A step ticks from what a design holds, read when the person has it open; in a sample design only
// what the person does there counts (a paste, a trace), never what the sample came with.
import { isNodeOfKind, kebab, type Document } from '../../document/model';
import { saveJsonPref } from '../../prefs';

export type StepId = 'device' | 'place' | 'paste' | 'cable' | 'trace';

export interface FirstStep {
  id: StepId;
  label: string;
  /** A few words beside the step, when it needs them. */
  note?: string;
  /** How to do it, said plainly. Shown under the step that is next. */
  how: string;
}

/** How Home lets a person start a design of their own: its New design button, the first card's Start drawing, or
 * neither, for someone who may only open what others made. */
export type StartsWith = 'new-design' | 'start-drawing' | 'none';

const OPENING: Record<StartsWith, string> = {
  'new-design': 'Press New design',
  'start-drawing': 'Press Start drawing',
  none: 'Open a design you may change',
};

const deviceHow = (startsWith: StartsWith): string => `${OPENING[startsWith]}, then drag a device from the Equipment tab onto the rack.`;

export const FIRST_STEPS: readonly FirstStep[] = [
  { id: 'device', label: 'Add your first device', how: deviceHow('new-design') },
  { id: 'place', label: 'Put it in a rack or on a wall', how: 'Drag the device onto a rack, a shelf or a wall.' },
  {
    id: 'paste',
    label: 'Paste its config',
    note: 'credentials never kept',
    how: "Copy a device's config, then paste it onto the canvas. The sample is a safe place to try.",
  },
  { id: 'cable', label: 'Connect two ports with a cable', how: 'Zoom in until a device shows its ports, then drag from one port to another.' },
  {
    id: 'trace',
    label: 'Trace a path between two devices',
    how: 'Right-click a device and choose Trace from here. In the sample, Try a question has some ready.',
  },
];

/** How to do `step`. The first one names the button this Home really has, so nobody looks for one that is not there. */
export function howTo(step: FirstStep, startsWith: StartsWith = 'new-design', phone = false): string {
  // A phone's Canvas is to look at (hintWords `phoneCanvas`), so the drag steps are not for it.
  if (phone && (step.id === 'device' || step.id === 'place')) return 'Drawing is done on a computer or a tablet. On a phone, use Find to look things up and Scan to open a label.';
  return step.id === 'device' ? deviceHow(startsWith) : step.how;
}

/** Which button this Home has for a design of one's own. Until Home has loaded enough to know, it is taken to be
 * New design, so the words do not change under a reader. */
export function homeStartsWith(firstHome: boolean, mayMakeDesigns: boolean, known: boolean): StartsWith {
  if (firstHome) return 'start-drawing';
  return mayMakeDesigns || !known ? 'new-design' : 'none';
}

/** The step to do next: the first not yet ticked, or null when all five are. */
export function nextStep(done: readonly StepId[]): StepId | null {
  return FIRST_STEPS.find((s) => !done.includes(s.id))?.id ?? null;
}

export interface FirstStepsState {
  done: StepId[];
  hidden: boolean;
  /** Designs opened from a sample, so their cables and devices are not the person's own steps. */
  samples: string[];
  /** Which sample each of those designs was made from, by sample id; a design opened before this was kept has none. */
  sampleOf: Record<string, string>;
  /** The ticked steps Home has already drawn. One ticked since then ticks itself there, once. */
  seen: StepId[];
}

const EMPTY: FirstStepsState = { done: [], hidden: false, samples: [], sampleOf: {}, seen: [] };
const STEP_IDS = new Set<string>(FIRST_STEPS.map((s) => s.id));

const key = (accountId: string | null | undefined): string => `fathom.firstSteps.${accountId ?? 'local'}`;

export function loadFirstSteps(accountId: string | null | undefined): FirstStepsState {
  try {
    const raw = localStorage.getItem(key(accountId));
    if (raw == null) return EMPTY;
    const parsed = JSON.parse(raw) as Partial<FirstStepsState>;
    const done = Array.isArray(parsed.done) ? (parsed.done.filter((s) => STEP_IDS.has(s)) as StepId[]) : [];
    return {
      done,
      // Kept before `seen` was: every step ticked then has been drawn already.
      seen: Array.isArray(parsed.seen) ? (parsed.seen.filter((s) => STEP_IDS.has(s)) as StepId[]) : done,
      hidden: parsed.hidden === true,
      samples: Array.isArray(parsed.samples) ? parsed.samples.filter((s): s is string => typeof s === 'string') : [],
      sampleOf:
        parsed.sampleOf != null && typeof parsed.sampleOf === 'object'
          ? Object.fromEntries(Object.entries(parsed.sampleOf).filter((e): e is [string, string] => typeof e[1] === 'string'))
          : {},
    };
  } catch {
    return EMPTY;
  }
}

function save(accountId: string | null | undefined, state: FirstStepsState): void {
  saveJsonPref(key(accountId), state);
}

export function setFirstStepsHidden(accountId: string | null | undefined, hidden: boolean): FirstStepsState {
  const next = { ...loadFirstSteps(accountId), hidden };
  save(accountId, next);
  return next;
}

export function rememberSample(accountId: string | null | undefined, designId: string, sampleId?: string): void {
  const state = loadFirstSteps(accountId);
  const samples = state.samples.includes(designId) ? state.samples : [...state.samples, designId];
  save(accountId, { ...state, samples, sampleOf: sampleId === undefined ? state.sampleOf : { ...state.sampleOf, [designId]: sampleId } });
}

/** The sample `designId` was made from: the one recorded, the home lab for a sample copy made before that was
 * recorded, or null for a design of the person's own. */
export function sampleOfDesign(accountId: string | null | undefined, designId: string): string | null {
  const state = loadFirstSteps(accountId);
  return state.sampleOf[designId] ?? (state.samples.includes(designId) ? 'home-lab' : null);
}

const PLACING_EDGE = [kebab('MountedIn'), kebab('SitsOn'), kebab('FixedTo')].map((k) => `${k}:`);

/** The steps `doc` shows were done. A sample counts only for a paste; its devices and cables came with it. */
export function stepsIn(doc: Document, isSample: boolean): StepId[] {
  const out = new Set<StepId>();
  if (doc.provenance.some((p) => p.origin.kind === 'parsed')) out.add('paste');
  if (isSample) return [...out];
  if (doc.nodes.some((n) => n.absentSince === undefined && isNodeOfKind(n.id, 'Device'))) out.add('device');
  if (doc.nodes.some((n) => n.absentSince === undefined && isNodeOfKind(n.id, 'Cable'))) out.add('cable');
  const placed = doc.edges.some((e) => {
    if (e.absentSince !== undefined) return false;
    return PLACING_EDGE.some((prefix) => e.id.startsWith(prefix)) && isNodeOfKind(e.from, 'Chassis');
  });
  if (placed) out.add('place');
  return [...out];
}

/** The steps ticked since Home last drew the list, in the list's order. */
export function freshSteps(state: FirstStepsState): StepId[] {
  return FIRST_STEPS.map((s) => s.id).filter((id) => state.done.includes(id) && !state.seen.includes(id));
}

/** Home has drawn every ticked step: none of them is fresh the next time. */
export function markStepsSeen(accountId: string | null | undefined): void {
  const state = loadFirstSteps(accountId);
  if (freshSteps(state).length > 0) save(accountId, { ...state, seen: [...state.done] });
}

/** Ticks what `doc` shows, plus `trace` when a trace ran; returns true when anything new ticked. */
export function recordFirstSteps(accountId: string | null | undefined, designId: string, doc: Document | null, traced: boolean): boolean {
  const state = loadFirstSteps(accountId);
  if (state.done.length === FIRST_STEPS.length) return false;
  const found = doc ? stepsIn(doc, state.samples.includes(designId)) : [];
  if (traced) found.push('trace');
  const fresh = found.filter((s) => !state.done.includes(s));
  if (fresh.length === 0) return false;
  save(accountId, { ...state, done: [...state.done, ...fresh] });
  return true;
}
