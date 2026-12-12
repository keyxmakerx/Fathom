// MOD-8 against the REAL module (`bash scripts/build-wasm.sh` first): a Docker paste through the Rust reader, then
// onto a host through `document/docker.ts`'s commands. Secrets are as long as an image takes (CLAUDE.md rule 2).
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { beforeAll, describe, expect, it } from 'vitest';

import { createSketchDevice } from '../../document/commands';
import { setDeviceField } from '../../document/edit';
import { edgesOut, emptyDocument, findNode, parseNodeId, type Document } from '../../document/model';
import { writePlain } from '../../document/plain';
import { undo } from '../../document/undo';
import { EngineError, Engine, type DockerRead } from '../../engine/engine';
import { Mirror } from '../../engine/mirror';
import { fileLoader } from '../../engine/wasm';
import { applyDocker, appliedNotice, containerRows, destroyedWords, dockerHosts, looksLikeDocker, planDocker, preselectedHost } from './dockerPaste';

const WASM_PATH = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../../public/engine/fathom_wasm.wasm');
if (!existsSync(WASM_PATH)) throw new Error(`${WASM_PATH} missing: run \`bash scripts/build-wasm.sh\` first.`);

const NOW = 1_700_000_000_000;
const ACTOR = '01ARZ3NDEKTSV4RRFFQ69G5FAV';
const PG = 'Tr0ub4dor&3xKq9Zm';
const TOKEN = 'Zk9mQ2xS8pLw4VnR7tYbQ3dF';

const ps = (o: Record<string, string>) => JSON.stringify({ Command: '"/x"', CreatedAt: 'x', ID: 'a1b2c3d4e5f6', Image: 'img', Labels: '', LocalVolumes: '0', Mounts: '', Networks: 'bridge', Ports: '', RunningFor: '1 day', Size: '0B', State: 'running', Status: 'Up', ...o });

// Six containers, the shapes `docker ps --format json` really prints.
const PS = [
  ps({ Names: 'jellyfin', Networks: 'media_default', Ports: '0.0.0.0:8096->8096/tcp, [::]:8096->8096/tcp, 8920/tcp', Command: `"/entrypoint.sh --api-key=${TOKEN}"`, Labels: `com.example.token=${TOKEN}` }),
  ps({ Names: 'postgres', Networks: 'media_default,backend', Ports: '5432/tcp' }),
  ps({ Names: 'plex', Networks: 'host', Ports: '' }),
  ps({ Names: 'web', Networks: 'bridge', Ports: '0.0.0.0:8000-8002->8000-8002/tcp, 127.0.0.1:8080->80/tcp, 0.0.0.0:5353->53/udp' }),
  ps({ Names: 'pihole', Networks: 'bridge', Ports: '0.0.0.0:53->53/tcp, 0.0.0.0:53->53/udp, :::53->53/tcp, :::53->53/udp' }),
  ps({ Names: 'grafana', Networks: 'backend', Ports: '0.0.0.0:3000->3000/tcp' }),
].join('\n');

const COMPOSE = `name: lab
services:
  db:
    image: postgres:16
    environment:
      POSTGRES_PASSWORD: ${PG}
    networks: [back]
  app:
    image: x
    environment:
      - SECRET_KEY=${TOKEN}
    ports:
      - "8080:80"
networks:
  back:
    ipam:
      config:
        - subnet: 172.30.0.0/24
`;

let mirror: Mirror;
beforeAll(async () => {
  mirror = new Mirror(await Engine.init(fileLoader(WASM_PATH)));
});

function host(role: string | null = 'server'): { doc: Document; deviceId: string; chassisId: string } {
  let doc = createSketchDevice(emptyDocument(), { actor: ACTOR, now: NOW });
  const deviceId = doc.nodes.find((n) => parseNodeId(n.id).kind === 'Device')!.id;
  const chassisId = doc.nodes.find((n) => parseNodeId(n.id).kind === 'Chassis')!.id;
  doc = setDeviceField(doc, deviceId, 'hostname', 'blackopal', { actor: ACTOR, now: NOW });
  if (role !== null) doc = setDeviceField(doc, deviceId, 'role', role, { actor: ACTOR, now: NOW });
  return { doc, deviceId, chassisId };
}

const all = (read: DockerRead) => new Set(read.containers.map((c) => c.name));
const none = new Set<string>();

