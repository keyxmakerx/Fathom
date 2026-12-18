import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { NOTICE_KINDS, parseMyMail, type MyMail } from '../../api/mail';
import { utf8 } from '../../crypto/bytes';
import { readMailLink } from './mailLink';
import { KIND_LABEL, localHour, MailSettingsView } from './MailSettings';

// Your account › Mail (ADR-0106): what the section says, given what the server answered.

const noop = () => undefined;
const choices = Object.fromEntries(NOTICE_KINDS.map((k) => [k, 'now'])) as MyMail['choices'];
const mine: MyMail = {
  address: 'sam@example.org',
  addressSource: 'sign_in',
  pending: null,
  pendingUntilUnix: null,
  choices,
  digestHourUtc: 7,
  links: true,
};
const view = (data: MyMail, extra: { note?: string; refusal?: string } = {}) =>
  renderToStaticMarkup(
    createElement(MailSettingsView, {
      data,
      busy: false,
      note: extra.note ?? null,
      refusal: extra.refusal ?? null,
      onAdd: noop,
      onForget: noop,
      onChoose: noop,
      onHour: noop,
    }),
  );

describe('Your account › Mail', () => {
  it('says where notices go and offers every kind three ways', () => {
    const out = view(mine);
    expect(out).toContain('Notices go to <strong>sam@example.org</strong>, your sign-in.');
    expect(out).not.toContain('account-mail-forget');
    for (const k of NOTICE_KINDS) expect(out).toContain(KIND_LABEL[k]);
    expect(out.match(/type="radio"/g)).toHaveLength(NOTICE_KINDS.length * 3);
    expect(out).not.toContain('account-mail-off');
  });

  it('offers to stop using an added address, and shows one waiting for its link', () => {
    const out = view({ ...mine, address: 'ops@example.net', addressSource: 'added', pending: 'new@example.net', pendingUntilUnix: 1_794_679_445 });
    expect(out).toContain('an address you added');
    expect(out).toContain('account-mail-forget');
    expect(out).toContain('A link went to <strong>new@example.net</strong>');
  });

  it('says nothing is mailed when the sign-in is not an address, and when the server sends no mail', () => {
    const out = view({ ...mine, address: null, addressSource: null, links: false });
    expect(out).toContain('nothing is mailed to you until you add one');
    expect(out).toContain('account-mail-off');
  });

  it('only lets the digest hour change once something goes in the digest', () => {
    expect(view(mine)).toMatch(/<select[^>]*disabled/);
    expect(view({ ...mine, choices: { ...choices, work_done: 'digest' } })).not.toMatch(/<select[^>]*disabled/);
  });

  it('shows the hour in this browser’s time', () => {
    const at = new Date(Date.UTC(2026, 11, 12, 7));
    expect(localHour(7)).toBe(at.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }));
  });

  it('reads the server’s answer and refuses a choice it does not know', () => {
    const wire = {
      address: 'sam@example.org',
      address_source: 'sign_in',
      pending: null,
      pending_until: null,
      choices: Object.fromEntries(NOTICE_KINDS.map((k) => [k, 'digest'])),
      digest_hour: 7,
      links: true,
    };
    const got = parseMyMail(utf8(JSON.stringify(wire)));
    expect(got.addressSource).toBe('sign_in');
    expect(got.choices.order_done).toBe('digest');
    expect(() => parseMyMail(utf8(JSON.stringify({ ...wire, choices: { ...wire.choices, work_done: 'weekly' } })))).toThrow();
    expect(() => parseMyMail(utf8(JSON.stringify({ ...wire, choices: {} })))).toThrow();
  });
});

describe('Links in mail', () => {
  it('reads the four shapes and nothing else', () => {
    const token = 'ab'.repeat(32);
    expect(readMailLink('#work')).toEqual({ kind: 'work' });
    expect(readMailLink('#account')).toEqual({ kind: 'account', mail: false });
    expect(readMailLink('#account-mail')).toEqual({ kind: 'account', mail: true });
    expect(readMailLink(`#mail-confirm=${token}`)).toEqual({ kind: 'confirm', token });
    expect(readMailLink(`#mail-confirm=${token}0`)).toBeNull();
    expect(readMailLink('#mail-confirm=AB')).toBeNull();
    expect(readMailLink('#admin/mail')).toBeNull();
    expect(readMailLink('')).toBeNull();
  });
});
