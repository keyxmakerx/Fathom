import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';

import { addSketchPort, createSketchDevice } from '../../document/commands';
import { IncompatibleConnectorError, PortAlreadyTerminatedError, connectPorts } from '../../document/cables';
import { addEdge, addNode, begin, finish, setNodeField } from '../../document/freeform';
import { setDeviceField } from '../../document/edit';
import { edgesOut, emptyDocument, interfaceName, token, type Document } from '../../document/model';
import {
  PlanRefusal,
  addCheck,
  addStep,
  answerCheck,
  callOff,
  createPlan,
  setIfWhen,
  setReleaseNotes,
  takeIfPath,
  currentStep,
  markDone,
  markWentDifferently,
  readPlan,
  recordPlan,
  startPlan,
  type Plan,
  type StepEdit,
} from '../../document/plans';
import type { CheckFinding } from '../../engine/engine';
import type { Mirror } from '../../engine/mirror';
import { buildCanon } from '../checks/checksModel';
import { PlanBand } from './PlanBand';
import { PlanListPage } from './PlanListPage';
import { PlanClashes } from './PlanNext';
import { PlanPanel } from './PlanPanel';
import { FirmwareStep } from './AddStepForm';
import { FirmwareContext, type FirmwareApi } from '../firmware/context';
import { setDeviceTarget } from '../../document/firmware';
import { clashNote, type WorkClash } from './clashes';
import { notesOf } from '../../document/notes';
import {
  EMPTY_FORM,
  buildMarks,
  buildStep,
  changedMarks,
  focusKeys,
  holdSiblings,
  mediaCandidatesFor,
  outcomeSentence,
  portsOfDevice,
  stateText,
  stepHead,
  touchedDevices,
  planEscTarget,
  prefillFor,
  asksKind,
  refusalFor,
  stepCheck,
  stepIsLive,
  stepWord,
  windowText,
  bandSentence,
} from './plansModel';
import { ENGINE_DOWN, editFailureText, loadPanelPrefs, refusalText, usePlansController, type PlansController, type TroubleFrom } from './usePlansController';

const tick = (() => {
  let now = 1_790_900_000_000;
  return () => ({ actor: '01ARZ3NDEKTSV4RRFFQ69G5FAV', now: (now += 1000) });
})();
const gate = (t: string) => t.replace(/hunter2-[A-Za-z0-9]+/g, '<REDACTED>');
const allow = () => null;

const finding = (over: Partial<CheckFinding> = {}): CheckFinding => ({
  rule: 'topo.cable.media',
  severity: 'refuse',
  title: 'These two ports cannot be joined',
  fix: 'Use a port of the same kind.',
  why: 'The connectors do not fit.',
  concept: 'check.cable',
  source: { title: '', url: '', note: '' },
  elements: [{ id: 'physical-port:A', name: 'sw-01 · Et1' }],
  ...over,
});

/** Three free ports (`ports`), and a cable already joining two more, for a plan to cut. */
function lab(): { doc: Document; devices: string[]; ports: string[]; cable: string } {
  let doc = emptyDocument();
  const ports: string[] = [];
  const devices: string[] = [];
  for (const label of ['Et1', 'Et2', 'Et3', 'Et4', 'Et5']) {
    const before = new Set(doc.nodes.map((n) => n.id));
    doc = createSketchDevice(doc, tick());
    const fresh = doc.nodes.filter((n) => !before.has(n.id));
    const chassis = fresh.find((n) => n.id.startsWith('chassis:'))!.id;
    devices.push(fresh.find((n) => n.id.startsWith('device:'))!.id);
    doc = addSketchPort(doc, chassis, { label, connector: 'rj45', face: 'front' }, tick());
    ports.push(edgesOut(doc, chassis, 'HasPort')[0]!.to);
  }
  doc = connectPorts(doc, ports[3], ports[4], {}, tick());
  const cable = doc.nodes.find((n) => n.id.startsWith('cable:'))!.id;
  return { doc, devices: devices.slice(0, 3), ports: ports.slice(0, 3), cable };
}

function planWith(doc: Document, edits: (StepEdit | null)[]): { doc: Document; id: string } {
  let made = createPlan(doc, { title: 'Move uplink', gate, ...tick() });
  for (const [i, edit] of edits.entries()) {
    const s = addStep(made.doc, made.id, { kind: edit ? 'cable' : 'other', change: `step ${i + 1}`, ...(edit ? { edit } : { targets: [] }), gate, ...tick() });
    made = { doc: s.doc, id: made.id };
  }
  return made;
}

describe('marks and their words', () => {
  it('words a step PLANNED, STEP n, ✓ DONE or ≠ WENT DIFFERENTLY', () => {
    const { doc, ports, cable } = lab();
    const made = planWith(doc, [
      { t: 'cable', a: ports[0], b: ports[1] },
      { t: 'cut', cable },
      { t: 'cable', a: ports[1], b: ports[2] },
    ]);
    const planning = readPlan(made.doc, made.id);
    expect(planning.steps.map((s) => stepWord(planning, s, currentStep(planning)))).toEqual(['PLANNED', 'PLANNED', 'PLANNED']);

    let d = startPlan(made.doc, made.id, tick());
    d = markDone(d, planning.steps[0].id, { check: allow, ...tick() });
    d = markWentDifferently(d, planning.steps[1].id, { note: 'cable was already gone', gate, ...tick() });
    const doing = readPlan(d, made.id);
    const cur = currentStep(doing);
    expect(doing.steps.map((s) => stepWord(doing, s, cur))).toEqual(['✓ DONE', '≠ WENT DIFFERENTLY', 'STEP 3']);
  });

  it('maps edits to marks by kind, with canonical keys, in step order', () => {
    const { doc, devices, ports, cable } = lab();
    const made = planWith(doc, [
      { t: 'cable', a: ports[0], b: ports[1] },
      { t: 'cut', cable },
      null,
    ]);
    const plan = readPlan(made.doc, made.id);
    const canon = buildCanon(made.doc);
    const marks = buildMarks(plan, canon);
    // The third step has no edit and no target: nothing to draw.
    expect(marks.map((m) => [m.ordinal, m.kind])).toEqual([
      [0, 'add-cable'],
      [1, 'cut-cable'],
    ]);
    expect(marks[0].ends).toEqual([ports[0], ports[1]]);
    expect(marks[0].keys).toEqual([devices[0], devices[1]]);
    expect(marks[1].keys).toEqual([cable]);
  });

  it('Do lights only the current step; Record lights nothing until asked, then the changes', () => {
    const { doc, devices, ports } = lab();
    const made = planWith(doc, [
      { t: 'cable', a: ports[0], b: ports[1] },
      { t: 'cable', a: ports[1], b: ports[2] },
    ]);
    const canon = buildCanon(made.doc);
    expect(focusKeys(readPlan(made.doc, made.id), canon, false)).toBeNull();

    let d = startPlan(made.doc, made.id, tick());
    const steps = readPlan(d, made.id).steps;
    expect([...focusKeys(readPlan(d, made.id), canon, false)!]).toEqual([devices[0], devices[1]]);
    d = markDone(d, steps[0].id, { check: allow, ...tick() });
    expect([...focusKeys(readPlan(d, made.id), canon, false)!]).toEqual([devices[1], devices[2]]);
    d = markWentDifferently(d, steps[1].id, { note: 'used port 3 instead', gate, ...tick() });
    d = recordPlan(d, made.id, { outcome: 'partial', text: 'one went differently', gate, ...tick() });
    const recorded = readPlan(d, made.id);
    expect(buildMarks(recorded, canon)).toEqual([]);
    expect(focusKeys(recorded, canon, false)).toBeNull();
    expect(focusKeys(recorded, canon, true)?.size).toBe(3);
    expect(changedMarks(recorded, canon).map((m) => m.word)).toEqual(['✓ DONE', '≠ WENT DIFFERENTLY']);
  });
});

