// MOD-10: the device panel's Wi-Fi section, wired to the open design. A change is made by `document/wifi.ts`, looked at
// by the Rust guards in the engine (`document/guards.ts`), and only then applied, as one undo step.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { fetchPlanVlanNames } from '../../api/ipPlan';

import type { WifiActions } from '../drawing';
import { checkedWifiChange, wifiOfDevice, type WifiChange } from '../../document/wifi';
import type { Document } from '../../document/model';
import type { Mirror } from '../../engine/mirror';

export interface WifiSession {
  doc: Document | null;
  canDraw: boolean;
  accountId: string | null;
  applyDocChange: (next: Document) => void;
  /** The engine, holding `doc`. */
  withMirror: () => Promise<Mirror>;
  /** Whose IP plan names the VLANs; absent, VLANs show by number only. */
  organisationId?: string;
}

export function useWifiActions({ doc, canDraw, accountId, applyDocChange, withMirror, organisationId }: WifiSession): WifiActions {
  const [vlanNames, setVlanNames] = useState<ReadonlyMap<number, string>>();
  useEffect(() => {
    if (organisationId == null) return undefined;
    let live = true;
    void fetchPlanVlanNames(organisationId).then((names) => live && setVlanNames(names));
    return () => {
      live = false;
    };
  }, [organisationId]);
  const held = useRef(doc);
  held.current = doc;
  const wifiOf = useCallback((id: string) => (doc == null ? null : wifiOfDevice(doc, id)), [doc]);
  const onWifi = useCallback(
    async (change: WifiChange): Promise<{ refused: string } | void> => {
      if (doc == null) return { refused: 'The design is not open yet.' };
      const mirror = await withMirror();
      // Someone's change arrived while the engine was starting: the check was of an older design.
      if (held.current !== doc) return { refused: 'The design changed while this was checked. Try again.' };
      const made = checkedWifiChange(mirror, doc, change, accountId != null ? { actor: accountId } : undefined);
      if ('refused' in made) return made;
      applyDocChange(made.doc);
    },
    [doc, accountId, applyDocChange, withMirror],
  );
  return useMemo(() => ({ wifiOf, onWifi: canDraw ? onWifi : undefined, vlanNames }), [wifiOf, onWifi, canDraw, vlanNames]);
}
