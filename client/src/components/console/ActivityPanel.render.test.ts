import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { parseActivity } from '../../api/activity';
import { concatBytes, lp, utf8 } from '../../crypto/bytes';
import { ActivityView, entryWords, matchesFilter, reasonWords } from './ActivityPanel';

// Admin › Activity. The bytes are the shape `admin.rs`'s `activity` answers.

const line = (...f: string[]) => lp(utf8(f.join('\t')));

describe('the activity page', () => {
  const bytes = concatBytes(
    line('12', '1793131179', 'account_created', '1', 'A1', 'Ada', '203.0.113.9', '10.0.0.2', ''),
    line('11', '1793131100', 'operator_signin_failed', '1', '', '', '198.51.100.4', '10.0.0.2', 'password_refused'),
    line('10', '1793131000', 'operator_signin', '0', '', '', '', '', ''),
    line('9', '1793130000', 'operator_signin', '1', 'A1', 'Ada', '', '', ''),
  );
  // UI review r1: a server that names the server admin behind an act on the console sends a tenth field.
  const named = concatBytes(
    line('20', '1793131179', 'operator_read', '1', '01M9JTA691AJ8NPJZFR1A7RGD9', 'Wren Hollis', '127.0.0.1', '127.0.0.1', '', 'admin'),
    line('19', '1793131100', 'totp_enrolled', '1', '01M9JTA691AJ8NPJZFR1A7RGD9', 'Wren Hollis', '127.0.0.1', 'A1', ''),
    line('18', '1793131000', 'enrolment_token_issued', '1', '', '', '', '', 'bootstrap', ''),
  );

  it('reads every line', () => {
    const e = parseActivity(bytes);
    expect(e.map((x) => x.seq)).toEqual([12, 11, 10, 9]);
    expect(e[0].client).toBe('203.0.113.9');
    expect(e[2].verified).toBe(false);
  });

  it('refuses a line of the wrong shape', () => {
    expect(() => parseActivity(lp(utf8('1\t2\t3')))).toThrow(/malformed/);
  });

  it('shows the address, the proxy, a refusal reason, an unverified entry and an old one without an address', () => {
    const html = renderToStaticMarkup(
      createElement(ActivityView, { loaded: { status: 'ready', value: parseActivity(bytes) }, filter: 'all' }),
    );
    expect(html).toContain('203.0.113.9');
    expect(html).toContain('10.0.0.2');
    expect(html).toContain('Admin sign-in refused');
    expect(html).toContain('wrong password');
    expect(html).toContain('did not verify');
    expect(html).toContain('not recorded');
  });

  it('filters sign-ins and refusals', () => {
    const e = parseActivity(bytes);
    expect(e.filter((x) => matchesFilter(x, 'refused')).map((x) => x.seq)).toEqual([11]);
    expect(e.filter((x) => matchesFilter(x, 'signins')).map((x) => x.seq)).toEqual([11, 10, 9]);
    expect(entryWords('something_new')).toBe('Something new');
  });

  it('names the person, marks a server admin, and says each event in plain words', () => {
    const e = parseActivity(named);
    expect(e[0].as).toBe('admin');
    expect(e[1].as).toBe('');
    const html = renderToStaticMarkup(createElement(ActivityView, { loaded: { status: 'ready', value: e }, filter: 'all' }));
    expect(html).toContain('Wren Hollis');
    expect(html).toContain('Server admin');
    expect(html).not.toContain('01M9JTA691AJ8NPJZFR1A7RGD9');
    expect(html).toContain('Opened an Admin page');
    expect(html).toContain('App code set up');
    expect(html).toContain('Invitation made');
    expect(html).toContain('first set-up');
    // "Through" is an address; an assurance level left in that field is not shown as one.
    expect(html).toContain('<th>Through</th>');
    expect(html).not.toContain('>A1<');
  });

  it('never says operator, totp or snake case for an event it does not know', () => {
    expect(entryWords('operator_key_rotated')).toBe('Server admin key rotated');
    expect(entryWords('totp_reset')).toBe('App code reset');
    expect(reasonWords('something_odd')).toBe('something odd');
  });
});
