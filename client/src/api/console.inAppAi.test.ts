import { describe, expect, it } from 'vitest';

import { concatBytes, lp, utf8 } from '../crypto/bytes';
import { inAppAiRemoveBytes, inAppAiValueBytes, parseInAppAi } from './console';

const hex = (b: Uint8Array) => Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('');

describe('Fathom’s own AI settings', () => {
  it('builds the same bytes as the server (vector shared with in_app_ai.rs)', () => {
    const bytes = inAppAiValueBytes({
      provider: 'anthropic',
      host: '',
      model: 'm',
      key: 'sk-test-12345',
    });
    expect(hex(bytes)).toBe('010000003109000000616e7468726f70696300000000010000006d0d000000736b2d746573742d3132333435');
    expect(bytes).toEqual(concatBytes(lp(utf8('1')), lp(utf8('anthropic')), lp(utf8('')), lp(utf8('m')), lp(utf8('sk-test-12345'))));
  });

  it('builds the removal the server expects: one field, "0"', () => {
    expect(hex(inAppAiRemoveBytes())).toBe('0100000030');
  });

  it('reads the status the server answers, and never a key', () => {
    const answer = {
      providers: [
        { word: 'anthropic', label: 'Anthropic', host: 'api.anthropic.com' },
        { word: 'compatible', label: 'OpenAI-compatible server', host: null },
        { word: 'mistral', label: 'Mistral', host: 'x' },
      ],
      listedHosts: ['llm.example.org'],
      serverSwitchAllowed: false,
      configured: true,
      provider: 'anthropic',
      host: 'api.anthropic.com',
      model: 'claude-sonnet-5-6',
      keyOnFile: true,
      wouldRun: false,
    };
    const s = parseInAppAi(utf8(JSON.stringify(answer)));
    expect(s.providers.map((p) => p.word)).toEqual(['anthropic', 'compatible']);
    expect(s.serverSwitchAllowed).toBe(false);
    expect(s.wouldRun).toBe(false);
    expect(s.keyOnFile).toBe(true);
    expect(s.listedHosts).toEqual(['llm.example.org']);
    expect(Object.keys(s)).not.toContain('key');
  });

  it('treats nothing saved as off', () => {
    const s = parseInAppAi(utf8('{"configured":false,"wouldRun":false,"providers":[],"listedHosts":[],"serverSwitchAllowed":true}'));
    expect(s.configured).toBe(false);
    expect(s.provider).toBeNull();
  });

  it('refuses what is not JSON', () => {
    expect(() => parseInAppAi(utf8('nope'))).toThrow(/not JSON/);
  });
});
