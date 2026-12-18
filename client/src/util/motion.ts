import { matchesNow } from './media';

/** True when the person has asked the system for less movement. Safe where `matchMedia` is missing. */
export function reducedMotion(): boolean {
  return matchesNow('(prefers-reduced-motion: reduce)');
}
