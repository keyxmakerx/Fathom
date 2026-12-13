import { useState, type ReactNode } from 'react';

import type { DesignSummary } from '../../api/designs';
import type { PlanRules } from '../../api/planApprovals';
import type { Place, Scope } from '../../api/scopes';
import { canStewardFor } from '../home/capabilities';
import { EmptyState } from '../ui/EmptyState';
import { EstateImport } from './EstateImport';
import { PLACE_ROLES, placeFormLabel, placeFormsFor, placeRoleLabel, takesRole } from './place';
import { PageHeader } from '../ui/PageHeader';

/** The interface's names for the server's scope kinds (the owner, 2026-09-23). */
const LEVEL: Record<string, string> = { network: 'Site', building: 'Building', rack: 'Closet' };
/** What can be created under each kind (`child_kind_under` on the server). */
const CHILD_LEVEL: Record<string, string | null> = { network: 'building', building: 'closet', rack: null };

export type Loadable<T> = { status: 'loading' } | { status: 'error'; message: string } | { status: 'ready'; value: T };

export interface FoldersPanelProps {
  organisationName: string;
  scopes: Loadable<Scope[]>;
  /** ADR-0054 §3: opens the new-folder form under `parentId`, or at the top when `null`. */
  onCreateScope: (parentId: string | null, parentLabel: string, child: string) => void;
  /** The open new-folder form, if any. */
  scopeForm: ReactNode;
  /** ADR-0074: a steward sets what kind of place a folder is and its role. Absent, the
   * words are shown but cannot be changed here. */
  onSetPlace?: (scopeId: string, place: Place, servedBy?: string | null) => Promise<void>;
  /** ADR-0074 §8: import sites, buildings and racks from a NetBox export. Absent, no button. */
  estate?: {
    organisationId: string;
    designScopeIds: readonly string[];
    onImported: (made: { scopes: Scope[]; designs: DesignSummary[] }) => void;
  };
  /** Sign-off r102: a folder's Steward asks for plans there to be approved before they start.
   * Absent, nothing is shown. */
  planApproval?: {
    rules: PlanRules | null;
    onSet: (scopeId: string, required: boolean) => Promise<void>;
  };
  /** Sign-off d49: a folder's Steward keeps its designs' trail to people who can draw. Absent, nothing is shown. */
  trailReading?: {
    narrowed: ReadonlySet<string> | null;
    onSet: (scopeId: string, on: boolean) => Promise<void>;
  };
}

/** The folder above `scope` whose rule already keeps the trail to people who can draw, if any. */
function trailKeptAbove(scopes: readonly Scope[], scope: Scope, narrowed: ReadonlySet<string>): Scope | null {
  const byId = new Map(scopes.map((s) => [s.scopeId, s]));
  for (let at = scope.parentScopeId ? byId.get(scope.parentScopeId) : undefined; at; at = at.parentScopeId ? byId.get(at.parentScopeId) : undefined) {
    if (narrowed.has(at.scopeId)) return at;
  }
  return null;
}

/** One folder's "hide the Trail panel from view-only readers" switch (sign-off d49). */
function TrailSwitch({ scope, scopes, trailReading }: { scope: Scope; scopes: readonly Scope[]; trailReading: NonNullable<FoldersPanelProps['trailReading']> }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const narrowed = trailReading.narrowed;
  if (narrowed == null) return null;
  const own = narrowed.has(scope.scopeId);
  const above = trailKeptAbove(scopes, scope, narrowed);
  return (
    <span className="home-folders__approval">
      <label title={above && !own ? 'Set on a folder above this one' : undefined}>
        <input
          type="checkbox"
          checked={own || above != null}
          disabled={busy || (above != null && !own)}
          data-testid="folder-trail-reading"
          onChange={(e) => {
            const want = e.currentTarget.checked;
            setBusy(true);
            setError(null);
            trailReading
              .onSet(scope.scopeId, want)
              .catch((err: unknown) => setError(err instanceof Error ? err.message : String(err)))
              .finally(() => setBusy(false));
          }}
        />{' '}
        Hide the Trail panel from view-only readers
      </label>
      {above != null && !own && <span className="home__muted"> (from {above.displayName})</span>}
      {error && (
        <span className="home__error" role="alert">
          {' '}
          {error}
        </span>
      )}
    </span>
  );
}

/** The folder above `scope` that already asks for approval, if any (it reaches every folder inside). */
function askedAbove(scopes: readonly Scope[], scope: Scope, rules: PlanRules): Scope | null {
  const byId = new Map(scopes.map((s) => [s.scopeId, s]));
  for (let at = scope.parentScopeId ? byId.get(scope.parentScopeId) : undefined; at; at = at.parentScopeId ? byId.get(at.parentScopeId) : undefined) {
    if (rules.rules.some((r) => r.required && r.scope === at!.scopeId)) return at;
  }
  return null;
}

