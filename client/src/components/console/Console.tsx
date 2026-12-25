import { useCallback, useEffect, useMemo, useState } from 'react';

import {
  fetchNotices,
  listAccounts,
  listOperators,
  listOrganisations,
  type AccountRow,
  type Notice,
  type OperatorRow,
  type OrganisationClaim,
  type OrganisationRow,
} from '../../api/console';
import { fetchBackupStatus, type BackupStatus } from '../../api/backups';
import { fetchPending, type ConsolePending } from '../../api/adminConsole';
import { fetchHealth, fetchSecurity, type HealthAnswer, type SecurityAnswer } from '../../api/adminHealth';
import { useConsoleHost } from '../../api/placement';
import { setAdminAttention } from '../../api/adminAttention';
import { formatToken } from '../../api/enrolment';
import { describeConsoleError } from './describeConsoleError';
import { InvitationHandover } from './InvitationHandover';
import { NoticesBanner } from './NoticesBanner';
import { ConsoleRail, consoleSections, type ConsoleSection } from './ConsoleRail';
import { AiSection } from './AiSection';
import { FirmwareSection } from './FirmwareSection';
import { EnginesSection } from './EnginesSection';
import { initialPageLink, showPageLink } from '../home/pageLink';
import { Operators } from './Operators';
import { PlacementForm } from './PlacementForm';
import { ActivityPanel } from './ActivityPanel';
import { DeviceReadingLine } from './DeviceReadingLine';
import { BackupsPanel } from './BackupsPanel';
import { SmtpForm } from './SmtpForm';
import { HealthSection, healthAttention, healthTiles } from './HealthSection';
import { SecuritySection } from './SecuritySection';
import { SignWaiting, signable } from './SignWaiting';
import { AccountForm, DisableForm, formatUnix, ListBlock, OrganisationForm, ReissueForm, SignedInAs, type Loaded, type Minted } from './ConsoleForms';
import { secondsLeft } from './placementCopy';
import { PageHeader } from '../ui/PageHeader';
import { SkeletonRows } from '../ui/Skeleton';
import '../ui/sideRail.css';
import './console.css';
import '../../styles/console.css';

/**
 * The operator console: Health first, then a list of sections on the left (ADR-0068 point 5, ADR-0108), the same
 * list Steward uses (`../ui/SideRail.tsx`).
 *
 * Every write here mints or changes something an operator answers for, and every token shown is shown once: the
 * server keeps only a hash (`admin.rs`: *"the token is answered once and never again"*). Nothing is emailed, even
 * once mail is set up, so a token is handed over out of band by the operator reading it off this board.
 */
export interface ConsoleProps {
  /** The signed-in operator's id (`sessionState.address` for an operator session) -- shown, because it is what they
   * sign in with next time. */
  operatorId: string;
  /** Pressing "Claim it now" hands the freshly minted claim up so the caller can open the claim screen on Home with
   * nothing to copy or paste. */
  onClaimNow?: (claim: OrganisationClaim) => void;
}

const SECTIONS: readonly ConsoleSection[] = consoleSections({ anyMinted: true });

function sectionFromLink(): ConsoleSection {
  const link = initialPageLink();
  if (link?.tab !== 'admin') return 'health';
  // Old addresses keep working: `#admin/activity` is History now, `#admin/settings` is Server.
  const page = link.page === 'activity' ? 'history' : link.page === 'settings' ? 'server' : link.page;
  return (SECTIONS as readonly string[]).includes(page) && page !== 'issued' ? (page as ConsoleSection) : 'health';
}

