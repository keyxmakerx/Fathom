// Correcting what was on a slip (ADR-0111 decision 2.1), worked out without a browser: the
// receiving page's counts and serials, started from what the slip holds, and which unit ids stay.

import type { Backorder, ReceiverLine, SlipContents, SlipUnit } from '../../api/purchases';
import { boxes, MAX_SLIP_UNITS, newTally, serialsOf, type Tally } from './receiving';

export type Tallies = Record<string, Tally>;

/** What the slip holds, line by line. */
export function talliesOf({ units, backorders }: SlipContents): Tallies {
  const out: Tallies = {};
  const lines = new Set([...units.map((u) => u.line), ...backorders.map((b) => b.line)]);
  for (const line of lines) {
    const held = units.filter((u) => u.line === line);
    const serials = held.map((u) => u.serial).filter((s) => s !== '');
    const toCome = backorders.find((b) => b.line === line)?.count;
    out[line] = { ...newTally(), count: String(held.length), serials: serials.join('\n'), none: held.length - serials.length, toCome: toCome === undefined ? '' : String(toCome) };
  }
  return out;
}

const said = (t: Tally) => [boxes(t).count, serialsOf(t.serials).serials.join(' '), t.toCome.trim()].join('|');
const sameTally = (a: Tally, b: Tally) => said(a) === said(b);
const absent = (): Tally => ({ ...newTally(), count: '0' });

export interface Rebased {
  lines: Tallies;
  /** Lines changed both here and by someone else, where saving replaces theirs. */
  both: string[];
}

/** What is typed, moved onto what the slip holds now: an untouched line follows the slip. */
export function rebaseUnits(typed: Tallies, was: Tallies, now: Tallies): Rebased {
  const lines: Tallies = {};
  const both: string[] = [];
  for (const line of new Set([...Object.keys(typed), ...Object.keys(now)])) {
    const mine = typed[line];
    const before = was[line] ?? absent();
    const after = now[line] ?? absent();
    // A line that was not on the slip when this was opened, and is now.
    if (mine === undefined || sameTally(mine, before)) {
      if (now[line]) lines[line] = { ...now[line], open: mine?.open ?? null };
    } else {
      lines[line] = mine;
      if (!sameTally(after, before) && !sameTally(after, mine)) both.push(line);
    }
  }
  return { lines, both };
}

export interface Correction {
  problems: string[];
  units: { id?: string; line: string; serial: string }[];
  backorders: Backorder[];
  /** Units with no id, units left out, and units whose line or serial changes. */
  added: number;
  removed: number;
  altered: number;
}

/** The ids that stay: a unit keeps its id by its serial, wherever it moved, and then by its
 * place on its line. */
function keepIds(wanted: Correction['units'], units: readonly SlipUnit[]): void {
  const left = new Set(units);
  const give = (w: Correction['units'][number], u: SlipUnit | undefined) => {
    if (!u) return;
    w.id = u.id;
    left.delete(u);
  };
  const find = (test: (u: SlipUnit) => boolean) => [...left].find(test);
  const open = () => wanted.filter((w) => w.id === undefined);
  const sameSerial = (w: { serial: string }, u: SlipUnit) => w.serial !== '' && u.serial.toUpperCase() === w.serial.toUpperCase();
  for (const w of open()) give(w, find((u) => u.line === w.line && sameSerial(w, u)));
  for (const w of open()) give(w, find((u) => sameSerial(w, u)));
  for (const w of open()) if (w.serial === '') give(w, find((u) => u.line === w.line && u.serial === ''));
  for (const w of open()) give(w, find((u) => u.line === w.line));
}

export function buildCorrection(typed: Tallies, held: SlipContents, lines: readonly ReceiverLine[]): Correction {
  const problems: string[] = [];
  const units: Correction['units'] = [];
  const backorders: Backorder[] = [];
  for (const line of lines) {
    const t = typed[line.id];
    if (!t) continue;
    const name = line.number !== '' ? `line ${line.number}` : line.part || line.model || line.description;
    const b = boxes(t);
    if (b.count === null) {
      problems.push(`The count on ${name} should be a whole number up to 1,000.`);
      continue;
    }
    for (let i = 0; i < b.count; i += 1) units.push({ line: line.id, serial: b.serials[i] ?? '' });
    const toCome = t.toCome.trim();
    if (toCome !== '') {
      if (/^\d{1,6}$/.test(toCome) && Number(toCome) <= 100_000) backorders.push({ line: line.id, count: Number(toCome) });
      else problems.push(`"To come" on ${name} should be a whole number.`);
    }
  }
  if (problems.length === 0 && units.length === 0 && backorders.length === 0) problems.push('A slip holds at least one item. If nothing on it should count, void the slip.');
  if (units.length > MAX_SLIP_UNITS) problems.push('A slip takes up to 1,000 items.');
  keepIds(units, held.units);
  const was = new Map(held.units.map((u) => [u.id, u]));
  const kept = units.filter((u) => u.id !== undefined);
  return {
    problems,
    units,
    backorders,
    added: units.length - kept.length,
    removed: held.units.length - kept.length,
    altered: kept.filter((u) => was.get(u.id!)!.line !== u.line || was.get(u.id!)!.serial !== u.serial).length,
  };
}

export function changesNothing(c: Correction, held: SlipContents): boolean {
  const counts = (of: readonly Backorder[]) => of.map((b) => `${b.line}:${b.count}`).sort().join();
  return c.added + c.removed + c.altered === 0 && counts(c.backorders) === counts(held.backorders);
}

/** Why the counts and serials cannot be changed, or `null`. The server decides again. */
export function heldWords(units: readonly SlipUnit[]): string | null {
  const why = units.some((u) => u.state === 'placed' || u.state === 'gone')
    ? 'something on this slip has been put into a design'
    : units.some((u) => u.state === 'unsorted')
      ? 'something on this slip has been sent to a design’s Unsorted'
      : units.some((u) => u.claimed)
        ? 'someone is putting something on this slip into a design now'
        : null;
  return why === null ? null : `Counts and serials cannot be changed here, because ${why}. The slip’s number, dates and carrier still can.`;
}
