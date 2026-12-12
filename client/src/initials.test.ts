import { afterEach, describe, expect, it } from 'vitest';

import { initialsOf } from './initials';
import { forgetOwnNames, ownInitials, rememberOwnName } from './ownName';

// The same cases `crates/fathom-server/src/live.rs`'s `initials_come_from_the_name` pins, so the bar's own square and
// the letters others see for you are one rule (UI review r1, H7).
describe('initialsOf', () => {
  it('takes the first letters of the first two words, or the first two of one word', () => {
    expect(initialsOf('Kim Marsh')).toBe('KM');
    expect(initialsOf('rowan')).toBe('RO');
    expect(initialsOf('  ')).toBe('-');
  });

  it('reads an address the way the server reads a name that is still the address', () => {
    // An account's name starts as its address: owner@fathom.invalid is OF on the canvas, so it is OF here too.
    expect(initialsOf('owner@fathom.invalid')).toBe('OF');
    expect(initialsOf('rowan.k@northwind.example')).toBe('RK');
  });

  it('reads letters beyond ASCII as letters', () => {
    expect(initialsOf('Jörg Öztürk')).toBe('JÖ');
    expect(initialsOf('陈 伟')).toBe('陈伟');
  });
});

describe('ownInitials', () => {
  afterEach(forgetOwnNames);

  it('draws from the address until the name is known, by the same rule', () => {
    expect(ownInitials('owner@fathom.invalid')).toBe('OF');
  });

  it('follows the name once something has said it, on every screen alike', () => {
    rememberOwnName('owner@fathom.invalid', 'Wren Hollis');
    expect(ownInitials('owner@fathom.invalid')).toBe('WH');
    expect(ownInitials('other@fathom.invalid')).toBe('OF');
  });

  it('ignores an empty name', () => {
    rememberOwnName('owner@fathom.invalid', '  ');
    expect(ownInitials('owner@fathom.invalid')).toBe('OF');
  });
});