/** One folder's "plans need approval" switch, signed with this browser's key when changed. */
function ApprovalSwitch({ scope, scopes, planApproval }: { scope: Scope; scopes: readonly Scope[]; planApproval: NonNullable<FoldersPanelProps['planApproval']> }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const rules = planApproval.rules;
  if (rules == null) return null;
  const own = rules.rules.some((r) => r.required && r.scope === scope.scopeId);
  const whole = rules.rules.some((r) => r.required && r.scope === null);
  const above = whole ? null : askedAbove(scopes, scope, rules);
  const inherited = whole || above != null;
  return (
    <span className="home-folders__approval">
      <label title={inherited ? 'Set on a folder above this one' : undefined}>
        <input
          type="checkbox"
          checked={own || inherited}
          disabled={busy || (inherited && !own)}
          data-testid="folder-plan-approval"
          onChange={(e) => {
            const want = e.currentTarget.checked;
            setBusy(true);
            setError(null);
            planApproval
              .onSet(scope.scopeId, want)
              .catch((err: unknown) => setError(err instanceof Error ? err.message : String(err)))
              .finally(() => setBusy(false));
          }}
        />{' '}
        Plans need approval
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

/** The organisation's folders: Sites, Buildings and Closets, and where to make more. */
export function FoldersPanel({ organisationName, scopes, onCreateScope, scopeForm, onSetPlace, estate, planApproval, trailReading }: FoldersPanelProps) {
  const [editing, setEditing] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  return (
    <section className="home__section">
      <PageHeader
        title="Folders"
        actions={
          <>
            <button type="button" className="btn btn-main" onClick={() => onCreateScope(null, organisationName, 'site')}>
              New site
            </button>
            {estate && !importing && (
              <button type="button" className="btn" onClick={() => setImporting(true)}>
                Import from NetBox
              </button>
            )}
          </>
        }
      />
      <p className="home__muted">
        Sites, Buildings and Closets sort designs, and say who may read, draw or look after them. None is needed to start one.
        Zoomed out, Fathom draws them as a map of your sites, with hubs in a double border.
      </p>
      <details className="home-folders__why">
        <summary>Who sees what</summary>
        <p className="home__muted">
          A folder is also a permission. Access given at a site covers every building, closet and design inside it; access given at
          a closet covers only that closet. Zoomed out, each person sees only the folders they may read, so someone with one closet
          sees that closet and the path to it. Moving a design to another folder changes who can see it, so it needs steward on both.
        </p>
      </details>
      {planApproval && (
        <details className="home-folders__why">
          <summary>Plans that need approval</summary>
          <p className="home__muted">
            Where a folder asks, a maintenance plan in it, or in any folder inside it, starts only once a lead or supervisor of the
            plan’s team, or a Steward of the folder, has approved it as it reads. Any change to the plan afterwards needs approving
            again. Whoever wrote the plan, is assigned it or asked for approval cannot approve it. A Maintenance tech can start one in an
            emergency with a reason; it stays flagged until someone approves it after.
          </p>
        </details>
      )}
      {trailReading && (
        <details className="home-folders__why">
          <summary>Who reads a design’s trail</summary>
          <p className="home__muted">
            Everyone who can read a design reads its trail: who changed what, and when. A folder’s Steward can hide the Trail panel,
            for every design in it and in the folders inside it, from people who can only view. It is hidden, not kept from them: the
            changes the drawing is built from still reach their browser, with who made each one.
          </p>
        </details>
      )}
      {scopeForm}
      {estate && importing && scopes.status === 'ready' && (
        <EstateImport
          organisationId={estate.organisationId}
          scopes={scopes.value}
          designScopeIds={estate.designScopeIds}
          onImported={estate.onImported}
          onClose={() => setImporting(false)}
        />
      )}
      {scopes.status === 'loading' && <p className="home__muted">Loading…</p>}
      {scopes.status === 'error' && <p className="home__error">{scopes.message}</p>}
      {scopes.status === 'ready' && scopes.value.length === 0 && (
        <EmptyState
          title="No folders yet."
          compact
          action={{ label: 'New site', onClick: () => onCreateScope(null, organisationName, 'site') }}
        >
          A site is the first folder. Buildings and closets go inside it.
        </EmptyState>
      )}
      {scopes.status === 'ready' && scopes.value.length > 0 && (
        <ul className="home-folders">
          {scopes.value.map((scope) => {
            const child = CHILD_LEVEL[scope.kind];
            const steward = canStewardFor(scope.capability);
            const formLabel = placeFormLabel(scope.kind, scope.placeForm);
            // "Closet" twice says nothing: the kind shows only where it adds to the level.
            const form = formLabel === LEVEL[scope.kind] ? null : formLabel;
            const role = takesRole(scope.kind) ? placeRoleLabel(scope.placeRole) : null;
            return (
              <li
                key={scope.scopeId}
                className="home-folders__row"
                style={{ paddingLeft: `calc(${Math.max(0, scope.depth - 1)} * var(--s4))` }}
              >
                <span className="home__scope-name">{scope.displayName}</span>
                <span className="home__scope-kind">{LEVEL[scope.kind] ?? scope.kind}</span>
                {form && <span className="home-folders__form">{form}</span>}
                {role && (
                  <span className={`home-folders__role${scope.placeRole === 'hub' ? ' home-folders__role--hub' : ''}`}>{role}</span>
                )}
                {steward && onSetPlace && editing !== scope.scopeId && (
                  <button type="button" className="btn btn-small home-folders__place-btn" onClick={() => setEditing(scope.scopeId)}>
                    {takesRole(scope.kind) ? 'Kind and role' : 'Kind of room'}
                  </button>
                )}
                {steward && planApproval && scopes.status === 'ready' && <ApprovalSwitch scope={scope} scopes={scopes.value} planApproval={planApproval} />}
                {steward && trailReading && scopes.status === 'ready' && <TrailSwitch scope={scope} scopes={scopes.value} trailReading={trailReading} />}
                {steward && child && (
                  <button
                    type="button"
                    className="btn btn-small"
                    onClick={() => onCreateScope(scope.scopeId, scope.displayName, child)}
                  >
                    New {child}
                  </button>
                )}
                {editing === scope.scopeId && onSetPlace && (
                  <PlaceEditor
                    scope={scope}
                    hubs={scopes.value.filter((s) => s.placeRole === 'hub' && s.scopeId !== scope.scopeId && takesRole(s.kind))}
                    onCancel={() => setEditing(null)}
                    onSave={async (place, servedBy) => {
                      await onSetPlace(scope.scopeId, place, servedBy);
                      setEditing(null);
                    }}
                  />
                )}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

export interface PlaceFieldsProps {
  /** The server's kind of the folder: `network`, `building` or `rack`. */
  kind: string;
  place: Place;
  onChange: (place: Place) => void;
  /** Distinguishes the ids of two sets of fields on one page. */
  idPrefix: string;
}

/** ADR-0074's two words as selects, shared by the new-folder form and the row editor. */
export function PlaceFields({ kind, place, onChange, idPrefix }: PlaceFieldsProps) {
  return (
    <>
      <label className="home-folders__place-label" htmlFor={`${idPrefix}-form`}>
        {kind === 'rack' ? 'Kind of room' : 'Kind of place'}
      </label>
      <select
        id={`${idPrefix}-form`}
        className="home-folders__place-select"
        value={place.form ?? ''}
        onChange={(e) => onChange({ ...place, form: e.target.value || null })}
      >
        <option value="">Not said</option>
        {placeFormsFor(kind).map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
      {takesRole(kind) && (
        <>
          <label className="home-folders__place-label" htmlFor={`${idPrefix}-role`}>
            Role
          </label>
          <select
            id={`${idPrefix}-role`}
            className="home-folders__place-select"
            value={place.role ?? ''}
            onChange={(e) => onChange({ ...place, role: e.target.value || null })}
          >
            <option value="">Not said</option>
            {PLACE_ROLES.map((o) => (
              <option key={o.value} value={o.value}>
                {o.label}
              </option>
            ))}
          </select>
        </>
      )}
    </>
  );
}

interface PlaceEditorProps {
  scope: Scope;
  /** The hubs a customer site may fold behind on the overview (ADR-0095 decision 10). */
  hubs: readonly Scope[];
  /** `servedBy` is sent only for a customer site: `undefined` leaves it alone. */
  onSave: (place: Place, servedBy?: string | null) => Promise<void>;
  onCancel: () => void;
}

function PlaceEditor({ scope, hubs, onSave, onCancel }: PlaceEditorProps) {
  const [place, setPlace] = useState<Place>({ form: scope.placeForm ?? null, role: scope.placeRole ?? null });
  const [servedBy, setServedBy] = useState<string>(scope.servedBy ?? '');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return (
    <form
      className="home-folders__place-form"
      onSubmit={(e) => {
        e.preventDefault();
        setBusy(true);
        setError(null);
        onSave(place, place.role === 'customer' ? (servedBy === '' ? null : servedBy) : undefined)
          .catch((err: unknown) => setError(err instanceof Error ? err.message : String(err)))
          .finally(() => setBusy(false));
      }}
    >
      <PlaceFields kind={scope.kind} place={place} onChange={setPlace} idPrefix={`place-${scope.scopeId}`} />
      {place.role === 'customer' && takesRole(scope.kind) && (
        <label className="home-folders__served-by">
          Served by
          <select id={`place-${scope.scopeId}-served-by`} value={servedBy} onChange={(e) => setServedBy(e.target.value)} data-testid="place-served-by">
            <option value="">The hub it has most links to</option>
            {hubs.map((h) => (
              <option key={h.scopeId} value={h.scopeId}>
                {h.displayName}
              </option>
            ))}
          </select>
        </label>
      )}
      <button type="submit" className="btn btn-small" disabled={busy}>
        {busy ? 'Saving…' : 'Save'}
      </button>
      <button type="button" className="btn btn-small" onClick={onCancel} disabled={busy}>
        Cancel
      </button>
      {takesRole(scope.kind) && <p className="home__muted home-folders__place-note">Fathom never decides a hub for you: it is what you set here.</p>}
      {error && <p className="home__error">{error}</p>}
    </form>
  );
}
