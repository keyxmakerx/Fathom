import type { OverwritePart } from '../../document/liveDoc';
import type { LiveStatus } from './useDesignSession';
import './liveNotices.css';
import { CloseButton } from '../ui/NavButtons';

interface Props {
  live: LiveStatus;
  onKeepTheirs: () => void;
  onPutMineBack: (id: string) => void;
  onDismissNote: () => void;
  /** "Restore the rest" (`true`) or "Cancel". */
  onAnswerRestore?: (rest: boolean) => void;
  /** Which notices this draws: the connection's strip under the bar (`down`), everything else (`rest`), or both. */
  part?: 'all' | 'down' | 'rest';
  onRetry?: () => void;
}

/** "<b>Bob changed the serial on <nowrap>core-sw-01</nowrap></b> just after you" */
function Line({ part }: { part: OverwritePart }) {
  return (
    <span className="live-notice__line">
      <b>
        {part.head} on <span className="live-notice__device">{part.on}</span>
      </b>
      {part.tail}
    </span>
  );
}

const cap = (s: string): string => s.charAt(0).toUpperCase() + s.slice(1);

/** Is there anything to show? */
export function hasLiveNotices(live: LiveStatus, part: 'all' | 'down' | 'rest' = 'all'): boolean {
  const down = live.mode !== 'legacy' && live.reconnecting;
  const rest = live.overwrite != null || live.merged != null || live.note != null || live.ask != null;
  return part === 'down' ? down : part === 'rest' ? rest : rest || down;
}

/** What a screen reader is told, once, by the one status region the shell keeps mounted. */
export function announcement(live: LiveStatus): string {
  const out: string[] = [];
  if (live.overwrite != null) out.push(...live.overwrite.lines);
  if (live.merged != null) out.push(live.merged);
  if (live.note != null) out.push(live.note);
  if (live.ask != null) out.push(live.ask);
  if (live.mode !== 'legacy' && live.reconnecting) {
    out.push(live.stuck ? `Reconnecting; your changes are kept. Still trying. ${live.stuck}` : 'Reconnecting; your changes are kept.');
  }
  return out.join('. ');
}

/** The live design's lines (ADR-0063), drawn where they belong: under the field, or the canvas's top right.
 * Not a live region: the shell's own hidden status region carries the announcement, so this can move. */
export function LiveNotices({ live, onKeepTheirs, onPutMineBack, onDismissNote, onAnswerRestore, part = 'all', onRetry }: Props) {
  if (!hasLiveNotices(live, part)) return null;
  const down = live.mode !== 'legacy' && live.reconnecting && part !== 'rest';
  const o = part === 'down' ? null : live.overwrite;
  if (part === 'down') {
    // UI/UX audit 1: a slim strip under the bar that pushes the page down, never over a field. Ink, no colour.
    return (
      <div className="live-strip" data-testid="live-down">
        <span className="live-strip__text">
          Reconnecting; your changes are kept.
          {live.stuck && (
            <>
              {' '}
              <span data-testid="live-stuck">Still trying. {live.stuck}</span>
            </>
          )}
        </span>
        {onRetry != null && (
          <button type="button" className="live-strip__retry" onClick={onRetry}>
            Retry
          </button>
        )}
      </div>
    );
  }
  return (
    <div className="live-notices">
      {live.ask != null && (
        <div className="live-notice live-notice--ink" role="group" aria-label="Restore this version" data-testid="live-restore-ask">
          <span className="live-notice__text">{live.ask}</span>
          <span className="live-notice__buttons">
            <button type="button" className="live-notice__btn" onClick={() => onAnswerRestore?.(true)}>
              Restore the rest
            </button>
            <button type="button" className="live-notice__btn" onClick={() => onAnswerRestore?.(false)}>
              Cancel
            </button>
          </span>
        </div>
      )}
      {o != null && (
        <div className="live-notice live-notice--ink" data-testid="live-overwrite">
          {o.parts.map((part) => (
            <Line key={`${part.head}\n${part.on}`} part={part} />
          ))}
          {o.items.length === 1 ? (
            <>
              <span className="live-notice__mono">{o.items[0].yours}</span>
              <span className="live-notice__buttons">
                <button type="button" className="live-notice__btn" onClick={onKeepTheirs}>
                  {o.keep}
                </button>
                <button type="button" className="live-notice__btn" onClick={() => onPutMineBack(o.items[0].id)}>
                  Put mine back
                </button>
              </span>
            </>
          ) : (
            <>
              {o.items.map((item) => (
                <span className="live-notice__item" key={item.id}>
                  <span className="live-notice__mono">
                    {cap(item.field)}: {item.yours}
                  </span>
                  <button
                    type="button"
                    className="live-notice__btn"
                    aria-label={`Put my ${item.field} back`}
                    onClick={() => onPutMineBack(item.id)}
                  >
                    Put mine back
                  </button>
                </span>
              ))}
              <span className="live-notice__buttons">
                <button type="button" className="live-notice__btn" onClick={onKeepTheirs}>
                  {o.keep}
                </button>
              </span>
            </>
          )}
        </div>
      )}
      {live.merged != null && (
        <span className="live-notice__muted" data-testid="live-merged">
          {live.merged}
        </span>
      )}
      {live.note != null && (
        <div className="live-notice" data-testid="live-note">
          <span className="live-notice__text">{live.note}</span>
          <CloseButton className="live-notice__close" what="this notice" onClick={onDismissNote} />
        </div>
      )}
      {down && (
        <span className="live-notice__muted" data-testid="live-down">
          Reconnecting; your changes are kept.
          {live.stuck && (
            <>
              {' '}
              <span data-testid="live-stuck">Still trying. {live.stuck}</span>
            </>
          )}
        </span>
      )}
    </div>
  );
}
