// What Fathom's own AI may read beyond the layout (ADR-0109 step 5). A Steward ticks addresses and/or
// notes; each is within the organisation's ceiling above, saved on its own, filed in the organisation's
// history, and applies from the next question. Nothing is kept between questions.
import { useState } from "react";
import { setInAppTiers, type AiPolicy, type Tier } from "../../api/ai";
import { TIER_WORDS } from "./parts";

const EXTRA: Tier[] = ["addresses", "notes"];

export function InAppTiers({
  organisationId,
  policy,
  onSaved,
  onError,
}: {
  organisationId: string;
  policy: AiPolicy;
  onSaved: () => void;
  onError: (message: string) => void;
}) {
  // Only the tiers shown (within the ceiling) are held and sent.
  const shown = EXTRA.filter((t) => policy.ceiling.includes(t));
  const [chosen, setChosen] = useState<Tier[]>(policy.inAppTiers.filter((t) => shown.includes(t)));
  const [busy, setBusy] = useState(false);
  const changed = shown.some((t) => chosen.includes(t) !== policy.inAppTiers.includes(t));

  async function save() {
    setBusy(true);
    try {
      await setInAppTiers(organisationId, chosen.filter((t) => shown.includes(t)), policy.version);
      onSaved();
    } catch (e) {
      onError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="ai-rule" data-testid="in-app-tiers">
      <h3 className="ai-rule__head">What Fathom’s own AI reads</h3>
      <p className="ai-muted">
        Fathom’s own AI always reads the layout. Tick more only if you want it to see more when someone asks it about a
        design. Each question shows which of these it went out with. Turning one off applies to the next question.
      </p>
      <div className="ai-ticks">
        {EXTRA.map((t) => {
          const allowed = policy.ceiling.includes(t);
          return (
            <label key={t} className="ai-tick">
              <input
                type="checkbox"
                checked={allowed && chosen.includes(t)}
                disabled={!allowed || busy}
                onChange={(e) => setChosen(e.target.checked ? [...chosen, t] : chosen.filter((c) => c !== t))}
              />
              <span>
                {TIER_WORDS[t]}
                {!allowed && <span className="ai-tick__why"> · above the most any connection may see; raise that first</span>}
              </span>
            </label>
          );
        })}
      </div>
      <div className="ai-actions">
        <button type="button" onClick={() => void save()} disabled={!changed || busy}>
          {busy ? "Saving…" : "Save what Fathom’s own AI reads"}
        </button>
      </div>
    </section>
  );
}
