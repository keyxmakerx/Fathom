// The Connection points list (ADR-0095 decision 11, card d44): every port marked as one, or whose cable ends in
// another design, across the organisation; searchable by circuit, customer or port. Each opens our side or their
// side at that port. Their side opens only from a design this person may read: from any other, they see the name
// their own design gives it and nothing more.

import { useMemo, useState } from 'react';

import { CONNECTION_KIND_WORD, openElsewhere, type ConnectionPoint } from '../../api/estate';
import { BackButton } from '../ui/NavButtons';
import { PageHeader } from '../ui/PageHeader';
import { Diamond } from './Diamond';

export interface ConnectionPointsProps {
  points: readonly ConnectionPoint[];
  /** How many designs were read, for the count in the header. */
  designs: number;
  /** The server stopped at its cap. */
  more: boolean;
  onBack: () => void;
}

const designWord = (name: string | null) => name ?? 'Untitled design';

/** Our side as a line: "POP-North · olt-2 PON 1/4". */
export function ourSide(p: ConnectionPoint): string {
  return [designWord(p.designName), [p.device, p.port].filter(Boolean).join(' ')].filter(Boolean).join(' · ');
}

/** Their side as a line: the far design's device and port when this person may read it, else the near design's word. */
export function theirSide(p: ConnectionPoint): string {
  if (p.farOpen != null) return [designWord(p.farOpen.designName), [p.farOpen.device, p.farOpen.port].filter(Boolean).join(' ')].filter(Boolean).join(' · ');
  return p.their !== '' ? p.their : p.far != null ? 'A design you cannot open' : 'Not named';
}

const kindWord = (p: ConnectionPoint) => (p.kind != null ? CONNECTION_KIND_WORD[p.kind] : p.far != null ? 'Link to another design' : '');

export function matchesPoint(p: ConnectionPoint, q: string): boolean {
  const needle = q.trim().toLowerCase();
  if (needle === '') return true;
  return [ourSide(p), theirSide(p), p.circuit, p.carrier, kindWord(p), p.place].some((w) => w.toLowerCase().includes(needle));
}

export function ConnectionPoints({ points, designs, more, onBack }: ConnectionPointsProps) {
  const [q, setQ] = useState('');
  const [chosen, setChosen] = useState<string | null>(null);
  const shown = useMemo(() => points.filter((p) => matchesPoint(p, q)), [points, q]);
  const open = shown.find((p) => `${p.design}/${p.element}` === chosen) ?? null;
  return (
    <section className="conn-points" data-testid="connection-points">
      <div className="conn-points__list">
        <BackButton to="the overview" onClick={onBack} testId="connection-points-back" />
        <PageHeader
          title="Connection points"
          lede={`${points.length}${more ? '+' : ''} across ${designs} ${designs === 1 ? 'design' : 'designs'} you can read`}
          actions={<input type="search" className="conn-points__search" placeholder="Circuit, customer, port" aria-label="Search connection points" value={q} onChange={(e) => setQ(e.target.value)} data-testid="connection-points-search" />}
        />
        {shown.length === 0 ? (
          <p className="conn-points__empty">{points.length === 0 ? 'No connection points yet. Mark one on a port, or cable a port to another design.' : 'None match.'}</p>
        ) : (
          <table className="conn-points__table">
            <thead>
              <tr>
                <th aria-label="Mark" />
                <th>Our side</th>
                <th>Their side</th>
                <th>Kind</th>
                <th>Circuit</th>
              </tr>
            </thead>
            <tbody>
              {shown.map((p) => {
                const key = `${p.design}/${p.element}`;
                return (
                  <tr key={key} aria-selected={key === chosen} className={key === chosen ? 'is-on' : undefined} onClick={() => setChosen(key)} data-testid="connection-point-row">
                    <td>
                      <Diamond size={12} />
                    </td>
                    <td>
                      <button type="button" className="conn-points__row-name" onClick={() => setChosen(key)}>
                        <strong>{designWord(p.designName)}</strong>
                        {[p.device, p.port].some(Boolean) ? ` · ${[p.device, p.port].filter(Boolean).join(' ')}` : ''}
                      </button>
                    </td>
                    <td>{theirSide(p)}</td>
                    <td>{kindWord(p)}</td>
                    <td className="conn-points__mono">{p.circuit !== '' ? p.circuit : '—'}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>
      {open != null && (
        <aside className="conn-points__detail" aria-label="Connection point" data-testid="connection-point-detail">
          <p className="conn-points__eyebrow">Connection point{open.kind != null ? ` · ${CONNECTION_KIND_WORD[open.kind]}` : ''}</p>
          <h3 className="conn-points__title">{theirSide(open)}</h3>
          <dl className="conn-points__facts">
            <dt>Our side</dt>
            <dd>{[ourSide(open), open.place].filter(Boolean).join(' · ')}</dd>
            <dt>Their side</dt>
            <dd>{theirSide(open)}</dd>
            {open.circuit !== '' && (
              <>
                <dt>Circuit</dt>
                <dd className="conn-points__mono">{open.circuit}</dd>
              </>
            )}
            {open.carrier !== '' && (
              <>
                <dt>Carrier</dt>
                <dd>{open.carrier}</dd>
              </>
            )}
          </dl>
          <div className="conn-points__actions">
            <button type="button" className="btn btn-main btn-small" onClick={() => openElsewhere(open.design, open.element)} data-testid="open-our-side">
              Open our side
            </button>
            <button
              type="button"
              className="btn btn-small"
              disabled={open.far == null || open.farOpen == null}
              title={open.far == null ? 'Its far end is not in a design' : open.farOpen == null ? 'That design is not one you can open' : undefined}
              onClick={() => open.far != null && openElsewhere(open.far.design, open.far.element)}
              data-testid="open-their-side"
            >
              Open their side
            </button>
          </div>
          <p className="conn-points__note">Each side opens its own design at that port. Someone who cannot read the other design sees its name and nothing else.</p>
        </aside>
      )}
    </section>
  );
}
