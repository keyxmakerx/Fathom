// Runs the maintenance plan surface for one open design (ADR-0061 round 7): which plan is open, the engine's
// preview of it, and every command a person gives it. The engine and mirror are the ones the page already
// holds (RacksPlace); this boots nothing itself. Pasted text goes through the gate before it is stored; typed text is
// stored as typed (ADR-0053 section 6), and the form says so.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { FIELD_KEYS } from '../../../../schema/generated/ir_types';
import { IncompatibleConnectorError, PortAlreadyTerminatedError } from '../../document/cables';
import { parseNodeId, type Document } from '../../document/model';
import { foldFrom } from '../../document/freeform';
import type { FirmwareWindowCalls } from './usePlanLoaders';
import { addNote } from '../../document/notes';
import { reserve } from '../../document/stock';
import {
  PlanRefusal,
  addCheck,
  addChecks,
  addStep,
  answerCheck,
  couldTouch,
  removeCheck,
  setIfWhen,
  setReleaseNotes,
  takeIfPath,
  type CheckAnswer,
  createPlan,
  currentStep,
  listPlans,
  markDone,
  type MarkDoneOptions,
  markWentDifferently,
  setSeen,
  moveStep,
  planFromIdea,
  readPlan,
  recordPlan,
  backOut,
  callOff,
  planAgain,
  type CallOffReason,
  removeStep,
  setPlanHead,
  startPlan,
  type IdeaForPlan,
  type Plan,
  type PlanOutcome,
  TYPED_AS_WRITTEN,
  type TextGate,
} from '../../document/plans';
import type { CheckFinding, PlanStepPreview } from '../../engine/engine';
import type { Comparison } from './checkSeen';
import type { Mirror } from '../../engine/mirror';
import type { UpgradeTemplate } from '../firmware/upgradePlan';
import { buildCanon, CHECKS_DEBOUNCE_MS, isTypingTarget, standingDelay, type Canon } from '../checks/checksModel';
import { fromElsewhere, heldOn, NO_CLASHES, offerNote, withOrders, type PlanClashes, type WindowText, type WorkClash } from './clashes';
import type { OrderHold } from '../../api/orders';
import type { ClashesAnswer, Unseen } from '../../api/workClashes';
import { useElsewhereClashes } from './useElsewhereClashes';
import { buildMarks, buildStep, changedMarks, EMPTY_FORM, focusKeys, planEscTarget, prefillFor, asksKind, stepCheck, titleFor, type StepForm } from './plansModel';
import type { TrailShow } from '../racks/trailFilter';
import { createPlansStore, type PlanMark, type PlansStore } from './plansStore';

const STORAGE_KEY = 'fathom.plans.panel';

export interface PlanPanelPrefs {
  x: number;
  y: number;
  /** null = not chosen: open whenever a plan is. */
  open: boolean | null;
}

export function loadPanelPrefs(storage: Pick<Storage, 'getItem'> | undefined = globalThis.localStorage): PlanPanelPrefs {
  try {
    const raw = storage?.getItem(STORAGE_KEY);
    if (!raw) return { x: 0, y: 0, open: null };
    const v = JSON.parse(raw) as Partial<PlanPanelPrefs>;
    return {
      x: typeof v.x === 'number' && Number.isFinite(v.x) ? v.x : 0,
      y: typeof v.y === 'number' && Number.isFinite(v.y) ? v.y : 0,
      open: typeof v.open === 'boolean' ? v.open : null,
    };
  } catch {
    return { x: 0, y: 0, open: null };
  }
}

function savePanelPrefs(p: PlanPanelPrefs, storage: Pick<Storage, 'setItem'> | undefined = globalThis.localStorage): void {
  try {
    storage?.setItem(STORAGE_KEY, JSON.stringify(p));
  } catch {
    // Private mode or a full disk: the panel just forgets where it was.
  }
}

/** A sentence for a refused command: the plan's own words, never a code, an id or the engine's text. */
export function refusalText(e: unknown): string {
  if (e instanceof PlanRefusal) return e.message.charAt(0).toUpperCase() + e.message.slice(1) + (/[.!?]$/.test(e.message) ? '' : '.');
  if (e instanceof IncompatibleConnectorError) return 'That cable cannot be made: the port connectors do not pair.';
  if (e instanceof PortAlreadyTerminatedError) return 'That cable cannot be made: one of its ports already has a cable.';
  return 'That did not go through.';
}

