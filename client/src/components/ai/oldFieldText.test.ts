import { describe, expect, it } from 'vitest';

import { oldFieldText } from './oldFieldText';
import { house } from '../../document/docFixture';

describe('the old value beside an AI idea', () => {
  it('reads a field the AI named plain from where the document keeps it', () => {
    const { doc, sw } = house();
    expect(oldFieldText(doc, sw.id, 'management_address')).toBe('10.0.10.2');
    expect(oldFieldText(doc, sw.id, 'no_such_field')).toBe('');
    expect(oldFieldText(doc, 'device:01ARZ3NDEKTSV4RRFFQ69G5FAV', 'management_address')).toBeNull();
  });
});
