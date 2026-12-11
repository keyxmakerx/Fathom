import { useCallback, useEffect, useState } from 'react';

import { type ActivityEntry, fetchActivity } from '../../api/activity';
import { SkeletonRows } from '../ui/Skeleton';
import './console.css';

/**
 * Admin › Activity (sign-offs r52, 2026-10-27). Who signed in, who was refused
 * and what was done on this console, newest first, with the address each came
 * from. It is read out of the sealed site history rather than a log file, so
 * nothing on it can have been edited since; an entry that does not verify says
 * so instead of showing what it claims.
 *
 * "From" is the client's own address. "Through" is the connection's peer,
 * which behind a reverse proxy is the proxy; when the two are always the same
 * address and a proxy is in front, `FATHOM_TRUSTED_PROXIES` is not set
 * (`docs/OPERATING.md`).
 */

// UI review r1 (2026-12-11): plain words, sentence case, and "server admin" where the history says operator.
const WORDS: Record<string, string> = {
  operator_signin: 'Signed in to Admin',
  operator_signin_failed: 'Admin sign-in refused',
  operator_signed_out: 'Signed out of Admin',
  account_signin: 'Signed in',
  account_signin_failed: 'Sign-in refused',
  account_signed_out: 'Signed out',
  account_created: 'Account made',
  account_disabled: 'Account turned off',
  account_enabled: 'Account turned on',
  account_renamed: 'Name changed',
  operator_bootstrapped: 'First server admin set up',
  operator_created: 'Server admin invited',
  operator_seconded: 'New server admin agreed by a second admin',
  operator_enrolled: 'Server admin finished setting up',
  operator_disabled: 'Server admin removed',
  operator_read: 'Opened an Admin page',
  operator_key_enrolled: "Server admin's signing key added",
  operator_recovered_from_host: 'Server admin restored from the server machine',
  operator_seat_hold_cleared: 'Server admin hold lifted',
  operator_adopted: 'Account became a server admin',
  single_operator_mode: 'Running with one server admin',
  enrolment_token_issued: 'Invitation made',
  enrolment_token_redeemed: 'Invitation used',
  enrolment_token_expired: 'Invitation ran out',
  invitation_issued: 'Invitation made',
  invitation_closed: 'Invitation closed',
  authenticator_registered: 'Sign-in key added',
  password_set: 'Password set',
  totp_enrolled: 'App code set up',
  reset_requested: 'Password reset asked for',
  reset_spent: 'Password reset used',
  backup_code_used: 'Backup code used',
  account_key_enrolled: 'Browser key added',
  account_key_superseded: 'Browser key replaced',
  account_key_retired: 'Browser key retired',
  setting_requested: 'Setting change asked for',
  setting_seconded: 'Setting change agreed by a second admin',
  setting_applied: 'Setting changed',
  setting_cancelled: 'Setting change cancelled',
  setting_unresolvable: 'Setting could not be read back',
  console_placement_requested: 'Admin address change asked for',
  console_placement_confirmed: 'Admin address change confirmed',
  console_placement_reverted: 'Admin address change undone',
  org_shell_created: 'Organisation made',
  org_genesis: 'Organisation set up',
  deployment_started: 'Server started',
  ai_switch_changed: 'AI on this server turned on or off',
  ai_key_disabled: 'AI key stopped',
  firmware_server_settings_changed: 'Firmware limits changed',
  firmware_ceiling_changed: "An organisation's firmware limit changed",
};

/** Why, in words, for the reasons the server records. */
const REASONS: Record<string, string> = {
  bootstrap: 'first set-up',
  setup: 'first set-up',
  account_shell: 'for a new account',
  reissued: 'a new one for an account',
  org_shell: 'for a new organisation',
  operator_created: 'for a new server admin',
  operator_recovered_from_host: 'after a restore on the server machine',
  adoption: 'for an account becoming a server admin',
  steward_invitation: 'from a Steward',
  operator_custody: 'as server admin',
  presented_after_expiry: 'after it ran out',
  password_refused: 'wrong password',
  no_such_account: 'no such account',
  no_such_operator: 'no such server admin',
  rate_limited: 'too many tries',
  rate_limited_source: 'too many tries from this address',
  operator_totp_refused: 'wrong app code',
  operator_second_factor_needed: 'app code needed',
  account_disabled: 'account turned off',
  operator_disabled: 'server admin removed',
  signed_out: 'signed out',
};

/** Plain words for an entry type. An unknown one is shown as itself, in sentence case, with "operator" said the
 * way the rest of Admin says it. */
