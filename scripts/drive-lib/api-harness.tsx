// The API controls on their own, for scripts/drive-api.mjs. `?s=rules-off|rules-on|key|key-off`.
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';

import './index.css';
import './styles/palette.css';
import './components/ai/ai.css';
import { ApiRules } from './components/ai/ApiRules';
import { HowToConnect } from './components/ai/HowToConnect';
import { SITE_DEFAULT_WORK, type AiOverview } from './api/ai';

const s = new URLSearchParams(location.search).get('s') ?? 'rules-off';
const overview = (apiAllowed: boolean): AiOverview => ({
  server: { allowed: true, reason: null, work: SITE_DEFAULT_WORK },
  policy: {
    allowed: true, makers: [], ceiling: ['layout', 'addresses'], maxDays: 90, secondPersonScopes: [], apps: ['claude'], mayChange: false,
    work: SITE_DEFAULT_WORK, ideasOnlyScopes: [], noAiScopes: [], only: [], perMinute: 10, perDay: 300, maxRemovals: 20,
    apiAllowed, apiPerDay: 5000, inAppTiers: [], changedBy: null, changedAt: null, version: 3,
  },
  steward: true, canMake: true, keys: [], deployment: 'D', connector: null,
});
const body =
  s === 'rules-off' || s === 'rules-on' ? (
    <ApiRules apiAllowed={s === 'rules-on'} apiPerDay={5000} onChange={() => {}} />
  ) : (
    <HowToConnect organisationId="o" organisationName="Acme" overview={overview(s === 'key')} folders={[]} origin="https://fathom.example.org" onMade={() => {}} />
  );
createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <div className="ai-org-frame" style={{ maxWidth: 680, margin: '24px auto' }} data-testid="shot">
      {body}
    </div>
  </StrictMode>,
);