describe('marks for steps that happened', () => {
  it('a went-differently cable step tags the devices and draws no cable, ghost or solid', () => {
    const { doc, devices, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    let d = startPlan(made.doc, made.id, tick());
    d = markWentDifferently(d, readPlan(d, made.id).steps[0].id, { note: 'patched by hand', gate, ...tick() });
    const plan = readPlan(d, made.id);
    const canon = buildCanon(d);
    for (const marks of [buildMarks(plan, canon, d), changedMarks({ ...plan, stage: 'recorded' }, canon, d)]) {
      expect(marks).toHaveLength(1);
      expect(marks[0].kind).toBe('touch');
      expect(marks[0].ends).toBeUndefined();
      expect(marks[0].keys).toEqual([devices[0], devices[1]]);
    }
  });

  it('a done cable step has no ghost: the real cable carries the mark', () => {
    const { doc, devices, ports, cable: existing } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }, null]);
    let d = startPlan(made.doc, made.id, tick());
    d = markDone(d, readPlan(d, made.id).steps[0].id, { check: allow, ...tick() });
    const cable = d.nodes.find((n) => n.id.startsWith('cable:') && n.id !== existing)!.id;
    const marks = buildMarks(readPlan(d, made.id), buildCanon(d), d);
    expect(marks[0]).toMatchObject({ kind: 'touch', word: '✓ DONE', keys: [cable, devices[0], devices[1]] });
    expect(marks.some((m) => m.kind === 'add-cable')).toBe(false);
  });
});

describe('the words on the band and the page', () => {
  it('says what a plan is doing without predicting anything', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }, null]);
    const plan = readPlan(made.doc, made.id);
    expect(bandSentence(plan)).toBe('2 changes · Maintenance next, no window set');
    const doing = readPlan(startPlan(made.doc, made.id, tick()), made.id);
    expect(bandSentence(doing)).toBe('Step 1 of 2');
    expect(outcomeSentence({ ...doing, steps: doing.steps.map((s) => ({ ...s, state: 'done' as const })) })).toBe('2 of 2 as planned.');
  });

  it('formats a window, and leaves what does not read as a date', () => {
    expect(windowText('2026-10-04T02:00', '2026-10-04T04:00')).toBe('Sun 4 Oct 02:00–04:00');
    expect(windowText('next Sat', '')).toBe('next Sat');
    expect(windowText('', '')).toBe('');
  });
});

describe('the add-step form', () => {
  it('builds each kind as the edit the canvas already makes', () => {
    const { doc, devices, ports } = lab();
    const canon = buildCanon(doc);
    const addr = buildStep(doc, canon, { ...EMPTY_FORM, kind: 'address', device: devices[0], value: '10.0.1.1' });
    expect(addr).toMatchObject({ kind: 'address', after: '10.0.1.1', edit: { t: 'field', id: devices[0], key: 'Device.management_address', value: '10.0.1.1' } });
    const cable = buildStep(doc, canon, { ...EMPTY_FORM, kind: 'cable', portA: ports[0], portB: ports[1] });
    expect(cable).toMatchObject({ kind: 'cable', edit: { t: 'cable', a: ports[0], b: ports[1] } });
    const route = buildStep(doc, canon, { ...EMPTY_FORM, kind: 'route', change: 'New default route', device: devices[0] });
    expect(route).toMatchObject({ kind: 'route', targets: [devices[0]] });
    expect(route).not.toHaveProperty('edit');
  });

  it('says what is missing instead of guessing', () => {
    const { doc, ports } = lab();
    const canon = buildCanon(doc);
    expect(buildStep(doc, canon, { ...EMPTY_FORM, kind: 'address' })).toEqual({ error: 'Choose the device.' });
    expect(buildStep(doc, canon, { ...EMPTY_FORM, kind: 'cable', portA: ports[0], portB: ports[0] })).toEqual({ error: 'A cable needs two different ports.' });
    expect(buildStep(doc, canon, { ...EMPTY_FORM, kind: 'other' })).toEqual({ error: 'Say what changes.' });
    expect(buildStep(doc, canon, { ...EMPTY_FORM, kind: 'move', device: '', rack: 'rack:R' })).toEqual({ error: 'Choose a device that has a chassis.' });
  });

  it('builds a LAG step from ticked members, naming it in the device\'s own words', () => {
    const { doc: base, devices } = lab();
    const b = begin(base, { actor: 'a', now: 1 });
    setNodeField(b, devices[0], 'Device.platform', token('junos-ex'));
    const ids = ['ge-0/0/0', 'ge-0/0/1'].map((name) => {
      const id = addNode(b, 'Interface', { 'Interface.name': interfaceName(name), 'Interface.form': token('ethernet') });
      addEdge(b, 'HasInterface', devices[0], id);
      return id;
    });
    const doc = finish(b, 'paste');
    const canon = buildCanon(doc);
    expect(buildStep(doc, canon, { ...EMPTY_FORM, kind: 'lag' })).toEqual({ error: 'Choose the device.' });
    expect(buildStep(doc, canon, { ...EMPTY_FORM, kind: 'lag', device: devices[0], members: [ids[0]] })).toEqual({ error: 'Tick two or more member interfaces.' });
    const lag = buildStep(doc, canon, { ...EMPTY_FORM, kind: 'lag', device: devices[0], members: ids });
    expect(lag).toMatchObject({
      kind: 'lag',
      before: 'ge-0/0/0, ge-0/0/1',
      after: 'ae0 (LACP active): ge-0/0/0, ge-0/0/1',
      edit: { t: 'lag', device: devices[0], name: 'ae0', lacp: 'active', members: ids },
    });
  });

  it('a right-click on a thing prefills the right kind', () => {
    const { doc, devices, ports } = lab();
    const canon = buildCanon(doc);
    expect(prefillFor(doc, canon, devices[0])).toMatchObject({ kind: 'address', device: devices[0] });
    expect(prefillFor(doc, canon, ports[0])).toMatchObject({ kind: 'cable', portA: ports[0], device: devices[0] });
    expect(prefillFor(doc, canon, 'device:nothing-here')).toBeNull();
  });

  it('asks what kind of change for a device or its chassis, and goes straight on for a port (sign-off r120)', () => {
    const { doc, devices, ports, cable } = lab();
    expect(asksKind(devices[0])).toBe(true);
    expect(asksKind(doc.nodes.find((n) => n.id.startsWith('chassis:'))!.id)).toBe(true);
    expect(asksKind(ports[0])).toBe(false);
    expect(asksKind(cable)).toBe(false);
  });
});

