// MOD-8: the card a pasted `docker ps` listing or compose file opens. The Rust reader has already kept only names,
// ports and networks and destroyed the rest unread (`dockerPaste.ts`); this card asks which host runs them, shows one
// tick per container, and applies the ticked ones in one batch (one undo). Cancelling stores nothing.
import { useEffect, useMemo, useRef, useState, type JSX } from 'react';

import type { Document } from '../../document/model';
import type { Actor } from '../../document/networks';
import type { DockerRead } from '../../engine/engine';
import { useGhostRef } from '../shell/ghost';
import { applyDocker, destroyedWords, dockerHosts, planDocker, preselectedHost, type DockerApplied, type DockerHost } from './dockerPaste';
import './paste.css';

export interface DockerCardProps {
  read: DockerRead;
  doc: Document;
  /** The chassis selected on the canvas; a server among them is the host to start on. */
  selectedChassisId: string | null;
  actor?: Actor;
  onApply: (applied: DockerApplied, host: DockerHost) => void;
  onCancel: () => void;
}

const SHOWN = 8;

export function DockerCard({ read, doc, selectedChassisId, actor, onApply, onCancel }: DockerCardProps): JSX.Element {
  const hosts = useMemo(() => dockerHosts(doc), [doc]);
  const [hostId, setHostId] = useState<string | null>(() => preselectedHost(doc, selectedChassisId));
  const [unticked, setUnticked] = useState<ReadonlySet<string>>(() => new Set());
  const [removing, setRemoving] = useState<ReadonlySet<string>>(() => new Set());
  const ref = useRef<HTMLDivElement>(null);
  const cardRef = useGhostRef(ref);

  useEffect(() => {
    ref.current?.querySelector<HTMLElement>('select, button')?.focus();
  }, []);
  useEffect(() => {
    // Escape closes only the top thing: this card, not the selection under it as well.
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      e.stopPropagation();
      onCancel();
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [onCancel]);

  const host = hosts.find((h) => h.deviceId === hostId) ?? null;
  const plan = useMemo(() => (host ? planDocker(doc, host.deviceId, read) : null), [doc, host, read]);
  const ticked = useMemo(() => new Set(read.containers.map((c) => c.name).filter((n) => !unticked.has(n))), [read, unticked]);
  // What the ticks would do, worked out on a copy: the counts and the refusals are the real ones.
  const applied = useMemo(() => (host ? applyDocker(doc, host.deviceId, read, ticked, removing, actor) : null), [doc, host, read, ticked, removing, actor]);
  const words = destroyedWords(read);
  const toggle = (set: ReadonlySet<string>, key: string): ReadonlySet<string> => {
    const next = new Set(set);
    if (!next.delete(key)) next.add(key);
    return next;
  };
  const what = read.source === 'ps' ? 'docker ps output' : 'a compose file';
  const nothing = applied === null || applied.doc === doc;

  return (
    <div className="paste-card paste-card--docker" role="dialog" aria-label="Paste Docker containers" ref={cardRef} data-testid="docker-card">
      <div className="paste-card__head">Paste Docker containers</div>
      <p className="paste-card__note">
        Read {what}: {read.containers.length} {read.containers.length === 1 ? 'container' : 'containers'}.
      </p>

      <label className="paste-docker__host">
        <span>Which server runs them?</span>
        <select value={hostId ?? ''} onChange={(e) => setHostId(e.target.value === '' ? null : e.target.value)} disabled={hosts.length === 0}>
          <option value="">{hosts.length === 0 ? 'No devices in this design yet' : 'Choose a device'}</option>
          {hosts.map((h) => (
            <option key={h.deviceId} value={h.deviceId}>
              {h.name}
              {h.isServer ? '' : ' (not a server)'}
            </option>
          ))}
        </select>
      </label>

      {plan && (
        <>
          <ul className="paste-docker__list" data-testid="docker-rows">
            {plan.rows.map((r) => (
              <li key={r.name}>
                <label>
                  <input type="checkbox" checked={ticked.has(r.name)} onChange={() => setUnticked(toggle(unticked, r.name))} />
                  <span className="paste-docker__name">{r.name}</span>
                  <span className="paste-docker__meta">
                    {r.networks.length === 0 ? 'no network' : r.networks.join(', ')}
                    {' · '}
                    {r.ports.length === 0 ? 'no published ports' : r.ports.slice(0, SHOWN).join(', ') + (r.ports.length > SHOWN ? ` and ${r.ports.length - SHOWN} more` : '')}
                    {r.existing ? ' · already here, adds what is new' : ''}
                  </span>
                </label>
              </li>
            ))}
          </ul>

          {plan.notInPaste.length > 0 && (
            <fieldset className="paste-docker__missing" data-testid="docker-not-in-paste">
              <legend>Not in this paste</legend>
              <p className="paste-card__note">On this server already. Nothing here is removed unless you tick it.</p>
              <ul className="paste-docker__list">
                {plan.notInPaste.map((m) => (
                  <li key={m.id}>
                    <label>
                      <input type="checkbox" checked={removing.has(m.id)} onChange={() => setRemoving(toggle(removing, m.id))} />
                      <span className="paste-docker__name">{m.name}</span>
                      <span className="paste-docker__meta">remove{m.ports > 0 ? ` (and its ${m.ports} published ${m.ports === 1 ? 'port' : 'ports'})` : ''}</span>
                    </label>
                  </li>
                ))}
              </ul>
            </fieldset>
          )}
        </>
      )}

      <p className="paste-card__gate" data-testid="docker-destroyed">
        {words.environment}
        {words.rest ? ` ${words.rest}` : ''}
        {read.exposedOnly > 0 ? ` ${read.exposedOnly} exposed ${read.exposedOnly === 1 ? 'port' : 'ports'} that ${read.exposedOnly === 1 ? 'is' : 'are'} not published left out.` : ''}
      </p>

      {read.skipped.length > 0 && (
        <details className="paste-docker__skipped" open data-testid="docker-skipped">
          <summary>
            Left out ({read.skipped.length})
          </summary>
          <ul>
            {read.skipped.slice(0, SHOWN * 2).map((s, i) => (
              <li key={i}>
                {s.what}: {s.why}
              </li>
            ))}
            {read.skipped.length > SHOWN * 2 && <li>and {read.skipped.length - SHOWN * 2} more</li>}
          </ul>
        </details>
      )}
      {read.notes.length > 0 && (
        <details className="paste-docker__skipped" data-testid="docker-notes">
          <summary>Assumed ({read.notes.length})</summary>
          <ul>
            {read.notes.slice(0, SHOWN * 2).map((s, i) => (
              <li key={i}>
                {s.what}: {s.why}
              </li>
            ))}
            {read.notes.length > SHOWN * 2 && <li>and {read.notes.length - SHOWN * 2} more</li>}
          </ul>
        </details>
      )}
      {read.networks.some((n) => n.driverAssumed) && (
        <p className="paste-card__note">Networks the paste did not describe are added as bridge networks, which Docker uses unless told otherwise.</p>
      )}
      {applied && applied.refused.length > 0 && (
        <p className="paste-card__refusal" data-testid="docker-refused">
          {applied.refused.length} could not be added: {applied.refused.slice(0, 3).map((r) => `${r.what} (${r.why})`).join('; ')}
          {applied.refused.length > 3 ? `; and ${applied.refused.length - 3} more` : ''}
        </p>
      )}

      <div className="paste-card__actions">
        <button type="button" disabled={nothing || host === null} onClick={() => applied && host && onApply(applied, host)}>
          Add {ticked.size} {ticked.size === 1 ? 'container' : 'containers'}
        </button>
        <button type="button" onClick={onCancel}>Cancel</button>
      </div>
    </div>
  );
}
