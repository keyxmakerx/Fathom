// Steward › Mail (ADR-0085 decision 7, the alpha card's Mail, 2026-11-14). Whether this server
// can send mail and from which address, what Fathom mails, and every mail sent for this
// organisation with how it went and the mail server's own answer. Never what a mail said.

import { useCallback, useEffect, useState } from 'react';

import { describeError } from '../../api/invitations';
import { fetchMailPage, setMailTitles, type MailPageData, type SentMail } from '../../api/mail';
import { dateTimeLabel } from './model';

type Load = { status: 'loading' } | { status: 'error'; message: string } | { status: 'ready'; value: MailPageData };

/** The six tries a mail gets: the first, then after 1, 5 and 30 minutes, 2 and 12 hours. */
const TRIES = 6;

/** How one mail went, in words. */
export function howItWent(m: SentMail): string {
  if (m.state === 'sent') return m.finishedAtUnix === null ? 'Sent' : `Sent ${dateTimeLabel(m.finishedAtUnix)}`;
  if (m.state === 'failed') return m.attempts > 1 ? `Not sent, after ${m.attempts} tries` : 'Not sent';
  if (m.attempts === 0) return 'Waiting to be sent';
  const next = m.nextAttemptAtUnix === null ? '' : `, next at ${dateTimeLabel(m.nextAttemptAtUnix)}`;
  return `Tried ${m.attempts} of ${TRIES} times${next}`;
}

