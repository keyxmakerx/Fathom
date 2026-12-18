// Found (sign-off research-discovery-status, Discovery A; #56): one side tab listing what the reads
// already taken saw that this design does not have. Each find is added, hidden or ignored. Adding is
// one undo step, as the person's own edit; hiding folds it away until brought back; ignoring keeps it
// out for good (also brought back from its fold). Nothing here scans: finds come from devices read
// here, the design's source (Zabbix) and sweeps a Steward ran under Device reading.

import { useMemo, useState, type JSX } from 'react';

import { chooseSource, decideFind, readSource, type FindDecision, type Found } from '../../api/discovery';
import type { Document } from '../../document/model';
import { Info } from '../ai/parts';
import { PanelHead } from '../shell/PanelHead';
import type { SideTab } from '../shell/sideSlot';
import { addFinds, finds, FROM_WORDS, type Find } from './found';
import { ago } from './status';
import type { FoundLoad } from './useFound';
import '../ai/ai.css';
import './found.css';

export interface FoundPanelProps {
  organisation: string;
  designId: string;
  doc: Document;
  load: FoundLoad | null;
  reload: () => void;
  canDraw: boolean;
  actor?: string;
  onApply: (next: Document) => void;
  /** Fixed time, for tests and screenshots. */
  now?: number;
}

const plural = (n: number, one: string, many: string): string => `${n} ${n === 1 ? one : many}`;

function words(e: unknown): string {
  return e instanceof Error ? e.message : 'That did not work.';
}

/** The side tab, present while there is something to decide or the panel is open. */
export function foundTab(count: number, open: boolean, setOpen: (open: boolean) => void, content: React.ReactNode): SideTab | null {
  if (count === 0 && !open) return null;
  return {
    id: 'found',
    label: 'Found',
    count,
    open,
    onOpen: () => setOpen(true),
    onClose: () => setOpen(false),
    content: open ? (
      <>
        <PanelHead name="Found" onFold={() => setOpen(false)} />
        {content}
      </>
    ) : null,
  };
}

/** How many finds wait for a decision. */
export function waitingCount(doc: Document, load: FoundLoad | null): number {
  return load?.status === 'ready' ? finds(doc, load.value).filter((f) => f.decision === null).length : 0;
}

function FindRow({ f, ticked, onTick, canDraw, busy, onDecide }: { f: Find; ticked: boolean; onTick: (on: boolean) => void; canDraw: boolean; busy: boolean; onDecide: (d: FindDecision | null) => void }) {
  return (
    <li className="found-row" data-testid="found-row">
      {canDraw && f.decision === null && (
        <input type="checkbox" checked={ticked} aria-label={`Add ${f.name}`} onChange={(e) => onTick(e.target.checked)} />
      )}
      <div className="found-row__body">
        <div className="found-row__head">
          <span className="found-row__name">{f.name}</span>
          {f.ip !== null && <span className="found-row__addr">{f.ip}</span>}
          {f.mac !== null && <span className="found-row__addr">{f.mac}</span>}
        </div>
        <div className="found-row__from">
          {f.from.map((w) => (
            <span key={w} className="found-chip">
              {FROM_WORDS[w]}
            </span>
          ))}
          {f.port !== null && <span className="found-row__note">adds its cable</span>}
        </div>
        {f.what !== null && <div className="found-row__what">{f.what}</div>}
        <ul className="found-row__seen">
          {f.seen.map((s, n) => (
            <li key={n}>{s}</li>
          ))}
        </ul>
        {canDraw && (
          <div className="found-row__actions">
            {f.decision === null ? (
              <>
                <button type="button" className="btn-small btn-quiet" disabled={busy} onClick={() => onDecide('hidden')}>
                  Hide
                </button>
                <button type="button" className="btn-small btn-quiet" disabled={busy} onClick={() => onDecide('ignored')}>
                  Ignore
                </button>
              </>
            ) : (
              <button type="button" className="btn-small btn-quiet" disabled={busy} onClick={() => onDecide(null)}>
                Bring back
              </button>
            )}
          </div>
        )}
      </div>
    </li>
  );
}