describe('Done is gated by the checks', () => {
  const noFieldKey = () => undefined;

  it('a refusal blocks markDone, is kept whole for the Why card, and leaves the design as it was', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const d = startPlan(made.doc, made.id, tick());
    const step = readPlan(d, made.id).steps[0];
    const hit = finding();
    let kept: CheckFinding | null = null;
    const mirror = { checkCable: () => [finding({ severity: 'warn', title: 'only a warning' }), hit], checkFieldEdit: () => [] };
    expect(() => markDone(d, step.id, { check: stepCheck(mirror, noFieldKey, (f) => (kept = f)), ...tick() })).toThrow(/cannot be joined/);
    expect(kept).toBe(hit);
    expect(readPlan(d, made.id).steps[0].state).toBe('planned');
    // Went differently is still open to that step.
    const after = markWentDifferently(d, step.id, { note: 'patched by hand', gate, ...tick() });
    expect(readPlan(after, made.id).steps[0].state).toBe('went_differently');
  });

  it('warnings and ideas do not block; a failing engine fails open; a field edit uses the registry number', () => {
    const calls: unknown[][] = [];
    const mirror = {
      checkCable: () => [finding({ severity: 'idea' })],
      checkFieldEdit: (...a: unknown[]) => {
        calls.push(a);
        return [];
      },
    };
    expect(refusalFor(mirror, { t: 'cable', a: 'p:1', b: 'p:2' }, noFieldKey)).toBeNull();
    expect(refusalFor(mirror, { t: 'field', id: 'device:A', key: 'Device.role', value: 'edge' }, (k) => (k === 'Device.role' ? 9 : undefined))).toBeNull();
    expect(calls).toEqual([[9, 'device:A', 'edge']]);
    const broken = {
      checkCable: () => {
        throw new Error('module gone');
      },
      checkFieldEdit: () => [],
    };
    expect(refusalFor(broken, { t: 'cable', a: 'p:1', b: 'p:2' }, noFieldKey)).toBeNull();
    expect(refusalFor(null, { t: 'cut', cable: 'cable:X' }, noFieldKey)).toBeNull();
  });

  it('only the current step of a plan being done is live, and only for someone who can edit', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [
      { t: 'cable', a: ports[0], b: ports[1] },
      { t: 'cable', a: ports[1], b: ports[2] },
    ]);
    const planning = readPlan(made.doc, made.id);
    expect(planning.steps.some((s) => stepIsLive(planning, s, true))).toBe(false);
    const doing = readPlan(startPlan(made.doc, made.id, tick()), made.id);
    expect(doing.steps.map((s) => stepIsLive(doing, s, true))).toEqual([true, false]);
    expect(doing.steps.map((s) => stepIsLive(doing, s, false))).toEqual([false, false]);
  });
});

describe('refusals in plain words', () => {
  it('pre-checks the cable with the media its connectors give, as the canvas does', () => {
    const { doc, ports } = lab();
    expect(mediaCandidatesFor(doc, ports[0], ports[1])).toEqual(['cat6']);
    const seen: string[] = [];
    const mirror = {
      checkCable: (_a: unknown, _b: unknown, media?: string) => {
        seen.push(media ?? '');
        return media === 'cat6' ? [finding()] : [];
      },
      checkFieldEdit: () => [],
    };
    expect(refusalFor(mirror, { t: 'cable', a: ports[0], b: ports[1] }, () => undefined, doc)?.title).toMatch(/cannot be joined/);
    expect(seen).toEqual(['cat6']);
  });

  it('a mismatched pair tries each end\'s own lead, so the Why card can name the refusal', () => {
    let d = emptyDocument();
    const before = new Set(d.nodes.map((n) => n.id));
    d = createSketchDevice(d, tick());
    const chassis = d.nodes.filter((n) => !before.has(n.id)).find((n) => n.id.startsWith('chassis:'))!.id;
    d = addSketchPort(d, chassis, { label: 'a', connector: 'rj45', face: 'front' }, tick());
    d = addSketchPort(d, chassis, { label: 'b', connector: 'lc', face: 'front' }, tick());
    const [a, b] = edgesOut(d, chassis, 'HasPort').map((e) => e.to);
    expect(mediaCandidatesFor(d, a, b).sort()).toEqual(['cat6', 'mmf']);
  });

  it('an edit that fails says so without ids, and offers Went differently', () => {
    const bad = new IncompatibleConnectorError('physical-port:01ABC', 'physical-port:01DEF', '"rj45" does not pair with "lc"');
    expect(refusalText(bad)).toBe('That cable cannot be made: the port connectors do not pair.');
    expect(refusalText(new PortAlreadyTerminatedError('physical-port:01ABC', 'cable:01XYZ'))).not.toMatch(/01ABC|01XYZ/);
    expect(refusalText(new Error('port "physical-port:01ABC" is gone'))).not.toMatch(/01ABC/);
    const said = editFailureText(new Error('node chassis:01ABC is absent'));
    expect(said).not.toMatch(/01ABC/);
    expect(said).toMatch(/Went differently/);
    expect(editFailureText(bad)).toMatch(/connectors do not pair.*Went differently/);
  });
});

describe('words for steps, ports and history', () => {
  it('shows the kind once: a badge unless the change already opens with it', () => {
    expect(stepHead({ kind: 'cable', change: 'Cable sw-02 → sw-03' })).toEqual({ badge: null, text: 'Cable sw-02 → sw-03' });
    expect(stepHead({ kind: 'move', change: 'Move sw-02 to Rack A' }).badge).toBeNull();
    expect(stepHead({ kind: 'cable', change: 'Remove sw-02 uplink' }).badge).toBe('Cable');
    expect(stepHead({ kind: 'cable', change: 'Cables on sw-02' }).badge).toBe('Cable');
    expect(stepHead({ kind: 'other', change: 'Back up first\nshow configuration' })).toEqual({ badge: null, text: 'Back up first' });
  });

  it('default step text does not repeat the kind', () => {
    const { doc, ports } = lab();
    const canon = buildCanon(doc);
    const built = buildStep(doc, canon, { ...EMPTY_FORM, kind: 'cable', portA: ports[0], portB: ports[1] });
    expect('error' in built ? '' : built.change).not.toMatch(/^Cable /);
  });

  it('gives repeated port labels their face, then a count', () => {
    let d = emptyDocument();
    const before = new Set(d.nodes.map((n) => n.id));
    d = createSketchDevice(d, tick());
    const fresh = d.nodes.filter((n) => !before.has(n.id));
    const chassis = fresh.find((n) => n.id.startsWith('chassis:'))!.id;
    const device = fresh.find((n) => n.id.startsWith('device:'))!.id;
    for (const face of ['front', 'rear', 'rear'] as const) d = addSketchPort(d, chassis, { label: '1', connector: 'rj45', face }, tick());
    d = addSketchPort(d, chassis, { label: '2', connector: 'rj45', face: 'front' }, tick());
    const names = portsOfDevice(d, buildCanon(d), device).map((c) => c.name);
    expect(names).toEqual(['1 (front)', '1 (rear) #1', '1 (rear) #2', '2']);
  });

  it('the history lists devices only, once each, and the band counts them', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    let d = startPlan(made.doc, made.id, tick());
    d = markDone(d, readPlan(d, made.id).steps[0].id, { check: allow, ...tick() });
    d = recordPlan(d, made.id, { outcome: 'succeeded', text: '', gate, ...tick() });
    const plan = readPlan(d, made.id);
    const canon = buildCanon(d);
    const touched = touchedDevices(d, canon, { ...plan, steps: plan.steps.map((s) => ({ ...s, targets: [...s.targets, ports[0], 'rack:none'] })) });
    expect(touched.every((t) => t.id.startsWith('device:'))).toBe(true);
    expect(new Set(touched.map((t) => t.id)).size).toBe(touched.length);
    expect(bandSentence(plan, d, canon)).toBe(`Succeeded · on ${touchedDevices(d, canon, plan).length} ${touchedDevices(d, canon, plan).length === 1 ? "device's" : "devices'"} history`);
  });

  it('Under way is not the glyph Do uses for what is still to come', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const d = startPlan(made.doc, made.id, tick());
    const plan = readPlan(d, made.id);
    expect(stateText(plan.steps[0], currentStep(plan))).not.toContain('…');
  });

  it('holds what is beside a covering page inert and lets go again', () => {
    const el = () => {
      const attrs = new Set<string>();
      return { attrs, hasAttribute: (n: string) => attrs.has(n), setAttribute: (n: string) => attrs.add(n), removeAttribute: (n: string) => attrs.delete(n) };
    };
    const canvas = el();
    const other = el();
    other.attrs.add('inert');
    const children: unknown[] = [canvas];
    const page = { ...el(), parentElement: { children: children as ArrayLike<Element> } };
    children.push(page, other);
    const release = holdSiblings(page);
    expect(canvas.attrs.has('inert')).toBe(true);
    expect(page.attrs.has('inert')).toBe(false);
    release();
    expect(canvas.attrs.has('inert')).toBe(false);
    expect(other.attrs.has('inert')).toBe(true);
  });
});