/** What a step's edit failing says on the day, with the way out in words. */
export function editFailureText(e: unknown): string {
  const said = e instanceof PlanRefusal || e instanceof IncompatibleConnectorError || e instanceof PortAlreadyTerminatedError ? refusalText(e) : 'That change cannot be made to the design as it stands.';
  return `${said} If it went another way on the day, mark it Went differently.`;
}

export const ENGINE_DOWN = "Fathom's engine did not start, so nothing was changed. Try again.";

/** A design id that names a device (what It's down asks about). */
const isDevice = (id: string): boolean => {
  try {
    return parseNodeId(id).kind === 'Device';
  } catch {
    return false;
  }
};

const howOf = (pasted: boolean): 'typed' | 'pasted' => (pasted ? 'pasted' : 'typed');

const fieldKey = (name: string): number | undefined => (FIELD_KEYS as Readonly<Record<string, number>>)[name];

export interface PlansController {
  store: PlansStore;
  doc: Document | null;
  canon: Canon;
  plans: Plan[];
  plan: Plan | null;
  canEdit: boolean;
  /** The band shows: a plan is open, or the picker was asked for. */
  bandOpen: boolean;
  setBandOpen(open: boolean): void;
  openPlan(id: string | null): void;
  panelOpen: boolean;
  setPanelOpen(open: boolean): void;
  prefs: PlanPanelPrefs;
  setOffset(x: number, y: number): void;
  listMode: boolean;
  setListMode(on: boolean): void;
  /** Per step, as the engine reads the plan; null before it has answered. */
  preview: PlanStepPreview[] | null;
  unavailable: boolean;
  notice: string | null;
  clearNotice(): void;
  /** The Done a check refused: the step and the finding behind it. */
  refused: { stepId: string; finding: CheckFinding } | null;
  why: CheckFinding | null;
  whyToken: number;
  openWhy(f: CheckFinding, trigger?: HTMLElement | null): void;
  closeWhy(): void;
  showChanges: boolean;
  toggleShowChanges(): void;
  /** Form values the right-click set; the add-step form starts from them. */
  /** `ask`: open the form on "What kind of change?" with the thing filled in (a device, sign-off r120). */
  prefill: { token: number; form: StepForm; ask: boolean } | null;
  planChange(elementId: string): void;
  /** One plan for the devices of a firmware upgrade (firmware): its steps are Fathom's own words, stored as given. */
  /** A firmware upgrade as a new plan, or added to `template.intoPlan`. */
  planFirmware(template: UpgradeTemplate): Promise<boolean>;
  /** A draft plan from an AI idea, opened for planning. The AI's words go through the redaction gate. */
  planIdea(idea: IdeaForPlan): Promise<boolean>;
  // `pasted`: a real paste reached that form (see `PasteMark`); its text goes through the redaction gate.
  create(input: { title: string; windowStart?: string; windowEnd?: string }, pasted?: boolean): Promise<boolean>;
  /** The open plan's title and window, while it is still being planned. */
  editHead(patch: { title?: string; windowStart?: string; windowEnd?: string }, pasted?: boolean): Promise<boolean>;
  addStep(form: StepForm, pasted?: boolean): Promise<boolean>;
  removeStep(stepId: string): Promise<boolean>;
  moveStep(stepId: string, index: number): Promise<boolean>;
  /** Planning to doing. With `note`, the note goes on the plan in the same undo step (r105: Start anyway). */
  start(note?: string): Promise<boolean>;
  /** This plan's firmware window, when the server keeps them; null when it does not. */
  firmwareWindow: FirmwareWindowCalls | null;
  /** Counts every time Start, Done or call-off changed the window, so a line showing it asks again. */
  firmwareWindowTick: number;
  /** Why Start, Done or call-off could not open or close the window, said in words; null when nothing is refused. */
  firmwareWindowNote: string | null;
  /** Sets that note for a plan (the window line's own buttons use it); dropped if that plan is no longer the one shown. */
  setFirmwareWindowNote(planId: string, note: string | null): void;
  /** Other open work on the devices this plan could touch, at an overlapping time (sign-off r105); [] when over.
   * The engine decides it (`OP_WORK_CLASHES`), over the design as it is now. */
  clashes: WorkClash[];
  /** The first time from this plan's window, the same length, that no other open plan here takes; null when none clashes. */
  /** Other work in designs this person can't open, on these devices then (r105 part 2); null when none. */
  unseen: Unseen | null;
  mineFree: WindowText | null;
  /** Moves this plan's window to `mineFree` (r105: manage your own part). One undo step. */
  moveMine(): Promise<boolean>;
  /** Leaves a note on the other plan or issue naming the clash and, for a plan, a time after this one (r105: offer
   * a solution). It changes nothing of theirs. One undo step. */
  offer(clash: WorkClash): Promise<boolean>;
  /** `old`: where the part that comes out of a swap goes, as the person answered (ADR-0110). */
  done(stepId: string, old?: Pick<MarkDoneOptions, 'oldPartTo' | 'reason' | 'wiped'>): Promise<boolean>;
  wentDifferently(stepId: string, note: string, pasted?: boolean): Promise<boolean>;
  /** What the device answered for a check step (ADR-0080 decision 5). Always gated: it is device output, never typed prose. */
  saveSeen(stepId: string, seen: string, compare: (raw: string) => Comparison): Promise<boolean>;
  record(outcome: PlanOutcome, text: string, pasted?: boolean): Promise<boolean>;
  /** A new plan back to where this one started, opened for planning (sign-off r16-backout). */
  backOut(): Promise<boolean>;
  /**
   * Stops the plan before any work (schema 0.37, sign-off r94-plan-next). With `troubleshoot` and It's down to hand,
   * It's down opens on the plan's first device afterwards, carrying the plan and the note.
   */
  callOff(reason: CallOffReason, note: string, pasted?: boolean): Promise<boolean>;
  /** A called-off plan back to planning. */
  planAgain(): Promise<boolean>;
  /** The device It's down would open on for the open plan: the first device it could touch, or null. */
  troubleshootDevice: string | null;
  // Sign-off r73-plan-flow (schema 0.33): checks after the work, release notes, If paths, Troubleshoot.
  /** Fathom's own Checks on what the open plan touches (or could, while planning); null before they have run. */
  touchedFindings: CheckFinding[] | null;
  addCheck(check: string, pasted?: boolean): Promise<boolean>;
  removeCheck(index: number): Promise<boolean>;
  answerCheck(index: number, answer: CheckAnswer, seen: string, pasted?: boolean): Promise<boolean>;
  setReleaseNotes(notes: string, pasted?: boolean): Promise<boolean>;
  setIfWhen(stepId: string, when: string, pasted?: boolean): Promise<boolean>;
  /** A step on `branchOf`'s If path, from the same form as any step. */
  addIfStep(branchOf: string, form: StepForm, pasted?: boolean): Promise<boolean>;
  takeIfPath(stepId: string): Promise<boolean>;
  /** Whether It's down can be opened from here (the page runs it). */
  canTroubleshoot: boolean;
  /** Opens It's down on the step's device, carrying what was written; the issue saved is tied to the step. */
  troubleshoot(stepId: string): void;
  /** A check answered Not OK: It's down on the first device the plan touched, carrying the check. */
  troubleshootCheck(index: number): void;
  /** Opens a saved issue (one tied to a step). */
  openIssue: ((issueId: string) => void) | null;
}