export function entryWords(entryType: string): string {
  const known = WORDS[entryType];
  if (known !== undefined) return known;
  const words = entryType.replace(/_/g, ' ').replace(/\boperator\b/g, 'server admin').replace(/\btotp\b/g, 'app code');
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** A reason in words; an unknown one with its underscores read as spaces. */
export function reasonWords(reason: string): string {
  return REASONS[reason] ?? reason.replace(/_/g, ' ');
}

export type ActivityFilter = 'all' | 'signins' | 'refused';

export function matchesFilter(e: ActivityEntry, filter: ActivityFilter): boolean {
  if (filter === 'refused') return e.entryType.endsWith('_failed');
  if (filter === 'signins') return /signin|signed_out/.test(e.entryType);
  return true;
}

/** The date and the time, in UTC, each kept on one line. */
function when(unix: number): { day: string; time: string } {
  if (!Number.isFinite(unix) || unix <= 0) return { day: '?', time: '' };
  const iso = new Date(unix * 1000).toISOString();
  return { day: iso.slice(0, 10), time: `${iso.slice(11, 19)} UTC` };
}

/** "Through" is an address. An entry written before the address was recorded may carry the sign-in's assurance
 * level in the same field ("A1"); that is not where it came from, so it is not shown as such. */
function throughAddress(via: string): string {
  return /[.:]/.test(via) ? via : '';
}

export interface ActivityViewProps {
  loaded: { status: 'loading' } | { status: 'error'; message: string } | { status: 'ready'; value: ActivityEntry[] };
  filter: ActivityFilter;
}

function Who({ e }: { e: ActivityEntry }) {
  const admin = e.as === 'admin';
  if (e.name === '' && e.account === '') return <>—</>;
  return (
    <>
      {e.name !== '' ? e.name : <code title="No name is on record for this id">{e.account}</code>}
      {admin && <span className="console__note console__who-role"> · Server admin</span>}
    </>
  );
}

export function ActivityView({ loaded, filter }: ActivityViewProps) {
  if (loaded.status === 'loading') return <SkeletonRows label="Loading activity…" rows={4} />;
  if (loaded.status === 'error') return <p className="console__warn">Could not read the activity: {loaded.message}</p>;
  const rows = loaded.value.filter((e) => matchesFilter(e, filter));
  if (rows.length === 0) return <p className="console__note">Nothing to show.</p>;
  return (
    <table className="console__table console__table--wide" data-testid="activity-table">
      <thead>
        <tr>
          <th>When</th>
          <th>What happened</th>
          <th>Who</th>
          <th>From</th>
          <th>Through</th>
        </tr>
      </thead>
      <tbody>
        {rows.map((e) => {
          const at = when(e.at);
          const through = throughAddress(e.via);
          return (
            <tr key={e.seq}>
              <td className="console__when">
                {at.day} <span className="console__note">{at.time}</span>
              </td>
              {e.verified ? (
                <>
                  <td>
                    {entryWords(e.entryType)}
                    {e.reason && <span className="console__note"> ({reasonWords(e.reason)})</span>}
                  </td>
                  <td>
                    <Who e={e} />
                  </td>
                  <td>{e.client ? <code>{e.client}</code> : <span className="console__note">not recorded</span>}</td>
                  <td>{through ? <code>{through}</code> : '—'}</td>
                </>
              ) : (
                <td colSpan={4} className="console__warn">
                  Entry {e.seq} ({entryWords(e.entryType)}) did not verify: its row was changed in the database. Treat it as an incident.
                </td>
              )}
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

const FILTERS: [ActivityFilter, string][] = [
  ['all', 'Everything'],
  ['signins', 'Sign-ins'],
  ['refused', 'Refused'],
];

export function ActivityPanel() {
  const [loaded, setLoaded] = useState<ActivityViewProps['loaded']>({ status: 'loading' });
  const [filter, setFilter] = useState<ActivityFilter>('all');
  const [more, setMore] = useState(true);
  const fail = (error: unknown) =>
    setLoaded({ status: 'error', message: error instanceof Error ? error.message : String(error) });
  const refresh = useCallback(() => {
    fetchActivity()
      .then((value) => {
        setLoaded({ status: 'ready', value });
        setMore(value.length > 0);
      })
      .catch(fail);
  }, []);
  useEffect(refresh, [refresh]);
  const older = () => {
    if (loaded.status !== 'ready' || loaded.value.length === 0) return;
    const oldest = loaded.value[loaded.value.length - 1].seq;
    fetchActivity(oldest)
      .then((page) => {
        setLoaded({ status: 'ready', value: [...loaded.value, ...page] });
        setMore(page.length > 0);
      })
      .catch(fail);
  };
  return (
    <div className="console__activity" aria-label="Activity">
      <p className="console__note">
        From the sealed history, so it cannot have been edited. "From" is the person's own address; "Through" is the
        proxy in front, if there is one.
      </p>
      <div className="console__tabs" role="tablist" aria-label="Show">
        {FILTERS.map(([key, label]) => (
          <button
            key={key}
            type="button"
            role="tab"
            aria-selected={filter === key}
            className={filter === key ? 'console__tab console__tab--on' : 'console__tab'}
            onClick={() => setFilter(key)}
          >
            {label}
          </button>
        ))}
      </div>
      <ActivityView loaded={loaded} filter={filter} />
      <div className="console__row">
        <button type="button" className="console__btn" onClick={refresh}>
          Refresh
        </button>
        {more && loaded.status === 'ready' && (
          <button type="button" className="console__btn" onClick={older}>
            Older
          </button>
        )}
      </div>
    </div>
  );
}
