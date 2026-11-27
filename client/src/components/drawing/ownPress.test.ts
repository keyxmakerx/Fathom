import { afterEach, describe, expect, it, vi } from 'vitest';

import { OWN_PRESS_EVENT, ownPress } from './ownPress';

afterEach(() => vi.unstubAllGlobals());

describe('ownPress', () => {
  it('stops the click where it landed and sends it on by name', () => {
    const sent: { type: string; detail: unknown }[] = [];
    vi.stubGlobal(
      'CustomEvent',
      class {
        readonly type: string;
        readonly detail: unknown;
        constructor(type: string, init: { detail: unknown }) {
          this.type = type;
          this.detail = init.detail;
        }
      },
    );
    vi.stubGlobal('window', { dispatchEvent: (e: { type: string; detail: unknown }) => sent.push({ type: e.type, detail: e.detail }) });
    const click = { clientX: 3, clientY: 4 } as MouseEvent;
    const stopPropagation = vi.fn();

    ownPress({ stopPropagation, nativeEvent: click });

    expect(stopPropagation).toHaveBeenCalledOnce();
    expect(sent).toEqual([{ type: OWN_PRESS_EVENT, detail: { click } }]);
  });

  it('names the thing the press is for when the click itself does not say', () => {
    const sent: unknown[] = [];
    vi.stubGlobal(
      'CustomEvent',
      class {
        readonly detail: unknown;
        constructor(_type: string, init: { detail: unknown }) {
          this.detail = init.detail;
        }
      },
    );
    vi.stubGlobal('window', { dispatchEvent: (e: { detail: unknown }) => sent.push(e.detail) });
    const click = { clientX: 3, clientY: 4 } as MouseEvent;

    // Two cables cross: the click landed on one, and the pointer had picked the other.
    ownPress({ stopPropagation: vi.fn(), nativeEvent: click }, { kind: 'cable', id: 'picked' });

    expect(sent).toEqual([{ click, thing: { kind: 'cable', id: 'picked' } }]);
  });
});
