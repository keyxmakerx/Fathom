import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import {
  Account,
  AuthenticatorEnrolment,
  ReauthFields,
  AuthenticatorSetupStage,
  RecoveryCodesStage,
  recoveryCodeFile,
  SignedInBrowsers,
  Passkeys,
  passkeyBlocker,
} from './Account';

// Render-to-string smoke tests (see `SignIn.render.test.ts`'s note). Written
// 2026-09-22 for ADR-0056 decisions 4 and 5; the account-screen assertions
// that used to live in `Setup.render.test.ts` are here now, beside the
// component they are about.

describe('the account screen', () => {
  it('for a person who came here themselves, offers the password and the authenticator app', () => {
    const html = renderToStaticMarkup(createElement(Account, { address: 'owner@example.test' }));
    expect(html).toContain('id="account-password"');
    expect(html).toMatch(/authenticator app/i);
    expect(html).toContain('owner@example.test');
  });

  it('asks for the current password too (ADR-0057 decision 3)', () => {
    const html = renderToStaticMarkup(createElement(Account, { address: 'owner@example.test' }));
    expect(html).toContain('id="account-current-password"');
    expect(html).toContain('autoComplete="current-password"');
  });

  it('for a person the server sent here, leads with why and drops the password form', () => {
    const html = renderToStaticMarkup(
      createElement(Account, { address: 'owner@example.test', purpose: 'app-code' }),
    );
    expect(html).toMatch(/is a server admin/i);
    expect(html).not.toContain('id="account-password"');
  });

  it('offers the "Signed-in browsers" section on the settings screen and not on the forced app-code one (ADR-0057 decision 8)', () => {
    const settings = renderToStaticMarkup(createElement(Account, { address: 'owner@example.test' }));
    expect(settings).toContain('Signed-in browsers');

    const appCode = renderToStaticMarkup(
      createElement(Account, { address: 'owner@example.test', purpose: 'app-code' }),
    );
    expect(appCode).not.toContain('Signed-in browsers');
  });

  it('says nothing to a person about an "app code" or a "backup code"', () => {
    // ADR-0056 decision 4. Case-insensitive, because the heading is
    // uppercased by the stylesheet and not by the string.
    const html = renderToStaticMarkup(
      createElement(Account, { address: 'owner@example.test' }),
    ).toLowerCase();
    expect(html).not.toContain('app code');
    expect(html).not.toContain('backup code');
  });
});

describe('the authenticator enrolment', () => {
  const closed = renderToStaticMarkup(
    createElement(AuthenticatorEnrolment, { address: 'owner@example.test', onDone: () => {} }),
  );

  it('starts closed, with the button that draws a secret', () => {
    expect(closed).toMatch(/Set up an authenticator app/);
    // Nothing is drawn before it is asked for: `POST /credentials/totp/enrol`
    // is one per session, and a screen that spent it on being rendered would
    // spend it for a person who only opened the page.
    expect(closed).not.toContain('data-testid="totp-secret"');
    expect(closed).not.toContain('data-testid="qr"');
  });

  it('asks for neither a password nor a code on a first enrolment', () => {
    expect(closed).not.toContain('id="authenticator-reauth-password"');
    expect(closed).not.toContain('id="authenticator-reauth-code"');
  });

  it('asks for the current password and a current code before replacing a confirmed one (ADR-0057 decision 3)', () => {
    const html = renderToStaticMarkup(
      createElement(AuthenticatorEnrolment, {
        address: 'owner@example.test',
        onDone: () => {},
        requiresReauth: true,
      }),
    );
    // Folded until Replace is pressed (sign-off rua-ui-audit): no code field sits open on the page.
    expect(html).not.toContain('id="authenticator-reauth-code"');
    expect(html).toMatch(/Replace the authenticator app/);
    const fields = renderToStaticMarkup(createElement(ReauthFields, { password: '', code: '', onPassword: () => {}, onCode: () => {}, disabled: false }));
    expect(fields).toContain('id="authenticator-reauth-password"');
    expect(fields).toContain('autoComplete="current-password"');
    expect(fields).toContain('id="authenticator-reauth-code"');
    expect(fields).toContain('autoComplete="one-time-code"');
  });
});

