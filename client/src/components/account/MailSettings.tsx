// Your account › Mail (ADR-0106): where notices go, and for each kind whether it comes at once,
// in the daily digest, or not at all. Password resets, invitations and security mails are not
// choices: they always go.

import { useEffect, useState, type FormEvent } from 'react';

import {
  addMailAddress,
  confirmMailAddress,
  fetchMyMail,
  forgetMailAddress,
  HOWS,
  NOTICE_KINDS,
  setMailChoices,
  type How,
  type MyMail,
  type NoticeKind,
} from '../../api/mail';
import { describeRefusal as describe } from '../../api/errors';
import '../../styles/appearance.css';
import './mailSettings.css';

export const KIND_LABEL: Record<NoticeKind, string> = {
  work_assigned: 'Work assigned to you',
  work_differently: 'A step of your work did not go to plan',
  work_started: 'Your work was started',
  work_done: 'Your work is done',
  work_due: 'Your work is due tomorrow',
  order_placed: 'A receipt for an order you place',
  order_done: 'Your order is finished',
  warranty_ending: 'A warranty is ending',
};

/** A line under a kind whose name does not say enough. */
export const KIND_HINT: Partial<Record<NoticeKind, string>> = {
  warranty_ending: 'Items in designs you can draw in, 30 days and 7 days before the end.',
};

const HOW_LABEL: Record<How, string> = { now: 'At once', digest: 'Daily', off: 'Off' };

/** An hour of the day in UTC, as this browser's local time. */
export function localHour(utcHour: number, now = new Date()): string {
  const d = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate(), utcHour));
  return d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}

function untilLabel(unix: number): string {
  return new Date(unix * 1000).toLocaleString([], { weekday: 'short', hour: '2-digit', minute: '2-digit' });
}

export interface MailSettingsViewProps {
  data: MyMail;
  busy: boolean;
  note: string | null;
  refusal: string | null;
  onAdd: (address: string) => void;
  onForget: () => void;
  onChoose: (kind: NoticeKind, how: How) => void;
  onHour: (utcHour: number) => void;
}

