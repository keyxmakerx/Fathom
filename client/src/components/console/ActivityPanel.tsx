import { useCallback, useEffect, useState } from 'react';

import { type ActivityEntry, fetchActivity } from '../../api/activity';
import { PageHeader } from '../ui/PageHeader';
import { SkeletonRows } from '../ui/Skeleton';
import './adminPages.css';
import './console.css';

/**
 * Admin › History (sign-offs r52, 2026-10-27, as Activity; ADR-0108 adds the filters, the day groups and folded
 * bursts). Who signed in, who was refused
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

export type ActivityFilter = 'all' | 'signins' | 'refused' | 'admin' | 'settings';

export function matchesFilter(e: ActivityEntry, filter: ActivityFilter): boolean {
  if (filter === 'refused') return e.entryType.endsWith('_failed');
  if (filter === 'signins') return /signin|signed_out/.test(e.entryType);
  if (filter === 'admin') return e.as === 'admin' || e.entryType.startsWith('operator_');
  if (filter === 'settings') return /^(setting_|console_placement_)/.test(e.entryType);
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

/** Entries this alike, in a row, fold into one line. */
export const BURST = 3;

export type HistoryLine = { kind: 'one'; e: ActivityEntry } | { kind: 'burst'; entries: ActivityEntry[] };

/** The entries of one day, newest first, with runs of the same act by the same person from the same address folded
 * (a script signing in every minute reads as one line, not sixty). Pure, so it is tested without a DOM. */
export function historyDays(rows: readonly ActivityEntry[]): { day: string; lines: HistoryLine[] }[] {
  const days: { day: string; lines: HistoryLine[] }[] = [];
  const alike = (a: ActivityEntry, b: ActivityEntry) =>
    a.verified && b.verified && a.entryType === b.entryType && a.account === b.account && a.client === b.client && a.reason === b.reason;
  let i = 0;
  while (i < rows.length) {
    const day = when(rows[i].at).day;
    let group = days[days.length - 1];
    if (!group || group.day !== day) {
      group = { day, lines: [] };
      days.push(group);
    }
    let j = i + 1;
    while (j < rows.length && when(rows[j].at).day === day && alike(rows[i], rows[j])) j++;
    if (j - i >= BURST) group.lines.push({ kind: 'burst', entries: rows.slice(i, j) });
    else for (let k = i; k < j; k++) group.lines.push({ kind: 'one', e: rows[k] });
    i = j;
  }
  return days;
}

export interface ActivityViewProps {
  loaded: { status: 'loading' } | { status: 'error'; message: string } | { status: 'ready'; value: ActivityEntry[] };
  filter: ActivityFilter;
  /** An account id: only what they did. */
  who?: string;
  /** `YYYY-MM-DD`: only that day (UTC). */
  day?: string;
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

function Row({ e }: { e: ActivityEntry }) {
  const at = when(e.at);
  const through = throughAddress(e.via);
  return (
    <tr>
      <td className="console__when">{at.time}</td>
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
}

function Burst({ entries }: { entries: ActivityEntry[] }) {
  const [open, setOpen] = useState(false);
  const first = entries[0];
  const last = entries[entries.length - 1];
  return (
    <>
      <tr>
        <td className="console__when">
          {when(last.at).time.slice(0, 5)}–{when(first.at).time.slice(0, 5)}
        </td>
        <td>
          <button type="button" className="hist-row__burst" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
            {entries.length} × {entryWords(first.entryType)}
            {first.reason && <span className="console__note"> ({reasonWords(first.reason)})</span>}
          </button>
        </td>
        <td>
          <Who e={first} />
        </td>
        <td>{first.client ? <code>{first.client}</code> : <span className="console__note">not recorded</span>}</td>
        <td>{throughAddress(first.via) ? <code>{throughAddress(first.via)}</code> : '—'}</td>
      </tr>
      {open && entries.map((e) => <Row key={e.seq} e={e} />)}
    </>
  );
}

export function ActivityView({ loaded, filter, who, day }: ActivityViewProps) {
  if (loaded.status === 'loading') return <SkeletonRows label="Loading the history…" rows={4} />;
  if (loaded.status === 'error') return <p className="console__warn">Could not read the history: {loaded.message}</p>;
  const rows = loaded.value.filter(
    (e) => matchesFilter(e, filter) && (who === undefined || who === '' || e.account === who) && (day === undefined || day === '' || when(e.at).day === day),
  );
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
      {historyDays(rows).map((d) => (
        <tbody key={d.day}>
          <tr>
            <th colSpan={5} className="hist-day" scope="rowgroup">
              {d.day}
            </th>
          </tr>
          {d.lines.map((l) => (l.kind === 'one' ? <Row key={l.e.seq} e={l.e} /> : <Burst key={l.entries[0].seq} entries={l.entries} />))}
        </tbody>
      ))}
    </table>
  );
}

const FILTERS: [ActivityFilter, string][] = [
  ['all', 'Everything'],
  ['signins', 'Sign-ins'],
  ['refused', 'Refused'],
  ['admin', 'Server admins'],
  ['settings', 'Settings'],
];

export function ActivityPanel() {
  const [loaded, setLoaded] = useState<ActivityViewProps['loaded']>({ status: 'loading' });
  const [filter, setFilter] = useState<ActivityFilter>('all');
  const [who, setWho] = useState('');
  const [day, setDay] = useState('');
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
  const people = new Map<string, string>();
  if (loaded.status === 'ready') for (const e of loaded.value) if (e.account !== '' && !people.has(e.account)) people.set(e.account, e.name || e.account);
  return (
    <section className="console__section console__activity" aria-label="History" data-testid="console-history">
      <PageHeader
        title="History"
        lede="Who signed in, who was refused and what was done here, newest first."
        tip={`From the sealed save history, so nothing on it can have been edited. "From" is the person's own address; "Through" is the proxy in front, if there is one. Times are UTC.`}
        actions={
          <button type="button" className="btn" onClick={refresh}>
            Refresh
          </button>
        }
      />
      <div className="hist-filter">
        <label>
          <span className="vh">Show</span>
          <select value={filter} onChange={(e) => setFilter(e.target.value as ActivityFilter)} data-testid="history-kind">
            {FILTERS.map(([key, label]) => (
              <option key={key} value={key}>
                {label}
              </option>
            ))}
          </select>
        </label>
        <label>
          <span className="vh">Who</span>
          <select value={who} onChange={(e) => setWho(e.target.value)} data-testid="history-who">
            <option value="">Anyone</option>
            {[...people].map(([id, name]) => (
              <option key={id} value={id}>
                {name}
              </option>
            ))}
          </select>
        </label>
        <label>
          <span className="vh">Day</span>
          <input type="date" value={day} onChange={(e) => setDay(e.target.value)} data-testid="history-day" />
        </label>
        {(filter !== 'all' || who !== '' || day !== '') && (
          <button type="button" className="btn btn-small" onClick={() => (setFilter('all'), setWho(''), setDay(''))}>
            Clear
          </button>
        )}
      </div>
      <ActivityView loaded={loaded} filter={filter} who={who} day={day} />
      {more && loaded.status === 'ready' && (
        <div className="console__row">
          <button type="button" className="btn" onClick={older}>
            Older
          </button>
        </div>
      )}
    </section>
  );
}
