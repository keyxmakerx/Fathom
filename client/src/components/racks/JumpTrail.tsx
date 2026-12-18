// The one Back, first in the tool row: "← BACK", with a small ▾ beside it that unfolds a tree of where you are
// inside the design (design, rack, device, port...). Where it goes is in its tooltip. It stays out of the way:
// nothing shows until there is somewhere to go back to. Then the row opens to make room for it, and closes up
// behind it when it goes, so the tools beside it slide along and never jump (sign-off r147). There is no Forward
// button; Alt+Right and the mouse's forward button still go forward (`useJumpBack.ts`).

import { useCallback, useEffect, useId, useRef, useState, type CSSProperties, type KeyboardEvent } from 'react';

import '../../styles/canvas-aids.css';

import { useGhostRef } from '../shell/ghost';
import { hint } from '../shell/hints';
import { TOOL_HINT } from '../shell/hintWords';
import { shortcutText } from '../shell/shortcuts';
import { canGoBack, type Trail } from './jumpBack';
import { KEEP_TOP, foldTrail, kindWord, nextFocus, type Level } from './jumpTree';
import { BackButton } from '../ui/NavButtons';

export interface JumpTrailProps {
  trail: Trail;
  backLabel: string | null;
  onBack: () => void;
  /** Where you are inside the design, outermost first; the last is "you are here". */
  levels: readonly Level[];
  /** A line of the tree was chosen. */
  onGo: (level: Level) => void;
  /** Starts unfolded (for tests and pictures). */
  defaultOpen?: boolean;
}

/** True when a press landed on the empty canvas itself (React Flow's pane), not on something drawn on it. */
export function isEmptyCanvas(target: EventTarget | null): boolean {
  const el = target as Element | null;
  if (el == null || typeof el.closest !== 'function') return false;
  return el.closest('.react-flow__pane') != null && el.closest('.react-flow__node, .react-flow__edge') == null;
}

/** Lets the press that is folding the tree do only that: the click it ends in is stopped before the canvas
 * hears it, so the selection is left as it was. Only this one click; the listener is gone a moment after
 * the button comes up whether or not a click followed (a drag does not make one). */
export function swallowNextClick(doc: Pick<Document, 'addEventListener' | 'removeEventListener'> = document): void {
  const stop = (e: Event) => e.stopPropagation();
  const remove = () => {
    doc.removeEventListener('click', stop, { capture: true });
    doc.removeEventListener('pointerup', onUp, { capture: true });
    doc.removeEventListener('pointercancel', onUp, { capture: true });
  };
  const onUp = () => {
    globalThis.setTimeout(remove, 0);
  };
  doc.addEventListener('click', stop, { capture: true, once: true });
  doc.addEventListener('pointerup', onUp, { capture: true });
  doc.addEventListener('pointercancel', onUp, { capture: true });
}