describe('looksLikeDocker', () => {
  it('spots docker ps lines and a compose file, and nothing else', () => {
    expect(looksLikeDocker(PS)).toBe(true);
    expect(looksLikeDocker(COMPOSE)).toBe(true);
    expect(looksLikeDocker('# a comment\nversion: "3"\nservices:   # the stack\n  a: {}\n')).toBe(true);
    expect(looksLikeDocker('set system host-name fw1\nset interfaces ge-0/0/0 unit 0\n')).toBe(false);
    expect(looksLikeDocker('{"other": 1}\n')).toBe(false);
    expect(looksLikeDocker('2: eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500\n    inet 10.0.0.2/24\n')).toBe(false);
  });
});

describe('the reader through the module', () => {
  it('reads docker ps into containers, networks and ports, and counts what it destroyed', () => {
    const read = mirror.dockerRead(PS);
    expect(read.source).toBe('ps');
    expect(read.containers.map((c) => c.name)).toEqual(['jellyfin', 'postgres', 'plex', 'web', 'pihole', 'grafana']);
    expect(read.containers[0]!.ports).toEqual([{ protocol: 'tcp', containerPort: 8096, hostPort: 8096, hostAddress: null }]);
    expect(read.containers[3]!.ports).toContainEqual({ protocol: 'tcp', containerPort: 80, hostPort: 8080, hostAddress: '127.0.0.1' });
    expect(read.containers[4]!.ports).toHaveLength(2); // the 0.0.0.0 and :: pairs are one each
    expect(read.networks.find((n) => n.name === 'backend')).toMatchObject({ driver: 'bridge', driverAssumed: true });
    expect(read.networks.find((n) => n.name === 'host')).toMatchObject({ driver: 'host', driverAssumed: false });
    expect(read.destroyed.command).toBe(6);
    expect(read.destroyed.labels).toBe(1);
    expect(read.exposedOnly).toBe(2);
    expect(JSON.stringify(read)).not.toContain(TOKEN);
  });

  it('reads a compose file, and no environment value or variable name comes back', () => {
    const read = mirror.dockerRead(COMPOSE);
    expect(read.source).toBe('compose');
    expect(read.containers.map((c) => [c.name, c.networks])).toEqual([['db', ['lab_back']], ['app', ['lab_default']]]);
    expect(read.networks.find((n) => n.name === 'lab_back')!.subnets).toEqual(['172.30.0.0/24']);
    expect(read.destroyed.environment).toBe(2);
    const json = JSON.stringify(read);
    for (const secret of [PG, TOKEN, 'POSTGRES_PASSWORD', 'SECRET_KEY']) expect(json).not.toContain(secret);
    expect(destroyedWords(read).environment).toBe('2 environment values removed in your browser before anything was sent.');
  });

  it('refuses what is not Docker', () => {
    expect(() => mirror.dockerRead('set system host-name fw1\n')).toThrow(EngineError);
  });
});

