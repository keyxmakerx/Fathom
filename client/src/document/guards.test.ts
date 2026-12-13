// The editor's door to the Rust guards, against the REAL module (`bash scripts/build-wasm.sh` first). The rules
// themselves are tested in Rust (`crates/fathom-workspace/tests/guards.rs`); this proves the bytes reach them and
// the refusals come back, every one.
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { beforeAll, describe, expect, it } from 'vitest';

import { Engine } from '../engine/engine';
import { Mirror } from '../engine/mirror';
import { fileLoader } from '../engine/wasm';
import type { Change } from './change';
import { guardRefusals, guardWords } from './guards';
import { text } from './model';

const WASM_PATH = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../public/engine/fathom_wasm.wasm');
if (!existsSync(WASM_PATH)) throw new Error(`${WASM_PATH} missing: run \`bash scripts/build-wasm.sh\` first.`);

const ME = '01HF7YAT000000000000000007';
const NET = 'wifi-network:01HF7YAT000000000000000010';
const DNS = 'dns-server:01HF7YAT000000000000000012';
const prov = (n: number) => `01HF7YAT00000000000000YGN${n}`;
const record = (n: number) => ({
  id: prov(n),
  origin: { kind: 'hand' as const },
  assertedAt: 1_700_000_000_000 + n,
  assertedBy: ME,
  confidence: 'asserted' as const,
});

/** A new network named `ssid`, and (when `selfish`) a DNS server forwarding to itself. */
function proposed(ssid: string, selfish: boolean): Change {
  const ops: Change['batch']['ops'] = [
    { type: 'add_node', node: NET, prov: prov(1) },
    { type: 'set_field', element: NET, key: 'WifiNetwork.ssid', presence: 'set', prov: prov(2) },
  ];
  const records = [record(1), record(2)];
  if (selfish) {
    ops.push(
      { type: 'add_node', node: DNS, prov: prov(3) },
      { type: 'add_edge', edge: 'forwards:01HF7YAT000000000000000013', from: DNS, to: DNS, prov: prov(4) },
    );
    records.push(record(3), record(4));
  }
  return { batch: { id: '01HF7YAT00000000000001X150', label: 'proposed', ops }, provenance: records, values: [text(ssid)] };
}

let mirror: Mirror;
beforeAll(async () => {
  mirror = new Mirror(await Engine.init(fileLoader(WASM_PATH)));
});

describe('guardRefusals', () => {
  it('returns every refusal, with the guard words and the element', () => {
    const got = guardRefusals(mirror, proposed('a'.repeat(33), true));
    expect(got.map((r) => r.code)).toEqual(['ssid-too-long', 'forwards-itself']);
    expect(got[0]).toMatchObject({ element: NET, field: 'ssid' });
    expect(got[0].words).toContain('at most 32 octets');
    expect(got[1].field).toBe('');
    expect(guardWords(got)).toContain('cannot forward to itself');
  });

  it('counts octets, not characters', () => {
    expect(guardRefusals(mirror, proposed('é'.repeat(16), false))).toEqual([]);
    expect(guardRefusals(mirror, proposed('€'.repeat(11), false)).map((r) => r.code)).toEqual(['ssid-too-long']);
  });

  it('refuses an SSID that holds an invisible, direction-changing or control character, in words that do not quote it', () => {
    for (const ssid of ['guest\u200b', '\u202egro.liame', 'a\u202egro.liame', 'a\0b', 'a\nb']) {
      const got = guardRefusals(mirror, proposed(ssid, false));
      expect(got.map((r) => r.code), JSON.stringify(ssid)).toEqual(['ssid-unsafe-characters']);
      expect(got[0]).toMatchObject({ element: NET, field: 'ssid' });
      expect(got[0].words).toContain('cannot hold a control character');
      expect(got[0].words).not.toMatch(/[\u200b-\u200f\u202a-\u202e]/);
      expect(got[0].words).not.toContain('\0');
      expect(got[0].words).not.toContain('\n');
    }
    expect(guardRefusals(mirror, proposed('Café ☕ 5G', false))).toEqual([]);
  });

  describe('a hostname', () => {
    const HOST = 'hostname:01HF7YAT000000000000000020';
    const DEVICE = 'device:01HF7YAT000000000000000021';
    /** A new hostname `name`, answered by a new device unless `anchored` is false. */
    const named = (name: string, anchored = true): Change => ({
      batch: {
        id: '01HF7YAT00000000000001X151',
        label: 'proposed',
        ops: [
          { type: 'add_node', node: HOST, prov: prov(5) },
          { type: 'set_field', element: HOST, key: 'Hostname.name', presence: 'set', prov: prov(6) },
          ...(anchored
            ? ([
                { type: 'add_node', node: DEVICE, prov: prov(7) },
                { type: 'add_edge', edge: 'served-by:01HF7YAT000000000000000022', from: HOST, to: DEVICE, prov: prov(8) },
              ] as Change['batch']['ops'])
            : []),
        ],
      },
      provenance: anchored ? [record(5), record(6), record(7), record(8)] : [record(5), record(6)],
      values: [text(name)],
    });

    it('is refused by the Fqdn scalar in words, and not as a skipped value', () => {
      const bad = guardRefusals(mirror, named('café.example.net'));
      expect(bad.map((r) => r.code)).toEqual(['value-not-valid']);
      expect(bad[0]).toMatchObject({ element: HOST, field: 'name' });
      expect(bad[0].words).toContain('letters a to z');
      expect(guardRefusals(mirror, named('photos.example.net'))).toEqual([]);
      expect(guardRefusals(mirror, named('nas')).map((r) => r.code)).toEqual(['hostname-one-label']);
    });

    it('is not quoted back when refused, whatever its length', () => {
      const bad = guardRefusals(mirror, named(`${'a'.repeat(2000)}\u202e${'b'.repeat(2000)}`));
      expect(bad.map((r) => r.code)).toEqual(['value-not-valid']);
      expect(bad[0].words.length).toBeLessThan(300);
      expect(bad[0].words).not.toContain('\u202e');
    });

    it('needs something to answer it or a proxy in front of it, judged on the design after the change', () => {
      const bare = guardRefusals(mirror, named('photos.example.net', false));
      expect(bare.map((r) => r.code)).toEqual(['hostname-no-anchor']);
      expect(bare[0]).toMatchObject({ element: HOST });
      expect(bare[0].words).toContain('Say what answers this name');
    });
  });
});