describe('the authenticator setup stage, rendered', () => {
  // The two screens ADR-0056 rewrote had no test that rendered them, because
  // rendering them through the stateful component meant spending a real
  // enrolment on the server. They are prop-driven components now, so the
  // fixture is the enrolment.
  const html = renderToStaticMarkup(
    createElement(AuthenticatorSetupStage, {
      address: 'owner@example.test',
      secretBase32: 'JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP',
      otpauthUri:
        'otpauth://totp/Fathom:owner@example.test?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=Fathom&algorithm=SHA1&digits=6&period=30',
      code: '',
      onCodeChange: () => {},
      onSubmit: () => {},
      refusal: null,
      busy: false,
    }),
  );

  it('draws the QR code as inline SVG, with nothing the policy has to allow', () => {
    // ADR-0056 decisions 5 and 7: a password manager reads the secret only
    // out of a picture, and the picture must not need `img-src` or an inline
    // style to draw.
    expect(html).toContain('data-testid="qr"');
    expect(html).toContain('<svg');
    expect(html).not.toContain('<img');
    expect(html).not.toContain('data:');
    expect(html).not.toContain('style=');
    expect(html).not.toContain('<style');
    expect(html).not.toContain('data-testid="qr-missing"');
  });

  it('shows the setup key and the otpauth link beside it', () => {
    expect(html).toContain('data-testid="totp-secret"');
    expect(html).toContain('JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP');
    expect(html).toContain('data-testid="totp-uri"');
    expect(html).toMatch(/setup key/);
    expect(html).toContain('owner@example.test');
  });

  it('asks for a verification code in a field a password manager can find', () => {
    expect(html).toContain('id="account-code"');
    expect(html).toContain('for="account-code"');
    // Bitwarden qualifies this field by `autocomplete` first (ADR-0056).
    // Case-insensitive: this renderer writes the attribute the way the JSX
    // prop is spelled, and HTML attribute names are case-insensitive, so
    // what reaches a browser is `autocomplete` either way.
    expect(html).toMatch(/autoComplete="one-time-code"/i);
    expect(html).toMatch(/Verification code/);
  });

  it('shows the sentence it is given and nothing when there is none', () => {
    expect(html).not.toContain('role="alert"');
    const refused = renderToStaticMarkup(
      createElement(AuthenticatorSetupStage, {
        address: 'owner@example.test',
        secretBase32: 'JBSWY3DPEHPK3PXP',
        otpauthUri: 'otpauth://totp/Fathom:owner@example.test?secret=JBSWY3DPEHPK3PXP',
        code: '123456',
        onCodeChange: () => {},
        onSubmit: () => {},
        refusal: 'That code was refused.',
        busy: true,
      }),
    );
    expect(refused).toContain('role="alert"');
    expect(refused).toContain('That code was refused.');
    expect(refused).toMatch(/Checking/);
  });

  it('says nothing about an "app code" or a "backup code"', () => {
    expect(html.toLowerCase()).not.toContain('app code');
    expect(html.toLowerCase()).not.toContain('backup code');
  });
});

