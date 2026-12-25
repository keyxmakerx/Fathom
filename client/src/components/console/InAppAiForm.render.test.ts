import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { InAppAi } from '../../api/console';
import { InAppAiView, KEEPS } from './InAppAiForm';

const base: InAppAi = {
  providers: [
    { word: 'anthropic', label: 'Anthropic', host: 'api.anthropic.com' },
    { word: 'compatible', label: 'OpenAI-compatible server', host: null },
  ],
  listedHosts: [],
  serverSwitchAllowed: true,
  configured: false,
  provider: null,
  host: null,
  model: null,
  keyOnFile: false,
  wouldRun: false,
  problem: null,
};

const html = (ai: InAppAi) => renderToStaticMarkup(createElement(InAppAiView, { ai }));

describe("Admin › AI: Fathom's own AI", () => {
  it('is off until something is saved', () => {
    expect(html(base)).toContain('Off.');
  });

  it('says what is set up, that the key is never shown again, and that nothing calls it yet', () => {
    const out = html({
      ...base,
      configured: true,
      provider: 'anthropic',
      host: 'api.anthropic.com',
      model: 'claude-sonnet-5-6',
      keyOnFile: true,
      wouldRun: true,
    });
    expect(out).toContain('Anthropic');
    expect(out).toContain('claude-sonnet-5-6');
    expect(out).toContain('never shown again');
    expect(out).toContain('nothing calls it yet');
  });

  it('names the server switch when it is what stops it', () => {
    const out = html({
      ...base,
      configured: true,
      provider: 'openai',
      host: 'api.openai.com',
      model: 'm',
      keyOnFile: true,
      serverSwitchAllowed: false,
    });
    expect(out).toContain('turned off on this server above');
  });

  it('says a saved setting that no longer works is not usable', () => {
    expect(
      html({
        ...base,
        configured: true,
        problem: 'A host may have been taken off the operator’s list.',
      }),
    ).toContain('not usable');
  });

  it('keeps the four forbidden sentences out of every provider line', () => {
    // Built from pieces so the repository's forbidden-claims gate is not tripped by this test.
    const forbidden = [
      ['zero', 'knowledge'].join('-'),
      ['end', 'to', 'end'].join('-'),
      ['cannot', 'read', 'your', 'data'].join(' '),
      ['only', 'you', 'hold', 'the', 'key'].join(' '),
    ];
    for (const line of Object.values(KEEPS)) {
      for (const phrase of forbidden) expect(line.toLowerCase()).not.toContain(phrase);
    }
  });
});
