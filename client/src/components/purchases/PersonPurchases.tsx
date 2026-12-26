// A person's Purchases access on their page, beside their folder access (ADR-0111 decision 2.5),
// for a Steward of the whole organisation. It reads as decision 2.3's table does.

import { useEffect, useState } from 'react';

import { fetchGrants, type Grant } from '../../api/purchaseGrants';
import { endWords, levelWords } from './model';

/** What their own newest row gives, and whether a team may still give them Receive. */
export function ownWords(row: Grant | undefined): { words: string; teams: boolean } {
  if (!row) return { words: 'Nothing has been given to them by name.', teams: true };
  if (row.level.length === 0) return { words: 'No access: it was taken away, and no team gives it back.', teams: false };
  const level = levelWords(row.level);
  if (!row.counts) return { words: `${level} was signed for them, but it does not count. It gives nothing, and no team gives them Receive.`, teams: false };
  if (row.ended) return { words: `${level} ended on ${endWords(row.ends)}. It gives nothing now.`, teams: true };
  return { words: `${level}, ${row.ends === 0 ? 'with no end date' : `until ${endWords(row.ends)}`}.`, teams: true };
}

/** What one team they are in gives them. */
export function teamWords(team: Grant, account: string): string {
  const none = `Nothing from the team ${team.name}`;
  if (team.level.length === 0) return `${none}: its access was taken away.`;
  if (!team.counts) return `${none}: what was signed for it does not count.`;
  if (team.ended) return `${none}: it ended on ${endWords(team.ends)}.`;
  if (!team.members.some((m) => m.account === account && m.covered)) return `${none}: they were added after it was signed.`;
  return `${levelWords(team.level)} from the team ${team.name}, ${team.ends === 0 ? 'with no end date' : `until ${endWords(team.ends)}`}.`;
}

export interface PersonPurchasesViewProps {
  grants: readonly Grant[] | null;
  failed?: boolean;
  account: string;
  name: string;
  /** A Steward of the whole organisation has Edit whatever is listed. */
  steward: boolean;
  onOpenAccess?: () => void;
}

export function PersonPurchasesView({ grants, failed = false, account, name, steward, onOpenAccess }: PersonPurchasesViewProps) {
  const own = ownWords(grants?.find((g) => g.sort === 'person' && g.subject === account));
  const teams = (grants ?? []).filter((g) => g.sort === 'team' && g.members.some((m) => m.account === account));
  return (
    <div data-testid="person-purchases">
      <div className="home__label">Purchases</div>
      {steward ? (
        <p className="org-note">
          {name} is a Steward of the whole organisation, so has Edit without being listed. Taking access away on Who can see purchases does not change that.
        </p>
      ) : failed ? (
        <p className="home__muted">Their access to Purchases could not be read.</p>
      ) : grants === null ? (
        <p className="home__muted">Loading…</p>
      ) : (
        <ul className="org-rows">
          <li className="org-row">
            <div className="org-row__main">{own.words}</div>
          </li>
          {own.teams &&
            teams.map((t) => (
              <li key={t.subject} className="org-row">
                <div className="org-row__main">{teamWords(t, account)}</div>
              </li>
            ))}
        </ul>
      )}
      {onOpenAccess && (
        <div className="org-actions">
          <button type="button" className="org-link" onClick={onOpenAccess}>
            Who can see purchases
          </button>
        </div>
      )}
    </div>
  );
}

export function PersonPurchases({ organisation, ...props }: Omit<PersonPurchasesViewProps, 'grants' | 'failed'> & { organisation: string }) {
  const [read, setRead] = useState<{ grants: Grant[] | null; failed: boolean }>({ grants: null, failed: false });
  useEffect(() => {
    let cancelled = false;
    fetchGrants(organisation).then(
      (grants) => !cancelled && setRead({ grants, failed: false }),
      () => !cancelled && setRead({ grants: null, failed: true }),
    );
    return () => {
      cancelled = true;
    };
  }, [organisation]);
  return <PersonPurchasesView {...props} grants={read.grants} failed={read.failed} />;
}