describe('Esc and sentences', () => {
  it('Esc closes the Why card first, then a notice, then the changes shown', () => {
    expect(planEscTarget({ why: true, notice: true, changes: true })).toBe('why');
    expect(planEscTarget({ why: false, notice: true, changes: true })).toBe('notice');
    expect(planEscTarget({ why: false, notice: false, changes: true })).toBe('changes');
    expect(planEscTarget({ why: false, notice: false, changes: false })).toBeNull();
  });

  it('speaks a refusal in words, with a capital and a full stop', () => {
    expect(refusalText(new PlanRefusal('not-doing', 'start the work first'))).toBe('Start the work first.');
    expect(loadPanelPrefs({ getItem: () => 'not json' })).toEqual({ x: 0, y: 0, open: null });
    expect(loadPanelPrefs({ getItem: () => JSON.stringify({ x: 5, y: 'no', open: false }) })).toEqual({ x: 5, y: 0, open: false });
  });
});

// The controller's commands, driven without a DOM: render once to get the controller, then call it.
interface Harness {
  controller: PlansController;
  applied: Document[];
}

function harness(
  doc: Document,
  opts: { gate?: ((t: string) => string) | null; mirror?: Partial<Mirror> | null; open?: string; canEdit?: boolean; onTroubleshoot?: (from: TroubleFrom) => void } = {},
): Harness {
  const applied: Document[] = [];
  let live = doc;
  const mirror = (opts.mirror === undefined ? { checkCable: () => [], checkFieldEdit: () => [], planPreview: () => [] } : opts.mirror) as Mirror | null;
  let captured: PlansController | null = null;
  const Probe = () => {
    captured = usePlansController({
      doc: live,
      boot: () => Promise.resolve(mirror as Mirror),
      mirrorNow: () => mirror,
      loadCostMs: () => null,
      redact: () => (opts.gate === undefined ? gate : opts.gate),
      applyDocChange: (next) => {
        applied.push(next);
        live = next;
      },
      actor: { actor: '01ARZ3NDEKTSV4RRFFQ69G5FAV' },
      canEdit: opts.canEdit ?? true,
      initialOpen: opts.open ?? null,
      onTroubleshoot: opts.onTroubleshoot,
    });
    return null;
  };
  renderToStaticMarkup(createElement(Probe));
  return { controller: captured!, applied };
}

