// MOD-8: a Docker paste (`docker ps --format json` lines, or a compose file) becomes containers on a host.
// The Rust reader (`fathom_ingest::docker`, reached through `OP_DOCKER_READ`) keeps names, ports and networks and
// destroys everything else unread; this file only plans and applies what it let through. The text itself is never
// held here: callers pass it to the engine and keep the `DockerRead`.
//
// Applying goes through `document/docker.ts`'s commands, so Docker's own naming and address rules are enforced
// there once. A command that refuses is listed by name and the rest still apply. The whole of it is one batch, so
// one undo takes it back. A second paste onto the same host adds what is new and removes nothing, unless the
// person ticks a container that the paste no longer lists.

import {
  DOCKER_PROTOCOL_NUMBERS,
  DockerRefusalError,
  addContainer,
  addContainerNetwork,
  addPublishedPort,
  attachContainerToNetwork,
  containersOnDevice,
  removeContainer,
} from '../../document/docker';
import { foldFrom } from '../../document/freeform';
import type { Actor } from '../../document/networks';
import { asString, edgesIn, edgesOut, fieldValue, findNode, parseNodeId, type Document } from '../../document/model';
import type { DockerContainerRead, DockerPortRead, DockerRead } from '../../engine/engine';


/** A cheap sniff, to route a paste to the Docker reader before config-platform detection. The Rust reader is the
 * authority: it refuses what is not Docker, and a refusal falls back to the ordinary paste path. */
