import { describe, expect, it } from 'vitest';

import { cableMeant } from './cableMeant';
import { createLiveStore } from './liveStore';

describe('the cable a press or a double-click means', () => {
  it('is the one picked where cables cross, whichever it landed on', () => {
    const store = createLiveStore();
    store.setState({ hoveredCableId: 'v', hoverStack: ['h', 'v'] });
    expect(cableMeant(store, 'h')).toBe('v');
    expect(cableMeant(store, 'v')).toBe('v');
  });

  it('is the one it landed on where nothing is picked', () => {
    const store = createLiveStore();
    expect(cableMeant(store, 'h')).toBe('h');
    // A cable lit from elsewhere (its tag, its coloured end) is not a pick at this place.
    store.setState({ hoveredCableId: 'far', hoverStack: [] });
    expect(cableMeant(store, 'h')).toBe('h');
  });
});
