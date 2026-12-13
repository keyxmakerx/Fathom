// The Wi-Fi tab's grouping: by VLAN number, networks with no VLAN stated last; inside a group by name, then design.

import { vlanWithName } from '../../api/ipPlan';
import type { WifiRow } from '../../api/wifi';

export interface WifiGroup {
  vlan: number | null;
  rows: WifiRow[];
}

export function groupByVlan(rows: readonly WifiRow[]): WifiGroup[] {
  const groups = new Map<number | null, WifiRow[]>();
  for (const row of rows) groups.set(row.vlan, [...(groups.get(row.vlan) ?? []), row]);
  const byName = (a: WifiRow, b: WifiRow) =>
    a.ssid.localeCompare(b.ssid) || (a.designName ?? '').localeCompare(b.designName ?? '') || a.element.localeCompare(b.element);
  return [...groups.entries()]
    .sort(([a], [b]) => (a === null ? 1 : b === null ? -1 : a - b))
    .map(([vlan, list]) => ({ vlan, rows: [...list].sort(byName) }));
}

export const groupWords = (vlan: number | null, names?: ReadonlyMap<number, string>): string => (vlan === null ? 'No VLAN stated' : vlanWithName(vlan, names));
