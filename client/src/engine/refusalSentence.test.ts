// `refusalSentence` for the refusals the paste card words itself: ADR-0044 Rule 2's
// redaction-unproven refusal names the platform as a person says it.
import { describe, expect, it } from 'vitest';

import { EngineError, ERRORS } from './engine';
import { refusalSentence } from './mirror';

describe('refusalSentence', () => {
  it("words a redaction-unproven refusal with ADR-0044's sentence and the platform", () => {
    const said = refusalSentence(new EngineError(ERRORS.ERR_REDACTION_UNPROVEN, 'eos'));
    expect(said).toContain('Arista EOS');
    expect(said).toContain("this platform's engine declares no secrets");
    expect(said).toContain('a config cannot be accepted until it does');
    expect(said).toContain('Nothing was stored');
  });

  it('keeps a platform it has no words for as sent', () => {
    expect(refusalSentence(new EngineError(ERRORS.ERR_REDACTION_UNPROVEN, 'ios-xe'))).toContain('ios-xe config');
  });
});
