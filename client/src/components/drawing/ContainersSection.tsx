// MOD-8: a host's Docker containers on the device panel: name, networks, published ports. Shown only for a device that
// has some; they arrive by pasting `docker ps` output or a compose file onto the canvas. MOD-11 hangs each container's
// public hostnames under its row, and a proxy's count of the names it routes (`HostnamesSection.tsx`). MOD-12 hangs a
// container's DNS server there too (`DnsSection.tsx`).

import { Fold } from './Fold';
import type { EditorActions } from './contract';
import { ContainerDnsBlock, DnsFootnote } from './DnsSection';
import { ContainerHostnamesBlock, HostnameFootnote } from './HostnamesSection';

export function ContainersSection({ deviceId, actions }: { deviceId: string; actions: EditorActions }) {
  const rows = actions.containersOf?.(deviceId) ?? [];
  if (rows.length === 0) return null;
  const names = actions.hostnames?.hostnamesOf(deviceId)?.containers ?? [];
  const byId = new Map(names.map((c) => [c.id, c]));
  const dnsRows = actions.dns?.dnsOf(deviceId)?.containers ?? [];
  const dnsById = new Map(dnsRows.map((c) => [c.id, c]));
  const hasDns = dnsRows.some((c) => c.servers.length > 0);
  // The footnote goes once, under the list, when any name is shown or can be added.
  const hasNames = names.some((c) => c.hostnames.length > 0 || c.routes > 0) || actions.hostnames?.onHostname != null;
  return (
    <Fold title="Containers" summary={`${rows.length} ${rows.length === 1 ? 'container' : 'containers'}`} testId="containers-fold">
      <ul className="drawing-editor__containers" data-testid="containers-list">
        {rows.map((c) => {
          const named = byId.get(c.id);
          return (
            <li key={c.id}>
              <span className="drawing-editor__container-name">{c.name}</span>
              <span className="drawing-editor__container-meta">
                {c.networks.length === 0 ? 'no network' : c.networks.join(', ')}
                {' · '}
                {c.ports.length === 0 ? 'no published ports' : c.ports.join(', ')}
              </span>
              {named !== undefined ? <ContainerHostnamesBlock container={named} actions={actions} /> : null}
              {dnsById.has(c.id) ? <ContainerDnsBlock container={dnsById.get(c.id)!} actions={actions} /> : null}
            </li>
          );
        })}
      </ul>
      {hasNames ? <HostnameFootnote /> : null}
      {hasDns ? <DnsFootnote /> : null}
    </Fold>
  );
}
