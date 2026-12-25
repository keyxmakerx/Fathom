// "Keep this design from AI" (ADR-0109 decision 4). A marked design is not read for any AI: not by a connected app
// and not by Fathom's own. Anyone who can draw on it may mark it; only a Steward lets AI read it again.
import { useCallback, useEffect, useRef, useState } from 'react';

import { fetchAiBlock, setAiBlock, type AiBlock } from '../../api/aiBlock';
import { SkeletonRows } from '../ui/Skeleton';
import { useModal } from '../shell/useModal';
import '../../styles/palette.css';
import './readingEngines.css';

export interface AiBlockViewProps {
  state: AiBlock | null;
  problem: string | null;
  busy: boolean;
  onSet: (blocked: boolean) => void;
}

/** The sheet's body, apart from loading and acting, so it renders on its own. */
export function AiBlockView({ state, problem, busy, onSet }: AiBlockViewProps) {
  return (
    <div className="reading-engines__body" data-testid="ai-block">
      <p className="reading-engines__lede">
        A design kept from AI is not read for any AI: not by an app you have connected (Claude, for example), and not by Fathom's own. It is
        left out of the lists an AI is shown and reads as if it were not there. It keeps the design from AI, not from
        people: a view link to it still works. Anyone who can draw on it can keep it
        from AI. Only a Steward can let AI read it again.
      </p>
      {problem != null && (
        <p className="reading-engines__problem" role="alert">
          {problem}
        </p>
      )}
      {state == null && problem == null && <SkeletonRows label="Reading the setting…" rows={2} />}
      {state != null && (
        <div className="reading-engines__row" data-testid="ai-block-state">
          <div className="reading-engines__name">{state.blocked ? 'Kept from AI' : 'Open to AI, as your Steward allows'}</div>
          <div className="reading-engines__standing">
            {state.blocked
              ? 'No AI reads this design. Orders in this organisation are also kept from AI while any design is.'
              : 'AI reads this design only as far as the AI settings and each person’s access allow.'}
          </div>
          <div className="reading-engines__actions">
            {!state.blocked && (
              <button type="button" onClick={() => onSet(true)} disabled={busy}>
                {busy ? 'Saving…' : 'Keep this design from AI'}
              </button>
            )}
            {state.blocked && state.mayClear && (
              <button type="button" onClick={() => onSet(false)} disabled={busy}>
                {busy ? 'Saving…' : 'Let AI read this design'}
              </button>
            )}
            {state.blocked && !state.mayClear && (
              <div className="reading-engines__who">A Steward can let AI read this design again.</div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

export interface AiBlockSheetProps {
  organisationId: string;
  designId: string;
  onClose: () => void;
}

export function AiBlockSheet({ organisationId, designId, onClose }: AiBlockSheetProps) {
  const sheetRef = useRef<HTMLDivElement>(null);
  useModal(sheetRef, onClose, { focus: 'container' });
  const [state, setState] = useState<AiBlock | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const read = useCallback(async () => {
    try {
      setState(await fetchAiBlock(organisationId, designId));
      setProblem(null);
    } catch (e) {
      setProblem(`The setting could not be read: ${e instanceof Error ? e.message : String(e)}`);
    }
  }, [organisationId, designId]);

  useEffect(() => {
    void read();
  }, [read]);

  const set = async (blocked: boolean) => {
    setBusy(true);
    try {
      setState(await setAiBlock(organisationId, designId, blocked));
      setProblem(null);
    } catch (e) {
      setProblem(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="float-scrim" onPointerDown={onClose}>
      <div
        ref={sheetRef}
        className="float-sheet reading-engines"
        role="dialog"
        aria-modal="true"
        aria-label="Keep this design from AI"
        tabIndex={-1}
        onPointerDown={(event) => event.stopPropagation()}
        data-testid="ai-block-sheet"
      >
        <div className="float-sheet__head">
          <h2 className="float-sheet__title">Keep this design from AI</h2>
          <button type="button" className="float-sheet__close" onClick={onClose}>
            Close
          </button>
        </div>
        <AiBlockView state={state} problem={problem} busy={busy} onSet={(b) => void set(b)} />
      </div>
    </div>
  );
}
