/**
 * The Steward list, as data (ADR-0088, sign-off r88-ui-map, pick "rail" A).
 *
 * Every page a Steward reaches sits in one of four quiet groups, in a fixed
 * order. Build threads add their page by flipping its `built` to true and
 * giving `OrganisationTab` a body for it; nobody reorders another thread's
 * entry. An entry that is not built is not shown, and a group with nothing
 * shown has no heading.
 *
 * Alpha (owner's pick, 2026-11-12): nothing is hidden. A part with server work and
 * no screen is `built` and `notFinished`: it is listed with the "Not finished"
 * mark and opens a page that says what is there and what is not. Its owner
 * removes `notFinished` when the real screen lands.
 */

/** Every Steward page, built or reserved. */
export type StewardPage =
  | 'people'
  | 'teams'
  | 'waiting'
  | 'browsers'
  | 'view-links'
  | 'folders'
  | 'firmware'
  | 'device-reading'
  | 'tags'
  | 'log-shipping'
  | 'pictures'
  | 'order-types'
  | 'ip-plan'
  | 'mail'
  | 'passwords'
  | 'ai'
  | 'ai-rules';

export interface StewardEntry {
  page: StewardPage;
  label: string;
  /** False until the thread that owns it lands its screen. */
  built: boolean;
  /** Who builds it, so a thread knows whose line it is (ADR-0088's table). */
  owner: string;
  /** True while the page only says it is not finished (alpha). Drawn with the "Not finished" mark. */
  notFinished?: boolean;
  /** Only for the organisation's Steward: what the page sets is organisation-wide, and the server
   * refuses a Steward of one folder. Hidden from them rather than offered and refused. */
  organisationOnly?: boolean;
}

export interface StewardGroup {
  heading: string;
  entries: readonly StewardEntry[];
}

export const STEWARD_RAIL: readonly StewardGroup[] = [
  {
    heading: 'People',
    entries: [
      { page: 'people', label: 'People', built: true, owner: 'built' },
      { page: 'teams', label: 'Teams', built: true, owner: 'ADR-0081 teams' },
      { page: 'waiting', label: 'Waiting for you', built: true, owner: 'built' },
      { page: 'browsers', label: 'Signed-in browsers', built: true, owner: '#50 people and permissions', organisationOnly: true },
      { page: 'view-links', label: 'View links', built: true, owner: '#50 people and permissions', organisationOnly: true },
    ],
  },
  {
    heading: 'Sites and devices',
    entries: [
      { page: 'folders', label: 'Folders', built: true, owner: 'built' },
      { page: 'firmware', label: 'Firmware', built: true, owner: 'built', organisationOnly: true },
      { page: 'device-reading', label: 'Device reading', built: true, owner: 'ADR-0082 device reading', organisationOnly: true },
      { page: 'tags', label: 'Tags', built: true, owner: 'sign-off d86 organisation tags', organisationOnly: true },
      { page: 'log-shipping', label: 'Log shipping', built: true, owner: 'sign-off d49', organisationOnly: true },
      { page: 'pictures', label: 'Stored pictures', built: true, owner: 'photo cleanup count', organisationOnly: true },
    ],
  },
  {
    heading: 'Work',
    entries: [
      { page: 'order-types', label: 'Order types', built: true, owner: 'ADR-0084 orders', organisationOnly: true },
      { page: 'ip-plan', label: 'IP plan', built: true, owner: 'ADR-0083 IP plan' },
      { page: 'mail', label: 'Mail', built: true, owner: 'built', organisationOnly: true },
    ],
  },
  {
    heading: 'Passwords and AI',
    entries: [
      { page: 'passwords', label: 'Passwords', built: true, owner: 'built' },
      { page: 'ai', label: 'AI and API', built: true, owner: 'built' },
      { page: 'ai-rules', label: 'AI rules', built: true, owner: 'built', organisationOnly: true },
    ],
  },
];

/** Pure: the groups to draw, each with only its built entries; `waiting` only once its count has
 * loaded; an `organisationOnly` entry only for the organisation's Steward. */
export function shownRail(
  { waitingReady, organisationSteward = false }: { waitingReady: boolean; organisationSteward?: boolean },
  rail: readonly StewardGroup[] = STEWARD_RAIL,
): StewardGroup[] {
  return rail
    .map((group) => ({
      heading: group.heading,
      entries: group.entries.filter(
        (entry) =>
          entry.built && (entry.page !== 'waiting' || waitingReady) && (!entry.organisationOnly || organisationSteward),
      ),
    }))
    .filter((group) => group.entries.length > 0);
}

/** Pure: whether `page` is one only the organisation's Steward sees (its rail entry says so). */
export function isOrganisationOnly(page: string, rail: readonly StewardGroup[] = STEWARD_RAIL): boolean {
  return rail.some((group) => group.entries.some((entry) => entry.page === page && entry.organisationOnly === true));
}
