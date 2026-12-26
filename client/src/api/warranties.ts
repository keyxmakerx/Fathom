// Warranties ending (ADR-0110), from the estate index: `design_api/warranty_routes.rs`.

import { body } from './fieldDefinitions';
import { arrayOf, asRec, int, jsonObject, oneOf, optStr, str } from './json';
import { signedFetch } from './signedFetch';

export const WARRANTY_ITEM_KINDS = ['spare', 'device', 'card', 'power_supply'] as const;
export type WarrantyItemKind = (typeof WARRANTY_ITEM_KINDS)[number];

export interface WarrantyItem {
  design: string;
  designName: string | null;
  element: string;
  kind: WarrantyItemKind;
  /** What shows it: a chassis for a device, card or power supply; a spare's store, or itself. */
  open: string;
  name: string;
  model: string;
  place: string;
  end: string;
}

/** Where the next page starts, sent back as it came. */
export type WarrantyCursor = readonly [string, string, string, string];

export interface WarrantyPage {
  items: WarrantyItem[];
  next: WarrantyCursor | null;
  designs: number;
  behind: number;
}

const what = 'warranties';

export function parseWarranties(bytes: Uint8Array): WarrantyPage {
  const r = jsonObject(bytes, what);
  const next = r.next;
  if (next !== null && !(Array.isArray(next) && next.length === 4 && next.every((v) => typeof v === 'string'))) {
    throw new Error(`malformed ${what} response: bad next`);
  }
  return {
    items: arrayOf(r, 'items', what).map((v) => {
      const o = asRec(v, what);
      return {
        design: str(o, 'design', what),
        designName: optStr(o, 'designName', what),
        element: str(o, 'element', what),
        kind: oneOf(o, 'kind', WARRANTY_ITEM_KINDS, what),
        open: str(o, 'open', what),
        name: str(o, 'name', what),
        model: str(o, 'model', what),
        place: str(o, 'place', what),
        end: str(o, 'end', what),
      };
    }),
    next: next as WarrantyCursor | null,
    designs: int(r, 'designs', what),
    behind: int(r, 'behind', what),
  };
}

export async function fetchWarranties(organisationId: string, after?: WarrantyCursor): Promise<WarrantyPage> {
  const path = `/organisations/${encodeURIComponent(organisationId)}/work/warranties`;
  return parseWarranties(await signedFetch('POST', path, body(after ? { after } : {})));
}