export function Console({ operatorId, onClaimNow }: ConsoleProps) {
  const [operators, setOperators] = useState<Loaded<OperatorRow[]>>({ status: 'loading' });
  const [organisations, setOrganisations] = useState<Loaded<OrganisationRow[]>>({ status: 'loading' });
  // UI review r1: the accounts, so a form picks one by name instead of asking for a typed id.
  const [accounts, setAccounts] = useState<Loaded<AccountRow[]>>({ status: 'loading' });
  const [health, setHealth] = useState<Loaded<HealthAnswer>>({ status: 'loading' });
  const [security, setSecurity] = useState<Loaded<SecurityAnswer>>({ status: 'loading' });
  const [backups, setBackups] = useState<BackupStatus | null>(null);
  const [pending, setPending] = useState<ConsolePending | null>(null);
  const [minted, setMinted] = useState<Minted[]>([]);
  const [section, setSectionState] = useState<ConsoleSection>(sectionFromLink);
  const setSection = useCallback((next: ConsoleSection) => {
    setSectionState(next);
    if (next !== 'issued') showPageLink({ tab: 'admin', page: next });
  }, []);
  // A token is shown once and lives only under "Invitations", so minting one takes the person there: left on the
  // form's page they would see nothing happen.
  const onMinted = useCallback(
    (m: Minted) => {
      setMinted((rows) => [m, ...rows]);
      setSection('issued');
    },
    [setSection],
  );
  // ADR-0055 decision 9: whether the console answers on the host this page was served from. Read once per page
  // load, before a control is rendered.
  const consoleHost = useConsoleHost();
  const [notices, setNotices] = useState<Notice[]>([]);
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000));
  // **The page arrives whole** (owner, 2026-10-26: "things loaded separately"): the board below the heading waits
  // for the first round, and a quick answer shows no loading shapes at all.
  const [firstLoadDone, setFirstLoadDone] = useState(false);

  // **A refresh does not put the lists back to `loading`**: doing that would unmount a form holding the server's
  // answer about what it just asked for. The first load still shows `loading`, the state everything starts in.
  const refresh = useCallback(() => {
    const ready =
      <T,>(set: (l: Loaded<T>) => void) =>
      (value: T) =>
        set({ status: 'ready', value });
    const failed =
      <T,>(set: (l: Loaded<T>) => void) =>
      (error: unknown) =>
        set({ status: 'error', message: describeConsoleError(error) });
    const lists = [
      listOperators().then(ready(setOperators), failed(setOperators)),
      listOrganisations().then(ready(setOrganisations), failed(setOrganisations)),
      listAccounts().then(ready(setAccounts), failed(setAccounts)),
      fetchHealth().then(ready(setHealth), failed(setHealth)),
      fetchSecurity().then(ready(setSecurity), failed(setSecurity)),
      fetchPending().then(setPending, () => setPending(null)),
    ];
    // A notice that cannot be fetched is not a notice that does not exist, but there is nothing honest to show in
    // its place: the banner stays empty and the sections say what failed. Backup notices (ADR-0070) join it.
    const banner = Promise.all([fetchNotices(), fetchBackupStatus().catch(() => null)])
      .then(([standing, backupStatus]) => {
        setBackups(backupStatus);
        setNotices([...standing, ...(backupStatus?.notices ?? []).map((line): Notice => ({ kind: 'backup', line }))]);
      })
      .catch(() => {});
    void Promise.all([...lists, banner]).then(() => setFirstLoadDone(true));
  }, []);

  // **Nothing is asked of the console on a host the console does not answer on.** Decision 9's "absent, not
  // hidden" covers the requests too.
  const answersHere = consoleHost.status === 'ready' && consoleHost.flag.consoleHost;
  useEffect(() => {
    if (answersHere) refresh();
  }, [answersHere, refresh]);

  // The one clock the pending-placement banner counts down on.
  const pendingConfirmBy = consoleHost.status === 'ready' ? consoleHost.flag.confirmByUnix : null;
  useEffect(() => {
    if (pendingConfirmBy === null) return;
    const tick = setInterval(() => setNow(Math.floor(Date.now() / 1000)), 1000);
    return () => clearInterval(tick);
  }, [pendingConfirmBy]);

  // The bar's Admin pill counts what Health counts (`api/adminAttention.ts`).
  const attentionCount =
    health.status === 'ready' ? healthAttention(healthTiles(health.value, backups, now, new Map()), pending) : 0;
  useEffect(() => setAdminAttention(attentionCount), [attentionCount]);
  useEffect(() => () => setAdminAttention(0), []);

  const names = useMemo(
    () => new Map(operators.status === 'ready' ? operators.value.map((o) => [o.id, o.displayName] as const) : []),
    [operators],
  );

  const host = typeof window === 'undefined' ? '' : window.location.host;
  // The scheme and host this page was served from, for the address beside every minted token (ADR-0056 decision 6).
  const origin = typeof window === 'undefined' ? '' : window.location.origin;

  // Decision 9, literally: on a host the console does not answer on, every operator control is ABSENT.
  if (consoleHost.status === 'loading') {
    return (
      <div className="console">
        <SkeletonRows label="Checking whether Admin is available here…" rows={3} />
      </div>
    );
  }
  if (consoleHost.status === 'ready' && !consoleHost.flag.consoleHost) {
    return (
      <div className="console console__absent">
        <p>
          Admin is not available at <code>{host}</code>. This server shows Admin only at another address, so nothing
          from Admin appears here.
        </p>
        <p>
          The address is set either by <code>FATHOM_ADMIN_HOSTS</code> and <code>FATHOM_ADMIN_SOURCES</code> on the
          server, or under Settings › Server › Where Admin answers. Go to the address Admin was moved to and sign in
          there.
        </p>
      </div>
    );
  }
  if (consoleHost.status === 'error') {
    return (
      <div className="console console__absent">
        <p>
          This browser could not check whether Admin is available at <code>{host}</code>: {consoleHost.message} Nothing
          from Admin is shown until it can.
        </p>
      </div>
    );
  }

  const tiles = health.status === 'ready' ? healthTiles(health.value, backups, now, names) : [];
  const marks = {
    healthAttention: healthAttention(tiles, pending) > 0,
    accountsWaiting: pending ? signable(pending) + pending.seats.filter((s) => s.youMayHandOver).length : 0,
    openFlags: security.status === 'ready' ? security.value.flags.filter((f) => f.decided === null).length : 0,
    anyMinted: minted.length > 0,
  };

  return (
    <div className="console">
      <p className="console__who">
        Signed in as <SignedInAs operatorId={operatorId} operators={operators} />, a server admin, on <code>{host}</code>.
        Everything you do here is signed with the key this browser holds for you.
      </p>

      {!firstLoadDone ? (
        <SkeletonRows label="Loading Admin…" rows={5} />
      ) : (
        <>
          <NoticesBanner
            notices={notices}
            pendingConfirmByUnix={pendingConfirmBy}
            pendingSecondsLeft={pendingConfirmBy === null ? null : secondsLeft(pendingConfirmBy, now)}
            host={host}
          />
          <div className="org">
            <ConsoleRail current={section} onSelect={setSection} marks={marks} />
            <div className="org__body">
              {section === 'health' && (
                <HealthSection
                  actingOperatorId={operatorId}
                  health={health}
                  backups={backups}
                  pending={pending}
                  names={names}
                  onChanged={refresh}
                  onOpenMail={() => setSection('mail')}
                />
              )}

              {section === 'accounts' && (
                <section className="console__section" aria-label="Accounts" data-testid="console-accounts">
                  <PageHeader
                    title="Accounts"
                    lede="Server admins, and everyone with an account on this server."
                    tip="Who can do what inside an organisation stays with its stewards, under Steward."
                  />
                  {pending && <SignWaiting actingOperatorId={operatorId} pending={pending} names={names} onChanged={refresh} />}
                  <h3 className="admin-h3">Server admins</h3>
                  <ListBlock
                    loaded={operators}
                    empty="No server admin is registered, which cannot be: you are one."
                    render={(rows) => (
                      <Operators actingOperatorId={operatorId} rows={rows} pending={pending} names={names} origin={origin} onChanged={refresh} />
                    )}
                  />
                  <h3 className="admin-h3">People on this server</h3>
                  <p className="console__note">
                    You hand an invitation over yourself: it is shown once, under Invitations, and Admin does not send it by
                    mail. Each invitation works once and runs out.
                  </p>
                  <AccountForm onMinted={onMinted} onMade={refresh} />
                  <ReissueForm accounts={accounts} onMinted={onMinted} />
                  <DisableForm accounts={accounts} onChanged={refresh} />
                </section>
              )}

              {section === 'security' && (
                <SecuritySection actingOperatorId={operatorId} security={security} pending={pending} names={names} onChanged={refresh} />
              )}

              {section === 'history' && <ActivityPanel />}

              {section === 'engines' && (
                <section className="console__section" aria-label="Engines">
                  <EnginesSection />
                </section>
              )}

              {section === 'firmware' && (
                <section className="console__section" aria-label="Firmware">
                  <PageHeader title="Firmware" lede="Limits for staged firmware images on this server, and each organisation's ceiling." />
                  <FirmwareSection organisations={organisations.status === 'ready' ? organisations.value : []} />
                </section>
              )}

              {section === 'ai' && (
                <section className="console__section" aria-label="AI">
                  <PageHeader title="AI on this server" lede="Whether organisations may use AI here, and the keys they use." />
                  <AiSection organisations={organisations.status === 'ready' ? organisations.value : []} actingOperatorId={operatorId} />
                </section>
              )}

              {section === 'server' && (
                <section className="console__section" aria-label="Server" data-testid="console-server">
                  <PageHeader
                    title="Server"
                    lede="This server's organisations, where Admin answers, backups and device reading."
                    tip="Set here, not in a file, so a change needs no restart and cannot lock you out halfway through a move."
                  />
                  <h3 className="admin-h3">Organisations</h3>
                  <p className="console__note">Admin sees only each organisation's name. It cannot open its designs, racks or cables.</p>
                  <ListBlock
                    loaded={organisations}
                    empty="No organisation exists yet."
                    render={(rows) => (
                      <table className="console__table">
                        <thead>
                          <tr>
                            <th>Name</th>
                            <th>ID</th>
                          </tr>
                        </thead>
                        <tbody>
                          {rows.map((row) => (
                            <tr key={row.id}>
                              <td>{row.displayName}</td>
                              <td>
                                <code>{row.id}</code>
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    )}
                  />
                  <OrganisationForm onMinted={onMinted} />
                  <PlacementForm actingOperatorId={operatorId} currentHost={host} />
                  <BackupsPanel />
                  <DeviceReadingLine />
                </section>
              )}

              {section === 'mail' && (
                <section className="console__section" aria-label="Mail" data-testid="console-mail">
                  <PageHeader
                    title="Mail"
                    lede="How this server sends password resets and notices."
                    tip="Invitations and setup codes are never mailed: you hand those over yourself."
                  />
                  <SmtpForm actingOperatorId={operatorId} />
                </section>
              )}

              {section === 'issued' && minted.length > 0 && (
                <section className="console__section" aria-label="Invitations">
                  <PageHeader
                    title="Invitations made this session"
                    lede="Shown here only until you sign out or reload. The server cannot show a code again."
                    tip={
                      <>
                        A lost invitation is replaced by making a new one. The start of the code says what it is for (
                        <code>inv_</code> an account invitation, <code>org_</code> an organisation's setup link); the
                        sign-up screen reads it, so the person just pastes the code and their email.
                      </>
                    }
                  />
                  <ul className="console__minted">
                    {minted.map((m) => {
                      const token = formatToken(m.invitation.token, m.kind === 'organisation' ? 'organisation' : 'steward');
                      const claim = m.kind === 'organisation' ? m.claim : undefined;
                      return (
                        <li key={m.invitation.tokenId} className="console__minted-row">
                          <div className="console__minted-label">{m.label}</div>
                          <div className="console__minted-meta">
                            {m.kind === 'organisation' ? 'organisation' : 'account'} <code>{m.invitation.subject}</code> · expires{' '}
                            {formatUnix(m.invitation.expiresAtUnix)}
                          </div>
                          {/* An organisation claim has no address to hand over; only the token and notice address
                              below, or "Claim it now". */}
                          {claim ? (
                            <>
                              <p className="console__note">
                                Contact email <code>{claim.noticeAddress}</code> -- the setup screen asks for this alongside
                                the code when it is pasted in rather than opened from here.
                              </p>
                              {onClaimNow && (
                                <button type="button" className="btn btn-main" onClick={() => onClaimNow(claim)}>
                                  Claim it now
                                </button>
                              )}
                            </>
                          ) : (
                            <InvitationHandover token={token} origin={origin} />
                          )}
                          <code className="console__token">{token}</code>
                        </li>
                      );
                    })}
                  </ul>
                </section>
              )}
            </div>
          </div>
        </>
      )}
    </div>
  );
}
