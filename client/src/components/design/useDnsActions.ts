// MOD-12: the DNS servers under a container and on a device's panel, wired to the open design. A change is made by
// `document/dns.ts`, looked at by the Rust guards in the engine (`document/guards.ts`), and only then applied, as one
// undo step.

import { useCallback, useMemo, useRef } from 'react';

import type { DnsActions } from '../drawing';
import { checkedDnsChange, dnsOfDevice, dnsServerChoices, dnsZoneChoices, type DnsChange } from '../../document/dns';
import type { HostnameSession } from './useHostnameActions';

export function useDnsActions({ doc, canDraw, accountId, applyDocChange, withMirror }: HostnameSession): DnsActions {
  const held = useRef(doc);
  held.current = doc;
  const dnsOf = useCallback((id: string) => (doc == null ? null : dnsOfDevice(doc, id)), [doc]);
  const servers = useCallback(() => (doc == null ? [] : dnsServerChoices(doc)), [doc]);
  const zones = useCallback(() => (doc == null ? [] : dnsZoneChoices(doc)), [doc]);
  const onDns = useCallback(
    async (change: DnsChange): Promise<{ refused: string } | void> => {
      if (doc == null) return { refused: 'The design is not open yet.' };
      const mirror = await withMirror();
      // Someone's change arrived while the engine was starting: the check was of an older design.
      if (held.current !== doc) return { refused: 'The design changed while this was checked. Try again.' };
      const made = checkedDnsChange(mirror, doc, change, accountId != null ? { actor: accountId } : undefined);
      if ('refused' in made) return made;
      applyDocChange(made.doc);
    },
    [doc, accountId, applyDocChange, withMirror],
  );
  return useMemo(() => ({ dnsOf, servers, zones, onDns: canDraw ? onDns : undefined }), [dnsOf, servers, zones, onDns, canDraw]);
}
