// MOD-11: the hostnames under a container and on a device's panel, wired to the open design. A change is made by
// `document/hostnames.ts`, looked at by the Rust guards in the engine (`document/guards.ts`), and only then applied,
// as one undo step.

import { useCallback, useMemo, useRef } from 'react';

import type { HostnameActions } from '../drawing';
import { checkedHostnameChange, hostnamesOfDevice, proxyChoices, type HostnameChange } from '../../document/hostnames';
import type { Document } from '../../document/model';
import type { Mirror } from '../../engine/mirror';

export interface HostnameSession {
  doc: Document | null;
  canDraw: boolean;
  accountId: string | null;
  applyDocChange: (next: Document) => void;
  /** The engine, holding `doc`. */
  withMirror: () => Promise<Mirror>;
}

export function useHostnameActions({ doc, canDraw, accountId, applyDocChange, withMirror }: HostnameSession): HostnameActions {
  const held = useRef(doc);
  held.current = doc;
  const hostnamesOf = useCallback((id: string) => (doc == null ? null : hostnamesOfDevice(doc, id)), [doc]);
  const proxies = useCallback(() => (doc == null ? { containers: [], devices: [] } : proxyChoices(doc)), [doc]);
  const onHostname = useCallback(
    async (change: HostnameChange): Promise<{ refused: string } | void> => {
      if (doc == null) return { refused: 'The design is not open yet.' };
      const mirror = await withMirror();
      // Someone's change arrived while the engine was starting: the check was of an older design.
      if (held.current !== doc) return { refused: 'The design changed while this was checked. Try again.' };
      const made = checkedHostnameChange(mirror, doc, change, accountId != null ? { actor: accountId } : undefined);
      if ('refused' in made) return made;
      applyDocChange(made.doc);
    },
    [doc, accountId, applyDocChange, withMirror],
  );
  return useMemo(() => ({ hostnamesOf, proxies, onHostname: canDraw ? onHostname : undefined }), [hostnamesOf, proxies, onHostname, canDraw]);
}