describe('the controller applies commands through the one write path', () => {
  it('refuses a pasted form, and changes nothing, when the engine has not given a gate', async () => {
    const { doc } = lab();
    const h = harness(doc, { gate: null });
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    expect(await h.controller.create({ title: 'Move uplink' }, true)).toBe(false);
    spy.mockRestore();
    expect(h.applied).toEqual([]);
    expect(ENGINE_DOWN).toMatch(/nothing was changed/);
  });

  it('a form with a paste marker uses the real gate; one without stores what was typed', async () => {
    const { doc } = lab();
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const line = 'Rotate hunter2-abc123 on fw-01';
    const typed = harness(doc);
    expect(await typed.controller.create({ title: line })).toBe(true);
    expect(readPlan(typed.applied[0], typed.applied[0].nodes.find((n) => n.id.startsWith('maintenance-plan:'))!.id).title).toBe(line);
    const pasted = harness(doc);
    expect(await pasted.controller.create({ title: line }, true)).toBe(true);
    expect(readPlan(pasted.applied[0], pasted.applied[0].nodes.find((n) => n.id.startsWith('maintenance-plan:'))!.id).title).toBe('Rotate <REDACTED> on fw-01');
    // Typed text needs no engine; a paste cannot go on without the gate.
    const down = harness(doc, { gate: null });
    expect(await down.controller.create({ title: line })).toBe(true);
    expect(await down.controller.create({ title: line }, true)).toBe(false);
    expect(down.applied).toHaveLength(1);
    spy.mockRestore();
  });

  it('typed words about secrets are stored intact; the same words pasted are whatever the gate returns', async () => {
    const { doc } = lab();
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const said = ['Rotate the pre-shared key on fw-01', 'Change SNMP community on core', 'Reset the admin password after cutover'];
    const seen: string[] = [];
    const lens = (t: string) => {
      seen.push(t);
      return t.toUpperCase();
    };
    const typed = harness(doc);
    expect(await typed.controller.create({ title: said[0] })).toBe(true);
    const planId = typed.applied[0].nodes.find((n) => n.id.startsWith('maintenance-plan:'))!.id;
    let h = harness(typed.applied[0], { open: planId });
    expect(await h.controller.addStep({ ...EMPTY_FORM, kind: 'other', change: said[1], before: said[2] })).toBe(true);
    const step = readPlan(h.applied[0], planId).steps[0];
    expect([step.change, step.before]).toEqual([said[1], said[2]]);
    h = harness(doc, { gate: lens });
    expect(await h.controller.create({ title: said[0] }, true)).toBe(true);
    expect(seen).toContain(said[0]);
    spy.mockRestore();
  });

  it('runs a plan created, stepped, started and done through applyDocChange, gated and attributed', async () => {
    const { doc, ports } = lab();
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    let h = harness(doc);
    expect(await h.controller.create({ title: 'Move uplink hunter2-abc123' }, true)).toBe(true);
    const planId = h.applied[0].nodes.find((n) => n.id.startsWith('maintenance-plan:'))!.id;
    // The title passed through the gate before it reached the document.
    expect(readPlan(h.applied[0], planId).title).toBe('Move uplink <REDACTED>');

    h = harness(h.applied[0], { open: planId });
    const form = { ...EMPTY_FORM, kind: 'cable' as const, portA: ports[0], portB: ports[1], change: 'Cable it hunter2-zzz999' };
    expect(await h.controller.addStep(form, true)).toBe(true);
    const withStep = readPlan(h.applied[0], planId);
    expect(withStep.steps[0].change).toBe('Cable it <REDACTED>');

    const withStepDoc = h.applied[0];
    h = harness(withStepDoc, { open: planId });
    expect(await h.controller.start()).toBe(true);
    const startedDoc = h.applied[0];
    const stepId = readPlan(startedDoc, planId).steps[0].id;
    const cables = (d: Document) => d.nodes.filter((n) => n.id.startsWith('cable:')).length;
    expect(cables(withStepDoc)).toBe(1);
    h = harness(startedDoc, { open: planId });
    expect(await h.controller.done(stepId)).toBe(true);
    const after = h.applied[0];
    expect(readPlan(after, planId).steps[0].state).toBe('done');
    // Done applied the step's edit through the normal command: a cable now joins the two ports.
    expect(cables(after)).toBe(2);
    expect(after.provenance.filter((r) => r.assertedBy === '01ARZ3NDEKTSV4RRFFQ69G5FAV').length).toBeGreaterThan(withStepDoc.provenance.length);
    spy.mockRestore();
  });

  it('a refusal from the checks blocks Done and applies nothing', async () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const started = startPlan(made.doc, made.id, tick());
    const stepId = readPlan(started, made.id).steps[0].id;
    const h = harness(started, { open: made.id, mirror: { checkCable: () => [finding()], checkFieldEdit: () => [], planPreview: () => [] } });
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    expect(await h.controller.done(stepId)).toBe(false);
    spy.mockRestore();
    expect(h.applied).toEqual([]);
  });

  it('the gate is applied to a Went differently note, and an empty note is refused', async () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const started = startPlan(made.doc, made.id, tick());
    const stepId = readPlan(started, made.id).steps[0].id;
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const h = harness(started, { open: made.id });
    expect(await h.controller.wentDifferently(stepId, '   ')).toBe(false);
    expect(h.applied).toEqual([]);
    expect(await h.controller.wentDifferently(stepId, 'port dead, line was: hunter2-secretpw99', true)).toBe(true);
    spy.mockRestore();
    const step = readPlan(h.applied[0], made.id).steps[0];
    expect(step.note).toBe('port dead, line was: <REDACTED>');
    expect(step.state).toBe('went_differently');
  });

  it('a pasted What went wrong is gated; a typed one is stored as typed', async () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    let d = startPlan(made.doc, made.id, tick());
    d = markWentDifferently(d, readPlan(d, made.id).steps[0].id, { note: 'by hand', gate, ...tick() });
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const pasted = harness(d, { open: made.id });
    expect(await pasted.controller.record('failed', 'key was hunter2-abcdef', true)).toBe(true);
    expect(readPlan(pasted.applied[0], made.id).record).toBe('key was <REDACTED>');
    const typed = harness(d, { open: made.id });
    expect(await typed.controller.record('failed', 'key was hunter2-abcdef')).toBe(true);
    expect(readPlan(typed.applied[0], made.id).record).toBe('key was hunter2-abcdef');
    spy.mockRestore();
  });

  it('Edit title and time gives a plan made without a window, such as an AI one, its date and title', async () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const h = harness(made.doc, { open: made.id });
    expect(await h.controller.editHead({ title: 'Junos upgrade on srx1500-lab', windowStart: '2026-11-08T02:00', windowEnd: '2026-11-08T04:00' })).toBe(true);
    const plan = readPlan(h.applied[0], made.id);
    expect([plan.title, plan.windowStart, plan.windowEnd]).toEqual(['Junos upgrade on srx1500-lab', '2026-11-08T02:00', '2026-11-08T04:00']);
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const started = harness(startPlan(made.doc, made.id, tick()), { open: made.id });
    expect(await started.controller.editHead({ windowStart: '2026-11-09T02:00' })).toBe(false);
    spy.mockRestore();
  });

  it('calls a plan off for troubleshooting and opens It\'s down on its device, the pasted note gated', async () => {
    const { doc, devices, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const opened: TroubleFrom[] = [];
    const h = harness(made.doc, { open: made.id, onTroubleshoot: (f) => opened.push(f) });
    expect(h.controller.troubleshootDevice).toBe(devices[0]);
    expect(await h.controller.callOff('troubleshoot', 'uplink flaps, key hunter2-abc123', true)).toBe(true);
    const plan = readPlan(h.applied[0], made.id);
    expect(plan.stage).toBe('called_off');
    expect(plan.record).toBe('Troubleshooting first\nuplink flaps, key <REDACTED>');
    expect(opened).toEqual([{ deviceId: devices[0], stepId: null, said: 'Instead of Move uplink: uplink flaps, key <REDACTED>' }]);
  });

  it('calls a plan off as not needed without opening anything, and plans it again', async () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const opened: TroubleFrom[] = [];
    const h = harness(made.doc, { open: made.id, onTroubleshoot: (f) => opened.push(f) });
    expect(await h.controller.callOff('not_needed', '')).toBe(true);
    expect(opened).toEqual([]);
    const off = h.applied[0];
    expect(readPlan(off, made.id).stage).toBe('called_off');
    const again = harness(off, { open: made.id });
    expect(await again.controller.planAgain()).toBe(true);
    expect(readPlan(again.applied[0], made.id)).toMatchObject({ stage: 'planned', record: '' });
  });

  it('a reader can look but not change', async () => {
    const { doc } = lab();
    const h = harness(doc, { canEdit: false });
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    expect(await h.controller.create({ title: 'Nope' })).toBe(false);
    spy.mockRestore();
    expect(h.applied).toEqual([]);
  });
});

describe('what kind of change, the form\'s first step (sign-off r120)', () => {
  function panel(doc: Document, planId: string, firmware: FirmwareApi | null): string {
    let controller: PlansController | null = null;
    const Probe = () => {
      controller = usePlansController({
        doc,
        boot: () => Promise.reject(new Error('no engine')),
        mirrorNow: () => null,
        loadCostMs: () => null,
        redact: () => null,
        applyDocChange: () => {},
        actor: undefined,
        canEdit: true,
        initialOpen: planId,
      });
      return null;
    };
    renderToStaticMarkup(createElement(Probe));
    const c = controller!;
    return renderToStaticMarkup(createElement(FirmwareContext.Provider, { value: firmware }, createElement(PlanPanel, { controller: c, plan: c.plan!, besideChecks: false })));
  }
  const fwApi = (doc: Document, over: Partial<FirmwareApi> = {}): FirmwareApi => ({ doc, canEdit: true, planUpgrade: vi.fn(), openModel: vi.fn() }) as unknown as FirmwareApi & typeof over;

  it('opens an empty plan on the question, with every kind of step as a choice', () => {
    const { doc } = lab();
    const made = createPlan(doc, { title: 'Empty', gate, ...tick() });
    const html = panel(made.doc, made.id, null);
    expect(html).toContain('What kind of change?');
    for (const word of ['Address', 'Route', 'Cable', 'Move', 'LAG', 'Swap a part', 'Other']) expect(html).toContain(`>${word}</span>`);
    expect(html).not.toContain('Firmware upgrade');
  });

  it('offers Firmware upgrade when the firmware place is there and the person may choose versions', () => {
    const { doc } = lab();
    const made = createPlan(doc, { title: 'Empty', gate, ...tick() });
    expect(panel(made.doc, made.id, fwApi(made.doc))).toContain('>Firmware upgrade</span>');
    expect(panel(made.doc, made.id, { ...fwApi(made.doc), canEdit: false })).not.toContain('Firmware upgrade');
  });

  it('says the version a device goes to, or that none is chosen yet', () => {
    const { doc, devices } = lab();
    const step = (d: Document) =>
      renderToStaticMarkup(createElement(FirmwareStep, { api: fwApi(d), device: devices[0], devices: [{ id: devices[0], name: 'sw1' }], onDevice: () => {}, onAdd: () => {}, refEl: { current: null } }));
    const none = step(doc);
    expect(none).toContain('data-testid="plans-firmware-none"');
    expect(none).toMatch(/<button[^>]*disabled=""[^>]*>Add firmware upgrade/);
    const chosen = step(setDeviceTarget(doc, devices[0], '9.1.2', tick()));
    expect(chosen).toContain('To 9.1.2, the version chosen for this device');
    expect(chosen).not.toMatch(/disabled=""[^>]*>Add firmware upgrade/);
  });
});

