// Adding or changing a login (mockups r32-vault-look and r32-vault-lockout-b). Who holds it is
// chosen here; the recovery sheet is always added when the organisation has one. A login only
// its owner holds says so, and needs a tick: it dies with their vault.

import { useEffect, useMemo, useState } from 'react';

import { KIND_LABELS, LOGIN_KINDS, recordBreach, SNMP_AUTH_LABELS, SNMP_AUTHS, type LoginKind, type SnmpAuth, type UsedOn, type VaultEntry, type VaultOverview } from '../../api/vault';
import { effectivePolicy, timesBreached } from '../../vault/breach';
import type { Secret } from '../../vault/crypto';
import { chooseRecipients, holderAccounts, renameLogin, reshareLogin, storeLogin } from '../../vault/session';
import { describeError } from '../design/useDesignSession';
import { generatePassword } from '../../vault/generate';
import { canMakeKeys, isSshKey, makeEd25519Key, parseOpenSshKey } from '../../vault/sshKey';
import { VaultModal } from './Modal';
import type { VaultPlace } from './useVault';

export interface LoginDialogProps {
  organisation: string;
  overview: VaultOverview;
  place: VaultPlace | null;
  /** Absent to add one. */
  entry?: VaultEntry;
  /** The opened secret of `entry`, when changing it. */
  secret?: Secret;
  /** Devices to start with, when adding from a device's Logins tab. */
  usedOn?: UsedOn[];
  /** `note`: what the person still needs to know once it is saved (a breach check that did not run). */
  onDone: (entry: VaultEntry, note: string | null) => void;
  onClose: () => void;
}

/** What to tell the person once a login is saved, when its breach check did not fully happen:
 * the list could not be reached, or the result could not be recorded. Never silent. */
export function breachSaveNote({ listReached, recorded }: { listReached: boolean; recorded: boolean }): string | null {
  if (!listReached) return 'Saved. The breach list could not be reached, so this password is not checked yet. It is checked at a later unlock.';
  if (!recorded) return 'Saved. Its breach check ran but could not be recorded, so it shows “Not checked yet” until a later unlock checks it again.';
  return null;
}

