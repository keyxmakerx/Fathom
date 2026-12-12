// A folder's signed rules on its row (sign-off r102, ADR-0107): plans need approval, clashing work
// can't start, and change freezes. Each change is signed with this browser's key.
import { useState } from 'react';

import type { Freeze, PlanRules, RuleKind } from '../../api/planApprovals';
import { browserZone, freezeWords, inForce, knownZone, wallToUnix } from '../../api/planStops';
import type { Scope } from '../../api/scopes';

export interface FolderRulesProps {
  rules: PlanRules | null;
  onSet: (scopeId: string, kind: Exclude<RuleKind, 'freeze'>, required: boolean) => Promise<void>;
  onFreeze: (scopeId: string, freeze: { from: number; to: number; zone: string; reason: string }) => Promise<void>;
  onEndFreeze: (scopeId: string, freezeId: string) => Promise<void>;
}

const messageOf = (e: unknown): string => (e instanceof Error ? e.message : String(e));

/** The folder above `scope` that already has a rule of `kind` on, if any (it reaches every folder inside). */
function setAbove(scopes: readonly Scope[], scope: Scope, rules: PlanRules, kind: RuleKind): Scope | null {
  const byId = new Map(scopes.map((s) => [s.scopeId, s]));
  for (let at = scope.parentScopeId ? byId.get(scope.parentScopeId) : undefined; at; at = at.parentScopeId ? byId.get(at.parentScopeId) : undefined) {
    const id = at.scopeId;
    if (rules.rules.some((r) => r.kind === kind && r.required && r.scope === id)) return at;
  }
  return null;
}

const SWITCH_WORDS: Record<Exclude<RuleKind, 'freeze'>, { label: string; testId: string }> = {
  approval: { label: 'Plans need approval', testId: 'folder-plan-approval' },
  clash_stop: { label: 'Clashing work can’t start', testId: 'folder-clash-stop' },
};

/** One folder's switch for a rule of `kind`. */
export function RuleSwitch({ scope, scopes, folderRules, kind }: { scope: Scope; scopes: readonly Scope[]; folderRules: FolderRulesProps; kind: Exclude<RuleKind, 'freeze'> }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const rules = folderRules.rules;
  if (rules == null) return null;
  const own = rules.rules.some((r) => r.kind === kind && r.required && r.scope === scope.scopeId);
  const whole = rules.rules.some((r) => r.kind === kind && r.required && r.scope === null);
  const above = whole ? null : setAbove(scopes, scope, rules, kind);
  const inherited = whole || above != null;
  return (
    <span className="home-folders__approval">
      <label title={inherited ? 'Set on a folder above this one' : undefined}>
        <input
          type="checkbox"
          checked={own || inherited}
          disabled={busy || (inherited && !own)}
          data-testid={SWITCH_WORDS[kind].testId}
          onChange={(e) => {
            const want = e.currentTarget.checked;
            setBusy(true);
            setError(null);
            folderRules
              .onSet(scope.scopeId, kind, want)
              .catch((err: unknown) => setError(messageOf(err)))
              .finally(() => setBusy(false));
          }}
        />{' '}
        {SWITCH_WORDS[kind].label}
      </label>
      {inherited && !own && <span className="home__muted"> (from {whole ? 'the whole organisation' : above!.displayName})</span>}
      {error && (
        <span className="home__error" role="alert">
          {' '}
          {error}
        </span>
      )}
    </span>
  );
}

/** The freezes standing on one folder, a way to end each, and a form to set one. */
export function FolderFreezes({ scope, folderRules, onClose }: { scope: Scope; folderRules: FolderRulesProps; onClose: () => void }) {
  const [from, setFrom] = useState('');
  const [to, setTo] = useState('');
  const [zone, setZone] = useState(browserZone);
  const [reason, setReason] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const own: Freeze[] = (folderRules.rules?.freezes ?? []).filter((f) => f.scope === scope.scopeId);
  const now = Math.floor(Date.now() / 1000);
  const run = (what: () => Promise<void>, after?: () => void) => {
    setBusy(true);
    setError(null);
    what()
      .then(after)
      .catch((err: unknown) => setError(messageOf(err)))
      .finally(() => setBusy(false));
  };
  const fromUnix = wallToUnix(from, zone);
  const toUnix = wallToUnix(to, zone);
  const zoneOk = knownZone(zone);
  const ready = fromUnix != null && toUnix != null && toUnix > fromUnix && toUnix > now && zoneOk && reason.trim() !== '';
  const id = `freeze-${scope.scopeId}`;
  return (
    <div className="home-folders__place-form home-folders__freezes" data-testid="folder-freezes">
      {own.length === 0 ? (
        <p className="home__muted home-folders__place-note">No change freeze on {scope.displayName}.</p>
      ) : (
        <ul className="home-folders__freeze-list">
          {own.map((f) => (
            <li key={f.id} data-testid="folder-freeze">
              {inForce(f, now) && <strong>In force · </strong>}
              {freezeWords(f)}{' '}
              <button type="button" className="btn btn-small" disabled={busy} onClick={() => run(() => folderRules.onEndFreeze(scope.scopeId, f.id))}>
                End it
              </button>
            </li>
          ))}
        </ul>
      )}
      <form
        className="home-folders__place-form"
        aria-label={`Set a change freeze on ${scope.displayName}`}
        onSubmit={(e) => {
          e.preventDefault();
          if (!ready) return;
          run(
            () => folderRules.onFreeze(scope.scopeId, { from: fromUnix!, to: toUnix!, zone, reason: reason.trim() }),
            () => {
              setFrom('');
              setTo('');
              setReason('');
            },
          );
        }}
      >
        <label className="home-folders__place-label" htmlFor={`${id}-from`}>
          From
        </label>
        <input id={`${id}-from`} type="datetime-local" value={from} onChange={(e) => setFrom(e.currentTarget.value)} data-testid="freeze-from" />
        <label className="home-folders__place-label" htmlFor={`${id}-to`}>
          To
        </label>
        <input id={`${id}-to`} type="datetime-local" value={to} onChange={(e) => setTo(e.currentTarget.value)} data-testid="freeze-to" />
        <label className="home-folders__place-label" htmlFor={`${id}-zone`}>
          Time zone
        </label>
        <input id={`${id}-zone`} value={zone} size={16} onChange={(e) => setZone(e.currentTarget.value.trim())} aria-invalid={!zoneOk} />
        <label className="home-folders__place-label" htmlFor={`${id}-why`}>
          Why
        </label>
        <input id={`${id}-why`} value={reason} maxLength={500} size={24} placeholder="Holiday freeze" onChange={(e) => setReason(e.currentTarget.value.replace(/[\r\n]+/g, ' '))} data-testid="freeze-reason" />
        <button type="submit" className="btn btn-small btn-main" disabled={busy || !ready} data-testid="freeze-set">
          {busy ? 'Signing…' : 'Set the freeze'}
        </button>
        <button type="button" className="btn btn-small" onClick={onClose} disabled={busy}>
          Close
        </button>
      </form>
      <p className="home__muted home-folders__place-note">
        While it is in force no plan in {scope.displayName}, or in a folder inside it, can start, except as an emergency. Times are read in the zone given; for sites in other zones, set one freeze per zone.
      </p>
      {error && <p className="home__error">{error}</p>}
    </div>
  );
}
