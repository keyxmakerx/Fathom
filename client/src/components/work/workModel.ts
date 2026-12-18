// The Work tab's sorting and words (sign-off r74), pure so they can be tested without a browser.

import type { Present, WorkAnswer, WorkRow, WorkRowKind } from '../../api/work';
import { numberWord } from '../../document/work';
import { browserZone, freezeWords, windowInFreeze } from '../../api/planStops';

export type KindFilter = 'all' | WorkRowKind;

export const KIND_FILTERS: ReadonlyArray<[KindFilter, string]> = [
  ['all', 'All'],
  ['plan', 'Maintenance'],
  ['issue', 'Troubleshooting'],
  ['spare', 'Orders'],
];

/** What Work says when no site has any work at all: what gathers here, and how the first piece starts. */
export const WORK_EMPTY =
  "Planned changes, things that are down and orders from every site gather here. To start one, open a design, select a device and choose Plan a change or It's down from Doing.";

/** The same, inside a design whose own list is empty: "Every site" shows the rest. */
export const WORK_EMPTY_HERE =
  "Planned changes, things that are down and orders in this design gather here. To start one, select a device and choose Plan a change or It's down from Doing. Every site, in the menu above, lists the work everywhere else.";

export const KIND_WORD: Record<WorkRowKind, string> = { plan: 'Maintenance', issue: 'Troubleshooting', spare: 'Order' };

export interface Filters {
  kind: KindFilter;
  mine: boolean;
  /** Only work that clashes with other work, or whose person is on two things then (sign-off r105). */
  clashes: boolean;
  /** A design id, or '' for every site. */
  design: string;
}

export const NO_FILTERS: Filters = { kind: 'all', mine: false, clashes: false, design: '' };

/** UI review r1 (ui-r1-work): inside a design, Work keeps its own filters for that design, so Home's list and
 * each design's list are each left as they were. */
const filtersKey = (organisationId: string, designId?: string | null): string =>
  designId ? `fathom.work.filters.${organisationId}.design.${designId}` : `fathom.work.filters.${organisationId}`;

/** What the list starts on: every site on Home, the open design inside one. */
export function startFilters(designId?: string | null): Filters {
  return designId ? { ...NO_FILTERS, design: designId } : NO_FILTERS;
}

/**
 * The filters the Work tab was left on, for this browser tab's session: leaving Work for a design and
 * coming back finds the same list (owner, 2026-11-02). Anything unreadable is the plain list.
 */
export function loadFilters(storage: Pick<Storage, 'getItem'> | undefined, organisationId: string, designId?: string | null): Filters {
  try {
    const raw: unknown = JSON.parse(storage?.getItem(filtersKey(organisationId, designId)) ?? 'null');
    if (raw == null || typeof raw !== 'object') return startFilters(designId);
    const r = raw as Record<string, unknown>;
    const kind = KIND_FILTERS.find(([k]) => k === r.kind)?.[0] ?? 'all';
    return { kind, mine: r.mine === true, clashes: r.clashes === true, design: typeof r.design === 'string' ? r.design : '' };
  } catch {
    return startFilters(designId);
  }
}

export function saveFilters(storage: Pick<Storage, 'setItem'> | undefined, organisationId: string, filters: Filters, designId?: string | null): void {
  try {
    storage?.setItem(filtersKey(organisationId, designId), JSON.stringify(filters));
  } catch {
    // Storage full or blocked: the filters simply are not remembered.
  }
}

export interface Sections {
  /** Doing now: a plan under way, an open issue. */
  now: WorkRow[];
  /** Planned plans and spares on order, away or lent. */
  coming: WorkRow[];
  /** How many rows each kind filter would show, with Mine and the site applied. */
  counts: Record<KindFilter, number>;
  /** How many of those clash: what the Clashes chip would show. */
  clashing: number;
}

/** Whether a row meets other work, or its person is on another plan then. */
export function clashes(r: WorkRow): boolean {
  return r.clashes.length > 0 || r.unseen != null || r.busy.length > 0 || frozenWords(r) !== '';
}