describe('the panel and the page, rendered', () => {
  function render(plan: Plan, doc: Document, extra: { canEdit?: boolean } = {}): { panel: string; page: string; band: string } {
    let controller: PlansController | null = null;
    const Probe = () => {
      controller = usePlansController({
        doc,
        boot: () => Promise.reject(new Error('no engine')),
        mirrorNow: () => null,
        loadCostMs: () => null,
        redact: () => null,
        applyDocChange: () => {},
        actor: undefined,
        canEdit: extra.canEdit ?? true,
        initialOpen: plan.id,
      });
      return null;
    };
    renderToStaticMarkup(createElement(Probe));
    const c = controller!;
    return {
      panel: renderToStaticMarkup(createElement(PlanPanel, { controller: c, plan: c.plan!, besideChecks: false })),
      page: renderToStaticMarkup(createElement(PlanListPage, { controller: c, plan: c.plan! })),
      band: renderToStaticMarkup(createElement(PlanBand, { controller: c })),
    };
  }

  it('offers Edit title and time while the plan is being planned, to someone who can edit', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    expect(render(readPlan(made.doc, made.id), made.doc).band).toContain('Edit title and time');
    expect(render(readPlan(made.doc, made.id), made.doc, { canEdit: false }).band).not.toContain('Edit title and time');
    const started = startPlan(made.doc, made.id, tick());
    expect(render(readPlan(started, made.id), started).band).not.toContain('Edit title and time');
  });

  it('shows where the plan goes, and offers Start the maintenance beside Call it off while planning', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const out = render(readPlan(made.doc, made.id), made.doc);
    expect(out.panel).toContain('data-testid="plans-route"');
    const words = ['>Plan<', '>Maintenance<', '>Checks after<', '>Record<'].map((w) => out.panel.indexOf(w));
    expect(words.every((i) => i > 0)).toBe(true);
    expect(words).toEqual([...words].sort((a, b) => a - b));
    expect(out.panel).toContain('What happens next');
    expect(out.panel).toContain('Call it off…');
    expect(out.panel.indexOf('Start the maintenance')).toBeLessThan(out.panel.indexOf('Call it off…'));
    expect(out.band).toContain('Maintenance next, no window set');
    expect(render(readPlan(made.doc, made.id), made.doc, { canEdit: false }).panel).not.toContain('Call it off');
    const started = startPlan(made.doc, made.id, tick());
    const doing = render(readPlan(started, made.id), started);
    expect(doing.panel).not.toContain('Call it off');
    expect(doing.panel).toContain('data-at="now" data-key="work"');
  });

  it('a called-off plan says why, what it would have done, offers Plan it again, and draws nothing', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const off = callOff(made.doc, made.id, { reason: 'done_another_way', note: 'fixed by the ISP', gate, ...tick() });
    const plan = readPlan(off, made.id);
    const out = render(plan, off);
    expect(out.panel).toContain('data-mode="off"');
    expect(out.panel).toContain('Done another way');
    expect(out.panel).toContain('fixed by the ISP');
    expect(out.panel).toContain('What it would have done');
    expect(out.panel).toContain('Plan it again');
    expect(out.panel).not.toContain('Start the maintenance');
    expect(out.panel).toContain('data-at="skipped" data-key="work"');
    expect(out.band).toContain('CALLED OFF');
    expect(out.band).toContain('Done another way · nothing was changed');
    expect(out.page).toContain('Not done');
    expect(buildMarks(plan, buildCanon(off))).toEqual([]);
    expect(render(plan, off, { canEdit: false }).panel).not.toContain('Plan it again');
  });

  it('offers Back out once a step is marked, and not before', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }, null]);
    const started = startPlan(made.doc, made.id, tick());
    expect(render(readPlan(started, made.id), started).panel).not.toContain('plans-back-out');
    const first = readPlan(started, made.id).steps[0].id;
    const done = markDone(started, first, { check: () => null, ...tick() });
    expect(render(readPlan(done, made.id), done).panel).toContain('Back out…');
  });

  it('with no plan open, says how a person makes one and where an AI one arrives', () => {
    const { doc } = lab();
    let controller: PlansController | null = null;
    const Probe = () => {
      controller = usePlansController({
        doc,
        boot: () => Promise.reject(new Error('no engine')),
        mirrorNow: () => null,
        loadCostMs: () => null,
        redact: () => null,
        applyDocChange: () => {},
        actor: undefined,
        canEdit: true,
      });
      return null;
    };
    renderToStaticMarkup(createElement(Probe));
    const band = (open?: () => void) => renderToStaticMarkup(createElement(PlanBand, { controller: controller!, onOpenAiIdeas: open }));
    expect(band()).toContain('Make one yourself with New plan');
    expect(band()).toContain('arrives as an AI idea');
    expect(band()).not.toContain('plans-ai-ideas');
    expect(band(() => {})).toContain('plans-ai-ideas');
  });

  it('the add-step form and the new-plan form say typed text is stored as typed', () => {
    const { doc } = lab();
    const made = planWith(doc, []);
    const out = render(readPlan(made.doc, made.id), made.doc);
    expect(out.panel).toContain('plans-add-step');
    expect(out.panel).toContain('Fathom does not redact what you type, only what you paste');
  });

  it('Plan lists the steps with reorder, remove, the add form and Start the maintenance', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [
      { t: 'cable', a: ports[0], b: ports[1] },
      { t: 'cable', a: ports[1], b: ports[2] },
    ]);
    const out = render(readPlan(made.doc, made.id), made.doc);
    expect(out.panel).toContain('data-mode="plan"');
    expect(out.panel).toContain('plans-step--planned');
    expect(out.panel).toContain('aria-label="Move step 2 up"');
    expect(out.panel).toContain('aria-label="Remove step 1"');
    expect(out.panel).toContain('Start the maintenance');
    expect(out.panel).toContain('Add a step');
    expect(out.band).toContain('PLANNING');
    expect(out.band).toContain('Move uplink');
  });

  it('Do: only the current step has buttons, in order; marked and later steps have none', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [
      { t: 'cable', a: ports[0], b: ports[1] },
      { t: 'cable', a: ports[1], b: ports[2] },
      { t: 'cable', a: ports[0], b: ports[2] },
    ]);
    let d = startPlan(made.doc, made.id, tick());
    d = markDone(d, readPlan(d, made.id).steps[0].id, { check: allow, ...tick() });
    const out = render(readPlan(d, made.id), d);
    expect(out.panel).toContain('data-mode="do"');
    expect(out.panel.match(/Mark done/g)).toHaveLength(1);
    expect(out.panel.match(/Went differently/g)).toHaveLength(1);
    expect(out.panel).toContain('data-state="done"');
    expect(out.panel).toContain('data-state="current"');
    expect(out.panel).toContain('data-state="later"');
    // Marked, then current, then later: the order a keyboard walks.
    const order = ['data-state="done"', 'data-state="current"', 'data-state="later"'].map((s) => out.panel.indexOf(s));
    expect(order).toEqual([...order].sort((a, b) => a - b));
    expect(out.panel).not.toContain('Start the maintenance');
    expect(out.band).toContain('Step 2 of 3');
  });

  it('Do shows nothing live to a reader', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const d = startPlan(made.doc, made.id, tick());
    const out = render(readPlan(d, made.id), d, { canEdit: false });
    expect(out.panel).not.toContain('Mark done');
  });

  it('Record asks for an outcome, then reads back with Show these changes and where it was saved', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    let d = startPlan(made.doc, made.id, tick());
    d = markDone(d, readPlan(d, made.id).steps[0].id, { check: allow, ...tick() });
    const ask = render(readPlan(d, made.id), d);
    expect(ask.panel).toContain('data-mode="record"');
    for (const word of ['Succeeded', 'Partial', 'Failed', 'What went wrong']) expect(ask.panel).toContain(word);
    expect(ask.panel).not.toContain('Show these changes');

    d = recordPlan(d, made.id, { outcome: 'partial', text: 'port 24 is dead', gate, ...tick() });
    const out = render(readPlan(d, made.id), d);
    expect(out.panel).toContain('Show these changes');
    expect(out.panel).toContain('port 24 is dead');
    expect(out.panel).toContain('Saved to the history of');
    expect(out.band).toContain('RECORDED');
    expect(out.band).toContain('Partial');
  });

  it('the list page has the table, What it touches, Notes, Print and Back to canvas, with row labels for a phone', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    let d = startPlan(made.doc, made.id, tick());
    d = markWentDifferently(d, readPlan(d, made.id).steps[0].id, { note: 'used port 23', gate, ...tick() });
    const { page } = render(readPlan(d, made.id), d);
    for (const word of ['What it touches', 'Notes', 'Print', 'Back to canvas', 'used port 23', 'data-label="Before"', '≠ Went differently']) {
      expect(page).toContain(word);
    }
  });

  it('Plan puts Start the maintenance after What it touches, and the Add a step form behind a button once there are steps', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const out = render(readPlan(made.doc, made.id), made.doc);
    expect(out.panel.indexOf('What it touches')).toBeLessThan(out.panel.indexOf('Start the maintenance'));
    expect(out.panel.indexOf('Start the maintenance')).toBeLessThan(out.panel.indexOf('Add a step'));
    expect(out.panel).not.toContain('data-testid="plans-add-step"');
    const empty = planWith(doc, []);
    expect(render(readPlan(empty.doc, empty.id), empty.doc).panel).toContain('data-testid="plans-add-step"');
  });

  it('a recorded plan never says it is reading the design; it names what it touched, as recorded', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    let d = startPlan(made.doc, made.id, tick());
    d = markDone(d, readPlan(d, made.id).steps[0].id, { check: allow, ...tick() });
    d = recordPlan(d, made.id, { outcome: 'succeeded', text: '', gate, ...tick() });
    const out = render(readPlan(d, made.id), d);
    expect(out.page).not.toContain('Reading the design');
    expect(out.page).toContain('As recorded');
    expect(out.panel).toContain('plans-step--recorded');
    expect(out.panel).not.toContain('plans-step--marked');
  });

  it('never uses amber or calls a plan private', () => {
    const { doc, ports } = lab();
    const made = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const out = render(readPlan(made.doc, made.id), made.doc);
    const all = `${out.panel}${out.page}${out.band}`.toLowerCase();
    // The sentences ADR-0040 forbids.
    expect(all).not.toMatch(/amber|private|zero-knowledge|end-to-end/);
  });
});

