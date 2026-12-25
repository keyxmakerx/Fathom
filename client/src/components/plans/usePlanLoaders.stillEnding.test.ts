import { describe, expect, it } from 'vitest';

import { stillEndingWords } from './usePlanLoaders';

describe('what Done says when SCP/SFTP access would not end at once', () => {
  it('says nothing when everything ended', () => {
    expect(stillEndingWords(0)).toBeNull();
  });
  it('says one grant is still ending, and that nothing else was held up', () => {
    expect(stillEndingWords(1)).toMatch(/every link is void.*1 grant is still ending.*retried/);
  });
  it('counts several', () => {
    expect(stillEndingWords(3)).toMatch(/3 grants are still ending/);
  });
});