/** "In a change freeze: Holiday freeze, …" when a planned window falls in one, read on its site's
 * clock (this browser's when the site names none); "" otherwise. */
export function frozenWords(r: WorkRow): string {
  const c = r.freezeCheck;
  if (c == null) return '';
  const f = windowInFreeze(c.start, c.end, c.zone || browserZone(), c.freezes);
  return f ? `In a change freeze: ${freezeWords(f)}` : '';
}

const numbered = (c: { number: number | null; title: string }): string => (c.number != null ? numberWord(c.number) : c.title);

/** "Clashes with W-41, W-38": other work on the same devices then, by number. "May clash" when only the time zones
 * say so. */
export function clashWords(r: WorkRow): string {
  const sure = r.clashes.filter((c) => !c.maybe).map(numbered);
  const maybe = r.clashes.filter((c) => c.maybe).map(numbered);
  const parts: string[] = [];
  if (sure.length > 0) parts.push(`Clashes with ${sure.join(', ')}`);
  if (maybe.length > 0) parts.push(`May clash with ${maybe.join(', ')} (another time zone)`);
  return parts.join(' · ');
}

/** "Sam is on W-40 then": the person's other plans at the same time. */
export function busyWords(r: WorkRow, people: Record<string, string>): string {
  if (r.busy.length === 0) return '';
  const who = people[r.assigned] ?? 'The same person';
  const sure = r.busy.filter((b) => !b.maybe).map(numbered);
  const maybe = r.busy.filter((b) => b.maybe).map(numbered);
  const parts: string[] = [];
  if (sure.length > 0) parts.push(`${who} is on ${sure.join(', ')} then`);
  if (maybe.length > 0) parts.push(`${who} may be on ${maybe.join(', ')} then (another time zone)`);
  return parts.join(' · ');
}

function isNow(r: WorkRow): boolean {
  return (r.kind === 'plan' && r.state === 'doing') || (r.kind === 'issue' && r.isOpen);
}

/** Soonest first; nothing given goes last; then the newest number. */
function byWhen(a: WorkRow, b: WorkRow): number {
  if (a.when !== b.when) {
    if (a.when === '') return 1;
    if (b.when === '') return -1;
    return a.when < b.when ? -1 : 1;
  }
  return (b.number ?? 0) - (a.number ?? 0);
}

export function sections(rows: readonly WorkRow[], filters: Filters, you: string): Sections {
  const scoped = rows.filter((r) => (!filters.mine || (you !== '' && r.assigned === you)) && (filters.design === '' || r.design === filters.design));
  const counts: Record<KindFilter, number> = { all: scoped.length, plan: 0, issue: 0, spare: 0 };
  for (const r of scoped) counts[r.kind] += 1;
  const kinded = scoped.filter((r) => filters.kind === 'all' || r.kind === filters.kind);
  const shown = filters.clashes ? kinded.filter(clashes) : kinded;
  return { now: shown.filter(isNow).sort(byWhen), coming: shown.filter((r) => !isNow(r)).sort(byWhen), counts, clashing: kinded.filter(clashes).length };
}

/** The designs the rows come from, by name, for the site menu. `here`, the open design, is always one of them,
 * so the menu can name it before it has any work. */
export function sitesOf(rows: readonly WorkRow[], here?: { id: string; name: string } | null): Array<{ id: string; name: string }> {
  const seen = new Map<string, string>();
  if (here) seen.set(here.id, here.name || 'Unnamed design');
  for (const r of rows) if (!seen.has(r.design)) seen.set(r.design, r.designName ?? 'Unnamed design');
  return [...seen].map(([id, name]) => ({ id, name })).sort((a, b) => a.name.localeCompare(b.name));
}

const STATE_WORD: Record<string, string> = {
  planned: 'Planned',
  doing: 'Doing',
  recorded: 'Recorded',
  called_off: 'Called off',
  open: 'Open',
  closed: 'Closed',
  on_order: 'On order',
  in_transit: 'In transit',
  in_repair: 'Away for repair',
  lent: 'Lent',
};

