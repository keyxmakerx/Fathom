// How a doc's `[[id]]` links and live fact blocks are drawn (#59, sign-off d59). A link is a chip with the thing's
// name now: a doc opens in the Docs panel, a thing is selected on the canvas. A fact block is read off the design
// each time it is drawn and marked by a black left edge, no colour. Logins come by name from the vault's overview,
// which never carries a secret.

import { useCallback, useContext, useMemo, type ReactNode } from 'react';
import type { FactBlockView, LoginsOf } from '../../document/docFacts';
import type { FactSet } from '../../document/docRefs';
import { parseNodeId } from '../../document/model';
import { useVault, VaultPlaceContext } from '../vault/useVault';
import type { DocsApi } from './context';
import type { Refs } from './markdown';

/** The login names the vault lists for a device in this design, or null while it is not loaded here. */
export function useLoginNames(): LoginsOf {
  const place = useContext(VaultPlaceContext);
  const vault = useVault(place?.organisation ?? '');
  const ready = place != null && vault.load.status === 'ready' ? vault.load.value : null;
  return useCallback(
    (deviceId: string) =>
      ready == null || place == null
        ? null
        : ready.entries.filter((e) => e.usedOn.some((u) => u.design === place.design && u.element === deviceId)).map((e) => e.name),
    [ready, place],
  );
}

function isDoc(id: string): boolean {
  try {
    return parseNodeId(id).kind === 'Doc';
  } catch {
    return false;
  }
}

export function RefChip({ api, id }: { api: DocsApi; id: string }) {
  const label = api.refLabel(id);
  if (label === 'a removed item') return <span className="doc-chip doc-chip--gone">{label}</span>;
  const open = () => {
    if (isDoc(id)) api.open({ kind: 'doc', id });
    else api.show?.(id);
  };
  return (
    <button type="button" className="doc-chip" onClick={open} title={isDoc(id) ? `Open ${label}` : `Show ${label} on the canvas`}>
      {label}
    </button>
  );
}

export function FactBlockBox({ block }: { block: FactBlockView }) {
  return (
    <section className="doc-facts" aria-label={block.heading} data-testid="doc-facts">
      <div className="doc-facts__head">{block.heading}</div>
      {block.missing ? <p className="doc-facts__missing">{block.missing}</p> : null}
      {block.rows.length > 0 ? (
        <dl className="doc-facts__rows">
          {block.rows.map((r, i) =>
            r.label === '' ? (
              <dd key={i} className={`doc-facts__line${r.mono ? ' doc-facts__mono' : ''}`}>
                {r.value}
              </dd>
            ) : (
              <div key={i} className="doc-facts__row">
                <dt>{r.label}</dt>
                <dd className={r.mono ? 'doc-facts__mono' : undefined}>{r.value}</dd>
              </div>
            ),
          )}
        </dl>
      ) : null}
      {block.more > 0 ? <p className="doc-facts__more">… {block.more} more</p> : null}
    </section>
  );
}

/** The `refs` a doc's Markdown is drawn with. */
export function useRefs(api: DocsApi): Refs {
  const logins = useLoginNames();
  return useMemo<Refs>(
    () => ({
      chip: (id: string, key: string): ReactNode => <RefChip key={key} api={api} id={id} />,
      facts: (id: string, set: FactSet, key: string): ReactNode => <FactBlockBox key={key} block={api.facts(id, set, logins)} />,
    }),
    [api, logins],
  );
}
