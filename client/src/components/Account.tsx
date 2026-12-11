import { BackButton } from './ui/NavButtons';
import { useCallback, useEffect, useState, type FormEvent } from 'react';

import {
  confirmAppCode,
  enrolAppCode,
  fetchOwnName,
  hasAuthenticator as fetchHasAuthenticator,
  registerBrowserKey,
  setOwnName,
  setPassword,
  type TotpEnrolment,
} from '../api/credentials';
import { ApiRefusal } from '../api/errors';
import {
  addPasskey,
  listPasskeys,
  passkeysSupported,
  removePasskey,
  type PasskeyList,
  type PasskeySummary,
} from '../api/passkeys';
import { fetchOrganisations, setTypeItYourself, type Organisation } from '../api/organisations';
import { endOtherSessions, endSession, listSessions, type SessionSummary } from '../api/sessions';
import { rememberOwnName } from '../ownName';
import { getSession } from '../state/sessionState';
import { formatLastChange } from './inventory/rows';
import { QrCode } from '../qr';
import { Appearance } from './Appearance';
import { describeAppCodeRefusal } from './appCodeRefusal';
import { downloadBytes } from '../print/download';
import '../styles/signin.css';
import '../styles/authenticator.css';
import { KeySaveActions, KeySaveConfirm } from './ui/KeySave';

export interface AccountProps {
  /** Whose account this is — the address of the live session. Shown, and
   * used to file this browser's key once the authenticator app exists. */
  address: string;
  /** `'app-code'` when the server has just refused an ordinary route with
   * its `CredentialError::NoTotpEnrolled`: the account holds the operator
   * custody and its session may do nothing else until the second factor is
   * enrolled (ADR-0055 decision 10). `'settings'` is the ordinary screen a
   * signed-in person opens themselves.
   *
   * The name is the server's refusal, not a label anybody reads — ADR-0056
   * decision 4 renames what is shown, not what is routed. */
  purpose?: 'settings' | 'app-code';
  /** Called once the authenticator app is confirmed and its recovery codes
   * are saved, so the caller can leave this screen. */
  onDone?: () => void;
  /** A way back, for the person who opened this themselves. Absent on the
   * `'app-code'` purpose, where there is nowhere else to go until the second
   * factor is enrolled. */
  onClose?: () => void;
  /** Opens scrolled to one section: the account menu's "Signed-in browsers"
   * (ADR-0060 decision 7). */
  focus?: 'browsers';
  /** Called when the person turns "type it yourself" on in an organisation, so an open design can
   * show commands to be typed without being opened again. */
  onTypeItYourself?: (organisationId: string) => void;
}

/**
 * The credential screen for whoever is signed in: set or change the password,
 * and set up the authenticator app.
 *
 * Both acts are `/credentials/*` routes, which is the one place a setup
 * session may reach — so this same screen serves the person the server has
 * just stopped for having no second factor and the person who came here on
 * purpose. What changes between them is the sentence at the top and whether
 * there is a way out; the controls are the same controls.
 *
 * **ADR-0057 decision 3.** The password form now asks for the current
 * password too — the server's `POST /credentials/password` checks it once
 * one is set (ASVS 6.2.3) — and this screen asks `GET /credentials/status`
 * once, on open, so the authenticator section knows whether it is a first
 * enrolment or a replacement that needs re-authenticating.
 */
