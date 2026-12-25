// The "Keep this design from AI" body on its own, for scripts/drive-ai-block.mjs. `?s=open|kept|kept-steward`.
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';

import './index.css';
import './styles/palette.css';
import './components/engines/readingEngines.css';
import { AiBlockView } from './components/engines/AiBlockSheet';

const s = new URLSearchParams(location.search).get('s') ?? 'open';
const state = { blocked: s !== 'open', mayClear: s === 'kept-steward' };
createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <div className="float-sheet reading-engines" style={{ position: 'static', margin: '24px auto', maxWidth: 560 }} data-testid="shot">
      <div className="float-sheet__head">
        <h2 className="float-sheet__title">Keep this design from AI</h2>
        <button type="button" className="float-sheet__close">Close</button>
      </div>
      <AiBlockView state={state} problem={null} busy={false} onSet={() => {}} />
    </div>
  </StrictMode>,
);
