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

  it('refuses a hostname the Fqdn scalar cannot hold, in words, and not as a skipped value', () => {
    const HOST = 'hostname:01HF7YAT000000000000000020';
    const named = (name: string): Change => ({
      batch: {
        id: '01HF7YAT00000000000001X151',
        label: 'proposed',
        ops: [
          { type: 'add_node', node: HOST, prov: prov(5) },
          { type: 'set_field', element: HOST, key: 'Hostname.name', presence: 'set', prov: prov(6) },
        ],
      },
      provenance: [record(5), record(6)],
      values: [text(name)],
    });
    const bad = guardRefusals(mirror, named('café.example.net'));
    expect(bad.map((r) => r.code)).toEqual(['value-not-valid']);
    expect(bad[0]).toMatchObject({ element: HOST, field: 'name' });
    expect(bad[0].words).toContain('letters a to z');
    expect(guardRefusals(mirror, named('photos.example.net'))).toEqual([]);
    expect(guardRefusals(mirror, named('nas')).map((r) => r.code)).toEqual(['hostname-one-label']);
  });
});
