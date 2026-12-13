import { describe, expect, it } from 'vitest';

import type { ActivityEntry } from '../../api/activity';
import { parseHealth, parseSecurity, type HealthAnswer } from '../../api/adminHealth';
import { utf8 } from '../../crypto/bytes';
import { historyDays } from './ActivityPanel';
import { healthAttention, healthTiles, KEY_FILE_STALE_DAYS } from './HealthSection';
import { setupAddress } from './invitationAddress';
import { flagWords } from './SecuritySection';

// The reworked Admin pages (ADR-0108): what Health, History and Security make of the server's answers.

const NOW = 1_800_000_000;
const DAY = 86_400;

const healthy: HealthAnswer = {
  version: '0.43.0',
  startedAtUnix: NOW - 4 * DAY,
  databaseBytes: 3 * 1024 * 1024 * 1024,
  databaseMillis: 3,
  history: { intact: true, entries: 18204, checkedAtUnix: NOW - 600, summary: 'verified' },
  mail: { setUp: true, problem: null, waiting: 0, failedThisWeek: 0 },
  keyFile: { atUnix: NOW - 10 * DAY, by: 'O1' },
};
const backups = { status: { last_backup_at: '2027-01-15T03:00:04Z' }, keysFile: {}, current: {}, files: [], notices: [] };
const names = new Map([['O1', 'Ana Ruiz']]);

describe('Health', () => {
  it('is all clear on a healthy server', () => {
    const tiles = healthTiles(healthy, backups, NOW, names);
    expect(tiles.map((t) => t.key)).toEqual(['server', 'backups', 'key_file', 'database', 'history', 'mail']);
    expect(tiles.filter((t) => t.attention)).toEqual([]);
    expect(tiles[0].line).toContain('up 4 days');
    expect(tiles[2].line).toContain('Ana Ruiz');
    expect(healthAttention(tiles, null)).toBe(0);
  });

  it('turns amber for an old key-file tick, a broken history, mail not set up and a backup notice', () => {
    const tiles = healthTiles(
      {
        ...healthy,
        keyFile: { atUnix: NOW - (KEY_FILE_STALE_DAYS + 4) * DAY, by: 'O1' },
        history: { intact: false, entries: 0, checkedAtUnix: NOW, summary: 'BROKEN at entry 12' },
        mail: { setUp: false, problem: 'not set up', waiting: null, failedThisWeek: null },
      },
      { ...backups, notices: ['The last backup failed.'] },
      NOW,
      names,
    );
    expect(tiles.filter((t) => t.attention).map((t) => t.key)).toEqual(['backups', 'key_file', 'history', 'mail']);
    expect(tiles[2].state).toBe(`Copy not checked for ${KEY_FILE_STALE_DAYS + 4} days`);
    expect(tiles[4].line).toBe('BROKEN at entry 12');
    const pending = { operators: [{ youMaySign: true }], settings: [], seats: [] } as never;
    expect(healthAttention(tiles, pending)).toBe(5);
  });

  it('reads the server answer', () => {
    const h = parseHealth(
      utf8(
        '{"databaseBytes":10,"databaseMillis":2,"history":null,"keyFile":null,"mail":{"failedThisWeek":null,"problem":"x","setUp":false,"waiting":null},"startedAt":5,"version":"1"}',
      ),
    );
    expect(h.history).toBeNull();
    expect(h.mail.setUp).toBe(false);
  });
});

function entry(seq: number, at: number, entryType: string, account = 'A1', client = '203.0.113.9'): ActivityEntry {
  return { seq, at, entryType, verified: true, account, name: 'Ada', client, via: '', reason: '', as: '' };
}

describe('History', () => {
  it('groups by day and folds a run of the same act', () => {
    const t = Date.UTC(2027, 0, 15, 12) / 1000;
    const rows = [
      entry(9, t, 'account_signin'),
      entry(8, t - 60, 'account_signin'),
      entry(7, t - 120, 'account_signin'),
      entry(6, t - 180, 'account_created'),
      entry(5, t - DAY, 'account_signin'),
    ];
    const days = historyDays(rows);
    expect(days.map((d) => d.day)).toEqual(['2027-01-15', '2027-01-14']);
    expect(days[0].lines.map((l) => (l.kind === 'burst' ? l.entries.length : 1))).toEqual([3, 1]);
  });
});

describe('Security', () => {
  it('says each flag in words, with the person and the address', () => {
    const s = parseSecurity(
      utf8(
        '{"flags":[{"account":"O1","at":1800000000,"count":1,"decided":null,"from":"198.51.100.7","id":"new_address:4","name":"","signal":"new_address"}],"scanned":40,"signals":[{"key":"new_address","on":true}]}',
      ),
    );
    const w = flagWords(s.flags[0], names);
    expect(w.what).toBe('Ana Ruiz signed in to Admin from a new address');
    expect(w.meta).toContain('198.51.100.7');
  });
});

describe('a setup code handed over', () => {
  it('goes after the # of /setup, so it never reaches a log', () => {
    expect(setupAddress('https://fathom.example/', 'op_ab12')).toBe('https://fathom.example/setup#op_ab12');
  });
});
