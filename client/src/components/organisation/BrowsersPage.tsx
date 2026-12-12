// Steward › Signed-in browsers (#50; ADR-0057 decision 8; OWASP ASVS 5.0.0 7.4.5). Every
// browser that has opened this organisation, for a Steward of the whole organisation: who,
// which browser, when last active and when signed in. Never an address (#86). Sign out one,
// all of one person's, or everyone but you; each needs your own current code.

import { type FormEvent, useCallback, useEffect, useMemo, useState } from 'react';

import type { Person } from '../../api/people';
import {
  endMemberSession,
  endMemberSessions,
  endOrganisationSessions,
  listOrganisationSessions,
  type OrganisationSession,
} from '../../api/sessions';
import { describe } from '../Account';
import { formatLastChange } from '../inventory/rows';

/** Rows drawn at once; "Show more" adds this many again. Hundreds stay quick. */
export const BROWSERS_PAGE_SIZE = 50;

type Ending =
  | { kind: 'one'; account: string; sessionId: string; who: string; browser: string }
  | { kind: 'person'; account: string; who: string }
  | { kind: 'everyone' };

/** The name to show for an account, from the People list; never an email. */
export function nameOf(people: readonly Person[], account: string): string {
  return people.find((p) => p.account === account)?.name ?? 'Someone no longer in People';
}

/** Pure: the rows a filter keeps, by person's name or browser, in the server's order. */
export function filterBrowsers(rows: readonly OrganisationSession[], people: readonly Person[], query: string, account: string | null): OrganisationSession[] {
  const q = query.trim().toLowerCase();
  return rows.filter((r) => {
    if (account !== null && r.account !== account) return false;
    if (q === '') return true;
    return nameOf(people, r.account).toLowerCase().includes(q) || (r.session.browserLabel ?? '').toLowerCase().includes(q);
  });
}

/** What the confirm box says before the code is typed. */
export function endingWords(ending: Ending): string {
  switch (ending.kind) {
    case 'one':
      return `Sign ${ending.who} out of ${ending.browser}. They can sign in again with their password and code.`;
    case 'person':
      return `Sign ${ending.who} out of every browser they have used here. They can sign in again with their password and code.`;
    case 'everyone':
      return 'Sign everyone in this organisation out of every browser, except you. Each of them can sign in again with their password and code.';
  }
}

export interface BrowsersPageProps {
  organisation: string;
  people: readonly Person[];
  /** Show only this person's browsers (opened from their page). */
  account?: string | null;
  /** Rows to show without asking the server (render tests). */
  initial?: { rows: OrganisationSession[]; more: boolean };
  /** Draw with this confirm box open (a render-test seam). */
  endingFirst?: Ending;
  onBack?: () => void;
}

