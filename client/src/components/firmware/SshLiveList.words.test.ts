import { describe, expect, it } from 'vitest';

import { endButtonWords, STILL_ENDING_REFRESH_MS } from './SshLiveList';

describe('the End button of a live SCP/SFTP grant', () => {
  it('says "End now" for a live grant and "Try again" for one still ending, with its own busy words', () => {
    expect(endButtonWords({ ending: false }, false)).toBe('End now');
    expect(endButtonWords({ ending: true }, false)).toBe('Try again');
    expect(endButtonWords({ ending: false }, true)).toBe('Ending…');
    expect(endButtonWords({ ending: true }, true)).toBe('Trying…');
  });

  it('reads the list again every fifteen seconds while some access is still ending', () => {
    expect(STILL_ENDING_REFRESH_MS).toBe(15_000);
  });
});
