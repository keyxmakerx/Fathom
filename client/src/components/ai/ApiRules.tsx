// The Steward's rules for scripts that use the API (ADR-0116): off until ticked, and a daily ceiling for each key.

import { MAX_API_PER_DAY } from '../../api/ai';

export function ApiRules({
  apiAllowed,
  apiPerDay,
  onChange,
}: {
  apiAllowed: boolean;
  apiPerDay: number;
  onChange: (change: { apiAllowed?: boolean; apiPerDay?: number }) => void;
}) {
  return (
    <section className="ai-rule" data-testid="ai-api-rules">
      <h3 className="ai-rule__head">Scripts and the API</h3>
      <label className="ai-tick">
        <input type="checkbox" data-testid="ai-policy-api-allowed" checked={apiAllowed} onChange={(e) => onChange({ apiAllowed: e.target.checked })} />
        <span>Let people make keys for scripts that use the API</span>
      </label>
      <p className="ai-muted">
        Off until you turn it on, whatever AI is set to. A script key reads and proposes through the same folders, levels and limits as an AI app; a
        person accepts every change. The server’s operator has a switch too.
      </p>
      {apiAllowed && (
        <label className="ai-limit">
          <span>Requests a day for each key</span>
          <input
            type="number"
            className="ai-input ai-input--num"
            data-testid="ai-policy-apiPerDay"
            min={1}
            max={MAX_API_PER_DAY}
            value={apiPerDay}
            onChange={(e) => {
              const n = Math.round(Number(e.target.value));
              if (Number.isFinite(n)) onChange({ apiPerDay: Math.min(MAX_API_PER_DAY, Math.max(1, n)) });
            }}
          />
          <span className="ai-tick__why">at most {MAX_API_PER_DAY}</span>
        </label>
      )}
    </section>
  );
}
