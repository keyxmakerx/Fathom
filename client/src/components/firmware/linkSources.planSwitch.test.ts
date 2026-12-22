import { describe, expect, it } from 'vitest';

import { grantsWhileDoing, newestAsk, sourcesFor } from './linkSources';

// These guard two bugs found in the audit of #546. The client has no DOM test environment (no jsdom), so
// the two rules are tested where they live, as plain functions the plan panel uses; `key={plan.id}` on the
// link scope and the window line is the second line of defence.

describe('the address list on a plan', () => {
  it('is the plan\'s own devices until someone types on that plan', () => {
    expect(sourcesFor(null, 'plan-a', '10.0.0.1')).toBe('10.0.0.1');
  });

  it('is what was typed on that plan', () => {
    expect(sourcesFor({ planId: 'plan-a', text: '10.99.0.1' }, 'plan-a', '10.0.0.1')).toBe('10.99.0.1');
  });

  it('never carries a list typed on plan A over to plan B', () => {
    expect(sourcesFor({ planId: 'plan-a', text: '10.99.0.1' }, 'plan-b', '192.0.2.5')).toBe('192.0.2.5');
  });
});

describe('a late answer about a plan\'s firmware window', () => {
  it('is kept when it is the newest ask and its plan is still shown', () => {
    const { ask } = newestAsk();
    expect(ask('plan-a').accept('plan-a')).toBe(true);
  });

  it('is dropped when another plan is shown by the time it arrives (A\'s window never shows on B)', () => {
    const { ask } = newestAsk();
    const forA = ask('plan-a');
    expect(forA.accept('plan-b')).toBe(false);
  });

  it('is dropped when a newer ask has been made since, even for the same plan', () => {
    const { ask } = newestAsk();
    const first = ask('plan-a');
    const second = ask('plan-a');
    expect(first.accept('plan-a')).toBe(false);
    expect(second.accept('plan-a')).toBe(true);
  });

  it('is dropped when the ask was made for no plan', () => {
    const { ask } = newestAsk();
    expect(ask(null).accept(null)).toBe(false);
  });
});

describe('the SCP/SFTP password on a plan', () => {
  const held = { img: { password: 'shown-once' } };
  it('is shown while the maintenance is under way', () => {
    expect(grantsWhileDoing('doing', held)).toBe(held);
  });
  it('is gone the moment it is Done, called off, or not started', () => {
    for (const stage of ['done', 'called_off', 'planned', 'cancelled']) expect(grantsWhileDoing(stage, held)).toEqual({});
  });
});