export function Account({ address, purpose = 'settings', onDone, onClose, focus, onTypeItYourself }: AccountProps) {
  useEffect(() => {
    if (focus === 'browsers') document.getElementById('account-browsers')?.scrollIntoView();
  }, [focus]);

  // `null` while unknown; the authenticator section defaults to "first
  // enrolment" until this answers, which is the state a fresh session with
  // no authenticator would leave it in anyway.
  const [hasAuthenticator, setHasAuthenticator] = useState<boolean | null>(null);
  // A new password ends every other session, so the list below reads again.
  const [sessionsRead, setSessionsRead] = useState(0);
  useEffect(() => {
    let cancelled = false;
    fetchHasAuthenticator()
      .then((confirmed) => {
        if (!cancelled) setHasAuthenticator(confirmed);
      })
      .catch(() => {
        if (!cancelled) setHasAuthenticator(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // The settings screen is long: on a wide window its sections sit in two
  // columns rather than one tall strip, the page scrolls instead of clipping
  // its top, and Back is at the top where it is seen first.
  const settings = purpose === 'settings';
  return (
    // Sign-off ui-r1-rules: the settings are a page inside the app, under the bar, with the one Back at its top
    // left. Only the app-code demand, which nothing else may be reached around, keeps the sign-in card.
    <div className={settings ? 'account-page' : 'signin'}>
      <div className={settings ? 'account__card' : 'signin__card'}>
        {settings && onClose && <BackButton className="account__back" onClick={onClose} />}
        <div className="account__head">
          <h1 className={settings ? 'page-head__title' : 'signin__title'}>{settings ? 'Your account' : 'Fathom'}</h1>
        </div>
        <p className="signin__subtitle">
          {purpose === 'app-code'
            ? 'This account is a server admin, so it needs an authenticator app before anything else.'
            : `Signed in as ${address}.`}
        </p>

        <div className={settings ? 'account__grid' : undefined}>
          {settings && <NameForm address={address} />}

          {settings && <Appearance />}

          {settings && <PasswordForm address={address} onSet={() => setSessionsRead((n) => n + 1)} />}

          {settings && <SignedInBrowsers key={sessionsRead} />}

          {settings && <Passkeys hasAuthenticator={hasAuthenticator} />}

          {settings && <TypeItYourselfSettings onTurnedOn={onTypeItYourself} />}

          <AuthenticatorEnrolment
            address={address}
            onDone={() => onDone?.()}
            requiresReauth={hasAuthenticator === true}
          />
        </div>
      </div>
    </div>
  );
}

/**
 * "Type it yourself" (sign-off card r30-nocopy), per organisation: commands shown to be typed by hand,
 * in labelled parts, with no copy button. A person may turn it on for themselves; only a steward turns
 * it off, so the button asks once before it does.
 */
export function TypeItYourselfSettings({ onTurnedOn }: { onTurnedOn?: (organisationId: string) => void }) {
  const [orgs, setOrgs] = useState<Organisation[] | null>(null);
  const [asking, setAsking] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let cancelled = false;
    fetchOrganisations()
      .then((got) => {
        if (!cancelled) setOrgs(got);
      })
      .catch(() => {
        if (!cancelled) setOrgs([]);
      });
    return () => {
      cancelled = true;
    };
  }, []);
  if (orgs === null || orgs.length === 0) return null;
  const me = getSession();
  return (
    <section className="signin__section" data-testid="account-typing">
      <h2 className="signin__heading">Type it yourself</h2>
      <p className="signin__hint">
        Commands are shown to be typed by hand, in labelled parts, with no copy button, so you learn them. Links and
        hashes still copy. {orgs.every((o) => o.role === 'admin') ? 'As a Steward you can turn it on and off.' : 'You can turn it on; only a steward turns it off.'}
      </p>
      {error && (
        <p className="signin__refusal" role="alert">
          {error}
        </p>
      )}
      <ul className="signin__body">
        {orgs.map((o) => (
          <li key={o.organisationId}>
            <strong>{o.displayName}</strong>:{' '}
            {o.typeItYourself ? (
              o.role === 'admin' ? (
                // Sign-off rua-ui-audit, "steward off": a Steward is not told only a steward turns it off.
                // The server still decides.
                <>
                  on{' '}
                  <button
                    type="button"
                    className="signin__switch"
                    disabled={busy || me === null}
                    onClick={async () => {
                      if (me === null) return;
                      setBusy(true);
                      setError(null);
                      try {
                        const on = await setTypeItYourself(o.organisationId, me.accountId, false);
                        setOrgs((all) => all && all.map((x) => (x.organisationId === o.organisationId ? { ...x, typeItYourself: on } : x)));
                      } catch (e) {
                        setError(describe(e));
                      } finally {
                        setBusy(false);
                      }
                    }}
                  >
                    Turn off
                  </button>
                </>
              ) : (
                'on'
              )
            ) : asking === o.organisationId ? (
              <>
                {o.role === 'admin' ? 'Turn it on for yourself?' : 'Only a steward can turn it off again.'}{' '}
                <button
                  type="button"
                  className="signin__switch"
                  disabled={busy || me === null}
                  onClick={async () => {
                    if (me === null) return;
                    setBusy(true);
                    setError(null);
                    try {
                      const on = await setTypeItYourself(o.organisationId, me.accountId, true);
                      setOrgs((all) => all && all.map((x) => (x.organisationId === o.organisationId ? { ...x, typeItYourself: on } : x)));
                      if (on) onTurnedOn?.(o.organisationId);
                      setAsking(null);
                    } catch (e) {
                      setError(describe(e));
                    } finally {
                      setBusy(false);
                    }
                  }}
                >
                  Turn it on
                </button>{' '}
                <button type="button" className="signin__switch" onClick={() => setAsking(null)}>
                  Not now
                </button>
              </>
            ) : (
              <>
                off{' '}
                <button type="button" className="signin__switch" onClick={() => setAsking(o.organisationId)}>
                  Turn on
                </button>
              </>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

/** The name other people see beside this person's work: the people list,
 * history, the dots of who else is here. Set from the address when the account
 * was made; changed here. */
function NameForm({ address }: { address: string }) {
  const [name, setName] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [done, setDone] = useState(false);

  useEffect(() => {
    let cancelled = false;
    fetchOwnName()
      .then((current) => {
        if (!cancelled) {
          setName(current);
          rememberOwnName(address, current);
        }
      })
      .catch((error) => {
        console.error(error);
        if (!cancelled) setRefusal('Could not load your name.');
      });
    return () => {
      cancelled = true;
    };
  }, [address]);

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (name === null) return;
    setRefusal(null);
    setDone(false);
    setBusy(true);
    try {
      const saved = await setOwnName(name);
      setName(saved);
      // The bar's letters follow the new name at once (UI review r1, H7).
      rememberOwnName(address, saved);
      setDone(true);
    } catch (error) {
      console.error(error);
      setRefusal(describe(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="signin__section" onSubmit={handleSubmit} data-testid="account-name">
      <h2 className="signin__heading">Name</h2>
      <div className="signin__field">
        <label className="signin__label" htmlFor="account-name">
          Your name
        </label>
        <input
          id="account-name"
          className="signin__input"
          type="text"
          autoComplete="name"
          maxLength={80}
          value={name ?? ''}
          onChange={(event) => {
            setName(event.target.value);
            setDone(false);
          }}
          disabled={busy || name === null}
          required
        />
        <p className="signin__hint">What other people see beside your work, in place of your email address.</p>
      </div>
      <button className="signin__submit" type="submit" disabled={busy || name === null || name.trim() === ''}>
        {busy ? 'Saving…' : 'Save name'}
      </button>
      {done && <p className="signin__note">Saved.</p>}
      {refusal && (
        <div className="signin__refusal" role="alert">
          {refusal}
        </div>
      )}
    </form>
  );
}

/** Set or change the password (ADR-0057 decision 3). `address` finds this
 * browser's enrolled key when `current` is left blank. */
export function PasswordForm({ address, onSet }: { address: string; onSet?: () => void }) {
  const [current, setCurrent] = useState('');
  const [chosen, setChosen] = useState('');
  const [again, setAgain] = useState('');
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [done, setDone] = useState(false);

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setRefusal(null);
    setDone(false);
    if (chosen !== again) {
      // Checked here because the two fields exist here; every rule about
      // what a password may BE is the server's (`credentials.rs`'s policy,
      // whose refusals explain themselves and are shown verbatim below).
      setRefusal('The two passwords are not the same.');
      return;
    }
    setBusy(true);
    try {
      await setPassword(address, current, chosen);
      setCurrent('');
      setChosen('');
      setAgain('');
      setDone(true);
      onSet?.();
    } catch (error) {
      console.error(error);
      setRefusal(describe(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="signin__section" onSubmit={handleSubmit}>
      <h2 className="signin__heading">Password</h2>
      <div className="signin__field">
        <label className="signin__label" htmlFor="account-current-password">
          Current password
        </label>
        <input
          id="account-current-password"
          className="signin__input"
          type="password"
          autoComplete="current-password"
          value={current}
          onChange={(event) => setCurrent(event.target.value)}
          disabled={busy}
        />
        <p className="signin__hint">Leave this blank if you have never set a password yet.</p>
      </div>
      <div className="signin__field">
        <label className="signin__label" htmlFor="account-password">
          New password
        </label>
        <input
          id="account-password"
          className="signin__input"
          type="password"
          autoComplete="new-password"
          value={chosen}
          onChange={(event) => setChosen(event.target.value)}
          disabled={busy}
          required
        />
        <p className="signin__hint">
          At least fifteen characters. No composition rules and no expiry: length is the whole of the requirement.
        </p>
      </div>
      <div className="signin__field">
        <label className="signin__label" htmlFor="account-password-again">
          Again
        </label>
        <input
          id="account-password-again"
          className="signin__input"
          type="password"
          autoComplete="new-password"
          value={again}
          onChange={(event) => setAgain(event.target.value)}
          disabled={busy}
          required
        />
      </div>
      <button className="signin__submit" type="submit" disabled={busy || chosen.length === 0}>
        {busy ? 'Setting…' : 'Set password'}
      </button>
      {done && <p className="signin__note">Password set. Every other session of this account has ended.</p>}
      {refusal && (
        <div className="signin__refusal" role="alert">
          {refusal}
        </div>
      )}
    </form>
  );
}

/** Which session ending is being confirmed: one specific row, or every
 * other browser at once. `null` when nothing is being confirmed. */
type EndingTarget = { kind: 'one'; sessionId: string } | { kind: 'others' };

/** "Last active", in `formatLastChange`'s "DD Mon HH:MM" — the format the
 * Networks list already uses, not the browser's locale format (inconsistent
 * across browsers) or a relative age (needs a running clock on a screen
 * left open). */
function formatLastActive(unixSeconds: number): string {
  return formatLastChange(unixSeconds * 1000);
}

/**
 * ADR-0057 decision 8: "Signed-in browsers" (ASVS 5.0.0 7.5.2). One row per
 * live session, "This browser" on the current one and "Sign out" on the
 * rest; ending any other session needs a current authenticator code inline.
 */
export function SignedInBrowsers() {
  const [sessions, setSessions] = useState<SessionSummary[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [ending, setEnding] = useState<EndingTarget | null>(null);
  const [code, setCode] = useState('');
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const list = await listSessions();
      setSessions(list);
      setLoadError(null);
    } catch (error) {
      console.error(error);
      setLoadError('Could not load your signed-in browsers.');
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  function start(target: EndingTarget) {
    setEnding(target);
    setCode('');
    setRefusal(null);
  }

  async function confirm(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!ending) return;
    setBusy(true);
    setRefusal(null);
    try {
      if (ending.kind === 'others') {
        await endOtherSessions(code);
      } else {
        await endSession(ending.sessionId, code);
      }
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

  const others = sessions?.filter((s) => !s.isCurrent) ?? [];
  // Polish (ui-r1-rules): one browser reopened all afternoon left a wall of identical rows. This one first, then the
  // five most recently active; the rest wait behind "Show all", and "Sign out all other browsers" still reaches them.
  const [showAll, setShowAll] = useState(false);
  const SHOWN = 5;
  const ordered = sessions == null ? null : [...sessions].sort((x, y) => Number(y.isCurrent) - Number(x.isCurrent) || y.lastActiveUnix - x.lastActiveUnix);
  const listed = ordered == null ? null : showAll ? ordered : ordered.slice(0, SHOWN + 1);
  const hidden = ordered == null || listed == null ? 0 : ordered.length - listed.length;

  return (
    <div className="signin__section">
      <h2 className="signin__heading" id="account-browsers">
        Signed-in browsers
      </h2>
      {loadError && (
        <div className="signin__refusal" role="alert">
          {loadError}
        </div>
      )}
      {listed && (
        <ul className="account__sessions">
          {listed.map((session) => (
            <li key={session.sessionId} className="account__session">
              <span className="account__session-info">
                <span className="account__session-browser">{session.browserLabel ?? 'Unknown browser'}</span>
                <span className="account__session-address">
                  {session.addressClass ?? 'Unknown address'}
                  {session.addressChanged ? ' — address changed since sign-in' : ''}
                </span>
                <span className="account__session-active">Last active {formatLastActive(session.lastActiveUnix)}</span>
              </span>
              {session.isCurrent ? (
                <span className="account__session-tag">This browser</span>
              ) : (
                <button
                  type="button"
                  className="signin__switch"
                  onClick={() => start({ kind: 'one', sessionId: session.sessionId })}
                >
                  Sign out
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      {hidden > 0 && (
        <button type="button" className="signin__switch" onClick={() => setShowAll(true)} data-testid="account-sessions-more">
          Show all {hidden + (listed?.length ?? 0)}
        </button>
      )}
      {others.length > 0 && (
        <button type="button" className="signin__switch" onClick={() => start({ kind: 'others' })}>
          Sign out all other browsers
        </button>
      )}
      <p className="signin__hint">
        Site sessions are not listed, end after 15 minutes idle, and never survive a reload.
      </p>
      {ending && (
        <form className="signin__field" onSubmit={confirm}>
          <label className="signin__label" htmlFor="signed-in-browsers-code">
            Verification code
          </label>
          <input
            id="signed-in-browsers-code"
            className="signin__input signin__input--mono"
            type="text"
            inputMode="numeric"
            autoComplete="one-time-code"
            spellCheck={false}
            value={code}
            onChange={(event) => setCode(event.target.value)}
            disabled={busy}
            required
          />
          <p className="signin__hint">The current code from your authenticator app, to confirm ending a session.</p>
          <button className="signin__submit" type="submit" disabled={busy || code.trim().length === 0}>
            {busy ? 'Ending…' : ending.kind === 'others' ? 'Sign out all other browsers' : 'Sign out'}
          </button>
          <button type="button" className="signin__switch" onClick={() => setEnding(null)} disabled={busy}>
            Cancel
          </button>
          {refusal && (
            <div className="signin__refusal" role="alert">
              {refusal}
            </div>
          )}
        </form>
      )}
    </div>
  );
}

/** What the Passkeys section says instead of offering "Add a passkey", or `null` when it may
 * offer it. Exported for its test. */
export function passkeyBlocker(
  list: PasskeyList | null,
  hasAuthenticator: boolean | null,
  supported: boolean,
): string | null {
  if (list && list.rpId === '') {
    return 'Passkeys are off on this server. An admin turns them on by giving the server its public address.';
  }
  if (!supported) return 'This browser cannot make passkeys.';
  if (hasAuthenticator === false) return 'Set up your authenticator app first. A passkey sits beside it, never instead of it.';
  return null;
}

/** "Last used" for a passkey: `never` when it has not signed in yet. */
function passkeyLastUsed(unixSeconds: number): string {
  return unixSeconds === 0 ? 'Never used' : `Last used ${formatLastActive(unixSeconds)}`;
}

/** A browser's own refusal of the ceremony (the person cancelled, or it timed out), said
 * plainly; anything else is the server's sentence. */
function describePasskeyError(error: unknown): string {
  if (error instanceof DOMException && (error.name === 'NotAllowedError' || error.name === 'AbortError')) {
    return 'No passkey was made. The request was cancelled or timed out.';
  }
  if (error instanceof DOMException && error.name === 'InvalidStateError') {
    return 'This device already holds a passkey for your account.';
  }
  return describe(error);
}

type PasskeyAct = { kind: 'add' } | { kind: 'remove'; passkey: PasskeySummary };

/**
 * ADR-0100: passkeys beside the authenticator app. A passkey answers the second sign-in step
 * with a touch instead of a typed code; the authenticator app and its recovery codes stay as
 * the way back. Adding and removing each ask for the current verification code.
 */
export function Passkeys({ hasAuthenticator }: { hasAuthenticator: boolean | null }) {
  const [list, setList] = useState<PasskeyList | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [act, setAct] = useState<PasskeyAct | null>(null);
  const [name, setName] = useState('');
  const [password, setPassword] = useState('');
  const [code, setCode] = useState('');
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [supported] = useState(passkeysSupported);

  const load = useCallback(async () => {
    try {
      setList(await listPasskeys());
      setLoadError(null);
    } catch (error) {
      console.error(error);
      setLoadError('Could not load your passkeys.');
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  function start(next: PasskeyAct) {
    setAct(next);
    setName('');
    setPassword('');
    setCode('');
    setRefusal(null);
  }

  async function confirm(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!act) return;
    setBusy(true);
    setRefusal(null);
    try {
      if (act.kind === 'add') {
        await addPasskey(password, code, name);
      } else {
        await removePasskey(act.passkey.id, code);
      }
      setAct(null);
      setPassword('');
      setCode('');
      await load();
    } catch (error) {
      console.error(error);
      setRefusal(describePasskeyError(error));
    } finally {
      setBusy(false);
    }
  }

  const blocker = passkeyBlocker(list, hasAuthenticator, supported);
  const passkeys = list?.passkeys ?? [];

  return (
    <div className="signin__section" data-testid="account-passkeys">
      <h2 className="signin__heading" id="account-passkeys">
        Passkeys
      </h2>
      <p className="signin__hint">
        A passkey signs you in with your fingerprint, face or device PIN instead of a typed code. Your
        authenticator app and recovery codes stay as the way back if you lose the device.
      </p>
      {loadError && (
        <div className="signin__refusal" role="alert">
          {loadError}
        </div>
      )}
      {passkeys.length > 0 && (
        <ul className="account__sessions">
          {passkeys.map((passkey) => (
            <li key={passkey.id} className="account__session">
              <span className="account__session-info">
                <span className="account__session-browser">{passkey.name}</span>
                <span className="account__session-active">
                  Added {formatLastActive(passkey.createdAtUnix)} · {passkeyLastUsed(passkey.lastUsedAtUnix)}
                </span>
                {passkey.synced && <span className="account__session-address">Synced to your other devices</span>}
              </span>
              <button
                type="button"
                className="signin__switch"
                onClick={() => start({ kind: 'remove', passkey })}
              >
                Remove
              </button>
            </li>
          ))}
        </ul>
      )}
      {list && passkeys.length === 0 && !blocker && <p className="signin__hint">No passkeys yet.</p>}
      {blocker ? (
        <p className="signin__hint">{blocker}</p>
      ) : (
        list && !act && (
          <button type="button" className="signin__switch" onClick={() => start({ kind: 'add' })}>
            Add a passkey
          </button>
        )
      )}
      {act && (
        <form className="signin__field" onSubmit={confirm}>
          {act.kind === 'add' && (
            <>
              <label className="signin__label" htmlFor="passkey-name">
                Name
              </label>
              <input
                id="passkey-name"
                className="signin__input"
                type="text"
                maxLength={64}
                placeholder="Work laptop"
                value={name}
                onChange={(event) => setName(event.target.value)}
                disabled={busy}
                required
              />
              <p className="signin__hint">So you can tell your passkeys apart.</p>
            </>
          )}
          {act.kind === 'add' ? (
            <ReauthFields
              password={password}
              code={code}
              onPassword={setPassword}
              onCode={setCode}
              disabled={busy}
              idPrefix="passkey-add"
              codeHint="The current code from your authenticator app. Your browser then asks you to make the passkey, and your other signed-in browsers are signed out."
            />
          ) : (
            <>
              <label className="signin__label" htmlFor="passkey-code">
                Verification code
              </label>
              <input
                id="passkey-code"
                className="signin__input signin__input--mono"
                type="text"
                inputMode="numeric"
                autoComplete="one-time-code"
                spellCheck={false}
                value={code}
                onChange={(event) => setCode(event.target.value)}
                disabled={busy}
                required
              />
              <p className="signin__hint">
                The current code from your authenticator app, to remove “{act.passkey.name}”. Your other signed-in
                browsers are signed out.
              </p>
            </>
          )}
          <button
            className="signin__submit"
            type="submit"
            disabled={
              busy ||
              code.trim().length === 0 ||
              (act.kind === 'add' && (name.trim().length === 0 || password.length === 0))
            }
          >
            {act.kind === 'add' ? (busy ? 'Waiting for your browser…' : 'Add passkey') : busy ? 'Removing…' : 'Remove passkey'}
          </button>
          <button type="button" className="signin__switch" onClick={() => setAct(null)} disabled={busy}>
            Cancel
          </button>
          {refusal && (
            <div className="signin__refusal" role="alert">
              {refusal}
            </div>
          )}
        </form>
      )}
    </div>
  );
}

type EnrolmentStage =
  | { kind: 'idle' }
  | { kind: 'drawing' }
  | { kind: 'enrolled'; enrolment: TotpEnrolment }
  | { kind: 'confirming'; enrolment: TotpEnrolment }
  | { kind: 'recovery'; codes: string[] };

/** Which of this component's two screens is up. The caller cannot see it
 * from the outside — the enrolment the server drew is held in here — and the
 * first run needs it: its progress line says which of five screens a person
 * is on, and the recovery codes are step 4 (ADR-0056 decision 2). `'done'` is
 * the moment the codes are dismissed, said once, beside `onDone`. */
export type AuthenticatorEnrolmentStage = 'setup' | 'recovery' | 'done';

/**
 * Who writes the heading over this component's screens.
 *
 * `'own'` — it writes its own, which is what the account screen wants: this
 * component is one section of that page and nothing above it names the step.
 * `'none'` — the caller has already written one, and a second would be two
 * headings on one screen. The first run is that caller: it draws its step
 * name and its progress line over this component, and until 2026-09-22 drew
 * them over the component's own heading as well, so steps 3 and 4 each showed
 * the same thing twice.
 */
export type EnrolmentHeading = 'own' | 'none';

export interface AuthenticatorEnrolmentProps {
  address: string;
  onDone: () => void;
  /** Called whenever the screen below changes, and with `'setup'` when the
   * secret is first drawn. Optional: the account screen has no progress line
   * and does not care. */
  onStage?: (stage: AuthenticatorEnrolmentStage) => void;
  /** Default `'own'`. See [`EnrolmentHeading`]. */
  heading?: EnrolmentHeading;
  /** True when this account already has a confirmed authenticator, so
   * drawing a new one is a replacement and needs the current password and a
   * current code from the one being replaced (ADR-0057 decision 3, ASVS
   * 7.5.1). Default `false`: a first enrolment, which `FirstRun.tsx` is
   * always for and needs neither. */
  requiresReauth?: boolean;
}

/**
 * Set up the authenticator app, in the three steps ADR-0056 decision 2 step 3
 * and decision 4 name: draw the secret and show it as a QR code with the
 * setup key beside it, prove a verification code made from it, then show the
 * ten recovery codes **once**.
 *
 * **The QR code is why this screen changed.** Bitwarden reads an
 * authenticator secret only by decoding a code out of a screenshot of the
 * visible tab; text and copy buttons are invisible to it (ADR-0056, *What was
 * looked at*). The previous screen had the secret as text alone, so a person
 * whose password manager holds their second factor could not enrol at all.
 * The code is drawn by `../qr`, in the page, so the
 * Content-Security-Policy does not move (decisions 5 and 7).
 *
 * The recovery codes are shown once because the server keeps only their
 * hashes (`credentials::backup_code_hash` — the column keeps its name,
 * decision 4); nothing here can fetch them again, so the step that dismisses
 * them asks the person to say they have them.
 */
export function AuthenticatorEnrolment({
  address,
  onDone,
  onStage,
  heading = 'own',
  requiresReauth = false,
}: AuthenticatorEnrolmentProps) {
  const [stage, setStage] = useState<EnrolmentStage>({ kind: 'idle' });
  const [code, setCode] = useState('');
  const [saved, setSaved] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  // ADR-0057 decision 3: the current password and a current code, asked
  // only when replacing a confirmed authenticator.
  const [reauthPassword, setReauthPassword] = useState('');
  const [reauthCode, setReauthCode] = useState('');
  // Sign-off rua-ui-audit, "fold replace": the current password and code stay folded until Replace
  // is pressed, so an account page never holds an open code field nobody asked for (a password
  // manager stretched its fill menu between two of them).
  const [replacing, setReplacing] = useState(false);

  async function draw() {
    setRefusal(null);
    setStage({ kind: 'drawing' });
    try {
      const enrolment = requiresReauth ? await enrolAppCode(reauthPassword, reauthCode) : await enrolAppCode();
      setReauthPassword('');
      setReauthCode('');
      setStage({ kind: 'enrolled', enrolment });
      onStage?.('setup');
    } catch (error) {
      console.error(error);
      setStage({ kind: 'idle' });
      // ADR-0055 decision 10: an account that already has a second factor is
      // refused here, with a 409 — and `./appCodeRefusal.ts` maps that **by
      // status** to a sentence of this client's own. The server's body is not
      // read out: it was written for the server's log, and a client that
      // prints whatever arrives cannot promise what any screen says. Every
      // other refusal keeps its own wording.
      setRefusal(describeAppCodeRefusal(error));
    }
  }

  async function confirm(event: FormEvent<HTMLFormElement>, enrolment: TotpEnrolment) {
    event.preventDefault();
    setRefusal(null);
    setStage({ kind: 'confirming', enrolment });
    try {
      const codes = await confirmAppCode(code);
      setCode('');
      // The second factor exists now, so a key for this browser can be
      // registered without turning the next setup session into a full one —
      // see `../api/auth.ts`'s note on why the order matters. Best effort: it
      // costs the next sign-in its `A1` and nothing else.
      await registerBrowserKey(address).catch(() => {});
      setStage({ kind: 'recovery', codes });
      onStage?.('recovery');
    } catch (error) {
      console.error(error);
      setStage({ kind: 'enrolled', enrolment });
      setRefusal(describeAppCodeRefusal(error));
    }
  }

  async function copy(what: string, text: string) {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(what);
    } catch {
      // A browser that refuses the clipboard is not an error state: the
      // value is on the screen as text and can be selected by hand.
      setCopied(null);
    }
  }

  if (stage.kind === 'recovery') {
    return (
      <RecoveryCodesStage
        address={address}
        heading={heading}
        codes={stage.codes}
        saved={saved}
        onSavedChange={setSaved}
        onCopy={() => copy('recovery', recoveryCodeFile(address, stage.codes))}
        copied={copied === 'recovery'}
        onDownload={() => downloadRecoveryCodes(address, stage.codes)}
        onDone={() => {
          // **The flag does not outlive the screen.** It is the person's
          // answer about THESE ten codes; carrying it into a second
          // enrolment would arm the Done button before the second set had
          // been looked at.
          setSaved(false);
          setCopied(null);
          setStage({ kind: 'idle' });
          onStage?.('done');
          onDone();
        }}
      />
    );
  }

  if (stage.kind === 'enrolled' || stage.kind === 'confirming') {
    const { enrolment } = stage;
    return (
      <AuthenticatorSetupStage
        address={address}
        heading={heading}
        secretBase32={enrolment.secretBase32}
        otpauthUri={enrolment.otpauthUri}
        code={code}
        onCodeChange={setCode}
        onSubmit={(event) => confirm(event, enrolment)}
        refusal={refusal}
        busy={stage.kind === 'confirming'}
        onCopy={copy}
        copied={copied}
      />
    );
  }

  return (
    <div className="signin__section">
      {heading === 'own' && <h2 className="signin__heading">Authenticator app</h2>}
      <p className="signin__body">
        A six-digit verification code from an authenticator app, beside your password. A server admin&apos;s account
        must have one.
        {requiresReauth &&
          ' This account already has one: replacing it needs the current password and a current code from it.'}
      </p>
      {requiresReauth && replacing && (
        <ReauthFields
          password={reauthPassword}
          code={reauthCode}
          onPassword={setReauthPassword}
          onCode={setReauthCode}
          disabled={stage.kind === 'drawing'}
        />
      )}
      {requiresReauth && !replacing ? (
        <button className="signin__submit" type="button" onClick={() => setReplacing(true)}>
          Replace the authenticator app
        </button>
      ) : (
        <button
          className="signin__submit"
          type="button"
          onClick={draw}
          disabled={stage.kind === 'drawing' || (requiresReauth && reauthCode.trim().length === 0)}
        >
          {stage.kind === 'drawing' ? 'Drawing a secret…' : requiresReauth ? 'Replace it' : 'Set up an authenticator app'}
        </button>
      )}
      {requiresReauth && replacing && stage.kind !== 'drawing' && (
        <button
          type="button"
          className="signin__switch"
          onClick={() => {
            setReplacing(false);
            setReauthPassword('');
            setReauthCode('');
            setRefusal(null);
          }}
        >
          Cancel
        </button>
      )}
      {refusal && (
        <div className="signin__refusal" role="alert">
          {refusal}
        </div>
      )}
    </div>
  );
}

/** Replacing a confirmed authenticator asks for the current password and a current code from it
 * (ADR-0057 decision 3). Shown only once Replace is pressed. */
export function ReauthFields({
  password,
  code,
  onPassword,
  onCode,
  disabled,
  idPrefix = 'authenticator-reauth',
  codeHint = 'The current code from the authenticator being replaced.',
}: {
  password: string;
  code: string;
  onPassword: (v: string) => void;
  onCode: (v: string) => void;
  disabled: boolean;
  /** Keeps the ids unique when two sections on one page ask for both. */
  idPrefix?: string;
  codeHint?: string;
}) {
  return (
    <>
      <div className="signin__field">
        <label className="signin__label" htmlFor={`${idPrefix}-password`}>
          Current password
        </label>
        <input
          id={`${idPrefix}-password`}
          className="signin__input"
          type="password"
          autoComplete="current-password"
          value={password}
          onChange={(event) => onPassword(event.target.value)}
          disabled={disabled}
        />
      </div>
      <div className="signin__field">
        <label className="signin__label" htmlFor={`${idPrefix}-code`}>
          Verification code
        </label>
        <input
          id={`${idPrefix}-code`}
          className="signin__input signin__input--mono"
          type="text"
          inputMode="numeric"
          autoComplete="one-time-code"
          spellCheck={false}
          value={code}
          onChange={(event) => onCode(event.target.value)}
          disabled={disabled}
        />
        <p className="signin__hint">{codeHint}</p>
      </div>
    </>
  );
}

export interface AuthenticatorSetupStageProps {
  /** Whose account the code is for. Shown, so that a person with accounts on
   * more than one server knows which one they are about to bind a phone to. */
  address: string;
  /** Default `'own'`. See [`EnrolmentHeading`]: the first run writes the step
   * name itself and passes `'none'`, so one screen carries one heading. */
  heading?: EnrolmentHeading;
  /** The base32 secret, for typing in by hand — the **setup key**. */
  secretBase32: string;
  /** The same secret inside the `otpauth://` URI, which is what the QR code
   * says and what the password manager photographs. */
  otpauthUri: string;
  code: string;
  onCodeChange: (code: string) => void;
  onSubmit: (event: FormEvent<HTMLFormElement>) => void;
  /** A sentence to show, or `null`. Written by the caller; this component
   * does not interpret errors. */
  refusal: string | null;
  /** True while the code is with the server. */
  busy: boolean;
  onCopy?: (what: 'secret' | 'uri', text: string) => void;
  /** Which of the two copy buttons has just been pressed, if either. */
  copied?: string | null;
}

/**
 * Step 3 of ADR-0056 decision 2: the QR code, the setup key beside it, the
 * `otpauth://` link for whoever wants it, and one field.
 *
 * **Pure and prop-driven**, so a test can render it with fixture data. The
 * stateful `AuthenticatorEnrolment` above owns the enrolment the server drew
 * and passes its two strings in; this component holds nothing. That split is
 * the finding it closes: neither of the two screens ADR-0056 rewrote had a
 * test that rendered it, because rendering them meant spending a real
 * enrolment.
 */
export function AuthenticatorSetupStage({
  address,
  heading = 'own',
  secretBase32,
  otpauthUri,
  code,
  onCodeChange,
  onSubmit,
  refusal,
  busy,
  onCopy,
  copied = null,
}: AuthenticatorSetupStageProps) {
  return (
    <form className="signin__section" onSubmit={onSubmit}>
      {heading === 'own' && <h2 className="signin__heading">Set up your authenticator app</h2>}
      <p className="signin__body">
        For {address}. Scan the code with your authenticator app, then type the six digits it shows.
      </p>

      {/* The code first and large, and **beside it the setup key** —
          `docs/UI-SPEC.md`, "First run and sign-in", screen 3, in those
          words. The sentence above already says to scan it, so the column
          beside the picture carries the way in for a person whose app cannot
          use a camera, which is the only other thing this screen offers.
          `authenticator.css` stacks the two on a narrow viewport. */}
      <div className="authenticator__scan">
        <QrCode value={otpauthUri} label="The QR code for this account's authenticator app" />
        <div className="authenticator__beside">
          <p className="signin__label">Or enter this setup key</p>
          <p className="signin__mono signin__mono--wrap" data-testid="totp-secret">
            {secretBase32}
          </p>
          <button
            type="button"
            className="signin__switch"
            onClick={() => onCopy?.('secret', secretBase32)}
          >
            {copied === 'secret' ? 'Copied.' : 'Copy the setup key'}
          </button>
        </div>
      </div>

      {/* Closed by default. The URI holds the setup key, so it is one more
          place the secret is on screen; the person who wants it knows they
          want it. */}
      <details className="authenticator__reveal">
        <summary>Show the otpauth link</summary>
        <p className="signin__mono signin__mono--wrap" data-testid="totp-uri">
          {otpauthUri}
        </p>
        <button type="button" className="signin__switch" onClick={() => onCopy?.('uri', otpauthUri)}>
          {copied === 'uri' ? 'Copied.' : 'Copy the link'}
        </button>
      </details>

      <div className="signin__field">
        <label className="signin__label" htmlFor="account-code">
          Verification code
        </label>
        <input
          id="account-code"
          className="signin__input signin__input--mono"
          type="text"
          inputMode="numeric"
          // ADR-0056: Bitwarden finds this field by `autocomplete` first and
          // by keywords second (`inline-menu-field-qualification.service.ts`).
          autoComplete="one-time-code"
          spellCheck={false}
          value={code}
          onChange={(event) => onCodeChange(event.target.value)}
          disabled={busy}
          required
        />
        <p className="signin__hint">Enter the six digits the app shows to confirm it is set up.</p>
      </div>
      <button className="signin__submit" type="submit" disabled={busy || code.trim().length === 0}>
        {busy ? 'Checking…' : 'Confirm'}
      </button>
      {refusal && (
        <div className="signin__refusal" role="alert">
          {refusal}
        </div>
      )}
    </form>
  );
}

export interface RecoveryCodesStageProps {
  /** The account the codes open. In the file and on the screen, because ten
   * codes with no server named beside them are ten codes nobody dares
   * delete. */
  address: string;
  /** Default `'own'`. See [`EnrolmentHeading`]. */
  heading?: EnrolmentHeading;
  codes: readonly string[];
  /** The person's answer to "I have saved these". Held by the caller, so the
   * caller can clear it when this screen is left. */
  saved: boolean;
  onSavedChange: (saved: boolean) => void;
  onDone: () => void;
  onCopy?: () => void;
  copied?: boolean;
  onDownload?: () => void;
}

/**
 * Step 4 of ADR-0056 decision 2: the ten recovery codes, shown **once**.
 *
 * The server keeps only their hashes, so nothing can fetch them again; that
 * is why leaving this screen is gated on the person saying they have them,
 * and why the gate is a control they have to press rather than a sentence
 * they can scroll past.
 */
export function RecoveryCodesStage({
  address,
  heading = 'own',
  codes,
  saved,
  onSavedChange,
  onDone,
  onCopy,
  copied = false,
  onDownload,
}: RecoveryCodesStageProps) {
  return (
    <div className="signin__section">
      {heading === 'own' && <h2 className="signin__heading">Save your recovery codes</h2>}
      <p className="signin__body">
        Each of these works once, and stands in for the phone: if you cannot reach your authenticator app, type one
        of them where the verification code goes. They are shown now and never again — the server keeps only their
        hashes. They open {address}.
      </p>
      <ul className="authenticator__codes">
        {codes.map((recovery) => (
          <li key={recovery} className="authenticator__code">
            {recovery}
          </li>
        ))}
      </ul>
      {/* Sign-off ui-r1-rules: the one key-saving step, as for an organisation's key and the vault's kit. */}
      <KeySaveActions onCopy={() => onCopy?.()} copied={copied} onDownload={() => onDownload?.()} onPrint={() => window.print()} />
      <KeySaveConfirm saved={saved} onSavedChange={onSavedChange} savedLabel="I have saved these." onContinue={onDone} onCard />
    </div>
  );
}

/**
 * What the downloaded file and the "Copy all" button both say.
 *
 * The address is in it because a person may hold accounts on more than one
 * Fathom, and ten codes in a text file with nothing to say which server they
 * open are ten codes nobody will dare delete. The secret is **not** in it:
 * these are the codes, not the setup key.
 */
export function recoveryCodeFile(address: string, codes: readonly string[]): string {
  return [
    `Fathom recovery codes for ${address}`,
    'Each code works once, and stands in for your authenticator app.',
    '',
    ...codes,
    '',
  ].join('\n');
}

/** Save the recovery codes as a file, from this browser, with no server round
 * trip: the codes are already on the page and asking for them again would be
 * a second chance to lose them. */
function downloadRecoveryCodes(address: string, codes: readonly string[]): void {
  downloadBytes('fathom-recovery-codes.txt', recoveryCodeFile(address, codes), 'text/plain;charset=utf-8');
}

/** The server's own sentence, verbatim, or this screen's honest "it did not
 * complete". The password policy is the one refusal that explains itself
 * (`api.rs`'s `CredentialRefusal`); everything else is uniform on purpose and
 * is not interpreted here. */
export function describe(error: unknown): string {
  if (error instanceof ApiRefusal) {
    return error.retryAfterSeconds != null
      ? `${error.message} Try again in ${error.retryAfterSeconds}s.`
      : error.message;
  }
  return 'That did not complete. See the console for detail.';
}
