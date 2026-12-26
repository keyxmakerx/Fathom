// "Ask AI about this design" (ADR-0109 steps 4 and 5). The question goes to the provider the admin chose, with this
// design at the tiers a Steward chose (the layout always; addresses and notes only where chosen), and the sheet says
// which on every question. Never passwords, captured output or files. The answer is shown as plain text and nothing
// in it is acted on.
import { useCallback, useEffect, useRef, useState } from 'react';

import { askAi, fetchAiAsk, type AiAsk } from '../../api/aiAsk';
import { SkeletonRows } from '../ui/Skeleton';
import { useModal } from '../shell/useModal';
import '../../styles/palette.css';
import './readingEngines.css';

export interface AiAskViewProps {
  state: AiAsk | null;
  problem: string | null;
  question: string;
  onQuestion: (q: string) => void;
  busy: boolean;
  onAsk: () => void;
  /** What the last question came back with. */
  answered: AiAsk | null;
}

const LAYOUT_SENT =
  'names, hostnames, models, platforms, OS and firmware versions and why a device is held back, ports and cables, folder names and labels, maintenance plan titles, windows and steps, “It’s down” issue titles, and spares with their bins and levels';
const ADDRESSES_SENT =
  'IP addresses (including load-balancer addresses and published ports), MAC addresses, VLANs, interface descriptions, management addresses and domain names, container networks, overlay and Wi-Fi networks, public hostnames, and DNS servers and zones';
const NOTES_SENT =
  'documents (runbooks and device pages, in full), shared notes, free-text labels, notes on ports, cables, premises and stores, plan records and what plan steps say before and after, what was typed while doing a plan or answering an issue, and spares’ notes, prices and suppliers';

/** The tiers as a person reads them: "layout", "layout and addresses", "layout, addresses and notes". */
export function tierWords(tiers: string[]): string {
  const t = tiers.length === 0 ? ['layout'] : tiers;
  return t.length === 1 ? t[0] : `${t.slice(0, -1).join(', ')} and ${t[t.length - 1]}`;
}

/** The sheet's body, apart from loading and acting, so it renders on its own. */
export function AiAskView({ state, problem, question, onQuestion, busy, onAsk, answered }: AiAskViewProps) {
  const available = state?.ok === true;
  return (
    <div className="reading-engines__body" data-testid="ai-ask">
      {problem != null && (
        <p className="reading-engines__problem" role="alert">
          {problem}
        </p>
      )}
      {state == null && problem == null && <SkeletonRows label="Checking whether AI is on…" rows={2} />}
      {state != null && !available && (
        <p className="reading-engines__problem" role="status" data-testid="ai-ask-off">
          {state.reason}.
        </p>
      )}
      {available && (
        <>
          <p className="reading-engines__lede" data-testid="ai-ask-sends">
            Your question goes to <strong>{state.sentTo}</strong>, with this design as Fathom lists it at its plainest level:{' '}
            {LAYOUT_SENT}.
            {state.tiers.includes('addresses') && <> A Steward also lets it read the addresses: {ADDRESSES_SENT}.</>}
            {state.tiers.includes('notes') && <> A Steward also lets it read the notes: {NOTES_SENT}.</>} Not sent:{' '}
            {state.tiers.includes('addresses') ? '' : 'IP addresses, '}
            {state.tiers.includes('notes') ? '' : 'free-text notes, '}passwords Fathom recognises, captured output, files, serial numbers or firewall and VPN settings.{' '}
            {state.left} of your questions left today.
          </p>
          <p className="reading-engines__who" data-testid="ai-ask-tiers">
            Going out at: {tierWords(state.tiers)}.
          </p>
          <label className="console__label" htmlFor="ai-ask-question">
            Your question
          </label>
          <textarea
            id="ai-ask-question"
            className="console__input"
            rows={4}
            maxLength={2000}
            value={question}
            onChange={(e) => onQuestion(e.target.value)}
            placeholder="For example: which switches have no uplink?"
          />
          <p className="reading-engines__who">Don’t paste passwords or keys. Fathom refuses the ones it recognises.</p>
          <div className="reading-engines__actions">
            <button type="button" onClick={onAsk} disabled={busy || question.trim() === ''}>
              {busy ? 'Asking…' : 'Ask'}
            </button>
          </div>
        </>
      )}
      {answered != null && (
        <div className="reading-engines__row" data-testid="ai-ask-answer">
          {answered.ok ? (
            <>
              <div className="reading-engines__name">The answer</div>
              <div className="reading-engines__standing" style={{ whiteSpace: 'pre-wrap' }}>
                {answered.answer}
              </div>
              <div className="reading-engines__who" data-testid="ai-ask-answer-tiers">
                This question went out at: {tierWords(answered.tiers)}.
              </div>
              <div className="reading-engines__who">AI can be wrong, and text in a design can steer an answer: anyone who can edit the design can word it that way. Check the answer against the design before you act on it.</div>
            </>
          ) : (
            <p role="alert">{answered.reason}.</p>
          )}
        </div>
      )}
    </div>
  );
}

export interface AiAskSheetProps {
  organisationId: string;
  designId: string;
  onClose: () => void;
}

export function AiAskSheet({ organisationId, designId, onClose }: AiAskSheetProps) {
  const sheetRef = useRef<HTMLDivElement>(null);
  useModal(sheetRef, onClose, { focus: 'container' });
  const [state, setState] = useState<AiAsk | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [question, setQuestion] = useState('');
  const [busy, setBusy] = useState(false);
  const [answered, setAnswered] = useState<AiAsk | null>(null);

  const read = useCallback(async () => {
    try {
      setState(await fetchAiAsk(organisationId, designId));
      setProblem(null);
    } catch (e) {
      setProblem(`Could not check whether AI is on: ${e instanceof Error ? e.message : String(e)}`);
    }
  }, [organisationId, designId]);

  useEffect(() => {
    void read();
  }, [read]);

  const ask = async () => {
    setBusy(true);
    setAnswered(null);
    try {
      const a = await askAi(organisationId, designId, question, state?.tiers ?? ['layout']);
      setAnswered(a);
      if (a.sentTo !== '') setState((s) => (s ? { ...s, left: a.left } : s));
      // What is sent changed while the sheet was open: nothing went out; show what would now.
      if (!a.ok && a.tiers.length > 0 && a.sentTo === '') await read();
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
        aria-label="Ask AI about this design"
        tabIndex={-1}
        onPointerDown={(event) => event.stopPropagation()}
        data-testid="ai-ask-sheet"
      >
        <div className="float-sheet__head">
          <h2 className="float-sheet__title">Ask AI about this design</h2>
          <button type="button" className="float-sheet__close" onClick={onClose}>
            Close
          </button>
        </div>
        <AiAskView
          state={state}
          problem={problem}
          question={question}
          onQuestion={setQuestion}
          busy={busy}
          onAsk={() => void ask()}
          answered={answered}
        />
      </div>
    </div>
  );
}