function SourceLine({ organisation, designId, found, canDraw, reload, now }: { organisation: string; designId: string; found: Found; canDraw: boolean; reload: () => void; now: number }) {
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState<string | null>(null);
  const [groups, setGroups] = useState(found.choices.groups.join(', '));
  const chosen = found.choices.source;
  if (found.sources.length === 0) {
    return <p className="ai-muted">No monitoring source is listed. A Steward adds one under Steward › Device reading.</p>;
  }
  const save = async (source: string | null) => {
    setBusy(true);
    setSaid(null);
    try {
      const list = groups
        .split(',')
        .map((g) => g.trim())
        .filter((g) => g !== '');
      await chooseSource(organisation, designId, source, list);
      reload();
    } catch (e) {
      setSaid(words(e));
    } finally {
      setBusy(false);
    }
  };
  const read = async () => {
    setBusy(true);
    setSaid(null);
    try {
      const a = await readSource(organisation, designId);
      if (a.outcome === 'read') {
        const parts = [`Read ${plural(a.hosts, 'host', 'hosts')}.`];
        if (a.missingGroups.length > 0) parts.push(`No group called ${a.missingGroups.join(', ')}.`);
        if (a.incomplete) parts.push('The list was cut at 4,000 hosts: choose host groups.');
        setSaid(parts.join(' '));
      } else setSaid(a.message);
      reload();
    } catch (e) {
      setSaid(words(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="found-source" data-testid="found-source">
      <label className="found-source__field">
        <span>Source</span>
        <select value={chosen ?? ''} disabled={!canDraw || busy} onChange={(e) => void save(e.target.value === '' ? null : e.target.value)}>
          <option value="">None</option>
          {found.sources.map((s) => (
            <option key={s.id} value={s.id}>
              {s.name}
            </option>
          ))}
        </select>
      </label>
      {chosen !== null && (
        <>
          <label className="found-source__field">
            <span>Host groups</span>
            <input
              value={groups}
              placeholder="Every group the token can see"
              disabled={!canDraw || busy}
              onChange={(e) => setGroups(e.target.value)}
              onBlur={() => {
                if (groups.trim() !== found.choices.groups.join(', ')) void save(chosen);
              }}
            />
          </label>
          <div className="found-source__read">
            <span className="ai-muted">{found.hosts !== null && found.hosts.source === chosen ? `Read ${ago(now - found.hosts.readAt)}, ${plural(found.hosts.hosts.length, 'host', 'hosts')}.` : 'Not read yet.'}</span>
            {canDraw && (
              <button type="button" className="btn-small" disabled={busy} onClick={() => void read()}>
                {busy ? 'Reading…' : 'Read now'}
              </button>
            )}
          </div>
        </>
      )}
      {said !== null && (
        <p className="ai-muted" role="status">
          {said}
        </p>
      )}
    </div>
  );
}

export function FoundPanel({ organisation, designId, doc, load, reload, canDraw, actor, onApply, now }: FoundPanelProps): JSX.Element {
  const [unticked, setUnticked] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [fold, setFold] = useState<FindDecision | null>(null);
  const at = now ?? Date.now();
  const list = useMemo(() => (load?.status === 'ready' ? finds(doc, load.value) : []), [doc, load]);

  if (load === null || load.status === 'loading') return <p className="ai-muted">Loading what the reads found…</p>;
  if (load.status === 'refused') return <p className="ai-muted">The Found list is for the organisation's Steward.</p>;
  if (load.status === 'error') {
    return (
      <p className="ai-error" role="alert">
        {load.message}
      </p>
    );
  }
  const found = load.value;
  const open = list.filter((f) => f.decision === null);
  const hidden = list.filter((f) => f.decision === 'hidden');
  const ignored = list.filter((f) => f.decision === 'ignored');
  const ticked = open.filter((f) => !unticked.has(f.key));

  const decide = async (f: Find, d: FindDecision | null) => {
    setBusy(f.key);
    setError(null);
    try {
      await decideFind(organisation, designId, f.key, d);
      reload();
    } catch (e) {
      setError(words(e));
    } finally {
      setBusy(null);
    }
  };
  const tick = (key: string, on: boolean) => {
    const next = new Set(unticked);
    if (on) next.delete(key);
    else next.add(key);
    setUnticked(next);
  };

  return (
    <div className="found" data-testid="found-panel">
      <p className="ai-muted">
        What the reads saw that this design does not have yet.{' '}
        <Info label="Where finds come from">
          Fathom does not scan. A find comes from what was already read: the LLDP neighbours and the MAC and ARP tables of devices
          read here, the hosts of this design&apos;s monitoring source, and the SNMP agents a Steward&apos;s sweep found under
          Steward › Device reading. Add puts the ticked ones on the canvas as sketch devices, with their address, their MAC and, for
          one seen on a switch port, its cable, all in one step you can undo. Hide folds a find away; Ignore keeps it out for good.
          Both can be brought back.
        </Info>
      </p>
      <SourceLine organisation={organisation} designId={designId} found={found} canDraw={canDraw} reload={reload} now={at} />
      {error !== null && (
        <p className="ai-error" role="alert">
          {error}
        </p>
      )}
      {open.length === 0 ? (
        <p className="ai-muted" data-testid="found-empty">
          Nothing new. Read a switch&apos;s MAC and ARP tables, read this design&apos;s source, or ask a Steward to sweep a range.
        </p>
      ) : (
        <>
          <ul className="found-list">
            {open.map((f) => (
              <FindRow key={f.key} f={f} ticked={!unticked.has(f.key)} onTick={(on) => tick(f.key, on)} canDraw={canDraw} busy={busy === f.key} onDecide={(d) => void decide(f, d)} />
            ))}
          </ul>
          {canDraw && (
            <div className="found-add">
              <button
                type="button"
                className="btn-main"
                data-testid="found-add"
                disabled={ticked.length === 0}
                onClick={() => onApply(addFinds(doc, found, new Set(ticked.map((f) => f.key)), actor !== undefined ? { actor } : undefined))}
              >
                Add {plural(ticked.length, 'device', 'devices')}
              </button>
            </div>
          )}
        </>
      )}
      {(hidden.length > 0 || ignored.length > 0) && (
        <div className="found-folds">
          {hidden.length > 0 && (
            <button type="button" className="btn-small btn-quiet" aria-expanded={fold === 'hidden'} onClick={() => setFold(fold === 'hidden' ? null : 'hidden')}>
              Hidden {hidden.length}
            </button>
          )}
          {ignored.length > 0 && (
            <button type="button" className="btn-small btn-quiet" aria-expanded={fold === 'ignored'} onClick={() => setFold(fold === 'ignored' ? null : 'ignored')}>
              Ignored {ignored.length}
            </button>
          )}
        </div>
      )}
      {fold !== null && (
        <ul className="found-list found-list--folded">
          {(fold === 'hidden' ? hidden : ignored).map((f) => (
            <FindRow key={f.key} f={f} ticked={false} onTick={() => {}} canDraw={canDraw} busy={busy === f.key} onDecide={(d) => void decide(f, d)} />
          ))}
        </ul>
      )}
    </div>
  );
}
