import type { DesignSummary } from '../../api/designs';
import type { Organisation } from '../../api/organisations';
import type { FirstStepsState } from './firstSteps';

/**
 * Sign-off ui-r1-sample, pick A (2026-12-11): Open sample always opens in the Practice space, and reopens the copy
 * already there instead of making another. These are the two pure halves of that.
 */

/** Where a sample opens: the account's Practice space, never an organisation of real work. Null when there is none
 * yet; the caller makes one if it may (ADR-0069), and otherwise does not offer the sample. */
export function sampleHome(organisations: readonly Organisation[]): Organisation | null {
  return organisations.find((o) => o.practice === true) ?? null;
}

/**
 * The copy of `sampleId` to reopen among `designs` (the Practice space's), or null to make one. A copy this browser
 * remembers making wins; then one still named as the sample came (a copy made in another browser). The newest of
 * either, so "Start again" and an older copy never compete.
 */
export function findSampleCopy(
  designs: readonly DesignSummary[],
  steps: Pick<FirstStepsState, 'samples' | 'sampleOf'>,
  sampleId: string,
  sampleName: string,
  homeSampleId = 'home-lab',
): DesignSummary | null {
  const newest = (list: DesignSummary[]) => list.reduce<DesignSummary | null>((best, d) => (best == null || d.createdAtUnix > best.createdAtUnix ? d : best), null);
  const remembered = designs.filter((d) => {
    const of = steps.sampleOf[d.designId];
    // A copy made before the sample was recorded is the home lab (`sampleOfDesign`).
    return of === sampleId || (of === undefined && sampleId === homeSampleId && steps.samples.includes(d.designId));
  });
  if (remembered.length > 0) return newest(remembered);
  return newest(designs.filter((d) => d.name === sampleName));
}