/** The section, given what the server answered. Separate so a test can render it. */
export function MailSettingsView({ data, busy, note, refusal, onAdd, onForget, onChoose, onHour }: MailSettingsViewProps) {
  const [typed, setTyped] = useState('');
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (typed.trim() !== '') onAdd(typed.trim());
  };
  const anyDigest = NOTICE_KINDS.some((k) => data.choices[k] === 'digest');
  return (
    <section className="signin__section" aria-labelledby="account-mail" data-testid="account-mail">
      <h2 className="signin__heading" id="account-mail">
        Mail
      </h2>
      {!data.links && (
        <p className="signin__hint" data-testid="account-mail-off">
          This server does not send mail yet. Your choices are kept for when it does.
        </p>
      )}
      <p className="signin__body" data-testid="account-mail-address">
        {data.address === null ? (
          'Your sign-in is not an email address, so nothing is mailed to you until you add one.'
        ) : (
          <>
            Notices go to <strong>{data.address}</strong>
            {data.addressSource === 'sign_in' ? ', your sign-in.' : ', an address you added. '}
            {data.addressSource === 'added' && (
              <button type="button" className="signin__switch" disabled={busy} onClick={onForget} data-testid="account-mail-forget">
                Stop using it
              </button>
            )}
          </>
        )}
      </p>
      {data.pending !== null && (
        <p className="signin__note" data-testid="account-mail-pending">
          A link went to <strong>{data.pending}</strong>. Open it while signed in to Fathom to start using that address
          {data.pendingUntilUnix !== null ? `; it works until ${untilLabel(data.pendingUntilUnix)}` : ''}.
        </p>
      )}
      <form className="signin__field" onSubmit={submit}>
        <label className="signin__label" htmlFor="account-mail-new">
          {data.address === null ? 'Mail notices to' : 'Mail notices somewhere else'}
        </label>
        <input
          id="account-mail-new"
          className="signin__input"
          type="email"
          autoComplete="email"
          maxLength={254}
          value={typed}
          onChange={(e) => setTyped(e.target.value)}
          disabled={busy}
        />
        <p className="signin__hint">Fathom mails a link there first. Only you, signed in here, can use it.</p>
        <button className="signin__submit" type="submit" disabled={busy || typed.trim() === ''}>
          Mail a link
        </button>
      </form>
      <table className="account-mail__choices" data-testid="account-mail-choices">
        <tbody>
          {NOTICE_KINDS.map((k) => (
            <tr key={k}>
              <th scope="row">
                {KIND_LABEL[k]}
                {KIND_HINT[k] ? <span className="account-mail__what">{KIND_HINT[k]}</span> : null}
              </th>
              <td>
                <div className="appearance__segments" role="radiogroup" aria-label={KIND_LABEL[k]}>
                  {HOWS.map((h) => (
                    <label key={h} className={`appearance__segment${data.choices[k] === h ? ' appearance__segment--on' : ''}`}>
                      <input
                        type="radio"
                        name={`account-mail-${k}`}
                        value={h}
                        checked={data.choices[k] === h}
                        disabled={busy}
                        onChange={() => onChoose(k, h)}
                      />
                      <span>{HOW_LABEL[h]}</span>
                    </label>
                  ))}
                </div>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <div className="signin__field">
        <label className="signin__label" htmlFor="account-mail-hour">
          Daily digest at
        </label>
        <select
          id="account-mail-hour"
          className="signin__input account-mail__hour"
          value={data.digestHourUtc}
          disabled={busy || !anyDigest}
          onChange={(e) => onHour(Number(e.target.value))}
        >
          {Array.from({ length: 24 }, (_, h) => (
            <option key={h} value={h}>
              {localHour(h)}
            </option>
          ))}
        </select>
        <p className="signin__hint">
          Your time. Only sent when something happened. Password resets, invitations and security notices (a new place signed in, a
          changed address) always come at once.
        </p>
      </div>
      {note && (
        <p className="signin__note" role="status">
          {note}
        </p>
      )}
      {refusal && (
        <div className="signin__refusal" role="alert">
          {refusal}
        </div>
      )}
    </section>
  );
}

/** Loads the section, and uses a confirmation link's token when the page was opened from one. */
export function MailSettings({ confirmToken }: { confirmToken?: string }) {
  const [data, setData] = useState<MyMail | null>(null);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    const first = confirmToken ? confirmMailAddress(confirmToken) : fetchMyMail();
    first
      .then((got) => {
        if (cancelled) return;
        setData(got);
        if (confirmToken) setNote(`Notices now go to ${got.address ?? 'that address'}.`);
      })
      .catch((e: unknown) => {
        if (cancelled) return;
        setRefusal(describe(e));
        if (confirmToken) fetchMyMail().then((got) => !cancelled && setData(got), () => undefined);
      });
    return () => {
      cancelled = true;
    };
  }, [confirmToken]);

  const act = async (run: () => Promise<MyMail>, said: (m: MyMail) => string | null) => {
    setBusy(true);
    setNote(null);
    setRefusal(null);
    try {
      const got = await run();
      setData(got);
      setNote(said(got));
    } catch (e) {
      setRefusal(describe(e));
      // A choice is shown at once; when the server refused it, show what it holds instead.
      fetchMyMail().then(setData, () => undefined);
    } finally {
      setBusy(false);
    }
  };

  if (data === null) {
    return (
      <section className="signin__section" data-testid="account-mail">
        <h2 className="signin__heading" id="account-mail">
          Mail
        </h2>
        {refusal ? (
          <div className="signin__refusal" role="alert">
            {refusal}
          </div>
        ) : (
          <p className="signin__hint">Loading…</p>
        )}
      </section>
    );
  }
  return (
    <MailSettingsView
      data={data}
      busy={busy}
      note={note}
      refusal={refusal}
      onAdd={(address) => void act(() => addMailAddress(address), () => `A link is on its way to ${address}.`)}
      onForget={() => void act(forgetMailAddress, (m) => (m.address ? `Notices go to ${m.address} again.` : 'Nothing is mailed to you now.'))}
      onChoose={(k, h) => {
        setData({ ...data, choices: { ...data.choices, [k]: h } });
        void act(() => setMailChoices({ [k]: h }), () => 'Saved.');
      }}
      onHour={(hour) => {
        setData({ ...data, digestHourUtc: hour });
        void act(() => setMailChoices({}, hour), () => 'Saved.');
      }}
    />
  );
}