export function LoginDialog({ organisation, overview, place, entry, secret, usedOn, onDone, onClose }: LoginDialogProps) {
  const [name, setName] = useState(entry?.name ?? '');
  const [kind, setKind] = useState<LoginKind>(entry?.kind ?? 'login');
  const [username, setUsername] = useState(secret?.username ?? '');
  const [password, setPassword] = useState(secret?.password ?? '');
  const [note, setNote] = useState(secret?.note ?? '');
  const [shown, setShown] = useState(false);
  /** A login signs in with a password or an SSH key (r117, finding 11). A key login keeps the
   * private key's text where a password would go. */
  const [signsIn, setSignsIn] = useState<'password' | 'key'>(secret && isSshKey(secret.password) ? 'key' : 'password');
  const [keyBusy, setKeyBusy] = useState(false);
  const [keyNote, setKeyNote] = useState<string | null>(null);
  const [copiedPublic, setCopiedPublic] = useState(false);
  const [devices, setDevices] = useState<UsedOn[]>(entry?.usedOn ?? usedOn ?? []);
  const [readOnly, setReadOnly] = useState(entry?.readOnly ?? false);
  const [snmpAuth, setSnmpAuth] = useState<SnmpAuth>(entry?.snmpAuth ?? 'sha256');
  const [privacy, setPrivacy] = useState(secret?.privacy ?? '');
  const [others, setOthers] = useState<string[]>(entry ? holderAccounts(entry).filter((a) => a !== overview.me) : []);
  const [aloneOk, setAloneOk] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** A breached password the policy only warns of, which this person chose to keep: for which. */
  const [keptBreached, setKeptBreached] = useState<string | null>(null);
  const [breachNote, setBreachNote] = useState<{ times: number; refuse: boolean } | null>(null);

  const people = overview.people.filter((p) => p.account !== overview.me);
  const alone = others.length === 0 && overview.recovery == null;
  const removed = entry ? holderAccounts(entry).filter((a) => a !== overview.me && !others.includes(a)) : [];
  const secretChanged =
    entry != null && secret != null && (username !== secret.username || password !== secret.password || note !== secret.note || privacy !== (secret.privacy ?? ''));
  const auth = kind === 'snmp' ? snmpAuth : null;
  const holdersChanged = entry != null && (removed.length > 0 || others.some((a) => !holderAccounts(entry).includes(a)));
  const detailsChanged =
    entry != null &&
    (name !== entry.name ||
      kind !== entry.kind ||
      readOnly !== entry.readOnly ||
      auth !== entry.snmpAuth ||
      JSON.stringify(devices) !== JSON.stringify(entry.usedOn));
  const theSecret = { username, password, note, ...(kind === 'snmp' && privacy ? { privacy } : {}) };
  const usesKey = kind === 'login' && signsIn === 'key';
  const keyComment = username.trim() ? `${username.trim()}@fathom` : 'fathom';
  const parsedKey = usesKey && password.trim() !== '' ? parseOpenSshKey(password, keyComment) : null;

  async function makeKey() {
    setKeyBusy(true);
    setKeyNote(null);
    try {
      if (!(await canMakeKeys())) {
        setKeyNote('This browser cannot make keys. Make one with ssh-keygen -t ed25519 -N "" and paste the private key here.');
        return;
      }
      const k = await makeEd25519Key(keyComment);
      setPassword(k.privateKey);
      setShown(false);
    } catch (e) {
      setKeyNote(describeError(e));
    } finally {
      setKeyBusy(false);
    }
  }

  const deviceChoices = useMemo(() => {
    if (!place) return [];
    return place.deviceIds
      .map((id) => ({ id, name: place.deviceName(id) ?? id }))
      .sort((a, b) => a.name.localeCompare(b.name));
  }, [place]);

  const toggleDevice = (id: string) => {
    if (!place) return;
    setDevices((d) => (d.some((u) => u.element === id && u.design === place.design) ? d.filter((u) => !(u.element === id && u.design === place.design)) : [...d, { design: place.design, element: id }]));
  };

  const policy = effectivePolicy(overview.breachPolicy, kind, entry?.critical ?? false);
  // A key is not a password anyone guesses, so it is never checked against the breach list.
  const newPassword = !usesKey && (!entry || (secret != null && password !== secret.password));

  /** Checks a new password against the breach list where the policy says to. Answers whether to
   * go on, and how many breaches it was found in (null when not checked). */
  async function breachGate(): Promise<{ go: boolean; times: number | null; unreached: boolean }> {
    if (!policy.level.enabled || !newPassword || password === '') return { go: true, times: null, unreached: false };
    let times: number;
    try {
      times = await timesBreached(password);
    } catch {
      // The list could not be reached: saving is not held hostage to a third party, but the
      // person is told the password was not checked (it is checked at a later unlock).
      setBreachNote(null);
      return { go: true, times: null, unreached: true };
    }
    if (times === 0) return { go: true, times, unreached: false };
    const refuse = policy.level.action === 'refuse';
    setBreachNote({ times, refuse });
    if (refuse) return { go: false, times, unreached: false };
    return { go: keptBreached === password, times, unreached: false };
  }

  async function save() {
    setBusy(true);
    setError(null);
    try {
      const gate = await breachGate();
      if (!gate.go) return;
      const recipients = await chooseRecipients(organisation, overview, others);
      const done = async (saved: VaultEntry) => {
        let recorded = true;
        if (gate.times !== null) {
          try {
            await recordBreach(organisation, saved.id, saved.epoch, gate.times > 0);
          } catch {
            recorded = false;
          }
        }
        onDone(saved, breachSaveNote({ listReached: !gate.unreached, recorded }));
      };
      if (!entry) {
        await done(await storeLogin(organisation, recipients, { name: name.trim(), kind, usedOn: devices, readOnly, snmpAuth: auth, secret: theSecret }));
        return;
      }
      let current = entry;
      if (detailsChanged) current = await renameLogin(organisation, entry.id, { ifVersion: current.version, name: name.trim(), kind, usedOn: devices, readOnly, snmpAuth: auth });
      if (secretChanged || holdersChanged) {
        current = await reshareLogin(organisation, current, recipients, secretChanged ? 'changed' : 'shared', theSecret);
      }
      await done(current);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  const dropped = useDroppedPreview(organisation, overview, others);
  const valid =
    name.trim().length > 0 &&
    (password.length > 0 || username.length > 0) &&
    (!usesKey || (parsedKey?.ok === true && username.trim().length > 0)) &&
    (!alone || aloneOk || entry != null);

  return (
    <VaultModal title={entry ? `Change ${entry.name}` : 'Add a login'} onClose={onClose} wide testId="vault-login-dialog">
      <form
        className="vault-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (valid && !busy) void save();
        }}
      >
        <div className="vault-row2">
          <label className="vault-field">
            <span className="vault-field__label">Name</span>
            <input className="vault-input" value={name} onChange={(e) => setName(e.target.value)} placeholder="admin" data-testid="vault-name" />
          </label>
          <label className="vault-field">
            <span className="vault-field__label">Kind</span>
            <select className="vault-input" value={kind} onChange={(e) => setKind(e.target.value as LoginKind)}>
              {LOGIN_KINDS.map((k) => (
                <option key={k} value={k}>
                  {KIND_LABELS[k]}
                </option>
              ))}
            </select>
          </label>
        </div>
        <p className="vault-small">The name is visible to admins. Do not put the password in it.</p>
        {kind === 'login' && (
          <div className="vault-field" data-testid="vault-signs-in">
            <span className="vault-field__label">Signs in with</span>
            <span className="vault-inline">
              <label className="vault-check">
                <input
                  type="radio"
                  name="vault-signs-in"
                  checked={signsIn === 'password'}
                  onChange={() => {
                    setSignsIn('password');
                    if (isSshKey(password)) setPassword('');
                  }}
                  data-testid="vault-signs-in-password"
                />{' '}
                A password
              </label>
              <label className="vault-check">
                <input
                  type="radio"
                  name="vault-signs-in"
                  checked={signsIn === 'key'}
                  onChange={() => {
                    setSignsIn('key');
                    if (!isSshKey(password)) setPassword('');
                    setBreachNote(null);
                  }}
                  data-testid="vault-signs-in-key"
                />{' '}
                An SSH key
              </label>
            </span>
            {usesKey && (
              <p className="vault-small">
                With a key the device is never handed a secret: Fathom signs in by proving it holds the key, so a device that is replaced or taken over learns
                nothing it could use elsewhere. Fathom reads with an Ed25519 or ECDSA key that has no passphrase; the vault keeps it locked instead.
              </p>
            )}
          </div>
        )}
        <div className="vault-row2">
          <label className="vault-field">
            <span className="vault-field__label">{kind === 'snmp' ? 'User or community name' : kind === 'wifi' ? 'Network name (SSID)' : 'User name'}</span>
            {/* A device's login, never this person's own: `data-bwignore` tells Bitwarden to leave both
                fields alone. Its source (clients, main, read 2026-10-31,
                collect-autofill-content.service.ts) honours the attribute only for someone who has turned
                that setting on, so this narrows the offer rather than promising it never comes. */}
            <input className="vault-input vault-input--mono" value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="off" spellCheck={false} data-bwignore="" data-testid="vault-username" />
          </label>
          {usesKey ? (
            <SshKeyField value={password} shown={shown} busy={keyBusy} onShow={() => setShown(!shown)} onChange={setPassword} onMake={() => void makeKey()} />
          ) : (
          <label className="vault-field">
            <span className="vault-field__label">{kind === 'api' ? 'Key' : kind === 'snmp' ? 'Authentication password' : 'Password'}</span>
            <span className="vault-inline">
              <input
                className="vault-input vault-input--mono"
                type={shown ? 'text' : 'password'}
                value={password}
                onChange={(e) => {
                  setPassword(e.target.value);
                  setBreachNote(null);
                }}
                autoComplete="new-password"
                spellCheck={false}
                data-bwignore=""
                data-testid="vault-password"
              />
              <button type="button" className="btn btn-quiet" onClick={() => setShown(!shown)}>
                {shown ? 'Hide' : 'Show'}
              </button>
              <button
                type="button"
                className="btn"
                onClick={() => {
                  setPassword(generatePassword());
                  setShown(true);
                  setBreachNote(null);
                }}
                data-testid="vault-generate"
              >
                Generate one
              </button>
            </span>
          </label>
          )}
        </div>
        {usesKey && parsedKey && !parsedKey.ok && (
          <p className="vault-note vault-note--danger" role="alert" data-testid="vault-key-error">
            {parsedKey.why}
          </p>
        )}
        {usesKey && keyNote && (
          <p className="vault-note vault-note--caution" role="alert">
            {keyNote}
          </p>
        )}
        {usesKey && parsedKey?.ok && (
          <div className="vault-field" data-testid="vault-public-key">
            <span className="vault-field__label">Public key: put this on the device</span>
            <span className="vault-inline">
              <code className="vault-input vault-input--mono vault-public-key">{parsedKey.publicLine}</code>
              <button
                type="button"
                className="btn"
                onClick={() =>
                  void navigator.clipboard?.writeText(parsedKey.publicLine).then(() => {
                    setCopiedPublic(true);
                    setTimeout(() => setCopiedPublic(false), 2000);
                  })
                }
                data-testid="vault-copy-public"
              >
                {copiedPublic ? 'Copied' : 'Copy'}
              </button>
            </span>
            <p className="vault-small">
              Add it on the device as the SSH key of {username.trim() ? <code>{username.trim()}</code> : 'the user above'}, in a read-only role. The public key is safe to
              share; the private key leaves the vault only to sign in.
            </p>
          </div>
        )}
        {kind === 'snmp' && (
          <div className="vault-row2" data-testid="vault-snmp">
            <label className="vault-field">
              <span className="vault-field__label">SNMPv3 authentication</span>
              <select className="vault-input" value={snmpAuth} onChange={(e) => setSnmpAuth(e.target.value as SnmpAuth)} data-testid="vault-snmp-auth">
                {SNMP_AUTHS.map((a) => (
                  <option key={a} value={a}>
                    {SNMP_AUTH_LABELS[a]}
                  </option>
                ))}
              </select>
            </label>
            <label className="vault-field">
              <span className="vault-field__label">Privacy password (AES), if it differs</span>
              <input
                className="vault-input vault-input--mono"
                type={shown ? 'text' : 'password'}
                value={privacy}
                onChange={(e) => setPrivacy(e.target.value)}
                autoComplete="new-password"
                spellCheck={false}
                data-bwignore=""
                data-testid="vault-snmp-privacy"
              />
            </label>
          </div>
        )}
        {kind === 'snmp' && (
          <p className="vault-small">Fathom reads SNMPv3 with authentication and AES privacy only. MD5 and DES are not offered. Left empty, the privacy password is the authentication password.</p>
        )}
        {(kind === 'login' || kind === 'snmp' || kind === 'api') && (
          <div className="vault-field">
            <label className="vault-check">
              <input type="checkbox" checked={readOnly} onChange={(e) => setReadOnly(e.target.checked)} data-testid="vault-read-only" /> This is a read-only account
            </label>
            <p className="vault-small">
              {kind === 'api'
                ? 'Tick it only if the token’s role reads and cannot change anything, such as a NetBird service user with the Auditor role, a Proxmox token or a monitoring system user with a read-only role. Fathom can’t check that, so it reads a system only with a token that carries this tick.'
                : 'Tick it only if the device itself lets this account read and not change anything, such as an SNMPv3 user with no write view or a read-only role. Fathom can’t check that, so it reads a device only with a login that carries this tick.'}
            </p>
          </div>
        )}
        <label className="vault-field">
          <span className="vault-field__label">Note (sealed with the password)</span>
          <textarea className="vault-input vault-textarea" value={note} onChange={(e) => setNote(e.target.value)} rows={2} />
        </label>

        {deviceChoices.length > 0 && (
          <fieldset className="vault-fieldset">
            <legend className="vault-field__label">Used on</legend>
            <div className="vault-choices">
              {deviceChoices.map((d) => (
                <label key={d.id} className="vault-check">
                  <input type="checkbox" checked={devices.some((u) => u.element === d.id && u.design === place?.design)} onChange={() => toggleDevice(d.id)} /> {d.name}
                </label>
              ))}
            </div>
          </fieldset>
        )}

        <fieldset className="vault-fieldset">
          <legend className="vault-field__label">Who holds it</legend>
          <p className="vault-small">
            You{overview.recovery ? ', and the recovery sheet, so a forgotten passphrase or a person leaving never loses it' : ''}. Add
            colleagues who need it:
          </p>
          <div className="vault-choices">
            {people.map((p) => (
              <label key={p.account} className={p.key ? 'vault-check' : 'vault-check vault-check--off'}>
                <input
                  type="checkbox"
                  disabled={!p.key}
                  checked={others.includes(p.account)}
                  onChange={() => setOthers((o) => (o.includes(p.account) ? o.filter((x) => x !== p.account) : [...o, p.account]))}
                />{' '}
                {p.name}
                {!p.key && <span className="vault-small"> · has not set up their vault</span>}
              </label>
            ))}
            {people.length === 0 && <p className="vault-small">Nobody else in the organisation yet.</p>}
          </div>
          {dropped.map((d) => (
            <p key={d.name} className="vault-note vault-note--danger" role="alert">
              {d.name} {d.why}. They will not be given this login.
            </p>
          ))}
          {removed.length > 0 && (
            <p className="vault-note vault-note--caution">
              Taking someone off stops Fathom handing them the password. If they ever saw it, change it on the device too.
            </p>
          )}
        </fieldset>

        {alone && !entry && (
          <div className="vault-note vault-note--caution" data-testid="vault-alone">
            <p>
              <strong>Nobody else has a copy of this.</strong> If you forget your passphrase, or leave, it is gone for good. Nobody at
              Fathom or in your organisation can get it back. Share it with a colleague to be safe.
            </p>
            <label className="vault-check">
              <input type="checkbox" checked={aloneOk} onChange={(e) => setAloneOk(e.target.checked)} data-testid="vault-alone-ok" /> I understand it dies with my vault
            </label>
          </div>
        )}

        {breachNote && breachNote.refuse && (
          <p className="vault-note vault-note--danger" role="alert" data-testid="vault-breached">
            This password is in a list of breached passwords ({breachNote.times.toLocaleString()} times), and{' '}
            {policy.from === 'critical' ? 'this login is marked critical' : 'your organisation refuses those'}. Choose another;
            Generate one makes one that is not.
          </p>
        )}
        {breachNote && !breachNote.refuse && (
          <div className="vault-note vault-note--caution" role="alert" data-testid="vault-breached">
            <p>
              This password is in a list of breached passwords ({breachNote.times.toLocaleString()} times). Anyone trying passwords
              against your devices tries these first.
            </p>
            <label className="vault-check">
              <input type="checkbox" checked={keptBreached === password} onChange={(e) => setKeptBreached(e.target.checked ? password : null)} data-testid="vault-breached-ok" /> Save it
              anyway
            </label>
          </div>
        )}
        {policy.level.enabled && newPassword && !breachNote && (
          <p className="vault-small">Checked against a list of breached passwords when you save. Only five characters of its hash leave this browser.</p>
        )}
        {error && (
          <p className="vault-error" role="alert">
            {error}
          </p>
        )}
        <div className="vault-actions">
          <button type="submit" className="btn btn-main" disabled={!valid || busy || (entry != null && !secretChanged && !holdersChanged && !detailsChanged)} data-testid="vault-save">
            {busy ? 'Locking and saving…' : 'Save'}
          </button>
          <button type="button" className="btn" onClick={onClose} disabled={busy}>
            Cancel
          </button>
        </div>
      </form>
    </VaultModal>
  );
}