/** What It's down is opened with from a plan: the device, and the words that sent it there. */
export interface TroubleFrom {
  deviceId: string;
  /** The step it came from; null for a check after the work. */
  stepId: string | null;
  /** "Step 4 of Junos upgrade: ae0 drops every few minutes" */
  said: string;
}

interface Inputs {
  doc: Document | null;
  boot: () => Promise<Mirror>;
  mirrorNow: (load?: boolean) => Mirror | null;
  loadCostMs: () => number | null;
  /** The redaction gate, once the engine is up (`Engine.redactText`); null before. */
  redact: () => TextGate | null;
  applyDocChange: (doc: Document) => void;
  /** `actorOpts(accountId)`. */
  actor: { actor: string } | undefined;
  authorName?: string;
  canEdit: boolean;
  /** A plan to start with open (a link, or a test). */
  initialOpen?: string | null;
  /** Fathom's Checks as they stand (the Checks controller's result); the panel narrows them to the plan. */
  findings?: readonly CheckFinding[] | null;
  /** Opens It's down (the page's troubleshoot controller). Left out, Troubleshoot is not offered. */
  onTroubleshoot?: (from: TroubleFrom) => void;
  onOpenIssue?: (issueId: string) => void;
  /** What open orders hold (ADR-0084 decision 18), asked each time a plan opens; left out, orders are not shown. */
  loadHolds?: () => Promise<readonly OrderHold[]>;
  /** Start opens the plan's firmware window and Done closes it (best effort; see `usePlanLoaders`). */
  firmwareWindow?: FirmwareWindowCalls;
  /** The design this page shows: a hold on another design is not this plan's. */
  designId?: string;
  /** Open work in other designs on the plan's devices (sign-off r105 part 2); left out, only this design is checked. */
  loadElsewhere?: (planId: string) => Promise<ClashesAnswer>;
  /** Sign-off d49: the Trail's filtered changes, drawn as tracked changes while no plan is open. */
  trailShow?: TrailShow | null;
}

