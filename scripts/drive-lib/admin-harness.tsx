// Harness for `drive-admin-console.mjs`, copied into client/src/ under this run's name only while that drive runs.
// Mounts the real App on an operator session, with the console's reads answered here: a server where a colleague
// asked for a new admin, a new admin waits for their setup code, the key file has not been ticked for 94 days and
// mail is not set up. What the page then draws is the client's own code.
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';

import './index.css';
import App from './App';
import { concatBytes, lp, u64LE } from './crypto/bytes';
import { generateKeyPair } from './crypto/keys';
import { setSession } from './state/sessionState';
import { overviewJson } from './components/console/EnginesSection.fixture';

declare global {
  interface Window {
    __posts__: string[];
  }
}

const ME = '01JADMINANARUIZ00000000001';
const SAM = '01JADMINSAMLEE000000000002';
const BEN = '01JADMINBENORTIZ0000000003';
const NOW = Math.floor(Date.now() / 1000);
const DAY = 86_400;
const enc = new TextEncoder();
const text = (s: string) => new Response(enc.encode(s) as BodyInit, { status: 200 });
const json = (v: unknown) => text(JSON.stringify(v));
const lps = (...parts: string[]) => new Response(concatBytes(...parts.map((p) => lp(enc.encode(p)))) as BodyInit, { status: 200 });

const scene = new URLSearchParams(location.search).get('scene') ?? 'busy';
const busy = scene === 'busy';
const aiScene = new URLSearchParams(location.search).get('ai') ?? 'off';

function activity(): Response {
  const rows: string[][] = [];
  let seq = 400;
  const at = (daysAgo: number, h: number, m: number) => {
    const d = new Date();
    d.setUTCDate(d.getUTCDate() - daysAgo);
    d.setUTCHours(h, m, 0, 0);
    return String(Math.floor(d.getTime() / 1000));
  };
  const push = (when: string, type: string, account: string, name: string, client: string, reason = '', as = '') =>
    rows.push([String(seq--), when, type, '1', account, name, client, client, reason, as]);
  push(at(0, 9, 42), 'operator_read', ME, 'Ana Ruiz', '203.0.113.20', '', 'admin');
  push(at(0, 9, 41), 'operator_signin', ME, 'Ana Ruiz', '203.0.113.20');
  for (let i = 0; i < 14; i++) push(at(0, 3, 40 - i), 'account_signin_failed', '', '', '198.51.100.77', 'password_refused');
  push(at(1, 16, 5), 'setting_requested', SAM, 'Sam Lee', '203.0.113.31', '', 'admin');
  push(at(1, 15, 58), 'operator_created', SAM, 'Sam Lee', '203.0.113.31', '', 'admin');
  push(at(1, 15, 50), 'account_signin', '01JACCOUNTMIA0000000000004', 'Mia Chen', '192.0.2.14');
  push(at(1, 15, 49), 'account_signin', '01JACCOUNTMIA0000000000004', 'Mia Chen', '192.0.2.14');
  push(at(1, 15, 48), 'account_signin', '01JACCOUNTMIA0000000000004', 'Mia Chen', '192.0.2.14');
  push(at(1, 15, 47), 'account_signin', '01JACCOUNTMIA0000000000004', 'Mia Chen', '192.0.2.14');
  push(at(2, 11, 3), 'account_created', '01JACCOUNTMIA0000000000004', 'Mia Chen', '203.0.113.20', '', 'admin');
  return new Response(concatBytes(...rows.map((r) => lp(enc.encode(r.join('\t'))))) as BodyInit, { status: 200 });
}

