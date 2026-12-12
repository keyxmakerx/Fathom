// Drives the REAL built client against the REAL server through a folder's hard stop on clashing
// work and change freezes (ADR-0107 §2, §3), on drive-orders.mjs's seed and harness (its plan
// clashes with Harbour Clinic's order hold). Needs what drive-orders.mjs needs.
//
//   node scripts/drive-stops.mjs
//
// Screenshots: FATHOM_SHOTS (default /mnt/project-files/reviews/stops/).
process.env.FATHOM_DRIVE_PART = 'stops';
process.env.FATHOM_SHOTS ??= '/mnt/project-files/reviews/stops';
await import('./drive-orders.mjs');