export function JumpTrail({ trail, backLabel, onBack, levels, onGo, defaultOpen = false }: JumpTrailProps) {
  const hasTree = levels.length > 1;
  // r30-device: Back shows only once you are deeper than the design itself. At the top the breadcrumb is the
  // way around, and a reload that lands on the top has no stale "Back to" left over.
  const canBack = canGoBack(trail) && backLabel != null && hasTree;
  const [open, setOpen] = useState(defaultOpen);
  const [expanded, setExpanded] = useState(false);
  const rootRef = useRef<HTMLElement>(null);
  // Gone, it leaves a still copy that the row closes up behind (`ghost.ts`).
  const navRef = useGhostRef(rootRef);
  const toggleRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLOListElement>(null);
  const listId = useId();
  const shown = open && hasTree;

  const close = useCallback((refocus: boolean) => {
    setOpen(false);
    setExpanded(false);
    if (refocus) toggleRef.current?.focus();
  }, []);

  // Esc and a click anywhere outside fold it. A click on the empty canvas only folds it: the selection stays,
  // and the next click there behaves as usual.
  useEffect(() => {
    if (!shown) return undefined;
    const onDown = (e: PointerEvent) => {
      if (e.target instanceof Node && rootRef.current?.contains(e.target)) return;
      close(false);
      if (isEmptyCanvas(e.target)) swallowNextClick();
    };
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented) return;
      e.preventDefault();
      close(true);
    };
    document.addEventListener('pointerdown', onDown, true);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('pointerdown', onDown, true);
      document.removeEventListener('keydown', onKey);
    };
  }, [shown, close]);

  // Opening puts focus on the line you are at, so the arrow keys work straight away.
  useEffect(() => {
    if (!shown || defaultOpen) return;
    listRef.current?.querySelector<HTMLButtonElement>('[aria-current="location"]')?.focus();
  }, [shown, defaultOpen]);

  // Unfolding the middle keeps focus where the fold was.
  useEffect(() => {
    if (expanded) listRef.current?.querySelectorAll<HTMLButtonElement>('button')[KEEP_TOP]?.focus();
  }, [expanded]);

  // Sign-off ui-r1-rules, "a stable tool row": with nowhere to go back to, Back keeps its place, faded, so the tools
  // beside it never move.
  if (!canBack) {
    return (
      <nav className="jump-trail jump-trail--idle" aria-hidden="true" data-print-omit="">
        <div className="jump-trail__bar">
          <BackButton className="jump-trail__nav" disabled tabIndex={-1} title="Nothing to go back to yet" />
          <button type="button" className="jump-trail__nav jump-trail__nav--icon" disabled tabIndex={-1}>
            <span aria-hidden="true">▾</span>
          </button>
        </div>
      </nav>
    );
  }

  const lines = foldTrail(levels, expanded);
  const onListKey = (e: KeyboardEvent<HTMLOListElement>) => {
    const items = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('button:not([disabled])'));
    const to = nextFocus(items.length, items.indexOf(document.activeElement as HTMLButtonElement), e.key);
    if (to == null) return;
    e.preventDefault();
    items[to]?.focus();
  };

  return (
    <nav className="jump-trail" aria-label="Back and where you are" data-print-omit="" ref={navRef}>
      <div className="jump-trail__bar">
        {canBack && (
          <BackButton className="jump-trail__nav" onClick={onBack} {...hint('Back', `Go back to ${backLabel}.`, shortcutText('go-back'))} title={`Back to ${backLabel} (${shortcutText('go-back')})`} testId="jump-back" />
        )}
        {hasTree && (
          <button
            type="button"
            ref={toggleRef}
            className="jump-trail__nav jump-trail__nav--icon"
            aria-expanded={shown}
            aria-controls={shown ? listId : undefined}
            aria-label="Where you are in this design"
            {...hint('Where you are', TOOL_HINT.where)}
            title="Where you are in this design"
            onClick={() => (shown ? close(false) : setOpen(true))}
            data-testid="jump-tree-toggle"
          >
            <span aria-hidden="true">▾</span>
          </button>
        )}
      </div>
      {shown && (
        <ol className="jump-tree" id={listId} ref={listRef} aria-label="Where you are in this design" onKeyDown={onListKey} data-testid="jump-tree">
          {lines.map((line) => {
            if (line.type === 'fold') {
              return (
                <li key="fold" className="jump-tree__item" style={{ '--depth': 2 } as CSSProperties}>
                  <button type="button" className="jump-tree__line jump-tree__line--fold" aria-expanded={false} onClick={() => setExpanded(true)} data-testid="jump-tree-fold">
                    <span aria-hidden="true">⋯</span> {line.hidden.length} more
                  </button>
                </li>
              );
            }
            const here = line.index === levels.length - 1;
            const { level } = line;
            return (
              <li key={level.key} className="jump-tree__item" style={{ '--depth': line.index } as CSSProperties}>
                <button
                  type="button"
                  className="jump-tree__line"
                  aria-current={here ? 'location' : undefined}
                  disabled={level.target == null}
                  onClick={() => {
                    close(true);
                    if (!here) onGo(level);
                  }}
                  data-testid="jump-tree-line"
                >
                  <span className="jump-tree__name">{level.name}</span>
                  <span className="jump-tree__kind">{kindWord(level.kind)}</span>
                  {here && <span className="jump-tree__here">you are here</span>}
                </button>
              </li>
            );
          })}
        </ol>
      )}
    </nav>
  );
}