/** A piece of work's state in words ("Planned", "Called off"); the state as stored when it has none. */
export function stateWord(state: string): string {
  return STATE_WORD[state] ?? state;
}

/** "Tue 11 Nov 22:00" for a date and time, "Fri 7 Nov" for a date; as typed when it is neither. */
export function whenWord(when: string): string {
  const t = when.trim();
  if (t === '') return '';
  const dateOnly = /^\d{4}-\d{2}-\d{2}$/.test(t);
  const d = new Date(dateOnly ? `${t}T00:00:00` : t);
  if (Number.isNaN(d.getTime())) return t;
  const day = d.toLocaleDateString('en-GB', { weekday: 'short', day: 'numeric', month: 'short' });
  if (dateOnly) return day;
  const time = d.toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' });
  return `${day} ${time}`;
}

/** The row's status in the kind's own words: "Doing · step 4 of 6", "On order · due Fri 7 Nov". */
export function stateLine(r: WorkRow): string {
  const word = stateWord(r.state);
  const when = whenWord(r.when);
  if (r.kind === 'plan') {
    if (r.state === 'doing' && r.steps > 0) {
      const at = Math.min(r.stepsDone + 1, r.steps);
      const off = r.stepsDifferently > 0 ? ` · ${r.stepsDifferently} went differently` : '';
      return `${word} · step ${at} of ${r.steps}${off}`;
    }
    return when && r.state === 'planned' ? `${word} · ${when}` : word;
  }
  return when && r.isOpen ? `${word} · due ${when}` : word;
}

/** Past its date and still open. A plan's window is "late" only once it is past and not begun. */
export function isLate(r: WorkRow, today: string): boolean {
  if (!r.isOpen || r.when === '') return false;
  const day = r.when.slice(0, 10);
  if (!/^\d{4}-\d{2}-\d{2}$/.test(day)) return false;
  if (r.kind === 'plan' && r.state !== 'planned') return false;
  return day < today;
}

/** "Key Maker" is KM, "jd" is JD: the server's own rule (`live::initials_of`). */
export function initialsOfName(name: string): string {
  const words = name.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  if (words.length === 0) return '-';
  const letters = words.length === 1 ? [...words[0]].slice(0, 2).join('') : [...words[0]][0] + [...words[1]][0];
  return letters.toUpperCase();
}

export interface Who {
  /** The person it is assigned to, or null. */
  assigned: { name: string; initials: string } | null;
  /** Assigned to someone who is no longer in the organisation. */
  gone: boolean;
  /** People in the design right now, the assignee first. */
  inIt: Present[];
}

export function whoOf(r: WorkRow, answer: Pick<WorkAnswer, 'people' | 'here'>): Who {
  const name = r.assigned ? answer.people[r.assigned] : undefined;
  const inIt = [...(answer.here[r.design] ?? [])].sort((a, b) => (a.account === r.assigned ? -1 : b.account === r.assigned ? 1 : 0));
  return {
    assigned: name != null ? { name, initials: initialsOfName(name) } : null,
    gone: r.assigned !== '' && name == null,
    inIt,
  };
}

export function numberOf(r: WorkRow): string {
  return r.number != null ? numberWord(r.number) : '…';
}

/** Where it is: the design, then the device's rack or the spare's store. */
export function whereOf(r: WorkRow, currentDesign: string | null = null): string {
  const design = r.design === currentDesign ? 'This design' : (r.designName ?? 'Unnamed design');
  const more = [r.device, r.place].filter(Boolean).join(' · ');
  return more ? `${design} › ${more}` : design;
}

/** Today as an ISO date in this browser's own time. */
export function todayIso(now: Date = new Date()): string {
  const p = (n: number) => String(n).padStart(2, '0');
  return `${now.getFullYear()}-${p(now.getMonth() + 1)}-${p(now.getDate())}`;
}
