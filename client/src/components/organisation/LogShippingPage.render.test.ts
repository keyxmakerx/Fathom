import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { parseLogShipping, shipBody, shortFingerprint, type LogShipping } from '../../api/logShipping';
import type { VaultEntry } from '../../api/vault';
import { LogShippingView, draftOf, lastWords, requestOf, tokenLogins } from './LogShippingPage';

const FP = Array.from({ length: 32 }, (_, i) => i.toString(16).padStart(2, '0').toUpperCase()).join(':');
const noop = () => undefined;
const none: LogShipping = { hosts: [], waiting: 0, maxAgeDays: 7, settings: null };
const listed: LogShipping = { ...none, hosts: ['logs.northwind.example'] };
const on: LogShipping = {
  ...listed,
  waiting: 1,
  settings: {
    on: true,
    transport: 'syslog_tls',
    host: 'logs.northwind.example',
    port: 6514,
    path: '',
    level: 'names',
    pin: FP,
    credential: null,
    hasToken: false,
    setBy: 'A',
    setAt: 1_797_000_000_000,
    lastSentAt: 1_797_000_100_000,
    lastTryAt: 1_797_000_100_000,
    lastError: null,
    dropped: 0,
  },
};
const view = (data: LogShipping) =>
  renderToStaticMarkup(createElement(LogShippingView, { data, logins: [], busy: false, error: null, notice: null, look: null, onLook: noop, onSave: noop, onTest: noop }));

describe('Steward › Log shipping (sign-off d49)', () => {
  it('says the operator lists no log server, and keeps the switch shut', () => {
    const out = view(none);
    expect(out).toContain('FATHOM_LOG_SHIPPING_HOSTS');
    expect(out).toMatch(/data-testid="log-shipping-on"[^>]*disabled/);
  });

  it('pre-selects who, when, which design, the kind and the thing’s name, and says what never leaves', () => {
    const out = view(listed);
    expect(out).toMatch(/checked=""[^>]*\/><span>Who, when, which design, what kind of change, and the thing’s name/);
    expect(out).toContain('Note and doc text, login fields, serial numbers, files');
    expect(out).toContain('Fetch the certificate');
  });

  it('shows the pinned certificate and how the last send went', () => {
    const out = view(on);
    expect(out).toContain(`SHA-256 ${FP}`);
    expect(out).toContain('pinned');
    expect(lastWords(on)).toContain('received');
    expect(lastWords({ ...on, settings: { ...on.settings!, lastError: 'the log server closed the connection' } })).toContain('not sent');
  });

  it('turns a draft into a request only for a listed host, and only on with a pinned certificate', () => {
    const d = draftOf(listed);
    expect(requestOf({ ...d, host: 'elsewhere.example' }, listed.hosts)).toEqual({ problem: expect.stringContaining('not one this server') });
    expect(requestOf({ ...d, on: true }, listed.hosts)).toEqual({ problem: expect.stringContaining('accept it') });
    expect(requestOf({ ...d, on: true, pin: FP }, listed.hosts)).toMatchObject({ req: { port: 6514, host: 'logs.northwind.example' } });
    const https = { ...d, transport: 'https_json' as const, pin: FP, on: true, path: '/api/v1/logs' };
    expect(requestOf(https, listed.hosts)).toEqual({ problem: expect.stringContaining('vault login') });
    expect(requestOf({ ...https, credential: 'L1' }, listed.hosts)).toMatchObject({ req: { port: 443, credential: 'L1' } });
  });

  it('offers only API logins copied for Fathom as a token', () => {
    const entry = (id: string, kind: string, state: string) => ({ id, name: id, kind, fathom: { state } }) as unknown as VaultEntry;
    expect(tokenLogins([entry('a', 'api', 'on'), entry('b', 'login', 'on'), entry('c', 'api', 'off')]).map((l) => l.id)).toEqual(['a']);
  });
});

describe('the log shipping wire', () => {
  it('sends canonical JSON and leaves out a default port and an unused login', () => {
    const body = new TextDecoder().decode(
      shipBody({ on: true, transport: 'syslog_tls', host: ' Logs.Example.Org ', port: 6514, path: '/x', level: 'names', pin: FP, credential: 'L1' }),
    );
    expect(body).toBe(`{"host":"logs.example.org","level":"names","on":true,"pin":"${FP}","transport":"syslog_tls"}\n`);
  });

  it('reads the page, and shortens a fingerprint the way the page shows it', () => {
    const parsed = parseLogShipping(new TextEncoder().encode(JSON.stringify({ hosts: ['h'], waiting: 2, maxAgeDays: 7, settings: null })));
    expect(parsed).toEqual({ hosts: ['h'], waiting: 2, maxAgeDays: 7, settings: null });
    expect(shortFingerprint(FP)).toBe('00:01:…:1E:1F');
  });
});