async function main() {
  window.__posts__ = [];
  const realFetch = window.fetch.bind(window);
  window.fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : (input as Request).url;
    const method = (init?.method ?? 'GET').toUpperCase();
    const p = new URL(url, location.origin).pathname;
    if (method === 'POST') window.__posts__.push(p);
    if (method === 'POST' && p === '/session/nonce') {
      return new Response(concatBytes(lp(crypto.getRandomValues(new Uint8Array(16))), u64LE(0)) as BodyInit, { status: 200 });
    }
    if (p === '/setup/state') return lps('done');
    if (p === '/placement/flag') return lps('yes', '');
    if (p === '/admin/operators') {
      const lines = [
        `${ME} Ana Ruiz - false false ana@example.org`,
        `${SAM} Sam Lee ${ME} false false sam@example.org`,
        ...(busy ? [`${BEN} Ben Ortiz ${ME} true false ben@example.org`] : []),
      ];
      return text(lines.join('\n') + '\n');
    }
    if (p === '/admin/accounts') {
      return text(
        ['01JACCOUNTMIA0000000000004\tmia@example.org\t0\tMia Chen', '01JACCOUNTRAJ0000000000005\traj@example.org\t0\tRaj Patel', `${ME}\tana@example.org\t0\tAna Ruiz`].join('\n') + '\n',
      );
    }
    if (p === '/admin/organisations/list') return text('01JORGHARBOUR000000000000A Harbour Networks\n01JORGNORTHLAB00000000000B North Lab\n');
    if (p === '/admin/notices') return new Response(new Uint8Array() as BodyInit, { status: 200 });
    if (p === '/admin/backups') {
      return lps(
        `last_backup_at ${new Date((NOW - 6 * 3600) * 1000).toISOString().slice(0, 19)}Z\nlast_backup_file fathom-nightly.fdata\nlast_backup_bytes 2254857830\nlast_result ok\n`,
        '',
        '',
        '',
        '',
      );
    }
    if (p === '/admin/health') {
      return json({
        version: '0.43.0',
        startedAt: NOW - 4 * DAY - 3600,
        databaseBytes: 3_221_225_472,
        databaseMillis: 3,
        history: { intact: true, entries: 18204, checkedAt: NOW - 540, summary: 'verified' },
        mail: busy ? { setUp: false, problem: 'not set up', waiting: null, failedThisWeek: null } : { setUp: true, problem: null, waiting: 0, failedThisWeek: 0 },
        keyFile: busy ? { at: NOW - 94 * DAY, by: SAM } : { at: NOW - 12 * DAY, by: ME },
      });
    }
    if (p === '/admin/pending' && aiScene === 'set') {
      // A later `ai` change waiting out its delay, asked by another admin who nobody can second.
      return json({
        operators: [],
        settings: [
          {
            id: '01JSETTINGAI00000000000001',
            key: 'ai',
            requestedBy: SAM,
            effectiveAt: NOW + DAY,
            secondedBy: null,
            needsSecond: false,
            youMaySign: false,
            valueDigest: '00'.repeat(32),
            summary: 'OpenAI at api.openai.com, model gpt-6-luna, with a new key',
          },
        ],
        seats: [],
      });
    }
    if (p === '/admin/pending') {
      return json(
        busy
          ? {
              operators: [
                {
                  id: '01JREQUESTDANA000000000009',
                  displayName: 'Dana Kim',
                  address: 'dana@example.org',
                  requestedBy: SAM,
                  requestedAt: NOW - 3600,
                  effectiveAt: NOW - 3600,
                  secondedBy: null,
                  needsSecond: true,
                  youMaySign: true,
                },
              ],
              settings: [],
              seats: [{ operator: BEN, displayName: 'Ben Ortiz', address: 'ben@example.org', requestedBy: ME, youMayHandOver: true }],
            }
          : { operators: [], settings: [], seats: [] },
      );
    }
    if (p === '/admin/security') {
      const hour = Math.floor(NOW / 3600) * 3600 - 6 * 3600;
      return json({
        signals: [
          { key: 'failed_signins', on: true },
          { key: 'new_address', on: true },
          { key: 'unusual_hours', on: true },
          { key: 'new_admin', on: true },
        ],
        scanned: 2000,
        flags: busy
          ? [
              { id: `failed_signins:${hour / 3600}`, signal: 'failed_signins', at: hour, account: '', name: '', from: '', count: 14, decided: null },
              { id: 'new_address:388', signal: 'new_address', at: NOW - 30 * 3600, account: SAM, name: '', from: '203.0.113.31', count: 1, decided: null },
              { id: 'new_admin:387', signal: 'new_admin', at: NOW - 30 * 3600, account: SAM, name: 'Sam Lee', from: '', count: 1, decided: { decision: 'looks_fine', by: ME, at: NOW - 20 * 3600 } },
            ]
          : [],
      });
    }
    // ADR-0109: `?ai=set` is a saved setting, `?ai=stopped` one the server switch holds off,
    // `?ai=hosts` an operator who listed a self-hosted server. The default is nothing saved.
    if (p === '/admin/ai') return json({ server: { allowed: aiScene !== 'stopped', reason: aiScene === 'stopped' ? 'Reviewing AI access' : null, version: 2 }, keys: [] });
    if (method === 'POST' && p === '/admin/ai/in-app/test') return json({ ok: true, reason: '', reply: 'ok', callsToday: 1, cap: 100 });
    if (p === '/admin/ai/in-app') {
      const providers = [
        { word: 'anthropic', label: 'Anthropic', host: 'api.anthropic.com' },
        { word: 'openai', label: 'OpenAI', host: 'api.openai.com' },
        { word: 'gemini', label: 'Google Gemini', host: 'generativelanguage.googleapis.com' },
        { word: 'compatible', label: 'OpenAI-compatible server', host: null },
      ];
      const saved = aiScene === 'set' || aiScene === 'stopped';
      return json({
        providers,
        listedHosts: aiScene === 'hosts' ? ['llm.harbour.example'] : [],
        serverSwitchAllowed: aiScene !== 'stopped',
        configured: saved,
        ...(saved ? { provider: 'anthropic', host: 'api.anthropic.com', model: 'claude-sonnet-5-6', keyOnFile: true } : {}),
        wouldRun: aiScene === 'set',
      });
    }
    if (p === '/admin/activity') return activity();
    if (p === '/admin/engines') return json(overviewJson);
    if (method === 'POST' && p.startsWith('/admin/operators/') && p.endsWith('/setup-code')) {
      // LP(subject) ‖ LP(token) ‖ LP(token id) ‖ u64(expires)
      const token = crypto.getRandomValues(new Uint8Array(32));
      return new Response(concatBytes(lp(enc.encode(BEN)), lp(token), lp(enc.encode('01JTOKEN')), u64LE(NOW + 3 * DAY)) as BodyInit, { status: 200 });
    }
    if (method === 'POST' && p.startsWith('/admin/')) return new Response(new Uint8Array() as BodyInit, { status: 200 });
    if (p.startsWith('/admin/')) return new Response('not in this harness\n', { status: 503 });
    return realFetch(input as RequestInfo, init);
  };

  setSession({
    sessionId: 'drive-session',
    kind: 'operator',
    token: new Uint8Array(32),
    sessionKeyPair: await generateKeyPair(),
    expiresAtUnix: NOW + 36_000,
    address: ME,
    accountId: ME,
  });

  createRoot(document.getElementById('root')!).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
}

void main();