describe('the recovery-codes stage, rendered', () => {
  const codes = ['aaaa-bbbb', 'cccc-dddd', 'eeee-ffff'];
  const render = (saved: boolean) =>
    renderToStaticMarkup(
      createElement(RecoveryCodesStage, {
        address: 'owner@example.test',
        codes,
        saved,
        onSavedChange: () => {},
        onDone: () => {},
      }),
    );

  it('shows every code once, and names the account they open', () => {
    const html = render(false);
    for (const code of codes) expect(html).toContain(code);
    expect(html).toContain('owner@example.test');
    expect(html).toMatch(/shown now and never again/);
  });

  it('keeps Continue shut until the person says they have saved them', () => {
    // The server keeps only hashes, so this screen is the only time these
    // exist. The gate is a control that has to be pressed.
    const unsaved = render(false);
    expect(unsaved).toContain('I have saved these.');
    expect(unsaved).toContain('aria-checked="false"');
    expect(unsaved).toMatch(/<button[^>]*disabled[^>]*>Continue<\/button>/);

    const saved = render(true);
    expect(saved).toContain('aria-checked="true"');
    expect(saved).toMatch(/<button[^>]*>Continue<\/button>/);
    expect(saved).not.toMatch(/<button[^>]*disabled[^>]*>Continue<\/button>/);
  });

  it('offers the three ways of keeping them, in the one order (sign-off ui-r1-rules)', () => {
    expect(render(false)).toMatch(/>Copy<\/button><button[^>]*>Download<\/button><button[^>]*>Print<\/button>/);
  });

  it('calls them recovery codes and nothing else', () => {
    const html = render(false).toLowerCase();
    expect(html).toContain('recovery codes');
    expect(html).not.toContain('backup code');
    expect(html).not.toContain('app code');
  });
});

describe('the signed-in browsers section (ADR-0057 decision 8)', () => {
  // `useEffect` does not run under `renderToStaticMarkup`, so `GET /sessions`
  // is never reached here — this is the section's closed state alone, before
  // the list answers; the interactive path is `scripts/drive-signed-in-browsers.mjs`'s.
  it('renders its heading with no code prompt yet', () => {
    const html = renderToStaticMarkup(createElement(SignedInBrowsers));
    expect(html).toContain('Signed-in browsers');
    expect(html).not.toContain('id="signed-in-browsers-code"');
    expect(html).not.toContain('This browser');
    expect(html).not.toContain('Sign out');
  });

  it('says plainly that site (console) sessions are not part of this list', () => {
    const html = renderToStaticMarkup(createElement(SignedInBrowsers));
    expect(html).toContain('Site sessions are not listed');
    expect(html).toContain('15 minutes idle');
  });
});

describe('the recovery-code file', () => {
  it('names the server account the codes open, and carries no secret but the codes', () => {
    const file = recoveryCodeFile('owner@example.test', ['aaaa-bbbb', 'cccc-dddd']);
    expect(file).toContain('owner@example.test');
    expect(file).toContain('aaaa-bbbb');
    expect(file).toContain('cccc-dddd');
    expect(file).toMatch(/works once/);
    expect(file.toLowerCase()).not.toContain('backup code');
  });
});

describe('the Passkeys section (ADR-0100)', () => {
  it('is on the settings screen and not on the forced app-code one', () => {
    expect(renderToStaticMarkup(createElement(Account, { address: 'owner@example.test' }))).toContain('Passkeys');
    expect(
      renderToStaticMarkup(createElement(Account, { address: 'owner@example.test', purpose: 'app-code' })),
    ).not.toContain('account-passkeys');
  });

  it('says the authenticator app stays as the way back', () => {
    const html = renderToStaticMarkup(createElement(Passkeys, { hasAuthenticator: true }));
    expect(html).toContain('authenticator app and recovery codes stay as the way back');
  });

  it('says why it cannot add one: off on the server, a browser without passkeys, or no authenticator yet', () => {
    const on = { rpId: 'fathom.example', passkeys: [] };
    expect(passkeyBlocker({ rpId: '', passkeys: [] }, true, true)).toMatch(/off on this server/);
    expect(passkeyBlocker(on, true, false)).toMatch(/This browser cannot/);
    expect(passkeyBlocker(on, false, true)).toMatch(/authenticator app first/);
    expect(passkeyBlocker(on, true, true)).toBeNull();
    // Unknown is not "no": the server refuses a begin without a confirmed app code anyway.
    expect(passkeyBlocker(on, null, true)).toBeNull();
  });
});
