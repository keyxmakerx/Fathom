import { useState } from 'react';

import type { BackupStatus } from '../../api/backups';
import { recordKeyFileChecked, type HealthAnswer } from '../../api/adminHealth';
import type { ConsolePending } from '../../api/adminConsole';
import { PageHeader } from '../ui/PageHeader';
import { SkeletonRows } from '../ui/Skeleton';
import { lastBackupSentence, sizeText } from './BackupsPanel';
import { describeConsoleError } from './describeConsoleError';
import { SignWaiting, signable } from './SignWaiting';
import './adminPages.css';

/** A key file nobody has ticked off for this long turns Health amber. */
export const KEY_FILE_STALE_DAYS = 90;

export interface Tile {
  key: 'server' | 'backups' | 'key_file' | 'database' | 'history' | 'mail';
  name: string;
  state: string;
  line: string;
  attention: boolean;
  action?: 'tick_key_file' | 'open_mail';
}

const DAY = 86_400;

function ago(seconds: number): string {
  if (seconds < 90) return 'just now';
  if (seconds < 90 * 60) return `${Math.round(seconds / 60)} minutes ago`;
  if (seconds < 36 * 3600) return `${Math.round(seconds / 3600)} hours ago`;
  return `${Math.round(seconds / DAY)} days ago`;
}

function day(unix: number): string {
  return new Date(unix * 1000).toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' });
}

/** Health's six tiles, from what the server answered. Pure, so it is tested without a server. `backups` is `null`
 * when the backup status could not be read. */
export function healthTiles(
  health: HealthAnswer,
  backups: BackupStatus | null,
  now: number,
  names: ReadonlyMap<string, string>,
): Tile[] {
  const up = now - health.startedAtUnix;
  const server: Tile = {
    key: 'server',
    name: 'Server',
    state: 'Running',
    line: `Version ${health.version} · up ${up < DAY ? ago(up).replace(' ago', '') : `${Math.floor(up / DAY)} days`} · database answers in ${health.databaseMillis} ms`,
    attention: false,
  };

  const backupTile: Tile =
    backups === null
      ? { key: 'backups', name: 'Backups', state: 'Could not be read', line: 'The backup status did not answer. Settings › Server shows more.', attention: true }
      : backups.notices.length > 0
        ? { key: 'backups', name: 'Backups', state: 'Needs you', line: backups.notices[0], attention: true }
        : {
            key: 'backups',
            name: 'Backups',
            state: backups.status.last_backup_at ? `Last ${backups.status.last_backup_at.slice(0, 10)}` : 'None yet',
            line: lastBackupSentence(backups.status),
            attention: false,
          };

  const tick = health.keyFile;
  const keyAge = tick ? Math.floor((now - tick.atUnix) / DAY) : null;
  const keyFile: Tile = {
    key: 'key_file',
    name: 'Key file',
    state: keyAge === null ? 'Copy never checked' : keyAge >= KEY_FILE_STALE_DAYS ? `Copy not checked for ${keyAge} days` : 'Copy checked',
    line: `${tick ? `Last ticked off by ${names.get(tick.by) ?? tick.by} on ${day(tick.atUnix)}.` : 'Nobody has ticked it off yet.'} Fathom cannot see where you keep it.`,
    attention: keyAge === null || keyAge >= KEY_FILE_STALE_DAYS,
    action: 'tick_key_file',
  };

  const database: Tile = {
    key: 'database',
    name: 'Database',
    state: sizeText(health.databaseBytes),
    line: 'What the database takes on disk, backups not counted.',
    attention: false,
  };

  const h = health.history;
  const history: Tile =
    h === null
      ? { key: 'history', name: 'Save history', state: 'Not checked yet', line: 'Checked when Health is opened.', attention: false }
      : h.intact
        ? { key: 'history', name: 'Save history', state: 'Unbroken', line: `Checked ${ago(now - h.checkedAtUnix)} · ${h.entries.toLocaleString()} entries`, attention: false }
        : { key: 'history', name: 'Save history', state: 'Broken', line: h.summary, attention: true };

  const m = health.mail;
  const mail: Tile = !m.setUp
    ? {
        key: 'mail',
        name: 'Mail',
        state: 'Not set up',
        line: 'Password resets and notices wait until it is.',
        attention: true,
        action: 'open_mail',
      }
    : (m.failedThisWeek ?? 0) > 0
      ? { key: 'mail', name: 'Mail', state: `${m.failedThisWeek} failed this week`, line: 'The Mail page says which and why.', attention: true, action: 'open_mail' }
      : {
          key: 'mail',
          name: 'Mail',
          state: 'Working',
          line: m.waiting === null ? 'The outbox could not be counted.' : m.waiting === 0 ? 'Nothing waiting to send.' : `${m.waiting} waiting to send.`,
          attention: false,
        };

  return [server, backupTile, keyFile, database, history, mail];
}

/** How many things on Health need this admin: amber tiles and signatures. The rail's dot and the Admin pill read it. */
export function healthAttention(tiles: readonly Tile[], pending: ConsolePending | null): number {
  return tiles.filter((t) => t.attention).length + (pending ? signable(pending) : 0);
}

export interface HealthSectionProps {
  actingOperatorId: string;
  health: { status: 'loading' } | { status: 'error'; message: string } | { status: 'ready'; value: HealthAnswer };
  backups: BackupStatus | null;
  pending: ConsolePending | null;
  names: ReadonlyMap<string, string>;
  onChanged: () => void;
  onOpenMail: () => void;
}

export function HealthSection({ actingOperatorId, health, backups, pending, names, onChanged, onOpenMail }: HealthSectionProps) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const tickKeyFile = async () => {
    setBusy(true);
    setError(null);
    try {
      await recordKeyFileChecked();
      onChanged();
    } catch (e) {
      setError(describeConsoleError(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="console__section" aria-label="Health" data-testid="console-health">
      <PageHeader
        title="Health"
        lede="How this server is doing. Amber means it needs you; the Admin pill turns amber too."
        tip="Health is checked each time you open it. Backups and the key file are what you tell Fathom when Fathom cannot see them."
      />
      {pending && <SignWaiting actingOperatorId={actingOperatorId} pending={pending} names={names} onChanged={onChanged} />}
      {health.status === 'loading' && <SkeletonRows label="Checking the server…" rows={3} />}
      {health.status === 'error' && <p className="console__error">Health could not be read: {health.message}</p>}
      {health.status === 'ready' && (
        <div className="health-tiles">
          {healthTiles(health.value, backups, Math.floor(Date.now() / 1000), names).map((t) => (
            <div key={t.key} className={t.attention ? 'health-tile health-tile--attn' : 'health-tile'} data-testid={`health-${t.key}`}>
              <div className="health-tile__name">{t.name}</div>
              <div className="health-tile__state">{t.state}</div>
              <div className="health-tile__line">{t.line}</div>
              {t.action === 'tick_key_file' && t.attention && (
                <div className="health-tile__act">
                  <button type="button" className="btn btn-small" disabled={busy} onClick={() => void tickKeyFile()}>
                    {busy ? 'Recording…' : 'I checked the copy'}
                  </button>
                </div>
              )}
              {t.action === 'open_mail' && (
                <div className="health-tile__act">
                  <button type="button" className="btn btn-small" onClick={onOpenMail}>
                    {health.value.mail.setUp ? 'Open Mail' : 'Set up mail'}
                  </button>
                </div>
              )}
            </div>
          ))}
        </div>
      )}
      {error && (
        <p className="console__error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}
