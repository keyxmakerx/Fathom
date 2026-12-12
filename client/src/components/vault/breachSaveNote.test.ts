import { describe, expect, it } from 'vitest';

import { breachSaveNote } from './LoginDialog';

describe('a saved login whose breach check did not fully happen', () => {
  it('says so, rather than look checked', () => {
    expect(breachSaveNote({ listReached: false, recorded: true })).toMatch(/could not be reached, so this password is not checked yet/);
    expect(breachSaveNote({ listReached: true, recorded: false })).toMatch(/could not be recorded/);
    expect(breachSaveNote({ listReached: true, recorded: true })).toBeNull();
  });
});
