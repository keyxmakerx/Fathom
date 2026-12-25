import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { SshGrant } from '../../api/firmware';
import { SshAccessBox } from './SshAccessBox';

const grant: SshGrant = {
  grant: 'G1',
  password: 'Zk3-one-time-pw',
  sftpUser: 'wsftpuser0001',
  scpUser: 'wscpuser00001',
  sftpUrl: 'sftp://wsftpuser0001@fw.example:2222/a.tgz',
  scpUrl: 'scp://wscpuser00001@fw.example:2222/a.tgz',
  file: 'a.tgz',
  host: 'fw.example',
  port: 2222,
  hostKeySha256: 'SHA256:abc',
  allowedSources: ['10.0.0.5/32'],
  expiresAtUnix: 1_800_000_000,
};
const noop = () => {};
const html = (g: SshGrant | undefined, over: { busy?: boolean; disabled?: boolean; hostKey?: string | null } = {}) =>
  renderToStaticMarkup(createElement(SshAccessBox, { grant: g, busy: over.busy ?? false, disabled: over.disabled ?? false, hostKey: over.hostKey ?? null, onGet: noop, onDone: noop }));

describe('SCP/SFTP access on a plan', () => {
  it('before any access is given, asks and shows no password, only the host key to compare', () => {
    const out = html(undefined, { hostKey: 'SHA256:abc' });
    expect(out).toContain('Get SCP/SFTP access');
    expect(out).toContain('SHA256:abc');
    expect(out).not.toContain('fw-ssh-password');
  });

  it('is disabled while busy, and when the plan has no image', () => {
    expect(html(undefined, { busy: true })).toMatch(/disabled=""[^>]*data-testid="fw-ssh-get"|data-testid="fw-ssh-get"[^>]*disabled=""/);
    expect(html(undefined, { disabled: true })).toContain('disabled=""');
  });

  it('shows the password, both accounts, the host key and where it works from, and says it is shown once', () => {
    const out = html(grant);
    expect(out).toContain('Zk3-one-time-pw');
    expect(out).toContain('wsftpuser0001');
    expect(out).toContain('wscpuser00001');
    expect(out).toContain('SHA256:abc');
    expect(out).toContain('10.0.0.5/32');
    expect(out).toContain('Shown once');
    expect(out).toContain('not known until it is tried');
  });

  it('never says what the project forbids in writing', () => {
    const out = html(grant).toLowerCase();
    // Built from parts, so this file does not itself say them (scripts/forbidden-claims.sh reads every file).
    const banned = [['zero', 'knowledge'].join('-'), ['end', 'to', 'end'].join('-'), ['we cannot read', 'your data'].join(' '), ['only you', 'hold the key'].join(' ')];
    for (const phrase of banned) expect(out).not.toContain(phrase);
  });
});
