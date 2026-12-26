// Who can see purchases (ADR-0111 decision 2): a root Steward's. Every change here, taking
// access away included, is signed in this browser (`api/purchaseGrants.ts`).

import { useCallback, useEffect, useState, type FormEvent } from 'react';

import { fetchGrants, signPurchaseGrant, type Grant, type GrantChoice, type SubjectSort } from '../../api/purchaseGrants';
import type { Level } from '../../api/purchases';
import { fetchTeams, type Teams } from '../../api/teams';
import { getSession } from '../../state/sessionState';
import { dateTimeLabel } from '../organisation/model';
import { BackButton } from '../ui/NavButtons';
import { Confirm } from './Confirm';
import { dayWords, endOfDay, endWords, isoDay, levelWords } from './model';
import { refusalWords, Words } from './problems';

export interface AccessViewProps {
  grants: Grant[];
  teams: Teams;
  me: string;
  busy: boolean;
  error: string | null;
  notice: string | null;
  onBack: () => void;
  onSign: (choice: GrantChoice, done: string) => void;
  /** Which subject's form a test draws open. */
  start?: { sort: SubjectSort; subject: string };
}

export function AccessView({ grants, teams, me, busy, error, notice, onBack, onSign, start }: AccessViewProps) {
  const [giving, setGiving] = useState<{ sort: SubjectSort; subject: string } | null>(start ?? null);
  const [taking, setTaking] = useState<Grant | null>(null);
  const names = new Map(teams.people.map((p) => [p.account, p.name]));
  const who = (account: string) => (account === me ? 'you' : (names.get(account) ?? 'someone who has left'));
  const rows = [...grants].sort((a, b) => a.name.localeCompare(b.name));
  return (
    <section className="org-page" data-testid="purchase-access">
      <header className="page-head">
        <div className="page-head__row">
          <BackButton to="Purchases" onClick={onBack} />
          <h2 className="page-head__title">Who can see purchases</h2>
          <div className="page-head__actions">
            <button type="button" className="btn btn-main" onClick={() => setGiving({ sort: 'person', subject: '' })}>
              Give access
            </button>
          </div>
        </div>
      </header>
      <p className="org-note">
        Receive: see purchases and record what arrives, with no prices. Read: also see prices and order files. Edit: also create and change them. Stewards of the whole organisation can edit without
        being listed, and taking access away here does not change that.
      </p>
      {notice && (
        <p className="org-note" role="status">
          {notice}
        </p>
      )}
      <Words text={error} />
      {giving !== null && (
        <GiveAccess
          key={`${giving.sort}:${giving.subject}`}
          teams={teams}
          grants={grants}
          busy={busy}
          start={giving}
          onCancel={() => setGiving(null)}
          onSign={(choice, done) => {
            setGiving(null);
            onSign(choice, done);
          }}
        />
      )}
      {rows.length === 0 ? (
        <p className="home__muted">Nobody has been given access.</p>
      ) : (
        <table className="org-table purchase-table purchase-table--access">
          <thead>
            <tr>
              <th>Who</th>
              <th>Access</th>
              <th>Signed by</th>
              <th>When</th>
              <th>Until</th>
              <th aria-label="Change" />
            </tr>
          </thead>
          <tbody>
            {rows.map((g) => {
              const uncovered = g.members.filter((m) => !m.covered);
              const gives = g.level.length > 0;
              return (
                <tr key={`${g.sort}:${g.subject}`} data-testid="grant-row">
                  <td className="purchase__a-who">
                    <strong>{g.name || 'Someone who has left'}</strong>
                    {g.sort === 'team' && <span className="org-tag">team</span>}
                    {gives && g.counts && !g.ended && uncovered.length > 0 && (
                      <div className="org-sub">
                        Not covered: {uncovered.map((m) => m.name).join(', ')}. Added after this was signed; they have the team’s folders, not Purchases.{' '}
                        <button
                          type="button"
                          className="org-link"
                          disabled={busy}
                          onClick={() =>
                            onSign(
                              { subject: g.subject, sort: 'team', level: g.level, ends: g.ends, covers: g.members.map((m) => m.act) },
                              `Signed. Everyone in ${g.name} now is covered.`,
                            )
                          }
                        >
                          Sign again to include them
                        </button>
                      </div>
                    )}
                  </td>
                  <td data-label="Access">
                    {levelWords(g.level)}
                    {gives && !g.counts && <span className="org-tag">does not count</span>}
                    {gives && g.ended && <span className="org-tag">ended</span>}
                  </td>
                  <td data-label="Signed by">{who(g.signedBy)}</td>
                  <td data-label="When">{dateTimeLabel(g.at)}</td>
                  <td data-label="Until">{g.ends === 0 ? (gives ? 'No end' : '') : endWords(g.ends)}</td>
                  <td className="purchase__a-actions">
                    <button type="button" className="btn btn-small" disabled={busy} onClick={() => setGiving({ sort: g.sort, subject: g.subject })}>
                      Change
                    </button>
                    {gives && (
                      <button type="button" className="btn btn-small btn-danger" disabled={busy} onClick={() => setTaking(g)}>
                        Take away
                      </button>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      {taking && (
        <Confirm
          title={`Take access to Purchases away from ${taking.name}?`}
          yes="Sign and take away"
          danger
          busy={busy}
          onNo={() => setTaking(null)}
          onYes={() => {
            const g = taking;
            setTaking(null);
            onSign({ subject: g.subject, sort: g.sort, level: [], ends: 0, covers: [] }, `Signed. ${g.name} has no access from this now.`);
          }}
        >
          <p>{taking.sort === 'person' ? 'They lose it at once, and no team gives it back to them.' : 'Its members lose what the team gave them at once. Access given to a person stays.'}</p>
        </Confirm>
      )}
    </section>
  );
}

function GiveAccess({
  teams,
  grants,
  busy,
  start,
  onCancel,
  onSign,
}: {
  teams: Teams;
  grants: Grant[];
  busy: boolean;
  start: { sort: SubjectSort; subject: string };
  onCancel: () => void;
  onSign: (choice: GrantChoice, done: string) => void;
}) {
  const current = (sort: SubjectSort, subject: string) => grants.find((g) => g.sort === sort && g.subject === subject);
  const [sort, setSort] = useState<SubjectSort>(start.sort);
  const [subject, setSubject] = useState(start.subject);
  const [level, setLevel] = useState<Level[]>(current(start.sort, start.subject)?.level ?? []);
  const was = current(start.sort, start.subject);
  const [until, setUntil] = useState(was && was.ends !== 0 && !was.ended ? isoDay(was.ends - 1) : '');
  const team = teams.teams.find((t) => t.id === subject);
  const name = sort === 'team' ? (team?.name ?? '') : (teams.people.find((p) => p.account === subject)?.name ?? '');
  // A team holds Receive and nothing else.
  const given: Level[] = sort === 'team' ? ['receive'] : level;
  const nothing = given.length === 0;
  const ends = nothing || until === '' ? 0 : endOfDay(until);
  const past = ends !== 0 && ends <= Date.now() / 1000;
  const pick = (next: string) => {
    setSubject(next);
    setLevel(current(sort, next)?.level ?? []);
  };
  return (
    <form
      className="org-box org-form"
      data-testid="grant-form"
      onSubmit={(e: FormEvent) => {
        e.preventDefault();
        if (subject === '' || past) return;
        onSign(
          { subject, sort, level: given, ends, covers: sort === 'team' ? (team?.members ?? []).map((m) => m.act) : [] },
          nothing ? `Signed. ${name} has no access.` : `Signed. ${name} has ${levelWords(given)}.`,
        );
      }}
    >
      <fieldset className="org-field">
        <legend className="org-field__label">Give it to</legend>
        {(['person', 'team'] as const).map((s) => (
          <label key={s} className="org-radio">
            <input
              type="radio"
              name="purchase-grant-sort"
              checked={sort === s}
              onChange={() => {
                setSort(s);
                setSubject('');
                setLevel([]);
              }}
            />{' '}
            {s === 'person' ? 'A person' : 'A team'}
          </label>
        ))}
      </fieldset>
      <label className="org-field">
        <span className="org-field__label">{sort === 'person' ? 'Person' : 'Team'}</span>
        <select className="org-input" value={subject} onChange={(e) => pick(e.target.value)}>
          <option value="">Choose…</option>
          {(sort === 'person' ? teams.people.map((p) => ({ id: p.account, name: p.name })) : teams.teams).map((o) => (
            <option key={o.id} value={o.id}>
              {o.name}
            </option>
          ))}
        </select>
      </label>
      {sort === 'person' ? (
        <fieldset className="org-field">
          <legend className="org-field__label">Access</legend>
          {(['receive', 'read', 'edit'] as const).map((l) => (
            <label key={l} className="org-radio">
              <input type="checkbox" checked={level.includes(l)} onChange={(e) => setLevel((now) => (e.target.checked ? [...now, l] : now.filter((x) => x !== l)))} /> {levelWords([l])}
            </label>
          ))}
          <span className="org-field__hint">Tick nothing to give no access, even through a team.</span>
        </fieldset>
      ) : (
        <p className="org-note">
          Teams can be given Receive only.
          {team && ` This covers the people in it now: ${team.members.map((m) => m.name).join(', ') || 'nobody yet'}. Anyone a lead adds later is not covered until you sign again.`}
        </p>
      )}
      {!nothing && (
        <label className="org-field">
          <span className="org-field__label">Last day, if there is one</span>
          <input className="org-input" type="date" value={until} onChange={(e) => setUntil(e.target.value)} />
          {past && <span className="org-field__hint">{dayWords(until)} has passed.</span>}
        </label>
      )}
      <p className="org-note">You sign this with this browser’s key. It is in the organisation’s history.</p>
      <div className="org-actions">
        <button type="submit" className="btn btn-main" disabled={busy || subject === '' || past}>
          {nothing ? 'Sign: no access' : 'Sign and give access'}
        </button>
        <button type="button" className="btn" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </form>
  );
}

export function AccessPage({ organisation, onBack }: { organisation: string; onBack: () => void }) {
  const [data, setData] = useState<{ grants: Grant[]; teams: Teams } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const [grants, teams] = await Promise.all([fetchGrants(organisation), fetchTeams(organisation)]);
      setData({ grants, teams });
    } catch (e) {
      setError(refusalWords(e));
    }
  }, [organisation]);
  useEffect(() => void load(), [load]);

  async function sign(choice: GrantChoice, done: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await signPurchaseGrant(organisation, choice);
      setNotice(done);
    } catch (e) {
      setError(refusalWords(e));
    }
    // After a refusal too: what is shown should be what stands.
    await load();
    setBusy(false);
  }

  if (data === null) {
    return (
      <section className="org-page" data-testid="purchase-access">
        <BackButton to="Purchases" onClick={onBack} />
        <Words text={error} />
        {error === null && <p className="home__muted">Loading…</p>}
      </section>
    );
  }
  return (
    <AccessView
      grants={data.grants}
      teams={data.teams}
      me={getSession()?.accountId ?? ''}
      busy={busy}
      error={error}
      notice={notice}
      onBack={onBack}
      onSign={(choice, done) => void sign(choice, done)}
    />
  );
}