export function BrowsersPage({ organisation, people, account = null, initial, endingFirst, onBack }: BrowsersPageProps) {
  const [list, setList] = useState<{ rows: OrganisationSession[]; more: boolean } | null>(initial ?? null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [query, setQuery] = useState('');
  const [shown, setShown] = useState(BROWSERS_PAGE_SIZE);
  const [ending, setEnding] = useState<Ending | null>(endingFirst ?? null);
  const [code, setCode] = useState('');
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setList(await listOrganisationSessions(organisation));
      setLoadError(null);
    } catch (error) {
      console.error(error);
      setLoadError(describe(error));
    }
  }, [organisation]);

  useEffect(() => {
    if (initial) return;
    void load();
  }, [load, initial]);

  const kept = useMemo(() => (list ? filterBrowsers(list.rows, people, query, account) : []), [list, people, query, account]);
  const person = account === null ? null : nameOf(people, account);
  const others = kept.filter((r) => !r.session.isCurrent);

  function start(next: Ending) {
    setEnding(next);
    setCode('');
    setRefusal(null);
    setNotice(null);
  }

  async function confirm(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!ending) return;
    setBusy(true);
    setRefusal(null);
    try {
      if (ending.kind === 'one') await endMemberSession(organisation, ending.account, ending.sessionId, code);
      else if (ending.kind === 'person') await endMemberSessions(organisation, ending.account, code);
      else await endOrganisationSessions(organisation, code);
      setNotice(ending.kind === 'everyone' ? 'Everyone else is signed out. It is in the site history.' : 'Signed out. It is in the site history.');
      setEnding(null);
      setCode('');
      await load();
    } catch (error) {
      console.error(error);
      setRefusal(describe(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="org-page" data-testid="steward-browsers">
      {onBack && (
        <button type="button" className="org-link" onClick={onBack}>
          ← {person ?? 'People'}
        </button>
      )}
      <div className="org-page__title">{person ? `${person}’s signed-in browsers` : 'Signed-in browsers'}</div>
      <p className="home__muted">
        Every browser that has opened this organisation, most recently active first. You see the browser and when it was last
        used, never where it is. A browser someone uses only for another organisation is not shown.
      </p>
      {notice && <p className="org-note">{notice}</p>}
      {loadError && (
        <p className="home__error" role="alert">
          {loadError}
        </p>
      )}
      {list && (
        <>
          {account === null && (
            <div className="org-actions">
              <input
                className="org-input"
                type="search"
                placeholder="Find a person or browser"
                aria-label="Find a person or browser"
                value={query}
                onChange={(e) => {
                  setQuery(e.target.value);
                  setShown(BROWSERS_PAGE_SIZE);
                }}
              />
              <span className="org-sub">
                {kept.length} of {list.rows.length}
                {list.more ? '+' : ''} browsers
              </span>
            </div>
          )}
          {kept.length === 0 ? (
            <p className="home__muted">{account === null ? 'No browsers match.' : 'Not signed in on any browser here.'}</p>
          ) : (
            <table className="org-table">
              <thead>
                <tr>
                  {account === null && <th>Person</th>}
                  <th>Browser</th>
                  <th>Last active</th>
                  <th>Signed in</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {kept.slice(0, shown).map((r) => {
                  const who = nameOf(people, r.account);
                  const browser = r.session.browserLabel ?? 'Unknown browser';
                  return (
                    <tr key={r.session.sessionId}>
                      {account === null && <td>{who}</td>}
                      <td>{browser}</td>
                      <td>{formatLastChange(r.session.lastActiveUnix * 1000)}</td>
                      <td>{formatLastChange(r.session.issuedAtUnix * 1000)}</td>
                      <td className="org-table__actions">
                        {r.session.isCurrent ? (
                          <span className="org-tag">This browser</span>
                        ) : people.some((p) => p.account === r.account && p.you) ? (
                          <span className="org-sub">Yours: Your account › Signed-in browsers</span>
                        ) : (
                          <button
                            type="button"
                            className="org-btn"
                            disabled={busy}
                            onClick={() => start({ kind: 'one', account: r.account, sessionId: r.session.sessionId, who, browser })}
                          >
                            Sign out
                          </button>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
          {kept.length > shown && (
            <div className="org-actions">
              <button type="button" className="org-btn" onClick={() => setShown(shown + BROWSERS_PAGE_SIZE)}>
                Show {Math.min(BROWSERS_PAGE_SIZE, kept.length - shown)} more
              </button>
            </div>
          )}
          {list.more && <p className="org-note">There are more browsers than one list holds. Signing everyone out still reaches all of them.</p>}
          <div className="org-actions">
            {account !== null && others.length > 0 && person && !people.some((p) => p.account === account && p.you) && (
              <button type="button" className="org-btn" disabled={busy} onClick={() => start({ kind: 'person', account, who: person })}>
                Sign {person} out everywhere here
              </button>
            )}
            {account === null && others.length > 0 && (
              <button type="button" className="org-btn" disabled={busy} onClick={() => start({ kind: 'everyone' })}>
                Sign everyone else out
              </button>
            )}
          </div>
        </>
      )}
      {ending && (
        <form className="org-form" onSubmit={confirm}>
          <p className="org-note">{endingWords(ending)}</p>
          <label className="org-field">
            <span className="org-field__label">Your verification code</span>
            <input
              className="org-input org-input--narrow"
              type="text"
              inputMode="numeric"
              autoComplete="one-time-code"
              spellCheck={false}
              value={code}
              onChange={(e) => setCode(e.target.value)}
              disabled={busy}
              required
            />
          </label>
          {refusal && (
            <p className="home__error" role="alert">
              {refusal}
            </p>
          )}
          <div className="org-actions">
            <button type="submit" className="org-btn btn-main" disabled={busy || code.trim() === ''}>
              {busy ? 'Signing out…' : 'Sign out'}
            </button>
            <button type="button" className="org-btn" onClick={() => setEnding(null)}>
              Keep
            </button>
          </div>
        </form>
      )}
    </section>
  );
}
