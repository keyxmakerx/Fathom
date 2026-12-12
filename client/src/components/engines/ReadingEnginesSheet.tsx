// Reading engines (ADR-0044 Rule 4, second half): which version of each engine this design reads and redacts a
// pasted config with. A design is pinned to the version its first paste read with, so installing a newer engine
// never quietly changes what a design means; a Steward moves it to the newer one here, seeing what would change.
// A pin never holds back redaction: when a newer version destroys a secret the pinned one does not, the design is
// served the newer one, and this says why.
import { useCallback, useEffect, useRef, useState } from 'react';

import { fetchDesignEngines, pinEngine, type DesignEngine, type DesignEngines } from '../../api/engines';
import { EmptyState } from '../ui/EmptyState';
import { SkeletonRows } from '../ui/Skeleton';
import { useModal } from '../shell/useModal';
import '../../styles/palette.css';
import './readingEngines.css';

export interface ReadingEnginesProps {
  organisationId: string;
  designId: string;
  onClose: () => void;
  /** A Steward chose another version: the design's engine boots again with it. */
  onChanged: () => void;
  /** For tests and screenshots: the page as the server would answer it. */
  load?: () => Promise<DesignEngines>;
  choose?: (engine: string, version: number) => Promise<unknown>;
}

function when(unix: number | null): string {
  return unix == null
    ? ''
    : new Date(unix * 1000).toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' });
}

function plural(n: number, one: string, many: string): string {
  return `${n} ${n === 1 ? one : many}`;
}

/** What one engine's row says about the version this design reads with. */
export function standing(e: DesignEngine): string {
  if (e.moved != null)
    return `Reads with version ${e.version}, the newest. It read with version ${e.pinned} before: ${e.moved}.`;
  if (e.held) return `Reads with version ${e.version}. Version ${e.newest} is installed.`;
  if (e.pinned == null)
    return `Version ${e.version}. Not pinned yet: the first paste read with it keeps this design on it.`;
  return `Reads with version ${e.version}, the newest.`;
}

function Changes({ e }: { e: DesignEngine }) {
  const offer = e.offer;
  if (offer == null) return null;
  const { readsMore, readsFewer } = offer;
  if (readsMore.count === 0 && readsFewer.count === 0) {
    return (
      <p className="reading-engines__changes">
        Version {e.newest} reads the same statements. It differs in how it reads them.
      </p>
    );
  }
  return (
    <div className="reading-engines__changes">
      <p>
        Version {e.newest} reads {plural(readsMore.count, 'kind of statement', 'kinds of statement')} this one does not
        {readsFewer.count > 0 ? `, and no longer reads ${readsFewer.count}` : ''}. It destroys every secret this one
        does.
      </p>
      {[
        { label: 'Reads as well', side: readsMore },
        { label: 'No longer reads', side: readsFewer },
      ]
        .filter((x) => x.side.count > 0)
        .map((x) => (
          <details key={x.label} className="reading-engines__list">
            <summary>
              {x.label} ({x.side.count})
            </summary>
            <ul>
              {x.side.named.map((n) => (
                <li key={n}>
                  <code>{n}</code>
                </li>
              ))}
              {x.side.count > x.side.named.length && <li>and {x.side.count - x.side.named.length} more</li>}
            </ul>
          </details>
        ))}
    </div>
  );
}

export interface ReadingEnginesViewProps {
  page: DesignEngines | null;
  problem: string | null;
  /** The engine being moved, while it is. */
  busy: string | null;
  onMove: (e: DesignEngine) => void;
}