describe('the plan-to-maintenance flow, rendered (sign-off r73)', () => {
  function panelFor(doc: Document, planId: string, extra: { findings?: CheckFinding[]; troubleshoot?: boolean } = {}): string {
    let controller: PlansController | null = null;
    const Probe = () => {
      controller = usePlansController({
        doc,
        boot: () => Promise.reject(new Error('no engine')),
        mirrorNow: () => null,
        loadCostMs: () => null,
        redact: () => null,
        applyDocChange: () => {},
        actor: undefined,
        canEdit: true,
        initialOpen: planId,
        findings: extra.findings ?? null,
        ...(extra.troubleshoot ? { onTroubleshoot: () => {}, onOpenIssue: () => {} } : {}),
      });
      return null;
    };
    renderToStaticMarkup(createElement(Probe));
    const c = controller!;
    return renderToStaticMarkup(createElement(PlanPanel, { controller: c, plan: c.plan!, besideChecks: false }));
  }

  function upgrade(): { doc: Document; id: string; steps: string[]; devices: string[] } {
    const { doc: d0, devices } = lab();
    let made = createPlan(d0, { title: 'Junos upgrade', gate, ...tick() });
    const steps: string[] = [];
    for (const [i, t] of [devices[0], devices[0]].entries()) {
      const s = addStep(made.doc, made.id, { kind: 'other', change: `step ${i + 1}`, targets: [t], gate, ...tick() });
      made = { doc: s.doc, id: made.id };
      steps.push(s.id);
    }
    let doc = setIfWhen(made.doc, steps[0], "It isn't back in 15 minutes", { gate, ...tick() });
    doc = addStep(doc, made.id, { kind: 'other', change: 'Console in, roll back', targets: [devices[1]], branchOf: steps[0], gate, ...tick() }).doc;
    doc = addCheck(doc, made.id, 'BGP to the ISP is Established', { gate, ...tick() });
    return { doc, id: made.id, steps, devices };
  }

  it('while planning: the If path under its step, the checks after the work, and a way to paste release notes', () => {
    const { doc, id } = upgrade();
    const html = panelFor(doc, id);
    expect(html).toContain('data-testid="plans-if"');
    expect(html).toContain("It isn&#x27;t back in 15 minutes");
    expect(html).toContain('1a');
    expect(html).toContain('Console in, roll back');
    expect(html).toContain('Checks after the work');
    expect(html).toContain('BGP to the ISP is Established');
    expect(html).toContain('Paste release notes');
    // The second step has no If path yet: it offers one.
    expect(html).toContain('data-testid="plans-add-if"');
  });

  it('marks the release-note lines that name what the plan touches', () => {
    const { doc, id, devices } = upgrade();
    const named = setDeviceField(doc, devices[0], 'hostname', 'srx1500-lab', tick());
    const html = panelFor(setReleaseNotes(named, id, 'Known issues\nPR1 LACP may flap on SRX1500-lab after upgrade\nPR2 slow web', { gate, ...tick() }), id);
    expect(html).toContain('data-testid="plans-notes"');
    expect((html.match(/data-hit="true"/g) ?? []).length).toBe(1);
    expect(html).toContain('1 line names something this plan touches');
  });

  it('on the night: a step gone differently offers Troubleshoot and its If path', () => {
    const { doc, id, steps } = upgrade();
    let d = startPlan(doc, id, tick());
    d = markWentDifferently(d, steps[0], { note: 'no ping after reboot', gate, ...tick() });
    const html = panelFor(d, id, { troubleshoot: true });
    expect(html).toContain('data-testid="plans-troubleshoot"');
    expect(html).toContain('Take the If path');
    // Without It's down on the page, Troubleshoot is not offered.
    expect(panelFor(d, id)).not.toContain('data-testid="plans-troubleshoot"');
    const taken = takeIfPath(d, steps[0], tick());
    const after = panelFor(taken, id, { troubleshoot: true });
    expect(after).not.toContain('Take the If path');
    expect(after).toContain('Took the If path: 1a.');
  });

  it("after the work: Fathom's checks on what it touched, the typed checks, and Record waits on them", () => {
    const { doc, id, steps, devices } = upgrade();
    let d = startPlan(doc, id, tick());
    for (const s of steps) d = markDone(d, s, { check: () => null, ...tick() });
    const onIt = finding({ title: 'A port on it has no cable', elements: [{ id: devices[0], name: 'it' }] });
    const elsewhere = finding({ title: 'Somewhere else', elements: [{ id: 'device:01ARZ3NDEKTSV4RRFFQ69G5FAV', name: 'x' }] });
    const html = panelFor(d, id, { findings: [onIt, elsewhere] });
    expect(html).toContain('data-testid="plans-after-work"');
    expect(html).toContain('A port on it has no cable');
    expect(html).not.toContain('Somewhere else');
    expect(html).toContain('1 check to answer before Record.');
    expect(html).toContain('Answer the checks after the work first.');
    const answered = answerCheck(d, id, 0, 'not_ok', { seen: 'Idle', gate, ...tick() });
    const next = panelFor(answered, id, { troubleshoot: true });
    expect(next).not.toContain('to answer before Record');
    expect(next).toContain('data-testid="plans-check-troubleshoot"');
  });
});