export function usePlansController({
  doc,
  boot,
  mirrorNow,
  loadCostMs,
  redact,
  applyDocChange,
  actor,
  authorName,
  canEdit,
  initialOpen = null,
  findings = null,
  onTroubleshoot,
  onOpenIssue,
  loadHolds,
  designId = '',
  loadElsewhere,
  firmwareWindow,
  trailShow = null,
}: Inputs): PlansController {
  const [store] = useState(createPlansStore);
  const [openId, setOpenId] = useState<string | null>(initialOpen);
  const [bandShown, setBandShown] = useState(false);
  const [listMode, setListMode] = useState(false);
  const [prefs, setPrefs] = useState<PlanPanelPrefs>(() => loadPanelPrefs());
  const [preview, setPreview] = useState<PlanStepPreview[] | null>(null);
  const [work, setWork] = useState<PlanClashes>(NO_CLASHES);
  const [holds, setHolds] = useState<readonly OrderHold[]>([]);
  const [unavailable, setUnavailable] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [refused, setRefused] = useState<{ stepId: string; finding: CheckFinding } | null>(null);
  const [why, setWhy] = useState<CheckFinding | null>(null);
  const [whyToken, setWhyToken] = useState(0);
  const [showChanges, setShowChanges] = useState(false);
  const [prefill, setPrefill] = useState<{ token: number; form: StepForm; ask: boolean } | null>(null);
  const whyTrigger = useRef<HTMLElement | null>(null);
  const tokenRef = useRef(0);
  const latest = useRef({ doc, boot, mirrorNow, loadCostMs, redact, applyDocChange, actor, authorName, canEdit });
  latest.current = { doc, boot, mirrorNow, loadCostMs, redact, applyDocChange, actor, authorName, canEdit };

  const canon = useMemo<Canon>(() => (doc ? buildCanon(doc) : (id) => id), [doc]);
  const plans = useMemo(() => (doc ? listPlans(doc) : []), [doc]);
  const plan = useMemo(() => {
    if (doc == null || openId == null) return null;
    try {
      return readPlan(doc, openId);
    } catch {
      return null;
    }
  }, [doc, openId]);
  const stage = plan?.stage ?? null;
  const planId = plan?.id ?? null;
  const [windowTick, setWindowTick] = useState(0);
  const [windowNote, setWindowNote] = useState<string | null>(null);
  // A refusal belongs to the plan it happened on.
  const windowPlanId = plan?.id ?? null;
  const windowPlanRef = useRef(windowPlanId);
  windowPlanRef.current = windowPlanId;
  useEffect(() => setWindowNote(null), [windowPlanId]);
  // A late answer for a plan that is no longer the one shown is dropped, not put on the new plan.
  const noteFor = (planId: string, note: string | null) => {
    if (windowPlanRef.current === planId) setWindowNote(note);
  };
  const elsewhere = useElsewhereClashes(loadElsewhere, planId, stage, doc);
  const clashes = useMemo(() => [...work.clashes, ...elsewhere.clashes.map(fromElsewhere)], [work.clashes, elsewhere.clashes]);
  const touchedFindings = useMemo(() => {
    if (plan == null || findings == null) return null;
    const touched = new Set(couldTouch(plan).map(canon));
    return findings.filter((f) => f.elements.some((e) => touched.has(canon(e.id))));
  }, [plan, findings, canon]);

  // A plan that is gone (undone, or another editor's) closes itself.
  useEffect(() => {
    if (openId != null && doc != null && plan == null) {
      setOpenId(null);
      setListMode(false);
    }
  }, [openId, doc, plan]);

  // What the canvas reads: the stage's colour, the marks, what stays lit. One write per change of the plan.
  const current = plan ? currentStep(plan) : null;
  const focusToken = `${planId ?? ''}|${stage ?? ''}|${current?.id ?? ''}|${showChanges}`;
  const lastFocusToken = useRef('');
  useEffect(() => {
    if (trailShow != null && trailShow.items.length > 0) {
      // The Trail's Show on canvas, pressed: it wins over an open plan's marks until it is let go. Each change a mark,
      // the things they touched lit, the rest faded.
      const marks: PlanMark[] = trailShow.items.flatMap((item, i) => {
        const keys = [...new Set(item.elements.map(canon))];
        return keys.length === 0 ? [] : [{ stepId: item.batchId, ordinal: i + 1, kind: 'touch' as const, keys, word: item.word }];
      });
      const focus = new Set(marks.flatMap((m) => m.keys));
      tokenRef.current += 1;
      store.set({ stage: 'recorded', marks, focus: focus.size === 0 ? null : focus, token: tokenRef.current });
      lastFocusToken.current = '';
      return;
    }
    if (plan == null) {
      if (store.get().stage != null) store.set({ stage: null, marks: [], focus: null });
      lastFocusToken.current = '';
      return;
    }
    const focus = focusKeys(plan, canon, showChanges, doc);
    const marks = plan.stage === 'recorded' && showChanges ? changedMarks(plan, canon, doc) : buildMarks(plan, canon, doc);
    const moved = focus != null && focusToken !== lastFocusToken.current;
    lastFocusToken.current = focusToken;
    if (moved) tokenRef.current += 1;
    store.set({ stage: plan.stage, marks, focus, ...(moved ? { token: tokenRef.current } : {}) });
  }, [plan, canon, doc, showChanges, store, focusToken, trailShow]);
  useEffect(() => () => store.set({ stage: null, marks: [], focus: null }), [store]);

  // Show these changes belongs to the plan it was asked of.
  useEffect(() => {
    setShowChanges(false);
    setRefused(null);
    setWhy(null);
    setNotice(null);
  }, [planId]);
  useEffect(() => {
    if (stage !== 'recorded') setShowChanges(false);
  }, [stage]);

  // The preview: after the document has been quiet, and never while a pointer is down (a drag is on).
  const pressed = useRef(false);
  useEffect(() => {
    const press = () => {
      pressed.current = true;
    };
    const lift = () => {
      pressed.current = false;
    };
    window.addEventListener('pointerdown', press, true);
    window.addEventListener('pointerup', lift, true);
    window.addEventListener('pointercancel', lift, true);
    window.addEventListener('blur', lift);
    return () => {
      window.removeEventListener('pointerdown', press, true);
      window.removeEventListener('pointerup', lift, true);
      window.removeEventListener('pointercancel', lift, true);
      window.removeEventListener('blur', lift);
    };
  }, []);
  useEffect(() => {
    if (doc == null || planId == null || stage === 'recorded' || stage === 'called_off') {
      setPreview(null);
      setWork(NO_CLASHES);
      return undefined;
    }
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const run = () => {
      if (pressed.current) {
        timer = setTimeout(run, CHECKS_DEBOUNCE_MS);
        return;
      }
      latest.current
        .boot()
        .then(() => {
          if (cancelled) return;
          const mirror = latest.current.mirrorNow();
          if (mirror == null) return;
          setPreview(mirror.planPreview(planId));
          const held = heldOn(holds, designId);
          setWork(stage === 'planned' || stage === 'doing' ? withOrders(mirror.workClashes(planId, held.things), held.holds) : NO_CLASHES);
          setUnavailable(false);
        })
        .catch(() => {
          if (!cancelled) setUnavailable(true);
        });
    };
    timer = setTimeout(run, standingDelay(latest.current.loadCostMs()));
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [doc, planId, stage, holds, designId]);

  // What open orders hold, asked again each time a plan opens or changes stage: an order is not in the document.
  const holdsLoader = useRef(loadHolds);
  holdsLoader.current = loadHolds;
  useEffect(() => {
    const load = holdsLoader.current;
    if (load == null || planId == null || !(stage === 'planned' || stage === 'doing')) return undefined;
    let live = true;
    load().then(
      (h) => live && setHolds(h),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [planId, stage]);

  const update = useCallback((patch: Partial<PlanPanelPrefs>) => {
    setPrefs((p) => {
      const next = { ...p, ...patch };
      savePanelPrefs(next);
      return next;
    });
  }, []);

  const closeWhy = useCallback(() => {
    setWhy(null);
    const back = whyTrigger.current;
    whyTrigger.current = null;
    if (back?.isConnected) back.focus();
  }, []);

  // Esc closes the topmost of: the Why card, a notice, the changes shown. Not while typing or in a dialog.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented) return;
      if (isTypingTarget(e.target as HTMLElement | null) || isTypingTarget(document.activeElement)) return;
      if (document.querySelector('[role="dialog"], [role="menu"], [aria-modal="true"]') != null) return;
      const which = planEscTarget({ why: why != null, changes: showChanges, notice: notice != null });
      if (which == null) return;
      e.preventDefault();
      if (which === 'why') closeWhy();
      else if (which === 'notice') setNotice(null);
      else setShowChanges(false);
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [why, showChanges, notice, closeWhy]);

  // One door for every command. 'pasted' needs the engine's gate and refuses without it, changing nothing; 'typed'
  // stores the text as typed and needs no engine; 'engine' is Done, which reads the checks. A refusal is said in words.
  const run = useCallback(async (make: (doc: Document, gate: TextGate, mirror: Mirror | null) => Document | null, how: 'typed' | 'pasted' | 'engine' = 'typed'): Promise<boolean> => {
    const now = latest.current;
    if (!now.canEdit) {
      setNotice('You can look at this plan but not change it.');
      return false;
    }
    let mirror: Mirror | null = null;
    if (how !== 'typed') {
      try {
        mirror = await now.boot();
      } catch {
        setNotice(ENGINE_DOWN);
        return false;
      }
    }
    const redact = how === 'pasted' ? latest.current.redact() : null;
    const base = latest.current.doc;
    if (how === 'pasted' && redact == null) {
      setNotice(ENGINE_DOWN);
      return false;
    }
    if (base == null) return false;
    try {
      const gate: TextGate = redact == null ? TYPED_AS_WRITTEN : (t) => redact(t);
      const next = make(base, gate, mirror);
      if (next == null) return false;
      latest.current.applyDocChange(next);
      setNotice(null);
      return true;
    } catch (e) {
      setNotice(refusalText(e));
      return false;
    }
  }, []);

  const troubleDevice = useMemo(() => (plan == null ? null : (couldTouch(plan).map(canon).find(isDevice) ?? null)), [plan, canon]);
  const stamp = () => ({ ...(latest.current.actor ?? {}), now: Date.now() });

  const openPlan = useCallback((id: string | null) => {
    setOpenId(id);
    if (id != null) setBandShown(true);
    setPrefill(null);
    if (id == null) setListMode(false);
  }, []);

  const api: PlansController = {
    store,
    doc,
    canon,
    plans,
    plan,
    canEdit,
    bandOpen: bandShown || openId != null,
    setBandOpen: (o) => {
      setBandShown(o);
      if (!o) {
        setOpenId(null);
        setListMode(false);
      }
    },
    openPlan,
    panelOpen: prefs.open ?? true,
    setPanelOpen: (o) => update({ open: o }),
    prefs,
    setOffset: (x, y) => update({ x, y }),
    listMode,
    setListMode,
    preview,
    unavailable,
    notice,
    clearNotice: () => setNotice(null),
    refused,
    why,
    whyToken,
    openWhy: (f, trigger) => {
      whyTrigger.current = trigger ?? null;
      setWhy(f);
      setWhyToken((n) => n + 1);
    },
    closeWhy,
    showChanges,
    toggleShowChanges: () => setShowChanges((s) => !s),
    prefill,
    planChange: (elementId) => {
      const d = latest.current.doc;
      if (d == null || !latest.current.canEdit) return;
      const c = buildCanon(d);
      const form = { ...EMPTY_FORM, ...(prefillFor(d, c, elementId) ?? {}) };
      const ask = asksKind(elementId);
      tokenRef.current += 1;
      const at = tokenRef.current;
      // Add to the plan being written, if there is one; else start one named for the thing.
      if (plan != null && plan.stage === 'planned') {
        setPrefill({ token: at, form, ask });
        update({ open: true });
        setListMode(false);
        return;
      }
      void run((doc0, gate) => {
        const made = createPlan(doc0, { title: titleFor(doc0, c, elementId), author: latest.current.authorName, gate, ...stamp() });
        setOpenId(made.id);
        setBandShown(true);
        setListMode(false);
        setPrefill({ token: at, form, ask });
        update({ open: true });
        return made.doc;
      });
    },
    planFirmware: (t) =>
      run((doc0, gate) => {
        // Into a plan still being planned (addStep refuses any other), or a new one.
        const made = t.intoPlan ? { doc: doc0, id: t.intoPlan } : createPlan(doc0, { title: t.title, author: latest.current.authorName, gate, ...stamp() });
        let next = made.doc;
        for (const s of t.steps) {
          next = addStep(next, made.id, { kind: s.kind, change: s.change, ...(s.after !== undefined ? { after: s.after } : {}), targets: t.deviceIds, gate, ...stamp() }).doc;
        }
        // Its own checks after the work (sign-off r73), in the same undo step.
        if (t.checks && t.checks.length > 0) next = foldFrom(addChecks(next, made.id, t.checks, { gate, ...stamp() }), doc0.batches.length);
        setOpenId(made.id);
        setBandShown(true);
        setListMode(false);
        setPrefill(null);
        update({ open: true });
        return next;
      }),
    planIdea: (idea) =>
      run((doc0, gate) => {
        const made = planFromIdea(doc0, idea, { author: latest.current.authorName, gate, ...stamp() });
        setOpenId(made.id);
        setBandShown(true);
        setListMode(false);
        setPrefill(null);
        update({ open: true });
        return made.doc;
      }, 'pasted'),
    create: ({ title, windowStart, windowEnd }, pasted = false) =>
      run((doc0, gate) => {
        const made = createPlan(doc0, { title, windowStart, windowEnd, author: latest.current.authorName, gate, ...stamp() });
        setOpenId(made.id);
        setBandShown(true);
        setPrefill(null);
        update({ open: true });
        return made.doc;
      }, howOf(pasted)),
    editHead: (patch, pasted = false) => run((doc0, gate) => (plan ? setPlanHead(doc0, plan.id, patch, { gate, ...stamp() }) : null), howOf(pasted)),
    addStep: (form, pasted = false) =>
      run((doc0, gate) => {
        if (plan == null) return null;
        const built = buildStep(doc0, canon, form);
        if ('error' in built) throw new PlanRefusal('bad-edit', built.error);
        const out = addStep(doc0, plan.id, { ...built, gate, ...stamp() });
        setPrefill(null);
        // A spare picked from stock is kept for the step in the same undo step (ADR-0076).
        if (form.kind === 'swap' && form.spare !== '') return foldFrom(reserve(out.doc, form.spare, out.id, stamp()), doc0.batches.length);
        return out.doc;
      }, howOf(pasted)),
    removeStep: (stepId) => run((doc0) => removeStep(doc0, stepId, stamp())),
    moveStep: (stepId, index) => run((doc0) => moveStep(doc0, stepId, index, stamp())),
    start: async (note) => {
      const ok = await run((doc0) => {
        if (plan == null) return null;
        const started = startPlan(doc0, plan.id, stamp());
        return note ? foldFrom(addNote(started, plan.id, { text: note, how: 'typed', ...stamp() }), doc0.batches.length) : started;
      });
      // Start also opens the firmware window, so a link can be issued for this maintenance.
      if (ok && plan != null && firmwareWindow != null) {
        noteFor(plan.id, await firmwareWindow.open(plan.id));
        setWindowTick((n) => n + 1);
      }
      return ok;
    },
    firmwareWindow: firmwareWindow ?? null,
    firmwareWindowTick: windowTick,
    firmwareWindowNote: windowNote,
    setFirmwareWindowNote: noteFor,
    clashes,
    unseen: elsewhere.unseen,
    mineFree: work.mineFree,
    moveMine: () =>
      run((doc0, gate, mirror) => {
        if (plan == null || plan.stage !== 'planned') return null;
        // Asked again over the design as it is now, so a plan someone else just moved is counted.
        const free = (latest.current.mirrorNow() ?? mirror)?.workClashes(plan.id).mineFree ?? null;
        if (free == null) return null;
        return setPlanHead(doc0, plan.id, { windowStart: free.start, windowEnd: free.end }, { gate, ...stamp() });
      }, 'engine'),
    offer: (clash) =>
      run((doc0) => {
        if (plan == null) return null;
        const text = offerNote({ title: plan.title, window: { start: plan.windowStart, end: plan.windowEnd } }, clash);
        return addNote(doc0, clash.id, { text, how: 'typed', ...stamp() });
      }),
    done: (stepId, old) => {
      setRefused(null);
      return run((doc0, _gate, mirror) => {
        if (mirror == null) return null;
        const kept: { finding: CheckFinding | null } = { finding: null };
        // Bring the module up to this document: the check reads what the design is now.
        const m = latest.current.mirrorNow() ?? mirror;
        const check = stepCheck(
          m,
          fieldKey,
          (f) => {
            kept.finding = f;
          },
          doc0,
        );
        try {
          return markDone(doc0, stepId, { check, ...old, ...stamp() });
        } catch (e) {
          if (kept.finding != null) {
            setRefused({ stepId, finding: kept.finding });
            // The card under the step says it (and is the alert); a second notice would say it twice.
            setNotice(null);
            return null;
          }
          setNotice(editFailureText(e));
          return null;
        }
      }, 'engine');
    },
    wentDifferently: (stepId, note, pasted = false) => {
      setRefused(null);
      return run((doc0, gate) => markWentDifferently(doc0, stepId, { note, gate, ...stamp() }), howOf(pasted));
    },
    // The comparison reads the paste before the gate (a hash does not survive it); only gated text is kept.
    saveSeen: (stepId, seen, compare) => run((doc0, gate) => setSeen(doc0, stepId, { seen, compared: compare(seen), gate, ...stamp() }), 'pasted'),
    record: async (outcome, text, pasted = false) => {
      const ok = await run((doc0, gate) => (plan ? recordPlan(doc0, plan.id, { outcome, text, gate, ...stamp() }) : null), howOf(pasted));
      // Done: nothing more may be fetched for this maintenance.
      if (ok && plan != null && firmwareWindow != null) {
        noteFor(plan.id, await firmwareWindow.close(plan.id));
        setWindowTick((n) => n + 1);
      }
      return ok;
    },
    callOff: async (reason, note, pasted = false) => {
      const ok = await run((doc0, gate) => (plan ? callOff(doc0, plan.id, { reason, note, gate, ...stamp() }) : null), howOf(pasted));
      if (ok && plan != null && firmwareWindow != null) {
        noteFor(plan.id, await firmwareWindow.close(plan.id));
        setWindowTick((n) => n + 1);
      }
      if (ok && reason === 'troubleshoot' && plan != null && onTroubleshoot != null && troubleDevice != null) {
        // A pasted note reaches It's down only through the gate, as it reached the plan.
        const gate = pasted ? redact() : TYPED_AS_WRITTEN;
        const words = gate == null ? '' : gate(note).trim();
        onTroubleshoot({ deviceId: troubleDevice, stepId: null, said: `Instead of ${plan.title}${words !== '' ? `: ${words}` : ''}` });
      }
      return ok;
    },
    planAgain: () => run((doc0) => (plan ? planAgain(doc0, plan.id, stamp()) : null)),
    troubleshootDevice: troubleDevice,
    backOut: () =>
      run((doc0) => {
        if (plan == null) return null;
        const made = backOut(doc0, plan.id, { author: latest.current.authorName, ...stamp() });
        setOpenId(made.id);
        setPrefill(null);
        return made.doc;
      }),
    touchedFindings,
    addCheck: (check, pasted = false) => run((doc0, gate) => (plan ? addCheck(doc0, plan.id, check, { gate, ...stamp() }) : null), howOf(pasted)),
    removeCheck: (index) => run((doc0) => (plan ? removeCheck(doc0, plan.id, index, stamp()) : null)),
    answerCheck: (index, answer, seen, pasted = false) =>
      run((doc0, gate) => (plan ? answerCheck(doc0, plan.id, index, answer, { seen, gate, ...stamp() }) : null), howOf(pasted)),
    setReleaseNotes: (notes, pasted = false) => run((doc0, gate) => (plan ? setReleaseNotes(doc0, plan.id, notes, { gate, ...stamp() }) : null), howOf(pasted)),
    setIfWhen: (stepId, when, pasted = false) => run((doc0, gate) => setIfWhen(doc0, stepId, when, { gate, ...stamp() }), howOf(pasted)),
    addIfStep: (branchOf, form, pasted = false) =>
      run((doc0, gate) => {
        if (plan == null) return null;
        const built = buildStep(doc0, canon, form);
        if ('error' in built) throw new PlanRefusal('bad-edit', built.error);
        const out = addStep(doc0, plan.id, { ...built, branchOf, gate, ...stamp() });
        if (form.kind === 'swap' && form.spare !== '') return foldFrom(reserve(out.doc, form.spare, out.id, stamp()), doc0.batches.length);
        return out.doc;
      }, howOf(pasted)),
    takeIfPath: (stepId) => run((doc0) => takeIfPath(doc0, stepId, stamp())),
    canTroubleshoot: onTroubleshoot != null && canEdit,
    troubleshoot: (stepId) => {
      const step = plan?.steps.find((s) => s.id === stepId);
      const device = step && doc ? step.targets.map(canon).find(isDevice) : undefined;
      if (plan == null || step == null || onTroubleshoot == null) return;
      if (device === undefined) {
        setNotice('This step names no device, so It\'s down has nothing to ask about. Right-click the device and choose It\'s down.');
        return;
      }
      onTroubleshoot({ deviceId: device, stepId, said: `Step ${step.label} of ${plan.title}${step.note !== '' ? `: ${step.note}` : ''}` });
    },
    troubleshootCheck: (index) => {
      const check = plan?.checks[index];
      const device = plan ? couldTouch(plan).map(canon).find(isDevice) : undefined;
      if (plan == null || check == null || onTroubleshoot == null) return;
      if (device === undefined) {
        setNotice('This plan names no device, so It\'s down has nothing to ask about. Right-click the device and choose It\'s down.');
        return;
      }
      onTroubleshoot({ deviceId: device, stepId: null, said: `After ${plan.title}: ${check.text}${check.seen !== '' ? ` (${check.seen})` : ''}` });
    },
    openIssue: onOpenIssue ?? null,
  };
  return api;
}
