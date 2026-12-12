// The IP plan's Wi-Fi tab (MOD-10): every Wi-Fi network in every design this person may read, from the estate index
// (`crates/fathom-server/src/estate_wifi.rs`). The server decides what is readable; nothing here widens it.

import { pageEstate, type EstateHit } from './estate';

export interface WifiRow {
  design: string;
  designName: string | null;
  element: string;
  /** What opening it shows, as a label's link names it: the first access point, or the network itself. */
  open: string;
  ssid: string;
  /** The VLAN number, or null when none is stated. */
  vlan: number | null;
  bands: string[];
  security: string;
  hidden: boolean;
  aps: number;
  /** The access points' names, comma separated. */
  apNames: string;
}

export interface WifiList {
  rows: WifiRow[];
  /** How many designs were looked in, and how many of them are still being brought up to date. */
  designs: number;
  behind: number;
  /** More networks than one page of pages would carry. */
  truncated: boolean;
}

/** The estate answers 100 rows a page. */
const PAGE = 100;
const MAX_PAGES = 20;

export function rowOf(hit: EstateHit): WifiRow {
  const w = hit.wifi;
  const vlan = w?.vlan ? Number(w.vlan) : NaN;
  return {
    design: hit.design,
    designName: hit.designName,
    element: hit.element,
    open: hit.open,
    ssid: hit.name,
    vlan: Number.isInteger(vlan) ? vlan : null,
    bands: w?.bands ?? [],
    security: w?.security ?? '',
    hidden: w?.hidden ?? false,
    aps: w?.aps ?? 0,
    apNames: hit.device,
  };
}

export async function fetchWifi(organisationId: string): Promise<WifiList> {
  const rows: WifiRow[] = [];
  let after: [string, string] | undefined;
  let designs = 0;
  let behind = 0;
  let truncated = false;
  for (let page = 0; page < MAX_PAGES; page += 1) {
    const answer = await pageEstate(organisationId, 'wifi', after);
    designs = answer.designs;
    behind = answer.behind;
    rows.push(...answer.hits.filter((h) => h.kind === 'wifi').map(rowOf));
    if (answer.hits.length < PAGE) return { rows, designs, behind, truncated };
    const last = answer.hits[answer.hits.length - 1];
    after = [last.design, last.element];
  }
  truncated = true;
  return { rows, designs, behind, truncated };
}