describe('work that clashes on the same devices (sign-off r105)', () => {
  // The engine decides the clashes and the free time (clashes.engine.test.ts asks the real one); here a stand-in
  // answers, and the page's words and buttons are what is tested.
  const theirs = (id: string): WorkClash => ({
    kind: 'plan',
    id,
    title: 'Replace PSU',
    stage: 'planned',
    devices: [{ id: 'device:x', name: 'core-sw1' }],
    ports: [{ id: 'port:x', name: 'core-sw1 Gi1/0/48' }],
    window: { start: '2026-11-04T23:00', end: '2026-11-05T01:00' },
    team: '',
    assignedTo: '',
    author: 'KM',
    theirsAfterMine: { start: '2026-11-05T02:00', end: '2026-11-05T04:00' },
  });
  const FREE = { start: '2026-11-05T01:00', end: '2026-11-05T05:00' };

  it('names the other work, the shared port and whose it is, and offers Move mine while planning', () => {
    const { doc, ports } = lab();
    const a = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const h = harness(a.doc, { open: a.id });
    const html = renderToStaticMarkup(createElement(PlanClashes, { controller: { ...h.controller, clashes: [theirs('maintenanceplan:b')], mineFree: FREE } }));
    expect(html).toContain('Also on these devices');
    expect(html).toContain('same port core-sw1 Gi1/0/48');
    expect(html).toContain('by KM');
    expect(html).toContain('Let them know');
    expect(html).toContain('Move mine to Thu 5 Nov 01:00–05:00');
    // Without a free time, or for someone who cannot edit, no buttons.
    expect(renderToStaticMarkup(createElement(PlanClashes, { controller: { ...h.controller, clashes: [theirs('x')], mineFree: null } }))).not.toContain('Move mine');
    const viewer = renderToStaticMarkup(createElement(PlanClashes, { controller: { ...h.controller, canEdit: false, clashes: [theirs('x')], mineFree: FREE } }));
    expect(viewer).not.toContain('Move mine');
    expect(viewer).not.toContain('Let them know');
  });

  it('names work in another design with its number and site, offers it no note, and says what they cannot open', () => {
    const { doc, ports } = lab();
    const a = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const h = harness(a.doc, { open: a.id });
    const away = {
      ...theirs('maintenanceplan:far'),
      elsewhere: { design: 'd2', designName: 'London', number: 44, maybe: true },
    };
    const unseen = { devices: [{ id: 'device:e', name: 'edge-r1' }], maybe: false };
    const html = renderToStaticMarkup(createElement(PlanClashes, { controller: { ...h.controller, clashes: [away], unseen, mineFree: null } }));
    expect(html).toContain('W-44');
    expect(html).toContain('in London');
    expect(html).toContain('may overlap: another time zone');
    expect(html).not.toContain('Let them know');
    expect(html).toContain("Other work you can&#x27;t open is on edge-r1 then.");
    expect(clashNote([away], unseen)).toContain('in London on the same port core-sw1 Gi1/0/48; other work you can');
  });

  it('Move mine takes the time the engine gives now, in one undo step', async () => {
    const { doc, ports } = lab();
    const a = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const asked: string[] = [];
    const workClashes = (id: string) => (asked.push(id), { mineFree: FREE, clashes: [theirs('x')] });
    const h = harness(a.doc, { open: a.id, mirror: { checkCable: () => [], checkFieldEdit: () => [], planPreview: () => [], workClashes } });
    expect(await h.controller.moveMine()).toBe(true);
    expect(asked).toEqual([a.id]);
    expect(h.applied).toHaveLength(1);
    expect(h.applied[0].batches.length).toBe(a.doc.batches.length + 1);
    expect(readPlan(h.applied[0], a.id)).toMatchObject({ windowStart: FREE.start, windowEnd: FREE.end });
  });

  it('Move mine does nothing when the engine finds no free time', async () => {
    const { doc, ports } = lab();
    const a = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const workClashes = () => ({ mineFree: null, clashes: [] });
    const h = harness(a.doc, { open: a.id, mirror: { checkCable: () => [], checkFieldEdit: () => [], planPreview: () => [], workClashes } });
    expect(await h.controller.moveMine()).toBe(false);
    expect(h.applied).toEqual([]);
  });

  it('Let them know leaves a note on their plan offering a time, and changes nothing else of theirs', async () => {
    const { doc, ports } = lab();
    const a = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const b = planWith(a.doc, [{ t: 'cable', a: ports[0], b: ports[2] }]);
    const h = harness(b.doc, { open: a.id });
    const before = readPlan(b.doc, b.id);
    expect(await h.controller.offer(theirs(b.id))).toBe(true);
    const after = h.applied[0];
    expect(after.batches.length).toBe(b.doc.batches.length + 1);
    const notes = notesOf(after, b.id).map((n) => n.text);
    expect(notes).toHaveLength(1);
    expect(notes[0]).toContain('This plan could run after it, at Thu 5 Nov 02:00–04:00, if that suits.');
    expect(readPlan(after, b.id)).toMatchObject({ windowStart: before.windowStart, windowEnd: before.windowEnd, stage: before.stage });
  });

  it('Start anyway leaves the clash note in the same undo step; Start alone adds none', async () => {
    const { doc, ports } = lab();
    const a = planWith(doc, [{ t: 'cable', a: ports[0], b: ports[1] }]);
    const h = harness(a.doc, { open: a.id });
    const note = clashNote([theirs('x')]);
    expect(await h.controller.start(note)).toBe(true);
    const after = h.applied[0];
    expect(after.batches.length).toBe(a.doc.batches.length + 1);
    expect(readPlan(after, a.id).stage).toBe('doing');
    expect(notesOf(after, a.id).map((n) => n.text)).toEqual([note]);
    const plain = harness(a.doc, { open: a.id });
    expect(plain.controller.clashes).toEqual([]);
    expect(renderToStaticMarkup(createElement(PlanClashes, { controller: plain.controller }))).toBe('');
    expect(await plain.controller.start()).toBe(true);
    expect(notesOf(plain.applied[0], a.id)).toEqual([]);
  });
});