/** The page, given what the server answered. Separate so a test can render it without a server. */
export function MailView({
  data,
  onRefresh,
  busy,
  onTitles,
  titlesError = null,
}: {
  data: MailPageData;
  onRefresh: () => void;
  busy: boolean;
  /** Turns titles in notices on or off; absent while it cannot be changed. */
  onTitles?: (titles: boolean) => void;
  titlesError?: string | null;
}) {
  return (
    <section className="org-page" data-testid="steward-mail">
      <div className="org-page__title">Mail</div>
      <p className="org-field__hint">
        What Fathom mails to people in this organisation, and how each mail went. A mail says what happened and gives a link; it never
        carries designs, addresses, notes or passwords.
      </p>
      {data.setUp ? (
        <dl className="org-facts" data-testid="steward-mail-ready">
          <dt>Sent from</dt>
          <dd className="org-mono">{data.fromAddress}</dd>
          <dt>Set by</dt>
          <dd>This server’s operator, in the console</dd>
        </dl>
      ) : (
        <p className="home__error" role="status" data-testid="steward-mail-not-set-up">
          {data.problem ?? (data.links ? 'Mail is not set up on this server.' : 'This server does not know its own address, so it cannot put links in mail.')}{' '}
          Until it is, nothing is mailed: hand invitation links over yourself, and people who forget their password ask you.
        </p>
      )}
      <div className="org-field__label">What Fathom mails</div>
      <table className="org-table org-mail__kinds">
        <tbody>
          <tr>
            <td>
              <strong>Password reset</strong>
            </td>
            <td>When someone asks, to their own sign-in address. Always on. They still need their authenticator app to sign in.</td>
          </tr>
          <tr>
            <td>
              <strong>Invitation link</strong>
            </td>
            <td>
              When you tick <em>Email them the link</em> while adding someone. The sign-in name is never in the mail: you give it to them
              yourself.
            </td>
          </tr>
          <tr>
            <td>
              <strong>Work and order notices</strong>
            </td>
            <td>
              Work assigned to someone, started, done, due tomorrow or not gone to plan, and receipts for orders. Each person chooses
              their own, at once, in a daily digest or not at all, under Your account. Never about their own change.
            </td>
          </tr>
          <tr>
            <td>
              <strong>Security notices</strong>
            </td>
            <td>
              A sign-in from a new place, a changed password, authenticator app, passkey or mail address, an AI key stopped by someone
              else. Always on, to the person themselves.
            </td>
          </tr>
        </tbody>
      </table>
      <label className="org-mail__titles">
        <input
          type="checkbox"
          checked={data.titles}
          disabled={busy || onTitles === undefined}
          onChange={(e) => onTitles?.(e.target.checked)}
          data-testid="steward-mail-titles"
        />{' '}
        Put titles and names in notices
      </label>
      <p className="org-field__hint">
        {data.titles
          ? 'A notice reads “W-12 “Replace core switch” was assigned to you by Sam Lee.” Turn this off if titles or names say more than a mailbox should hold.'
          : 'A notice reads “W-12 was assigned to you.” and nothing more: the title is only in Fathom.'}
      </p>
      {titlesError && (
        <p className="home__error" role="alert">
          {titlesError}
        </p>
      )}
      <div className="org-mail__head">
        <div className="org-field__label">Sent for this organisation</div>
        <button type="button" className="btn btn-small" disabled={busy} onClick={onRefresh} data-testid="steward-mail-refresh">
          {busy ? 'Checking…' : 'Check again'}
        </button>
      </div>
      {data.mail.length === 0 ? (
        <p className="org-field__hint" data-testid="steward-mail-empty">
          Nothing has been mailed for this organisation yet.
        </p>
      ) : (
        <div>
          <table className="org-table org-mail__list" data-testid="steward-mail-list">
            <thead>
              <tr>
                <th>When</th>
                <th>What, and to whom</th>
                <th>How it went, and what the mail server said</th>
              </tr>
            </thead>
            <tbody>
              {data.mail.map((m) => (
                <tr key={m.id} data-state={m.state}>
                  <td className="org-mail__when">{dateTimeLabel(m.createdAtUnix)}</td>
                  <td className="org-mail__what">
                    {m.what}
                    {m.to === null ? (
                      <span className="org-mail__to">{m.toName ? `${m.toName}, a notice address is set` : 'A notice address is set'}</span>
                    ) : (
                      <span className="org-mono org-mail__to">{m.to}</span>
                    )}
                  </td>
                  <td className="org-mail__how">
                    <span className={`org-mail__state org-mail__state--${m.state}`}>{howItWent(m)}</span>
                    {m.lastReply ? <span className="org-mono org-mail__reply">{m.lastReply}</span> : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <p className="org-field__hint">Kept for 90 days. What each mail said is not kept once it is sent. An address someone added for their own notices is theirs, so it
        is not shown here.</p>
    </section>
  );
}

export function MailPage({ organisationId }: { organisationId: string }) {
  const [load, setLoad] = useState<Load>({ status: 'loading' });
  const [busy, setBusy] = useState(false);
  const [titlesError, setTitlesError] = useState<string | null>(null);

  const reload = useCallback(() => {
    setBusy(true);
    fetchMailPage(organisationId).then(
      (value) => {
        setLoad({ status: 'ready', value });
        setBusy(false);
      },
      (e: unknown) => {
        setLoad({ status: 'error', message: describeError(e) });
        setBusy(false);
      },
    );
  }, [organisationId]);
  useEffect(reload, [reload]);

  if (load.status === 'loading') return <p className="home__muted">Loading…</p>;
  if (load.status === 'error') {
    return (
      <section className="org-page">
        <div className="org-page__title">Mail</div>
        <p className="home__error" role="alert">
          {load.message}
        </p>
      </section>
    );
  }
  const value = load.value;
  const onTitles = (titles: boolean) => {
    // Shown at once; the server's answer, or what it still holds after a refusal, follows.
    setLoad({ status: 'ready', value: { ...value, titles } });
    setBusy(true);
    setTitlesError(null);
    setMailTitles(organisationId, titles).then(
      (shown) => {
        setLoad({ status: 'ready', value: { ...value, titles: shown } });
        setBusy(false);
      },
      (e: unknown) => {
        setLoad({ status: 'ready', value });
        setTitlesError(describeError(e));
        setBusy(false);
      },
    );
  };
  return <MailView data={value} onRefresh={reload} busy={busy} onTitles={onTitles} titlesError={titlesError} />;
}
