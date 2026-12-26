// The "Ask AI about this design" body on its own, for scripts/drive-ai-ask.mjs. `?s=ready|answered|refused|off`.
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';

import './index.css';
import './styles/palette.css';
import './components/engines/readingEngines.css';
import { AiAskView } from './components/engines/AiAskSheet';

const s = new URLSearchParams(location.search).get('s') ?? 'ready';
const on = { ok: true, reason: '', answer: '', sentTo: 'Anthropic at api.anthropic.com, model claude-sonnet-5-6', left: 18 };
const state = s === 'off' ? { ...on, ok: false, reason: 'AI is stopped on this server', sentTo: '' } : on;
const question = s === 'ready' || s === 'off' ? '' : 'Which switches have no uplink?';
const answered =
  s === 'answered'
    ? { ...on, answer: 'In this design, core-sw1 and edge-sw2 each have one link to the router. edge-sw3 has no link drawn, so it has no uplink.\nThe design does not say whether edge-sw3 is meant to be offline.', left: 17 }
    : s === 'refused'
      ? { ...on, ok: false, reason: 'that reads like it holds a password or a key, and Fathom does not send those; take it out and ask again' }
      : null;
createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <div className="float-sheet reading-engines" style={{ position: 'static', margin: '24px auto', maxWidth: 600 }} data-testid="shot">
      <div className="float-sheet__head">
        <h2 className="float-sheet__title">Ask AI about this design</h2>
        <button type="button" className="float-sheet__close">Close</button>
      </div>
      <AiAskView state={state} problem={null} question={question} onQuestion={() => {}} busy={false} onAsk={() => {}} answered={answered} />
    </div>
  </StrictMode>,
);
