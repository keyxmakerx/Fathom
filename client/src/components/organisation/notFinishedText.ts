/**
 * What the "Not finished" Steward pages say (alpha, 2026-11-12). Plain words, checked against
 * `docs/decisions/` ADR-0085 (email). When a real screen lands, delete its lines here and drop
 * `notFinished` in `stewardRail.ts`. Order types landed on 2026-11-14 (`components/orders/`); the
 * IP plan has its own page (`IpPlanPage`).
 */

export const MAIL_WORKS: readonly string[] = [
  'An operator can save mail settings in the console. They are stored sealed and never shown again.',
  'Every screen that needs mail says so, and says what to do instead.',
];
export const MAIL_MISSING: readonly string[] = [
  'Nothing is sent. The test message gives an error, and there is no reset or notice by mail.',
  'Invitations are not emailed: a Steward hands the link over in person or by a message they choose.',
  'No place here to choose what Fathom tells people about.',
];