export function looksLikeDocker(text: string): boolean {
  const t = text.replace(/^﻿/, '').trimStart();
  if (t.startsWith('{') || t.startsWith('[')) return /"(Names|services)"\s*:/.test(t.slice(0, 4096));
  return /^services:[ \t]*(#.*)?$/m.test(t);
}

// ---------------------------------------------------------------------------
// Hosts

export interface DockerHost {
  deviceId: string;
  chassisId: string | null;
  name: string;
  isServer: boolean;
}

function deviceName(doc: Document, id: string): string {
  const n = findNode(doc, id);
  return (n && asString(fieldValue(n.fields, 'Device.hostname'))) || 'unnamed device';
}

/** The Device a canvas chassis belongs to, or null. */
export function deviceOfChassis(doc: Document, chassisId: string): string | null {
  return edgesIn(doc, chassisId, 'HasChassis')[0]?.from ?? null;
}

/** Every live Device, servers first, then by name: the choices for "which server runs these?". */
export function dockerHosts(doc: Document): DockerHost[] {
  const hosts: DockerHost[] = [];
  for (const n of doc.nodes) {
    if (n.absentSince !== undefined || parseNodeId(n.id).kind !== 'Device') continue;
    hosts.push({
      deviceId: n.id,
      chassisId: edgesOut(doc, n.id, 'HasChassis')[0]?.to ?? null,
      name: deviceName(doc, n.id),
      isServer: asString(fieldValue(n.fields, 'Device.role')) === 'server',
    });
  }
  return hosts.sort((a, b) => Number(b.isServer) - Number(a.isServer) || a.name.localeCompare(b.name));
}

/** The host to start on: the selected device if it is a server, else none (the card asks). */
export function preselectedHost(doc: Document, selectedChassisId: string | null): string | null {
  if (selectedChassisId === null) return null;
  const device = deviceOfChassis(doc, selectedChassisId);
  if (device === null) return null;
  return dockerHosts(doc).find((h) => h.deviceId === device && h.isServer)?.deviceId ?? null;
}

// ---------------------------------------------------------------------------
// Words

export function portWords(p: DockerPortRead): string {
  const host = p.hostPort === null ? '' : `${p.hostAddress ?? ''}${p.hostAddress ? ':' : ''}${p.hostPort}→`;
  return `${host}${p.containerPort}/${p.protocol}`;
}

/** "What was not read": the counts, in a sentence, without a word of the values. */
export function destroyedWords(read: DockerRead): { environment: string; rest: string | null } {
  const d = read.destroyed;
  const environment =
    d.environment === 0
      ? 'No environment values were in this paste.'
      : `${d.environment} environment ${d.environment === 1 ? 'value' : 'values'} removed in your browser before anything was sent.`;
  const parts = [
    d.labels > 0 ? `${d.labels} ${d.labels === 1 ? 'label' : 'labels'}` : null,
    d.command > 0 ? `${d.command} ${d.command === 1 ? 'command' : 'commands'}` : null,
    d.other > 0 ? `${d.other} other ${d.other === 1 ? 'setting' : 'settings'}` : null,
    d.credentialNames > 0 ? `${d.credentialNames} ${d.credentialNames === 1 ? 'name' : 'names'} that looked like a credential` : null,
  ].filter((p): p is string => p !== null);
  return { environment, rest: parts.length === 0 ? null : `Also removed unread: ${parts.join(', ')}.` };
}

// ---------------------------------------------------------------------------
// What is on the host already

export interface ExistingContainer {
  id: string;
  name: string;
  networks: string[];
  ports: DockerPortRead[];
}

function numberOf(v: unknown): number | null {
  const n = typeof v === 'string' ? Number(v) : NaN;
  return Number.isInteger(n) ? n : null;
}

/** `IpProtocol`'s number back to docker's word, from docker.ts's one table; tcp when unset. */
function protocolWord(n: number | null): DockerPortRead['protocol'] {
  const hit = Object.entries(DOCKER_PROTOCOL_NUMBERS).find(([, v]) => v === n);
  return (hit?.[0] ?? 'tcp') as DockerPortRead['protocol'];
}

/** What the host panel's Containers section lists. */
export function containerViews(doc: Document, deviceId: string): { id: string; name: string; networks: string[]; ports: string[] }[] {
  return containerRows(doc, deviceId).map((c) => ({ id: c.id, name: c.name, networks: c.networks, ports: c.ports.map(portWords) }));
}

/** The live containers on `deviceId` with their networks and published ports, as the design holds them. */
export function containerRows(doc: Document, deviceId: string): ExistingContainer[] {
  return containersOnDevice(doc, deviceId).map(({ id, name }) => {
    const networks: string[] = [];
    for (const e of edgesOut(doc, id, 'AttachedTo')) {
      const n = findNode(doc, e.to);
      const nn = n && asString(fieldValue(n.fields, 'ContainerNetwork.name'));
      if (nn) networks.push(nn);
    }
    const ports: DockerPortRead[] = [];
    for (const e of edgesOut(doc, id, 'HasPublishedPort')) {
      const n = findNode(doc, e.to);
      if (!n || n.absentSince !== undefined) continue;
      const proto = numberOf(fieldValue(n.fields, 'PublishedPort.protocol'));
      const container = numberOf(fieldValue(n.fields, 'PublishedPort.container_port'));
      if (container === null) continue;
      ports.push({
        protocol: protocolWord(proto),
        containerPort: container,
        hostPort: numberOf(fieldValue(n.fields, 'PublishedPort.host_port')),
        hostAddress: asString(fieldValue(n.fields, 'PublishedPort.host_address')) ?? null,
      });
    }
    return { id, name, networks, ports };
  });
}

function networkIdByName(doc: Document, deviceId: string, name: string): string | null {
  for (const e of edgesOut(doc, deviceId, 'HasContainerNetwork')) {
    const n = findNode(doc, e.to);
    if (n && n.absentSince === undefined && asString(fieldValue(n.fields, 'ContainerNetwork.name')) === name) return n.id;
  }
  return null;
}

// ---------------------------------------------------------------------------
// Plan: what the card lists

export interface DockerRow {
  name: string;
  /** Already on the host. */
  existing: boolean;
  networks: string[];
  ports: string[];
}

export interface DockerPlan {
  rows: DockerRow[];
  /** On the host, not in the paste: shown unticked, with a remove tick. */
  notInPaste: { id: string; name: string; ports: number }[];
}

export function planDocker(doc: Document, hostId: string, read: DockerRead): DockerPlan {
  const here = containerRows(doc, hostId);
  const named = new Set(read.containers.map((c) => c.name));
  return {
    rows: read.containers.map((c) => ({
      name: c.name,
      existing: here.some((h) => h.name === c.name),
      networks: c.networks,
      ports: c.ports.map(portWords),
    })),
    notInPaste: here.filter((h) => !named.has(h.name)).map((h) => ({ id: h.id, name: h.name, ports: h.ports.length })),
  };
}

// ---------------------------------------------------------------------------
// Apply

export interface DockerApplied {
  doc: Document;
  added: { containers: number; networks: number; attachments: number; ports: number; removed: number };
  /** Already on the host: nothing to do. */
  already: number;
  /** A command refused it: the item and Docker's own reason. */
  refused: { what: string; why: string }[];
}

function refusalOf(e: unknown): string {
  if (e instanceof DockerRefusalError) return e.message;
  throw e;
}

/**
 * Adds the ticked containers to `hostId`, with the networks they sit on and their published ports, and removes the
 * `remove`d ones. One batch. A container already on the host is reused: what the paste adds to it is new ports and
 * new attachments only. Nothing is removed unless named in `remove`.
 */
export function applyDocker(
  doc: Document,
  hostId: string,
  read: DockerRead,
  ticked: ReadonlySet<string>,
  remove: ReadonlySet<string>,
  opts?: Actor,
): DockerApplied {
  const out: DockerApplied = { doc, added: { containers: 0, networks: 0, attachments: 0, ports: 0, removed: 0 }, already: 0, refused: [] };
  let working = doc;
  const chosen: DockerContainerRead[] = read.containers.filter((c) => ticked.has(c.name));

  // The networks the chosen containers sit on, each added once.
  const netIds = new Map<string, string | null>();
  for (const c of chosen) {
    for (const name of c.networks) {
      if (netIds.has(name)) continue;
      const existing = networkIdByName(working, hostId, name);
      if (existing !== null) {
        netIds.set(name, existing);
        continue;
      }
      const net = read.networks.find((n) => n.name === name);
      try {
        working = addContainerNetwork(
          working,
          { hostDeviceId: hostId, name, driver: net?.driver ?? 'bridge', subnets: net?.subnets, gateways: net?.gateways },
          opts,
        );
        netIds.set(name, networkIdByName(working, hostId, name));
        out.added.networks += 1;
      } catch (e) {
        out.refused.push({ what: `network ${name}`, why: refusalOf(e) });
        netIds.set(name, null);
      }
    }
  }

  for (const c of chosen) {
    let containerId = containersOnDevice(working, hostId).find((x) => x.name === c.name)?.id ?? null;
    if (containerId === null) {
      try {
        working = addContainer(working, { hostDeviceId: hostId, name: c.name }, opts);
        containerId = containersOnDevice(working, hostId).find((x) => x.name === c.name)?.id ?? null;
        out.added.containers += 1;
      } catch (e) {
        out.refused.push({ what: `container ${c.name}`, why: refusalOf(e) });
        continue;
      }
    }
    if (containerId === null) continue;
    for (const net of c.networks) {
      const id = netIds.get(net) ?? null;
      if (id === null) {
        out.refused.push({ what: `${c.name} on ${net}`, why: 'the network was not added' });
        continue;
      }
      try {
        working = attachContainerToNetwork(working, { networkId: id, container: { kind: 'existing', containerId } }, opts);
        out.added.attachments += 1;
      } catch (e) {
        if (e instanceof DockerRefusalError && e.code === 'already-attached') out.already += 1;
        else out.refused.push({ what: `${c.name} on ${net}`, why: refusalOf(e) });
      }
    }
    for (const p of c.ports) {
      try {
        working = addPublishedPort(
          working,
          {
            containerId,
            protocol: p.protocol,
            containerPort: p.containerPort,
            hostPort: p.hostPort ?? undefined,
            hostAddress: p.hostAddress ?? undefined,
          },
          opts,
        );
        out.added.ports += 1;
      } catch (e) {
        if (e instanceof DockerRefusalError && e.code === 'duplicate-published-port') out.already += 1;
        else out.refused.push({ what: `${c.name} port ${portWords(p)}`, why: refusalOf(e) });
      }
    }
  }

  for (const row of containersOnDevice(doc, hostId)) {
    if (!remove.has(row.id)) continue;
    try {
      working = removeContainer(working, row.id, opts);
      out.added.removed += 1;
    } catch (e) {
      out.refused.push({ what: `remove ${row.name}`, why: refusalOf(e) });
    }
  }

  // One undo for all of it, labelled for the history.
  let folded = foldFrom(working, doc.batches.length);
  const first = doc.batches.length;
  const merged = folded.batches[first];
  if (merged !== undefined) {
    const n = out.added.containers;
    const label = n > 0 ? `add ${n} ${n === 1 ? 'container' : 'containers'} from a Docker paste` : 'update containers from a Docker paste';
    folded = { ...folded, batches: [...folded.batches.slice(0, first), { ...merged, label }] };
  }
  out.doc = folded;
  return out;
}

/** One line for the note that follows an apply: what went in, counts only. */
export function appliedNotice(a: DockerApplied): string {
  const { containers, networks, ports, removed } = a.added;
  const bits = [
    `${containers} ${containers === 1 ? 'container' : 'containers'}`,
    networks > 0 ? `${networks} ${networks === 1 ? 'network' : 'networks'}` : null,
    ports > 0 ? `${ports} published ${ports === 1 ? 'port' : 'ports'}` : null,
  ].filter((b): b is string => b !== null);
  const tail = [removed > 0 ? `${removed} removed` : null, a.refused.length > 0 ? `${a.refused.length} could not be added` : null].filter(
    (b): b is string => b !== null,
  );
  return `Added ${bits.join(', ')}${tail.length > 0 ? `; ${tail.join(', ')}` : ''}.`;
}