/** The sheet's body, apart from loading and acting, so it renders on its own. */
export function ReadingEnginesView({ page, problem, busy, onMove }: ReadingEnginesViewProps) {
  return (
    <div className="reading-engines__body">
      <p className="reading-engines__lede">
        A pasted config is read and redacted with one version of its engine. This design keeps the version its first
        paste read with, so a newer engine never changes what it means without a Steward choosing it.
      </p>
      {problem != null && (
        <p className="reading-engines__problem" role="alert">
          {problem}
        </p>
      )}
      {page == null && problem == null && <SkeletonRows label="Reading the engines…" rows={3} />}
      {page != null && page.engines.length === 0 && (
        <EmptyState title="No engines are in use" compact>
          Pastes are read with Fathom's own dictionaries.
        </EmptyState>
      )}
      {page != null && page.engines.length > 0 && (
        <ul className="reading-engines__rows">
          {page.engines.map((e) => (
            <li
              key={e.engine}
              className={e.held ? 'reading-engines__row reading-engines__row--held' : 'reading-engines__row'}
              data-testid={`reading-engine-${e.engine}`}
            >
              <div className="reading-engines__name">{e.name}</div>
              <div className="reading-engines__standing">{standing(e)}</div>
              {e.pinnedBy != null && e.pinnedBy !== '' && (
                <div className="reading-engines__who">
                  Set by {e.pinnedBy}
                  {e.pinnedAtUnix != null ? `, ${when(e.pinnedAtUnix)}` : ''}
                </div>
              )}
              {e.held && <Changes e={e} />}
              {e.held &&
                (page.steward ? (
                  <div className="reading-engines__actions">
                    <button type="button" onClick={() => onMove(e)} disabled={busy != null}>
                      {busy === e.engine ? 'Moving…' : `Read with version ${e.newest}`}
                    </button>
                  </div>
                ) : (
                  <div className="reading-engines__who">A Steward can move this design to version {e.newest}.</div>
                ))}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export function ReadingEnginesSheet({
  organisationId,
  designId,
  onClose,
  onChanged,
  load,
  choose,
}: ReadingEnginesProps) {
  const sheetRef = useRef<HTMLDivElement>(null);
  useModal(sheetRef, onClose, { focus: 'container' });
  const [page, setPage] = useState<DesignEngines | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const read = useCallback(async () => {
    try {
      setPage(await (load ?? (() => fetchDesignEngines(organisationId, designId)))());
      setProblem(null);
    } catch (e) {
      setProblem(`The engines could not be read: ${e instanceof Error ? e.message : String(e)}`);
    }
  }, [load, organisationId, designId]);

  useEffect(() => {
    void read();
  }, [read]);

  const move = async (e: DesignEngine) => {
    setBusy(e.engine);
    try {
      await (
        choose ?? ((engine: string, version: number) => pinEngine(organisationId, designId, engine, version, 'choose'))
      )(e.engine, e.newest);
      onChanged();
      await read();
    } catch (err) {
      setProblem(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="float-scrim" onPointerDown={onClose}>
      <div
        ref={sheetRef}
        className="float-sheet reading-engines"
        role="dialog"
        aria-modal="true"
        aria-label="Reading engines"
        tabIndex={-1}
        onPointerDown={(event) => event.stopPropagation()}
        data-testid="reading-engines"
      >
        <div className="float-sheet__head">
          <h2 className="float-sheet__title">Reading engines</h2>
          <button type="button" className="float-sheet__close" onClick={onClose}>
            Close
          </button>
        </div>
        <ReadingEnginesView page={page} problem={problem} busy={busy} onMove={(e) => void move(e)} />
      </div>
    </div>
  );
}

/** The paste card's one line about the version a paste was read with, when there is something to say: the design
 * reads with an older version on purpose, or its pinned version is no longer served. */
export function readingLine(
  dictionaries: readonly { platform: string; engine?: string; floor?: boolean }[],
  design: DesignEngines | null,
  platform: string,
): string | null {
  const dict = dictionaries.find((d) => d.platform === platform);
  if (dict == null || dict.floor === true || dict.engine == null || design == null) return null;
  const e = design.engines.find((x) => x.engine === dict.engine);
  if (e == null) return null;
  if (e.held)
    return `Read with ${e.name} version ${e.version}, the version this design keeps. Version ${e.newest} is installed: see Reading engines.`;
  if (e.moved != null && e.pinned != null)
    return `Read with ${e.name} version ${e.version}. This design read with version ${e.pinned} before, and moves to ${e.version} with this paste: ${e.moved}.`;
  return null;
}
