// How a warranty end reads (ADR-0110). `end` is `YYYY-MM-DD`, the last day covered.

import { dayWords, isoDay } from '../purchases/model';

export const OPTIC_WARRANTY_WORDS = 'A fitted optic has nowhere to keep a warranty date, so this one is lost when it is fitted.';

/** An end this close is said so beside the date, as the first reminder is. */
export const SOON_DAYS = 30;

/** Whole days from `today` to `end`; null when either is not a date. */
export function daysUntil(end: string, today: string): number | null {
  const days = (Date.parse(`${end}T00:00:00Z`) - Date.parse(`${today}T00:00:00Z`)) / 86_400_000;
  return Number.isFinite(days) ? Math.round(days) : null;
}

export const today = (): string => isoDay(Date.now() / 1000);

const days = (n: number): string => (n === 1 ? '1 day' : `${n} days`);

/** "Ends in 12 days", "Ends today", "Ended 3 days ago". */
export function endsWords(end: string, on: string = today()): string {
  const n = daysUntil(end, on);
  if (n === null) return '';
  if (n === 0) return 'Ends today';
  return n > 0 ? `Ends in ${days(n)}` : `Ended ${days(-n)} ago`;
}

/** The same, only for an end that has passed or is within {@link SOON_DAYS}; '' otherwise. */
export function soonWords(end: string, on: string = today()): string {
  const n = daysUntil(end, on);
  return n === null || n > SOON_DAYS ? '' : endsWords(end, on);
}

/** "Warranty ends 19 Mar 2027", or "ended" once it has. */
export function warrantyLine(end: string, on: string = today()): string {
  return `Warranty ${(daysUntil(end, on) ?? 0) < 0 ? 'ended' : 'ends'} ${dayWords(end)}`;
}