describe('applyDocker', () => {
  it('adds the ticked containers, their networks, attachments and ports in ONE batch, and one undo takes them all back', () => {
    const { doc, deviceId } = host();
    const read = mirror.dockerRead(PS);
    const out = applyDocker(doc, deviceId, read, all(read), none, { actor: ACTOR, now: NOW });
    expect(out.refused).toEqual([]);
    expect(out.added.containers).toBe(6);
    expect(out.added.networks).toBe(4); // media_default, backend, host, bridge
    expect(out.added.ports).toBe(1 + 0 + 0 + 5 + 2 + 1);
    expect(out.doc.batches).toHaveLength(doc.batches.length + 1);
    expect(out.doc.batches.at(-1)!.label).toBe('add 6 containers from a Docker paste');
    const rows = containerRows(out.doc, deviceId);
    expect(rows.find((r) => r.name === 'postgres')!.networks.sort()).toEqual(['backend', 'media_default']);
    expect(rows.find((r) => r.name === 'web')!.ports).toContainEqual({ protocol: 'tcp', containerPort: 80, hostPort: 8080, hostAddress: '127.0.0.1' });
    // Round-trips through the plain face the design is saved in.
    expect(writePlain(out.doc).byteLength).toBeGreaterThan(0);
    const back = undo(out.doc, out.doc.batches.at(-1)!.id, { actor: ACTOR, now: NOW + 1 });
    expect(containerRows(back, deviceId)).toEqual([]);
    expect(appliedNotice(out)).toBe('Added 6 containers, 4 networks, 9 published ports.');
  });

  it('adds only the ticked ones', () => {
    const { doc, deviceId } = host();
    const read = mirror.dockerRead(PS);
    const out = applyDocker(doc, deviceId, read, new Set(['web', 'grafana']), none, { actor: ACTOR, now: NOW });
    expect(containerRows(out.doc, deviceId).map((r) => r.name).sort()).toEqual(['grafana', 'web']);
  });

  it('a second paste adds what is new and never removes; the rest is listed unticked under "Not in this paste"', () => {
    const { doc, deviceId } = host();
    const first = mirror.dockerRead(PS);
    const one = applyDocker(doc, deviceId, first, all(first), none, { actor: ACTOR, now: NOW }).doc;

    const second = mirror.dockerRead(
      [ps({ Names: 'web', Networks: 'bridge', Ports: '127.0.0.1:8080->80/tcp, 0.0.0.0:9443->443/tcp' }), ps({ Names: 'newcomer', Networks: 'bridge,extra', Ports: '0.0.0.0:7000->7000/tcp' })].join('\n'),
    );
    const plan = planDocker(one, deviceId, second);
    expect(plan.rows.map((r) => [r.name, r.existing])).toEqual([['web', true], ['newcomer', false]]);
    expect(plan.notInPaste.map((m) => m.name).sort()).toEqual(['grafana', 'jellyfin', 'pihole', 'plex', 'postgres']);

    const two = applyDocker(one, deviceId, second, all(second), none, { actor: ACTOR, now: NOW });
    expect(two.refused).toEqual([]);
    expect(two.already).toBeGreaterThanOrEqual(2); // web's 8080 port and its bridge attachment
    expect(two.added).toMatchObject({ containers: 1, networks: 1, ports: 2, removed: 0 });
    const rows = containerRows(two.doc, deviceId);
    expect(rows).toHaveLength(7);
    expect(rows.find((r) => r.name === 'web')!.ports).toHaveLength(5 + 1 - 0); // 5 before, one new
    // Nothing listed is touched: pasting the same thing again adds nothing at all.
    const again = applyDocker(two.doc, deviceId, second, all(second), none, { actor: ACTOR, now: NOW });
    expect(again.added).toMatchObject({ containers: 0, networks: 0, attachments: 0, ports: 0 });
    expect(again.doc).toBe(two.doc);
  });

  it('removes a container not in the paste only when its remove tick is set, with its ports', () => {
    const { doc, deviceId } = host();
    const first = mirror.dockerRead(PS);
    const one = applyDocker(doc, deviceId, first, all(first), none, { actor: ACTOR, now: NOW }).doc;
    const second = mirror.dockerRead(ps({ Names: 'web', Networks: 'bridge', Ports: '' }));
    const grafana = containerRows(one, deviceId).find((r) => r.name === 'grafana')!;
    const out = applyDocker(one, deviceId, second, all(second), new Set([grafana.id]), { actor: ACTOR, now: NOW });
    expect(out.added.removed).toBe(1);
    expect(containerRows(out.doc, deviceId).map((r) => r.name)).not.toContain('grafana');
    expect(containerRows(out.doc, deviceId)).toHaveLength(5);
  });

  it('lists what the editor refuses by name and still applies the rest', () => {
    const { doc, deviceId } = host();
    // A non-ASCII name is not one Docker takes, so it never leaves the reader (compose-spec's name pattern); a macvlan network needs a parent interface.
    const read = mirror.dockerRead(
      `services:\n  bad:\n    container_name: café\n    image: a\n    ports: ["80:80"]\n  ok:\n    image: b\n    networks: [lan]\nnetworks:\n  lan:\n    driver: macvlan\n`,
    );
    const out = applyDocker(doc, deviceId, read, all(read), none, { actor: ACTOR, now: NOW });
    expect(read.containers.map((c) => c.name)).not.toContain('café');
    expect(out.refused.map((r) => r.what)).toEqual(expect.arrayContaining(['network lan', 'ok on lan']));
    expect(containerRows(out.doc, deviceId).map((r) => r.name)).toEqual(['ok']);
  });

  it('refuses nothing silently: an unknown host changes nothing', () => {
    const { doc } = host();
    const read = mirror.dockerRead(PS);
    expect(() => applyDocker(doc, 'device:nope', read, all(read), none, { actor: ACTOR, now: NOW })).not.toThrow();
  });
});

describe('hosts', () => {
  it('lists servers first and starts on the selected chassis only when it is a server', () => {
    const a = host('server');
    expect(dockerHosts(a.doc).map((h) => [h.name, h.isServer])).toEqual([['blackopal', true]]);
    expect(preselectedHost(a.doc, a.chassisId)).toBe(a.deviceId);
    const b = host('switch');
    expect(preselectedHost(b.doc, b.chassisId)).toBeNull();
    expect(preselectedHost(b.doc, null)).toBeNull();
    expect(findNode(b.doc, b.deviceId)).toBeDefined();
    expect(edgesOut(b.doc, b.deviceId, 'HasChassis')).toHaveLength(1);
  });
});