/** The people `chooseRecipients` will drop, shown before Save so nothing is a surprise. */
function useDroppedPreview(organisation: string, overview: VaultOverview, others: readonly string[]) {
  const [dropped, setDropped] = useState<{ name: string; why: string }[]>([]);
  const key = others.join(',');
  useEffect(() => {
    let live = true;
    void chooseRecipients(organisation, overview, others).then((r) => live && setDropped(r.dropped.filter((d) => !d.why.startsWith('has not set up'))));
    return () => {
      live = false;
    };
  }, [organisation, overview, key]);
  return dropped;
}

/** The private key of a key login: pasted, or made here. Hidden until asked for, as a password is. */
function SshKeyField({
  value,
  shown,
  busy,
  onShow,
  onChange,
  onMake,
}: {
  value: string;
  shown: boolean;
  busy: boolean;
  onShow: () => void;
  onChange: (v: string) => void;
  onMake: () => void;
}) {
  const has = value.trim() !== '';
  return (
    <div className="vault-field" data-testid="vault-ssh-key">
      <span className="vault-field__label">Private key</span>
      {has && !shown ? (
        <span className="vault-inline">
          <span className="vault-input vault-input--mono vault-mask vault-key-held" data-testid="vault-key-held">
            ••••••••••••••
          </span>
          <button type="button" className="btn btn-quiet" onClick={onShow}>
            Show
          </button>
          <button type="button" className="btn btn-quiet" onClick={() => onChange('')}>
            Clear
          </button>
        </span>
      ) : (
        <>
          <textarea
            className="vault-input vault-input--mono vault-textarea vault-key-text"
            value={value}
            onChange={(e) => onChange(e.target.value)}
            rows={has ? 6 : 3}
            spellCheck={false}
            autoComplete="off"
            data-bwignore=""
            placeholder="-----BEGIN OPENSSH PRIVATE KEY-----"
            data-testid="vault-key-text"
          />
          <span className="vault-inline">
            {has ? (
              <button type="button" className="btn btn-quiet" onClick={onShow}>
                Hide
              </button>
            ) : null}
            <button type="button" className="btn" onClick={onMake} disabled={busy} data-testid="vault-make-key">
              {busy ? 'Making…' : has ? 'Make a new key instead' : 'Make a new key'}
            </button>
          </span>
        </>
      )}
    </div>
  );
}
