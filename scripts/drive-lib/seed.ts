// Scenes for the drawing drives, copied into client/src/ as drive-seed.ts only
// while a drive runs. Built with the real document commands, so each is a real Document.

import { setPortSpeed } from './document/portSpeed';
import { parseCatalogueModel, type CatalogueModel } from './api/catalogue';
import { createPremises } from './components/racks/emptyDesign';
import { connectOneEnd, connectPorts, setCableField, type Sheath } from './document/cables';
import {
  addSketchPort,
  createRack,
  createShelf,
  createSketchDevice,
  createSurface,
  fixTo,
  mountSpotUnknown,
  movePlacement,
  placeChassis,
  placeOnShelf,
  resizeShelf,
  type CreateSurfaceOptions,
} from './document/commands';
import { setChassisField, setDeviceField, setPortMac } from './document/edit';
import { addNote, type NoteHow } from './document/notes';
import { edgesOut, emptyDocument, findNode, formatEdgeId, formatNodeId, identifier, parseNodeId, token, type Document, type NodeKind } from './document/model';
import { addSubnet, addVlan, attachTargetForPort } from './document/networks';
import { addOverlay } from './document/overlays';
import { addContainer, addContainerNetwork, attachContainerToNetwork } from './document/docker';
import { addRoute } from './document/routes';
import { addVirtualServer } from './document/loadBalancers';
import { setFieldValue, type FieldDefView } from './document/fields';
import { bulkEstate } from './components/inventory/bulkEstate';
import { tagObject } from './document/tags';
import { addEdge, addNode, begin, createFreeBox, finish, setNodeField } from './document/freeform';
import { setFirmwareHold, setTarget } from './document/firmware';
import { addStock, addStore, setStockLevel, shipStock } from './document/stock';
import { addDoc, editDoc } from './document/docs';
import { startDevicePage } from './document/devicePage';
import { TYPED_AS_WRITTEN, addStep, callOff, createPlan, markDone, recordPlan, startPlan } from './document/plans';
import { setWorkField } from './document/work';
import { newUlid } from './document/ulid';
import { naturalLabelCompare, viewOf, type PortView } from './document/view';

export function catalogueFrom(cat: { models: Record<string, unknown> }): CatalogueModel[] {
  return Object.values(cat.models).map((m) =>
    parseCatalogueModel(new TextEncoder().encode(JSON.stringify(m))),
  );
}

/** The config-drawer drive's own starting point: nothing placed yet, so the
 * driven browser drags a sketch device onto the pending rack itself. */
export function seedEmptyDesign(): Document {
  return emptyDocument();
}

function firstRack(doc: Document, catalogue: CatalogueModel[]) {
  return viewOf(doc, catalogue).racks[0];
}

/** Placed by `rackId` directly, not `firstRack`'s own racks[0] — the many
 * multi-rack scenes below (`seedManyDevicesScene` past one rack's own
 * capacity, `seedCableGroupsScene`) need a device landing in a SPECIFIC
 * rack, not always the first one `viewOf` happens to return. */
function place(
  doc: Document,
  catalogue: CatalogueModel[],
  rackId: string,
  model: CatalogueModel,
  positionU: number,
  hostname: string,
  actor: string,
): Document {
  const working = placeChassis(doc, rackId, model, positionU, 'front', { actor });
  // The device this placement added, from its own batch: rebuilding the view each time made a big scene quadratic.
  const added = working.batches.at(-1)?.ops.find((o) => o.type === 'add_node' && parseNodeId(o.node).kind === 'Device');
  const deviceId =
    added?.type === 'add_node'
      ? added.node
      : viewOf(working, catalogue).racks.find((r) => r.id === rackId)!.chassis.find((c) => c.positionU === positionU)!.deviceId;
  return setDeviceField(working, deviceId, 'hostname', hostname, { actor });
}

/** The device's lowest-numbered front RJ45 port, so both cable ends always
 * pair. Port order in the view follows random ids, so "first" is not
 * stable. Searches every rack, not only `firstRack`'s racks[0] — the same
 * reason `place` above does. */
function frontRj45(doc: Document, catalogue: CatalogueModel[], hostname: string): { deviceId: string; portId: string } {
  const view = viewOf(doc, catalogue);
  for (const rack of view.racks) {
    const chassis = rack.chassis.find((c) => c.hostname === hostname);
    if (!chassis) continue;
    const ports = chassis.ports
      .filter((p) => p.face === 'front' && p.connector === 'rj45')
      .sort((x, y) => x.label.localeCompare(y.label, undefined, { numeric: true }));
    if (ports.length === 0) continue;
    return { deviceId: chassis.deviceId, portId: ports[0].id };
  }
  throw new Error(`${hostname} has no front rj45 port`);
}

function oneRack(catalogue: CatalogueModel[], actor: string, heightU = 42): { doc: Document; rackId: string; premisesId: string } {
  let doc = emptyDocument();
  const premises = createPremises(doc, { actor });
  doc = createRack(premises.doc, premises.premisesId, {
    label: 'A-04',
    heightU,
    unitNumbering: 'ascending',
    actor,
  });
  return { doc, rackId: firstRack(doc, catalogue).id, premisesId: premises.premisesId };
}

/** The newest node of `kind` in `after` that was not in `before` —
 * `createSurface`/`createSketchDevice` return only the `Document`, never the id they minted. */
function newestNode(before: Document, after: Document, kind: NodeKind): string {
  const beforeIds = new Set(before.nodes.map((n) => n.id));
  const found = after.nodes.find((n) => !beforeIds.has(n.id) && parseNodeId(n.id).kind === kind);
  if (!found) throw new Error(`no new ${kind} node appeared`);
  return found.id;
}

function newSurface(
  doc: Document,
  premisesId: string,
  opts: CreateSurfaceOptions,
): { doc: Document; surfaceId: string } {
  const working = createSurface(doc, premisesId, opts);
  return { doc: working, surfaceId: newestNode(doc, working, 'Surface') };
}

function newSketchDevice(doc: Document, hostname: string, actor: string): { doc: Document; chassisId: string } {
  const working = createSketchDevice(doc, { hostname, actor });
  return { doc: working, chassisId: newestNode(doc, working, 'Chassis') };
}

/** A `FixtureView` port by connector, off a surface fixture named `hostname`
 * — a fixture's ports live under `SurfaceView.fixtures`, not `RackView.chassis`. */
function surfacePort(
  doc: Document,
  catalogue: CatalogueModel[],
  hostname: string,
  connector: string,
  occurrence = 0,
): { deviceId: string; portId: string } {
  const view = viewOf(doc, catalogue);
  for (const surface of view.surfaces) {
    const fixture = surface.fixtures.find((f) => f.label === hostname);
    if (!fixture) continue;
    const ports = fixture.ports.filter((p) => p.connector === connector);
    const port = ports[occurrence];
    if (!port) throw new Error(`${hostname} has no ${connector} port at occurrence ${occurrence}`);
    return { deviceId: fixture.id, portId: port.id };
  }
  throw new Error(`no surface fixture named ${hostname}`);
}

/** A device Inventory's own "Unplaced" group lists: one hand-made sketch
 * device (`createSketchDevice`), never moved anywhere. */
export function seedUnplacedDevice(me: string): Document {
  const doc = emptyDocument();
  const premises = createPremises(doc, { actor: me });
  const { doc: withDevice } = newSketchDevice(premises.doc, 'sketch-01', me);
  return withDevice;
}

/** One rack, one device — the "note"/"typed" scenes' own starting point: a
 * chassis to select and an editor panel to add a note in. */
export function seedSingleDevice(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me);
  const model = catalogue.find((m) => m.model === 'SRX340');
  if (!model) throw new Error('the drive catalogue fixture has no juniper/SRX340');
  return place(doc, catalogue, rackId, model, 42, 'hq-fw-01', me);
}

/** Two devices and a cable, both by `me` — the "trail" scene's own starting
 * point: "connect ports" is the newest batch, undoable with no conflict. */
export function seedConnectedDevices(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me);
  const core = catalogue.find((m) => m.model === 'EX4300-48P');
  const acc = catalogue.find((m) => m.model === 'EX2300-48P');
  if (!core || !acc) throw new Error('the drive catalogue fixture has no juniper/EX4300-48P or EX2300-48P');
  let working = place(doc, catalogue, rackId, core, 40, 'core-01', me);
  working = place(working, catalogue, rackId, acc, 38, 'acc-01', me);
  const a = frontRj45(working, catalogue, 'core-01');
  const b = frontRj45(working, catalogue, 'acc-01');
  const sheath: Sheath = 'blue';
  return connectPorts(working, a.portId, b.portId, { sheath }, { actor: me });
}

/** #295: `seedConnectedDevices`, plus two devices in the rack at a unit nobody knows yet: `nas-01`, a 2U
 * sketch cabled to core-01, and `spare-sw`, a 1U sketch. Both draw in the strip under the frame. */
export function seedSpotUnknownScene(catalogue: CatalogueModel[], me: string): Document {
  const doc = seedConnectedDevices(catalogue, me);
  const rackId = firstRack(doc, catalogue).id;
  const nas = newSketchDevice(doc, 'nas-01', me);
  let working = addSketchPort(nas.doc, nas.chassisId, { label: 'eth0', connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
  working = mountSpotUnknown(working, nas.chassisId, rackId, 2, { actor: me });
  const spare = newSketchDevice(working, 'spare-sw', me);
  working = mountSpotUnknown(spare.doc, spare.chassisId, rackId, 1, { actor: me });
  const nasPort = viewOf(working, catalogue).racks[0]!.spotUnknown!.find((c) => c.hostname === 'nas-01')!.ports[0]!;
  const coreChassis = viewOf(working, catalogue).racks[0]!.chassis.find((c) => c.hostname === 'core-01')!;
  const free = coreChassis.ports.filter((p) => p.face === 'front' && p.connector === 'rj45' && p.cable == null)[0]!;
  return connectPorts(working, free.id, nasPort.id, { sheath: 'blue' }, { actor: me });
}

/** `seedConnectedDevices`, plus a colleague's own batch landed after it: the cable's label changed. The cable is
 * what Ctrl+Z on "connect ports" would remove, so the undo is refused (ADR-0053 §3, narrowed 2026-11-27:
 * refused when it would take a colleague's work with it). */
export function seedConflictingChange(catalogue: CatalogueModel[], me: string, colleague: string): Document {
  const doc = seedConnectedDevices(catalogue, me);
  const cable = doc.nodes.find((n) => n.id.startsWith('cable:'));
  if (!cable) throw new Error('the connected devices scene has no cable');
  return setCableField(doc, cable.id, 'label', 'uplink', { actor: colleague });
}

/** `seedConnectedDevices`, plus a colleague's note on one of the two ports the cable joins. The note is beside
 * the cable and not on it, so Ctrl+Z on "connect ports" goes through and the note stays (ADR-0053 §3, narrowed
 * 2026-11-27). Before that it was refused. */
export function seedBesideChange(catalogue: CatalogueModel[], me: string, colleague: string): Document {
  const doc = seedConnectedDevices(catalogue, me);
  const a = frontRj45(doc, catalogue, 'core-01');
  const how: NoteHow = 'typed';
  return addNote(doc, a.portId, { text: 'checked the cabling', how, actor: colleague });
}

/** Two devices with no name, each given an address: the trail has to say which is which. */
export function seedUnnamedDevices(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me);
  const model = catalogue.find((m) => m.model === 'SRX340');
  if (!model) throw new Error('the drive catalogue fixture has no juniper/SRX340');
  let working = doc;
  for (const u of [40, 31]) {
    working = placeChassis(working, rackId, model, u, 'front', { actor: me });
    const rack = viewOf(working, catalogue).racks.find((r) => r.id === rackId)!;
    const chassis = rack.chassis.find((c) => c.positionU === u)!;
    working = setDeviceField(working, chassis.deviceId, 'management_address', `10.0.0.${u}`, { actor: me });
  }
  return working;
}

/** One device renamed sixty times, so the trail has more rows than its first page. */
export function seedLongHistory(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me);
  const model = catalogue.find((m) => m.model === 'SRX340');
  if (!model) throw new Error('the drive catalogue fixture has no juniper/SRX340');
  let working = place(doc, catalogue, rackId, model, 42, 'hq-fw-01', me);
  const device = working.nodes.find((n) => parseNodeId(n.id).kind === 'Device');
  if (!device) throw new Error('no device placed');
  // The first twenty were a week ago, so a row from another day shows its day.
  for (let i = 0; i < 60; i += 1) working = setDeviceField(working, device.id, 'hostname', `fw-${i}`, { actor: me, now: Date.now() - (i < 20 ? 8 * 86_400_000 : 0) + i });
  return working;
}

/** ADR-0051 §1/§2's equipment that is never rack-mounted: one rack (`sw-01`)
 * plus desk/floor/wall surfaces, each `FixedTo` it, cabled fw-01→switch and ont-01→fw-01. */
export function seedFreestanding(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId, premisesId } = oneRack(catalogue, me);
  const switchModel = catalogue.find((m) => m.model === 'USW-24-PoE');
  if (!switchModel) throw new Error('the drive catalogue fixture has no ubiquiti/USW-24-PoE');
  let working = place(doc, catalogue, rackId, switchModel, 42, 'sw-01', me);

  const desk = newSurface(working, premisesId, { label: 'Desk 1', form: 'desk', actor: me });
  working = desk.doc;
  const fw = newSketchDevice(working, 'fw-01', me);
  working = fw.doc;
  working = fixTo(working, fw.chassisId, desk.surfaceId, { xMm: 100, yMm: 50 }, { actor: me });
  for (let i = 0; i < 4; i += 1) {
    working = addSketchPort(
      working,
      fw.chassisId,
      { label: `eth${i}`, connector: 'rj45', service: 'ethernet', face: 'front' },
      { actor: me },
    );
  }
  working = addSketchPort(
    working,
    fw.chassisId,
    { label: 'power', connector: 'c14', service: 'power', face: 'rear' },
    { actor: me },
  );

  const floor = newSurface(working, premisesId, { label: 'Floor 1', form: 'floor', actor: me });
  working = floor.doc;
  const ups = newSketchDevice(working, 'ups-01', me);
  working = ups.doc;
  working = fixTo(working, ups.chassisId, floor.surfaceId, { xMm: 150 }, { actor: me });
  working = addSketchPort(
    working,
    ups.chassisId,
    { label: 'out1', connector: 'c13', service: 'power', face: 'rear' },
    { actor: me },
  );
  working = addSketchPort(
    working,
    ups.chassisId,
    { label: 'out2', connector: 'c13', service: 'power', face: 'rear' },
    { actor: me },
  );
  working = addSketchPort(
    working,
    ups.chassisId,
    { label: 'in', connector: 'c14', service: 'power', face: 'rear' },
    { actor: me },
  );

  const wall = newSurface(working, premisesId, { label: 'Wall 1', form: 'wall', actor: me });
  working = wall.doc;
  const ont = newSketchDevice(working, 'ont-01', me);
  working = ont.doc;
  working = fixTo(working, ont.chassisId, wall.surfaceId, { xMm: 200, yMm: 800 }, { actor: me });
  working = addSketchPort(
    working,
    ont.chassisId,
    { label: 'eth0', connector: 'rj45', service: 'ethernet', face: 'front' },
    { actor: me },
  );
  working = addSketchPort(
    working,
    ont.chassisId,
    { label: 'pon', connector: 'sc', service: 'pon', face: 'front' },
    { actor: me },
  );

  const switchPort = frontRj45(working, catalogue, 'sw-01');
  const fwToSwitch = surfacePort(working, catalogue, 'fw-01', 'rj45', 0);
  working = connectPorts(working, fwToSwitch.portId, switchPort.portId, { sheath: 'blue' as Sheath }, { actor: me });

  const ontPort = surfacePort(working, catalogue, 'ont-01', 'rj45', 0);
  const fwToOnt = surfacePort(working, catalogue, 'fw-01', 'rj45', 1);
  working = connectPorts(working, ontPort.portId, fwToOnt.portId, { sheath: 'yellow' as Sheath }, { actor: me });

  return working;
}

/** Five sketch devices and no rack: a and b cabled together, c and d not, e for the subnet.
 * The drive adds the networks itself through the Add network editor. */
export function seedNetworksScene(catalogue: CatalogueModel[], me: string): Document {
  void catalogue; // sketch devices need no catalogue model
  let doc = emptyDocument();

  function sketchDevice(hostname: string, portLabel: string): { deviceId: string; chassisId: string; portId: string } {
    const beforeDevice = doc;
    doc = createSketchDevice(doc, { hostname, actor: me });
    const deviceId = newestNode(beforeDevice, doc, 'Device');
    const chassisId = newestNode(beforeDevice, doc, 'Chassis');
    const beforePort = doc;
    doc = addSketchPort(doc, chassisId, { label: portLabel, connector: 'rj45', face: 'front' }, { actor: me });
    const portId = newestNode(beforePort, doc, 'PhysicalPort');
    return { deviceId, chassisId, portId };
  }

  const a = sketchDevice('sketch-a', 'Et1');
  const b = sketchDevice('sketch-b', 'Et1');
  const sheath: Sheath = 'blue';
  doc = connectPorts(doc, a.portId, b.portId, { sheath }, { actor: me });

  sketchDevice('sketch-c', 'Et1');
  sketchDevice('sketch-d', 'Et1');

  sketchDevice('sketch-e', 'wg0');

  return doc;
}

/** One sketch device, no rack, no port — a Docker bridge network needs
 * neither. The drive adds the network, containers and ports itself. */
export function seedDockerScene(catalogue: CatalogueModel[], me: string): Document {
  void catalogue;
  const doc = createSketchDevice(emptyDocument(), { hostname: 'dock-01', actor: me });
  return doc;
}

/** A 42U rack fully populated with 42 devices, plus five smaller mixed
 * racks — sketch devices with one port each, not a heavy catalogue faceplate repeated 42 times. */
export function seedPrintScene(catalogue: CatalogueModel[], me: string): Document {
  let doc = emptyDocument();
  const premises = createPremises(doc, { actor: me });
  doc = premises.doc;
  const premisesId = premises.premisesId;

  const varietyNames = ['SRX340', 'USW-24-PoE', 'UDM-SE'];
  const variety = varietyNames.map((name) => catalogue.find((m) => m.model === name));
  if (variety.some((m) => !m)) {
    throw new Error('the drive catalogue fixture is missing a model seedPrintScene needs');
  }

  function mkRack(label: string, heightU: number): string {
    const before = doc;
    doc = createRack(doc, premisesId, { label, heightU, unitNumbering: 'ascending', actor: me });
    return newestNode(before, doc, 'Rack');
  }

  function place(rackId: string, model: CatalogueModel, positionU: number, hostname: string): void {
    const before = doc;
    doc = placeChassis(doc, rackId, model, positionU, 'front', { actor: me });
    const deviceId = newestNode(before, doc, 'Device');
    doc = setDeviceField(doc, deviceId, 'hostname', hostname, { actor: me });
  }

  /** One RJ45 port, nothing else — light enough that 42 of these render in
   * a real browser without the page looking hung. */
  function placeSketch(rackId: string, positionU: number, hostname: string): void {
    const before = doc;
    doc = createSketchDevice(doc, { hostname, actor: me });
    const chassisId = newestNode(before, doc, 'Chassis');
    doc = addSketchPort(doc, chassisId, { label: 'eth0', connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
    doc = movePlacement(doc, chassisId, { kind: 'rack', rackId, positionU, face: 'front' }, { actor: me });
  }

  // Rack 1 — 42U, fully populated, so its own rack sheet needs exactly two
  // pages on A4 and on Letter.
  const rack1 = mkRack('R1', 42);
  const rack1Hostnames: string[] = [];
  for (let u = 1; u <= 42; u += 1) {
    const hostname = `sw-${String(u).padStart(2, '0')}`;
    placeSketch(rack1, u, hostname);
    rack1Hostnames.push(hostname);
  }

  // Racks 2-6 — a smaller, mixed closet, two catalogue devices each (real
  // faceplates, real free ports, for the cut sheet's own variety).
  const otherPairs: [string, string][] = [];
  let rack2Id = '';
  for (let r = 2; r <= 6; r += 1) {
    const rackId = mkRack(`R${r}`, 12);
    if (r === 2) rack2Id = rackId;
    const model = variety[(r - 2) % variety.length]!;
    const a = `r${r}-a`;
    const b = `r${r}-b`;
    place(rackId, model, 10, a);
    place(rackId, model, 8, b);
    otherPairs.push([a, b]);
  }

  // A shelf on R2, with two occupants — the rack sheet's own coverage of
  // ADR-0051's shelves, drawn at their unit and listed in the table.
  const beforeShelf = doc;
  doc = createShelf(doc, rack2Id, { positionU: 3, label: 'patch shelf', actor: me });
  const shelfId = newestNode(beforeShelf, doc, 'PassiveNode');
  for (const occupantHostname of ['nuc-01', 'ont-01']) {
    const beforeOcc = doc;
    doc = createSketchDevice(doc, { hostname: occupantHostname, actor: me });
    const occChassisId = newestNode(beforeOcc, doc, 'Chassis');
    const slot = occupantHostname === 'nuc-01' ? 0 : 1;
    doc = movePlacement(doc, occChassisId, { kind: 'shelf', shelfId, slot }, { actor: me });
  }

  // One `viewOf` call for the whole scene — every port id below is a
  // lookup against it, never a fresh traversal.
  const view = viewOf(doc, catalogue);
  const byHostname = new Map(view.racks.flatMap((r) => r.chassis).map((c) => [c.hostname, c] as const));

  function firstFrontRj45(hostname: string): string {
    const chassis = byHostname.get(hostname);
    if (!chassis) throw new Error(`no chassis named ${hostname}`);
    const ports = chassis.ports
      .filter((p) => p.face === 'front' && p.connector === 'rj45')
      .sort((a, b) => naturalLabelCompare(a.label, b.label));
    if (ports.length === 0) throw new Error(`${hostname} has no front rj45 port`);
    return ports[0].id;
  }

  const sheaths: Sheath[] = ['blue', 'grey', 'yellow', 'green', 'red'];
  let sheathIndex = 0;
  function connect(hostA: string, hostB: string): void {
    const a = firstFrontRj45(hostA);
    const b = firstFrontRj45(hostB);
    const sheath = sheaths[sheathIndex % sheaths.length];
    sheathIndex += 1;
    doc = connectPorts(doc, a, b, { sheath }, { actor: me });
  }

  for (let i = 0; i + 1 < rack1Hostnames.length; i += 2) {
    connect(rack1Hostnames[i], rack1Hostnames[i + 1]);
  }
  for (const [a, b] of otherPairs) connect(a, b);

  return doc;
}

/** A layout-stress scene: 50-character FQDN hostnames, a long cable label
 * and many VLANs — real values long enough to overflow a fixed-height row. */
export function seedPrintAttackScene(catalogue: CatalogueModel[], me: string): Document {
  let doc = emptyDocument();
  const premises = createPremises(doc, { actor: me });
  doc = premises.doc;
  const premisesId = premises.premisesId;

  const before1 = doc;
  doc = createRack(doc, premisesId, { label: 'R1', heightU: 38, unitNumbering: 'ascending', actor: me });
  const rackId = newestNode(before1, doc, 'Rack');

  const hostnames: string[] = [];
  for (let u = 1; u <= 38; u += 1) {
    const hostname = `access-switch-${String(u).padStart(2, '0')}.floor-3.building-a.example-corp.net`;
    const before = doc;
    doc = createSketchDevice(doc, { hostname, actor: me });
    const chassisId = newestNode(before, doc, 'Chassis');
    for (let p = 0; p < 12; p += 1) {
      doc = addSketchPort(doc, chassisId, { label: `eth${p}`, connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
    }
    doc = movePlacement(doc, chassisId, { kind: 'rack', rackId, positionU: u, face: 'front' }, { actor: me });
    hostnames.push(hostname);
  }

  const view = viewOf(doc, catalogue);
  const byHostname = new Map(view.racks.flatMap((r) => r.chassis).map((c) => [c.hostname, c] as const));
  function portId(hostname: string, label: string): string {
    const c = byHostname.get(hostname)!;
    return c.ports.find((p) => p.label === label)!.id;
  }

  const longCableLabel = 'PATCH-DC1-RACK04-U22-TO-RACK04-U18-PRIMARY-UPLINK-REDUNDANT-001';
  for (let i = 0; i + 1 < hostnames.length; i += 2) {
    const label = i === 0 ? longCableLabel : `C-${String(i).padStart(3, '0')}`;
    doc = connectPorts(doc, portId(hostnames[i], 'eth0'), portId(hostnames[i + 1], 'eth0'), { sheath: 'blue', label }, { actor: me });
  }

  // Many VLANs, spread across several cabled ports on the first device —
  // a fresh unit refuses a tagged (trunk) attach, so access mode per port instead.
  const firstDevice = byHostname.get(hostnames[0])!;
  for (let i = 0; i < 8; i += 1) {
    doc = addSketchPort(doc, firstDevice.id, { label: `vlan-${i}`, connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
  }
  const withVlanPorts = viewOf(doc, catalogue);
  const firstDeviceView = withVlanPorts.racks.flatMap((r) => r.chassis).find((c) => c.hostname === hostnames[0])!;
  function vlanPort(i: number): string {
    return firstDeviceView.ports.find((p) => p.label === `vlan-${i}`)!.id;
  }
  const vlanIds = [110, 120, 130, 140, 150, 160, 170, 180];
  for (let i = 0; i + 1 < 8; i += 2) {
    doc = connectPorts(doc, vlanPort(i), vlanPort(i + 1), { sheath: 'yellow' }, { actor: me });
    doc = addVlan(doc, { vlanId: vlanIds[i], name: `many-vlans-${vlanIds[i]}`, attach: [{ target: { kind: 'port', portId: vlanPort(i), interfaceName: `vlan-${i}` } }] }, { actor: me });
  }

  return doc;
}

/** A real, mixed-vendor rack for the owner's own look against the board's
 * print panel: a patch panel, a switch, a firewall, two servers, a NAS, a UPS and a PDU, every model real, with a serial and a management address. */
export function seedPrintLoftScene(catalogue: CatalogueModel[], me: string): Document {
  let doc = emptyDocument();
  const premises = createPremises(doc, { actor: me });
  doc = premises.doc;
  const premisesId = premises.premisesId;

  const before1 = doc;
  doc = createRack(doc, premisesId, { label: 'R1', heightU: 24, unitNumbering: 'ascending', actor: me });
  const rackId = newestNode(before1, doc, 'Rack');

  function modelOf(vendor: string, model: string): CatalogueModel {
    const found = catalogue.find((m) => m.vendor === vendor && m.model === model);
    if (!found) throw new Error(`the drive catalogue fixture is missing ${vendor}/${model}`);
    return found;
  }

  function place(positionU: number, vendor: string, model: string, hostname: string): { deviceId: string; chassisId: string } {
    const before = doc;
    doc = placeChassis(doc, rackId, modelOf(vendor, model), positionU, 'front', { actor: me });
    const deviceId = newestNode(before, doc, 'Device');
    const chassisId = newestNode(before, doc, 'Chassis');
    doc = setDeviceField(doc, deviceId, 'hostname', hostname, { actor: me });
    return { deviceId, chassisId };
  }

  place(24, 'panduit', 'NK6PPG24Y', 'patch-01');
  const sw = place(22, 'ubiquiti', 'USW-24-PoE', 'sw-core');
  const fw = place(21, 'juniper', 'SRX300', 'fw-01');
  const dock1 = place(17, 'dell', 'R740xd', 'dock-01');
  const dock2 = place(15, 'hpe', 'DL380-Gen10', 'dock-02');
  const nas = place(14, 'synology', 'RS822+', 'nas-01');
  const ups = place(2, 'cyberpower', 'PR1500LCDRT2U', 'ups-01');
  const pdu = place(1, 'apc', 'AP7920B', 'pdu-01');

  // Every device but the patch panel gets a serial and a management
  // address, so "leave out serials" has something real to hide.
  const fitted: [{ deviceId: string; chassisId: string }, string, string][] = [
    [sw, 'CTAZ2609J001', '10.20.0.2'],
    [fw, 'AK0625AB0042', '10.20.0.1'],
    [dock1, 'FCH2609AB01', '10.20.0.11'],
    [dock2, 'MXQ2609XY02', '10.20.0.12'],
    [nas, '2050LOFT0001', '10.20.0.20'],
    [ups, '3B2609PR0099', '10.20.0.30'],
    [pdu, '5A2609AP0007', '10.20.0.31'],
  ];
  for (const [target, serial, mgmt] of fitted) {
    doc = setChassisField(doc, target.chassisId, 'serial', serial, { actor: me });
    doc = setDeviceField(doc, target.deviceId, 'management_address', mgmt, { actor: me });
  }

  const view = viewOf(doc, catalogue);
  const byHostname = new Map(view.racks.flatMap((r) => r.chassis).map((c) => [c.hostname, c] as const));
  function onePort(hostname: string, face: 'front' | 'rear', connector: string, occurrence: number): string {
    const c = byHostname.get(hostname)!;
    const ports = c.ports.filter((p) => p.face === face && p.connector === connector).sort((a, b) => a.column - b.column);
    if (!ports[occurrence]) throw new Error(`${hostname} has no ${face} ${connector} port #${occurrence}`);
    return ports[occurrence].id;
  }

  doc = connectPorts(doc, onePort('patch-01', 'front', 'rj45', 0), onePort('sw-core', 'front', 'rj45', 0), { sheath: 'blue' }, { actor: me });
  doc = connectPorts(doc, onePort('sw-core', 'front', 'sfp_plus', 0), onePort('fw-01', 'front', 'sfp_plus', 0), { sheath: 'yellow', label: 'uplink, trunk' }, { actor: me });
  doc = connectPorts(doc, onePort('dock-01', 'rear', 'rj45', 0), onePort('sw-core', 'front', 'rj45', 1), { sheath: 'blue' }, { actor: me });
  doc = connectPorts(doc, onePort('dock-02', 'rear', 'rj45', 0), onePort('sw-core', 'front', 'rj45', 2), { sheath: 'blue' }, { actor: me });
  doc = connectPorts(doc, onePort('nas-01', 'rear', 'rj45', 0), onePort('sw-core', 'front', 'rj45', 3), { sheath: 'blue' }, { actor: me });

  return doc;
}

/** Enough rack-mounted devices, side by side, that a hover, a selection, a
 * drag or a wheel-zoom touches many nodes nobody meant to disturb. One cable between the first two, so a hover has something lit to prove stays lit. */
/** `Rack.height_u`'s own schema bound (`schema/schema.yaml`: `range: 1..100`)
 * — one rack alone cannot hold a count past 100, so past 42 (the reference
 * height every other scene in this file uses) this spills into further
 * racks, same label scheme (`A-04`, `A-05`, ...), `dev-NN` numbering
 * carrying straight across the seam. */
const MANY_DEVICES_RACK_HEIGHT_U = 42;

export function seedManyDevicesScene(catalogue: CatalogueModel[], me: string, count = 16): Document {
  const model = catalogue.find((m) => m.model === 'EX4300-48P');
  if (!model) throw new Error('the drive catalogue fixture has no juniper/EX4300-48P');
  let doc = emptyDocument();
  const premises = createPremises(doc, { actor: me });
  doc = premises.doc;
  const rackCount = Math.max(1, Math.ceil(count / MANY_DEVICES_RACK_HEIGHT_U));
  const rackIds: string[] = [];
  for (let r = 0; r < rackCount; r += 1) {
    const before = doc;
    doc = createRack(doc, premises.premisesId, {
      label: `A-${String(4 + r).padStart(2, '0')}`,
      heightU: MANY_DEVICES_RACK_HEIGHT_U,
      unitNumbering: 'ascending',
      actor: me,
    });
    rackIds.push(newestNode(before, doc, 'Rack'));
  }
  let working = doc;
  for (let i = 0; i < count; i += 1) {
    const rackId = rackIds[Math.floor(i / MANY_DEVICES_RACK_HEIGHT_U)];
    const positionU = (i % MANY_DEVICES_RACK_HEIGHT_U) + 1;
    working = place(working, catalogue, rackId, model, positionU, `dev-${String(i + 1).padStart(2, '0')}`, me);
  }
  const a = frontRj45(working, catalogue, 'dev-01');
  const b = frontRj45(working, catalogue, 'dev-02');
  return connectPorts(working, a.portId, b.portId, { sheath: 'blue' as Sheath }, { actor: me });
}

/** ADR-0059's own drive: `seedConnectedDevices`'s two devices and cable, with
 * `core-01` already carrying one tag ("core") so the suggestion list has
 * something to offer when the cable is tagged next. */
export function seedTagsScene(catalogue: CatalogueModel[], me: string): Document {
  const doc = seedConnectedDevices(catalogue, me);
  const core = firstRack(doc, catalogue).chassis.find((c) => c.hostname === 'core-01')!;
  return tagObject(doc, core.deviceId, 'core', { actor: me });
}

/** One rack holding a shelf at U20, with the sketch device `box-01` on its first slot. */
export function seedShelfScene(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me);
  const withShelf = createShelf(doc, rackId, { positionU: 20, label: 'Shelf 1', actor: me });
  const shelfId = newestNode(doc, withShelf, 'PassiveNode');
  const box = newSketchDevice(withShelf, 'box-01', me);
  let working = placeOnShelf(box.doc, box.chassisId, shelfId, 1, { actor: me });
  working = addSketchPort(working, box.chassisId, { label: 'eth0', connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
  return working;
}

/** Sign-off r63: a full 1U shelf (five things over six slots, more than fit by name, so it shows "+N")
 * beside a sketch switch it is cabled to, for stepping into a shelf. */
export function seedShelfRoomScene(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me);
  const sw = newSketchDevice(doc, 'core-sw', me);
  let working = movePlacement(sw.doc, sw.chassisId, { kind: 'rack', rackId, positionU: 24, face: 'front' }, { actor: me });
  for (let i = 1; i <= 4; i += 1) working = addSketchPort(working, sw.chassisId, { label: `ge${i}`, connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
  const before = working;
  working = createShelf(working, rackId, { positionU: 20, label: 'Top shelf', actor: me });
  const shelfId = newestNode(before, working, 'PassiveNode');
  working = resizeShelf(working, shelfId, { slots: 6 }, { actor: me, catalogue });
  const things: Array<[string, number, number]> = [['padparadscha', 1, 2], ['morpheus-nas', 2, 2], ['homeassistant', 3, 1], ['pihole-02', 5, 1], ['kvm', 6, 1]];
  for (const [name, slot, ports] of things) {
    const t = newSketchDevice(working, name, me);
    working = placeOnShelf(t.doc, t.chassisId, shelfId, slot, { actor: me });
    for (let i = 0; i < ports; i += 1) working = addSketchPort(working, t.chassisId, { label: `eth${i}`, connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
    // Sign-off shelf-view, version 3: a port on a side, seen only from that end of the shelf.
    if (name === 'kvm') working = addSketchPort(working, t.chassisId, { label: 'mgmt', connector: 'rj45', service: 'ethernet', face: 'right' }, { actor: me });
  }
  // Sign-off shelf-view, answer C: one thing whose catalogue model records its size (the maker's
  // 75 x 75 mm), so the shelf draws it solid beside the guessed, dashed ones.
  const edge = newSketchDevice(working, 'bnuuy-edge', me);
  working = placeOnShelf(edge.doc, edge.chassisId, shelfId, 4, { actor: me });
  // The editor sets only a chassis's serial (`setChassisField`); a model is the catalogue's word, set as a capture does.
  const withModel = begin(working, { actor: me });
  setNodeField(withModel, edge.chassisId, 'Chassis.model', identifier('R2'));
  working = finish(withModel, 'seed: catalogue model');
  const view = viewOf(working, catalogue);
  const rack = view.racks.find((r) => r.id === rackId)!;
  const swPorts = rack.chassis.find((c) => c.hostname === 'core-sw')!.ports;
  const shelfThings = rack.shelves.find((x) => x.id === shelfId)!.occupants;
  shelfThings.slice(0, 3).forEach((o, i) => {
    working = connectPorts(working, o.ports[0]!.id, swPorts[i]!.id, { sheath: 'blue' as Sheath }, { actor: me });
  });
  // Sign-off shelf-view: one cable between two things on the same shelf, which hangs between them.
  working = connectPorts(working, shelfThings[0]!.ports[1]!.id, shelfThings[1]!.ports[1]!.id, { sheath: 'yellow' as Sheath }, { actor: me });
  return working;
}

/** The shelf room's cables that leave it for several places: a switch each for one, two and two cables,
 * and and two cables with a loose end, so every kind of far-end tag shows at once (bench cable labels). */
export function seedShelfFarScene(catalogue: CatalogueModel[], me: string): Document {
  let working = seedShelfRoomScene(catalogue, me);
  const rackOf = (d: Document) => viewOf(d, catalogue).racks[0]!;
  const rackId = rackOf(working).id;
  const far: Array<[string, number, number]> = [['sweetch', 12, 2], ['sodola', 14, 3]];
  for (const [name, u, ports] of far) {
    const dev = newSketchDevice(working, name, me);
    working = movePlacement(dev.doc, dev.chassisId, { kind: 'rack', rackId, positionU: u, face: 'front' }, { actor: me });
    for (let i = 0; i < ports; i += 1) working = addSketchPort(working, dev.chassisId, { label: `p${i}`, connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
  }
  const shelfId = rackOf(working).shelves[0]!.id;
  for (const t of rackOf(working).shelves.find((x) => x.id === shelfId)!.occupants.filter((o) => o.label !== 'bnuuy-edge')) {
    for (let i = 0; i < 2; i += 1) working = addSketchPort(working, t.id, { label: `x${i}`, connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
  }
  const view = viewOf(working, catalogue);
  const rack = view.racks[0]!;
  const free = (o: { ports: Array<{ id: string; cable: unknown }> }) => o.ports.filter((p) => p.cable == null);
  const dev = (name: string) => rack.chassis.find((c) => c.hostname === name)!;
  const plan: Array<[string, { ports: Array<{ id: string }> }]> = [
    ['pihole-02', dev('sweetch')], ['kvm', dev('sodola')], ['kvm', dev('sodola')],
  ];
  const used = new Map<string, number>();
  for (const [name, target] of plan) {
    const t = viewOf(working, catalogue).racks[0]!.shelves.find((x) => x.id === shelfId)!.occupants.find((o) => o.label === name)!;
    const from = free(t)[0]!;
    const n = used.get(target.ports[0]!.id) ?? 0;
    used.set(target.ports[0]!.id, n + 1);
    working = connectPorts(working, from.id, target.ports[n]!.id, { sheath: 'blue' as Sheath }, { actor: me });
  }
  // Two cables with one end not yet landed anywhere.
  for (let n = 0; n < 2; n += 1) {
    const after = viewOf(working, catalogue).racks[0]!.shelves.find((x) => x.id === shelfId)!.occupants;
    working = connectOneEnd(working, free(after.find((o) => o.label === 'padparadscha')!)[0]!.id, { sheath: 'blue' as Sheath }, { actor: me });
  }
  return working;
}

/** The wonky shelf cable: a full shelf ("+N") above a two-row switch, one cable from a thing
 * folded into "+N" to a bottom-row port and one from a thing named on the shelf to a top-row port. */
export function seedShelfCableScene(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me, 12);
  const sw = catalogue.find((c) => c.model === 'USW-24-PoE');
  if (!sw) throw new Error('the drive catalogue fixture has no USW-24-PoE');
  let working = place(doc, catalogue, rackId, sw, 6, 'access-sw', me);
  const before = working;
  working = createShelf(working, rackId, { positionU: 9, label: 'shelf', actor: me });
  const shelfId = newestNode(before, working, 'PassiveNode');
  working = resizeShelf(working, shelfId, { slots: 5 }, { actor: me, catalogue });
  for (const [name, slot] of [['padparadscha', 1], ['morganite', 2], ['tanzanite', 3], ['kunzite', 4], ['spinel', 5]] as const) {
    const t = newSketchDevice(working, name, me);
    working = placeOnShelf(t.doc, t.chassisId, shelfId, slot, { actor: me });
    working = addSketchPort(working, t.chassisId, { label: 'eth0', connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
  }
  const rack = viewOf(working, catalogue).racks.find((r) => r.id === rackId)!;
  const swRj = rack.chassis
    .find((c) => c.hostname === 'access-sw')!
    .ports.filter((p) => p.face === 'front' && p.connector.toLowerCase() === 'rj45')
    .sort((x, y) => naturalLabelCompare(x.label, y.label));
  const things = rack.shelves.find((x) => x.id === shelfId)!.occupants;
  const by = (name: string) => things.find((o) => o.label === name)!;
  working = connectPorts(working, by('spinel').ports[0]!.id, swRj[19]!.id, { sheath: 'blue' as Sheath }, { actor: me });
  working = connectPorts(working, by('padparadscha').ports[0]!.id, swRj[2]!.id, { sheath: 'yellow' as Sheath }, { actor: me });
  return working;
}

/** Three catalogued devices in one rack, a bundle of three cables between the
 * two switches, an SFP+ link and one to the firewall: the canvas-looks-right scene. */
export function seedCanvasScene(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me, 12);
  const find = (model: string) => {
    const m = catalogue.find((c) => c.model === model);
    if (!m) throw new Error(`the drive catalogue fixture has no ${model}`);
    return m;
  };
  let working = place(doc, catalogue, rackId, find('SRX340'), 3, 'fw-01', me);
  working = place(working, catalogue, rackId, find('USW-48-PoE'), 6, 'core-sw-01', me);
  working = place(working, catalogue, rackId, find('USW-24-PoE'), 8, 'sw-02', me);
  const portsOf = (host: string, connector: string) =>
    firstRack(working, catalogue)
      .chassis.find((c) => c.hostname === host)!
      .ports.filter((p) => p.face === 'front' && p.connector.toLowerCase() === connector)
      .sort((x, y) => naturalLabelCompare(x.label, y.label));
  const link = (a: string, b: string, sheath: Sheath) => {
    working = connectPorts(working, a, b, { sheath }, { actor: me });
  };
  const coreRj = portsOf('core-sw-01', 'rj45');
  const accRj = portsOf('sw-02', 'rj45');
  for (let i = 0; i < 3; i += 1) link(coreRj[i]!.id, accRj[i]!.id, 'blue');
  link(portsOf('core-sw-01', 'sfp_plus')[0]!.id, portsOf('sw-02', 'sfp_plus')[0]!.id, 'yellow');
  link(coreRj[10]!.id, portsOf('fw-01', 'rj45')[0]!.id, 'green');
  return working;
}

/** The organisation field the inventory drive starts with (the harness serves it from its mocked store). */
export const COST_CENTRE: FieldDefView = {
  id: '01ARZ3NDEKTSV4RRFFQ69G5FCC',
  appliesTo: 'device',
  name: 'Cost centre',
  type: 'text',
  choices: [],
  version: 1,
  createdBy: 'drive',
  archived: false,
};

/** ADR-0062's drive: the tags scene, a "Cost centre" field with a value on core-01, and `count`
 * unplaced sketch devices so the table has hundreds of rows to window. */
export function seedInventoryScene(catalogue: CatalogueModel[], me: string, count = 600): Document {
  let doc = seedTagsScene(catalogue, me);
  const core = firstRack(doc, catalogue).chassis.find((c) => c.hostname === 'core-01')!;
  doc = setFieldValue(doc, core.deviceId, COST_CENTRE.id, 'IT-204', [COST_CENTRE], { actor: me });
  for (let i = 0; i < count; i += 1) {
    doc = createSketchDevice(doc, { hostname: `bulk-${String(i + 1).padStart(4, '0')}`, actor: me });
  }
  return doc;
}

/**
 * The prefixes drive: four sketch devices on one floor of one premises. fw-01 gateways VLAN 20
 * (10.0.20.0/24) and has 10.0.10.1/24 and 172.16.9.9/16; two nas/cam boxes sit in 10.0.20.0/24,
 * and nas-02 and cam-07 carry the same 10.0.20.16 so the page shows a clash.
 */
export function seedIpamScene(catalogue: CatalogueModel[], me: string): Document {
  void catalogue; // sketch devices need no catalogue model
  const premises = createPremises(emptyDocument(), { actor: me });
  const floor = newSurface(premises.doc, premises.premisesId, { label: 'Floor 1', form: 'floor', actor: me });
  let doc = floor.doc;
  const box = (hostname: string, ports: string[], role?: string) => {
    const made = newSketchDevice(doc, hostname, me);
    doc = fixTo(made.doc, made.chassisId, floor.surfaceId, { xMm: 100 + doc.nodes.length, yMm: 100 }, { actor: me });
    if (role) {
      const deviceId = doc.nodes.filter((n) => parseNodeId(n.id).kind === 'Device').find((n) => n.fields['Device.hostname']?.value === hostname)!.id;
      doc = setDeviceField(doc, deviceId, 'role', role, { actor: me });
    }
    return ports.map((label) => {
      const before = doc;
      doc = addSketchPort(doc, made.chassisId, { label, connector: 'rj45', face: 'front' }, { actor: me });
      return newestNode(before, doc, 'PhysicalPort');
    });
  };
  const fw = box('fw-01', ['ge-0/0/1', 'ge-0/0/2', 'ge-0/0/3'], 'firewall');
  const nas1 = box('nas-01', ['eth0']);
  const nas2 = box('nas-02', ['eth0']);
  const cam = box('cam-07', ['eth0']);
  const label = ['ge-0/0/1', 'ge-0/0/2', 'ge-0/0/3'];
  doc = addVlan(
    doc,
    { vlanId: 20, name: 'Storage', attach: [{ target: { kind: 'port', portId: fw[0]!, interfaceName: label[0]! }, gateway: true }], subnet: '10.0.20.0/24', gatewayAddress: '10.0.20.1/24' },
    { actor: me },
  );
  const put = (prefix: string, address: string, portId: string, name: string) => {
    doc = addSubnet(doc, { prefix, attach: [{ target: { kind: 'port', portId, interfaceName: name }, address }] }, { actor: me });
  };
  put('10.0.20.0/24', '10.0.20.15/24', nas1[0]!, 'eth0');
  put('10.0.20.0/24', '10.0.20.16/24', nas2[0]!, 'eth0');
  put('10.0.20.0/24', '10.0.20.16/24', cam[0]!, 'eth0');
  put('10.0.10.0/24', '10.0.10.1/24', fw[1]!, label[1]!);
  put('172.16.0.0/16', '172.16.9.9/16', fw[2]!, label[2]!);
  return doc;
}

/** The canvas scene plus three more racks and a firewall cable to sw-09 in the
 * last (R7), far enough away to draw as stubs: the look-switch scene. */
export function seedLookScene(catalogue: CatalogueModel[], me: string): Document {
  let working = seedCanvasScene(catalogue, me);
  const premisesId = viewOf(working, catalogue).premisesId;
  for (const label of ['R2', 'R3', 'R7']) {
    working = createRack(working, premisesId, { label, heightU: 12, unitNumbering: 'ascending', actor: me });
  }
  const rack = (label: string) => viewOf(working, catalogue).racks.find((r) => r.label === label)!;
  const srx = catalogue.find((c) => c.model === 'SRX340')!;
  working = placeChassis(working, rack('R7').id, srx, 3, 'front', { actor: me });
  const far = rack('R7').chassis[0]!;
  working = setDeviceField(working, far.deviceId, 'hostname', 'sw-09', { actor: me });
  const rj = (host: string, rackLabel: string) =>
    rack(rackLabel)
      .chassis.find((c) => c.hostname === host)!
      .ports.filter((p) => p.face === 'front' && p.connector.toLowerCase() === 'rj45')
      .sort((x, y) => naturalLabelCompare(x.label, y.label));
  working = connectPorts(working, rj('fw-01', 'A-04')[1]!.id, rj('sw-09', 'R7')[0]!.id, { sheath: 'red' }, { actor: me });
  return working;
}

/** INV-2's drive (#375): the look scene (fw-01 in A-04, sw-09 in R7, a cable between them) with docs on a device,
 * a rack, the cable, a model and the design, and five plans: two still to run on fw-01 in the same night (so they
 * clash), one under way on sw-09, one recorded and one called off. `assignee` is assigned the fw-01 upgrade. */
export function seedWorkScene(catalogue: CatalogueModel[], me: string, assignee: string): Document {
  let doc = seedLookScene(catalogue, me);
  const view = viewOf(doc, catalogue);
  const rack = (label: string) => view.racks.find((r) => r.label === label)!;
  const host = (name: string) => view.racks.flatMap((r) => r.chassis).find((c) => c.hostname === name)!;
  const fw = host('fw-01');
  const sw9 = host('sw-09');
  const cable = view.cables.find((c) => c.ends.some((e) => 'portId' in e && sw9.ports.some((p) => p.id === e.portId)))!;
  let t = Date.UTC(2026, 10, 2, 9, 0);
  const at = () => ({ actor: me, now: (t += 3_600_000) });
  const gate = TYPED_AS_WRITTEN;
  const doc1 = (target: Parameters<typeof addDoc>[1], title: string, body: string) => {
    doc = addDoc(doc, target, { title, body, how: 'typed' }, at()).doc;
  };
  doc1({ kind: 'design' }, 'Why the closet is laid out this way', 'Firewall at the top, switches under it.');
  doc1({ kind: 'model', model: 'SRX340' }, 'SRX340: console and recovery', 'Console is RJ45 at 9600.');
  doc1({ kind: 'thing', id: fw.deviceId }, 'fw-01 uplinks and zones', 'ge-0/0/0 to core, ge-0/0/1 to R7.');
  doc1({ kind: 'thing', id: rack('R7').id }, 'R7 power feeds', 'Two feeds, A and B.');
  doc1({ kind: 'thing', id: cable.id }, 'The long run to R7', 'Runs under the floor.');
  const plan = (title: string, start: string, end: string, steps: Array<[string, string]>) => {
    const made = createPlan(doc, { title, windowStart: start, windowEnd: end, gate, ...at() });
    doc = made.doc;
    const ids = steps.map(([change, target]) => {
      const step = addStep(doc, made.id, { kind: 'other', change, targets: [target], gate, ...at() });
      doc = step.doc;
      return step.id;
    });
    return { id: made.id, steps: ids };
  };
  const upgrade = plan('Upgrade fw-01 to 22.4', '2026-12-05T22:00', '2026-12-06T01:00', [
    ['Save the running config', fw.deviceId],
    ['Load 22.4R3 and reboot', fw.deviceId],
    ['Check both uplinks', fw.deviceId],
  ]);
  doc = setWorkField(doc, upgrade.id, 'assigned_to', assignee, { gate, ...at() });
  plan('Re-patch the fw-01 uplink', '2026-12-05T23:00', '2026-12-06T00:00', [['Move the uplink to ge-0/0/2', fw.deviceId]]);
  const move = plan('Move sw-09 into R3', '2026-12-03T20:00', '2026-12-03T23:00', [
    ['Label both ends', cable.id],
    ['Move sw-09 to R3', sw9.deviceId],
  ]);
  doc = startPlan(doc, move.id, at());
  doc = markDone(doc, move.steps[0]!, { check: () => null, ...at() });
  const label = plan('Label rack A-04', '2026-11-12T10:00', '2026-11-12T11:00', [['Print the labels', rack('A-04').id]]);
  doc = startPlan(doc, label.id, at());
  doc = markDone(doc, label.steps[0]!, { check: () => null, ...at() });
  doc = recordPlan(doc, label.id, { outcome: 'succeeded', text: 'Done.', gate, ...at() });
  const idea = plan('Add a second firewall', '2026-12-10T21:00', '2026-12-10T23:00', []);
  doc = callOff(doc, idea.id, { reason: 'not_needed', gate, ...at() });
  return doc;
}

/** INV-3's drive (ADR-0096): the look scene with a store, two optics on order (one shipped by DHL with a tracking
 * number), a switch on order to arrive as a device to place, one spare optic, and a level of four LR optics. */
export function seedShipmentsScene(catalogue: CatalogueModel[], me: string): Document {
  let doc = seedLookScene(catalogue, me);
  const store = addStore(doc, { name: 'Comms cupboard', place: '2nd floor' }, { actor: me });
  doc = store.doc;
  const add = addStock(
    doc,
    [
      { part: 'optic', model: 'SFP-10G-LR', name: 'LR optic, 10 km', serial: 'FNS2231A0LR', state: 'on_order', due: '2026-12-16' },
      { part: 'optic', model: 'SFP-10G-LR', name: 'LR optic, 10 km', serial: 'FNS2231A0LS', state: 'on_order', due: '2026-12-16' },
      { part: 'device', model: 'EX4300-48P', name: 'Access switch for R3', serial: 'NX0123456789', state: 'on_order', due: '2026-12-19' },
      { part: 'optic', model: 'SFP-10G-LR', name: 'LR optic, 10 km', serial: 'FNS2231A0LA', storeId: store.id, bin: 'bin 2' },
    ],
    { actor: me },
  );
  doc = add.doc;
  doc = shipStock(doc, add.ids[0]!, { carrier: 'DHL', tracking: 'JD014600006281234567', due: '2026-12-15' }, { actor: me });
  doc = setStockLevel(doc, 'SFP-10G-LR', 4, { actor: me });
  return doc;
}

/** Inventory v5's drives: a made-up estate (components/inventory/bulkEstate.ts). `scale` 1 is about
 * 1,900 devices, 13,000 ports and 5,000 cables. */
export function seedBulkEstate(me: string, scale: number, sites?: readonly string[]): Document {
  return bulkEstate({ scale, actor: me, sites }).doc;
}

/** The lowest-numbered UNCABLED front RJ45 port — `frontRj45`'s own doc,
 * plus "free": a device with several cables (`seedCableGroupsScene`'s own
 * `sw-core`) needs a fresh port picked each time, never the same one an
 * earlier call already terminated. */
function freeFrontRj45(doc: Document, catalogue: CatalogueModel[], hostname: string): { deviceId: string; portId: string; label: string } {
  const view = viewOf(doc, catalogue);
  for (const rack of view.racks) {
    const chassis = rack.chassis.find((c) => c.hostname === hostname);
    if (!chassis) continue;
    const ports = chassis.ports
      .filter((p) => p.face === 'front' && p.connector === 'rj45' && p.cable == null)
      .sort((x, y) => x.label.localeCompare(y.label, undefined, { numeric: true }));
    if (ports.length === 0) continue;
    return { deviceId: chassis.deviceId, portId: ports[0].id, label: ports[0].label };
  }
  throw new Error(`${hostname} has no free front rj45 port`);
}

/** The Cables list's own drive: one rack, `sw-core` and `sw-edge` (a trunk
 * uplink between them carrying VLAN 30 tagged), `cam-01` (VLAN 30, access),
 * `srv-01` (VLAN 10, access), a fibre pair (`nas-01` / `patch-01`, LC-LC,
 * media smf), a power lead (`ups-01` / `pdu-01`, C13-C14) and `wifi-ap`, sat
 * on its own shelf rather than mounted directly, tagged `shelfgear` — a
 * Device-kind tag proving it catches a shelf occupant's cable the same way
 * it catches a rack-mounted one's. Six cables: the trunk, the two access
 * leads, the fibre pair, the power lead and the shelf device's own uplink.
 *
 * The trunk cannot be built through `document/networks.ts`'s own
 * `attachToVlan` — "tagged... is refused unless the resolved unit already
 * carries a live trunk membership... a trunk is never made here" (its own
 * doc): a real trunk enters a document only through config the Rust engine
 * parses, which this seed script does not run. `LogicalUnit.vlan_id` alone
 * marks a unit a trunk carrier (`document/networks-derive.ts`'s own
 * `unitCarries`) — the same raw node/edge shape
 * `client/src/document/networks-derive.test.ts`'s own "pasted interface"
 * fixture and `client/src/components/drawing/cableGroups.test.ts`'s own
 * `trunkVlanScene` both build, reused here rather than invented twice. */
export function seedCableGroupsScene(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me);
  const coreModel = catalogue.find((m) => m.model === 'EX4300-48P');
  const edgeModel = catalogue.find((m) => m.model === 'EX2300-48P');
  if (!coreModel || !edgeModel) throw new Error('the drive catalogue fixture has no juniper/EX4300-48P or EX2300-48P');
  let working = place(doc, catalogue, rackId, coreModel, 40, 'sw-core', me);
  working = place(working, catalogue, rackId, edgeModel, 38, 'sw-edge', me);

  function sketch(hostname: string, positionU: number, portLabel: string, connector: string, service: string) {
    const beforeDevice = working;
    working = createSketchDevice(working, { hostname, actor: me });
    const chassisId = newestNode(beforeDevice, working, 'Chassis');
    const deviceId = newestNode(beforeDevice, working, 'Device');
    working = movePlacement(working, chassisId, { kind: 'rack', rackId, positionU, face: 'front' }, { actor: me });
    const beforePort = working;
    working = addSketchPort(working, chassisId, { label: portLabel, connector, service, face: 'front' }, { actor: me });
    const portId = newestNode(beforePort, working, 'PhysicalPort');
    return { chassisId, deviceId, portId };
  }

  const cam = sketch('cam-01', 10, 'Et0', 'rj45', 'ethernet');
  const srv = sketch('srv-01', 9, 'Et0', 'rj45', 'ethernet');
  const nas = sketch('nas-01', 8, 'p1', 'lc', 'ethernet');
  const patch = sketch('patch-01', 7, 'p1', 'lc', 'ethernet');
  const ups = sketch('ups-01', 6, 'out1', 'c13', 'power');
  const pdu = sketch('pdu-01', 5, 'in', 'c14', 'power');

  const trunkFar = freeFrontRj45(working, catalogue, 'sw-edge');
  const trunkNear = freeFrontRj45(working, catalogue, 'sw-core');
  working = connectPorts(working, trunkNear.portId, trunkFar.portId, { sheath: 'grey' as Sheath }, { actor: me });

  const camNear = freeFrontRj45(working, catalogue, 'sw-core');
  working = connectPorts(working, camNear.portId, cam.portId, { sheath: 'yellow' as Sheath }, { actor: me });

  // `srv-01` hangs off `sw-edge`, not `sw-core` — VLAN 10 needs no bridging
  // at all (one cable, its own domain already); VLAN 30's own bridging,
  // below, is `sw-core`'s alone, between exactly the two ports (`cam-01`'s
  // downlink and the trunk uplink) that VLAN 30 itself touches. Sharing a
  // bridged device with a THIRD, unrelated VLAN would merge that VLAN's own
  // domain into 30's too (`document/networks-derive.ts`'s "blank bridge"
  // unions every one of a device's own ports, not only the ones a VLAN
  // names) — true of a real dumb switch, wrong for this scene's own count.
  const srvNear = freeFrontRj45(working, catalogue, 'sw-edge');
  working = connectPorts(working, srvNear.portId, srv.portId, { sheath: 'blue' as Sheath }, { actor: me });

  working = connectPorts(working, nas.portId, patch.portId, { media: 'smf' }, { actor: me });
  working = connectPorts(working, ups.portId, pdu.portId, {}, { actor: me });

  // `wifi-ap`, sat on its own shelf rather than mounted directly — a
  // Device-kind tag placed on it (below) must catch its cable the same way
  // it catches a rack-mounted device's, `document/view.ts`'s own
  // `ShelfView.occupants` reached through `SitsOn`, never `MountedIn`.
  const beforeShelf = working;
  working = createShelf(working, rackId, { positionU: 4, label: 'AP shelf', actor: me });
  const shelfId = newestNode(beforeShelf, working, 'PassiveNode');
  const beforeShelfDevice = working;
  working = createSketchDevice(working, { hostname: 'wifi-ap', actor: me });
  const shelfChassisId = newestNode(beforeShelfDevice, working, 'Chassis');
  const shelfDeviceId = newestNode(beforeShelfDevice, working, 'Device');
  working = placeOnShelf(working, shelfChassisId, shelfId, 0, { actor: me });
  const beforeShelfPort = working;
  working = addSketchPort(working, shelfChassisId, { label: 'Et0', connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
  const shelfPortId = newestNode(beforeShelfPort, working, 'PhysicalPort');
  const shelfFar = freeFrontRj45(working, catalogue, 'sw-edge');
  working = connectPorts(working, shelfPortId, shelfFar.portId, { sheath: 'grey' as Sheath }, { actor: me });
  working = tagObject(working, shelfDeviceId, 'shelfgear', { actor: me });

  // `sw-core` bridges its own downlink (to `cam-01`) and its uplink (to
  // `sw-edge`) onto the SAME VLAN 30 domain — the "blank bridge" rule above,
  // now safe: `sw-core` carries exactly these two cabled ports.
  working = setDeviceField(working, camNear.deviceId, 'role', 'switch', { actor: me });

  working = addVlan(
    working,
    { vlanId: 10, name: 'servers', attach: [{ target: { kind: 'port', portId: srv.portId, interfaceName: 'Et0' } }] },
    { actor: me },
  );
  working = addVlan(
    working,
    { vlanId: 30, name: 'cameras', attach: [{ target: { kind: 'port', portId: cam.portId, interfaceName: 'Et0' } }] },
    { actor: me },
  );

  const now = Date.now();
  const trunkIfaceId = formatNodeId('Interface', newUlid(now));
  const trunkUnitId = formatNodeId('LogicalUnit', newUlid(now));
  working = {
    ...working,
    nodes: [
      ...working.nodes,
      { id: trunkIfaceId, existence: newUlid(now), fields: { 'Interface.name': { presence: 'set', prov: newUlid(now), value: trunkFar.label } } },
      {
        id: trunkUnitId,
        existence: newUlid(now),
        fields: {
          'LogicalUnit.index': { presence: 'set', prov: newUlid(now), value: 30 },
          'LogicalUnit.vlan_id': { presence: 'set', prov: newUlid(now), value: '30' },
        },
      },
    ],
    edges: [
      ...working.edges,
      { id: formatEdgeId('HasInterface', newUlid(now)), from: trunkFar.deviceId, to: trunkIfaceId, prov: newUlid(now), fields: {} },
      { id: formatEdgeId('Occupies', newUlid(now)), from: trunkIfaceId, to: trunkFar.portId, prov: newUlid(now), fields: {} },
      { id: formatEdgeId('HasUnit', newUlid(now)), from: trunkIfaceId, to: trunkUnitId, prov: newUlid(now), fields: {} },
    ],
  };

  // A tag on the trunk cable — `design/proposals/cables/cable-filter.dc.html`
  // panel 1's own "Uplinks" tag row.
  const trunkCableId = viewOf(working, catalogue)
    .cables.find((c) => c.ends.some((e) => 'portId' in e && e.portId === trunkNear.portId))!.id;
  working = tagObject(working, trunkCableId, 'uplinks', { actor: me });

  return working;
}

/** The Cables list's own speed measurement, at `count` devices —
 * `seedManyDevicesScene`'s own scene (racks packed to capacity, dev-01
 * cabled to dev-02) plus one VLAN on that same cable, so "tick a VLAN
 * group" has a real one to tick rather than only a type group, which
 * `cableGroups.ts`'s own membership resolution never has to touch
 * `deriveNetworks` for. */
export function seedCableGroupsSpeedScene(catalogue: CatalogueModel[], me: string, count: number): Document {
  const doc = seedManyDevicesScene(catalogue, me, count);
  const a = frontRj45(doc, catalogue, 'dev-01');
  return addVlan(doc, { vlanId: 50, name: 'load', attach: [{ target: { kind: 'port', portId: a.portId, interfaceName: 'up' } }] }, { actor: me });
}

/** The canvas scene with VLAN 20 and an address on the firewall cable, and a tag: the Show-menu scene. */
export function seedShowScene(catalogue: CatalogueModel[], me: string): Document {
  let working = seedCanvasScene(catalogue, me);
  const chassis = (host: string) => viewOf(working, catalogue).racks[0]!.chassis.find((c) => c.hostname === host)!;
  const rj = (host: string, i: number) =>
    chassis(host).ports.filter((p) => p.face === 'front' && p.connector.toLowerCase() === 'rj45').sort((x, y) => naturalLabelCompare(x.label, y.label))[i]!;
  const fwPort = rj('fw-01', 0);
  const corePort = rj('core-sw-01', 10);
  working = addVlan(
    working,
    {
      vlanId: 20,
      name: 'Clients',
      subnet: '10.0.20.0/24',
      gatewayAddress: '10.0.20.1/24',
      attach: [
        { target: { kind: 'port', portId: fwPort.id, interfaceName: fwPort.label }, gateway: true },
        { target: { kind: 'port', portId: corePort.id, interfaceName: corePort.label } },
      ],
    },
    { actor: me },
  );
  return tagObject(working, chassis('fw-01').deviceId, 'edge', { actor: me });
}

/** The Routing lens's scene (sign-off r101), shaped like its mockup: edge-fw routes to the internet and
 * to core-sw over a /30; core-sw is the gateway of VLAN 11 for acc-sw1, which switches it to srv-01
 * (gateway set) and nas-01 (none). */
export function seedRoutingScene(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me, 20);
  const find = (model: string) => catalogue.find((c) => c.model === model)!;
  let working = place(doc, catalogue, rackId, find('SRX300'), 1, 'edge-fw', me);
  working = place(working, catalogue, rackId, find('EX4300-48P'), 3, 'core-sw', me);
  working = place(working, catalogue, rackId, find('USW-24-PoE'), 5, 'acc-sw1', me);
  working = place(working, catalogue, rackId, find('R740xd'), 8, 'srv-01', me);
  working = place(working, catalogue, rackId, find('RS822+'), 11, 'nas-01', me);
  const ch = (host: string) => firstRack(working, catalogue).chassis.find((c) => c.hostname === host)!;
  const rj = (host: string) =>
    ch(host).ports.filter((p) => p.connector.toLowerCase() === 'rj45').sort((x, y) => naturalLabelCompare(x.label, y.label));
  const fw = rj('edge-fw');
  const core = rj('core-sw');
  const acc = rj('acc-sw1');
  const srv = rj('srv-01');
  const nas = rj('nas-01');
  const link = (a: string, b: string, sheath: Sheath) => {
    working = connectPorts(working, a, b, { sheath }, { actor: me });
  };
  link(fw[1]!.id, core[0]!.id, 'green');
  link(core[1]!.id, acc[0]!.id, 'blue');
  link(acc[1]!.id, srv[0]!.id, 'blue');
  link(acc[2]!.id, nas[0]!.id, 'blue');
  const put = (prefix: string, address: string, port: { id: string; label: string }) => {
    working = addSubnet(working, { prefix, attach: [{ target: { kind: 'port', portId: port.id, interfaceName: port.label }, address }] }, { actor: me });
  };
  put('203.0.113.0/30', '203.0.113.2/30', fw[0]!);
  put('10.255.255.0/31', '10.255.255.0/31', fw[1]!);
  put('10.255.255.0/31', '10.255.255.1/31', core[0]!);
  put('10.10.11.0/24', '10.10.11.20/24', srv[0]!);
  put('10.10.11.0/24', '10.10.11.30/24', nas[0]!);
  working = addVlan(
    working,
    {
      vlanId: 11,
      name: 'Servers',
      subnet: '10.10.11.0/24',
      gatewayAddress: '10.10.11.1/24',
      attach: [
        { target: { kind: 'port', portId: core[1]!.id, interfaceName: core[1]!.label }, gateway: true },
        { target: { kind: 'port', portId: acc[0]!.id, interfaceName: acc[0]!.label } },
        { target: { kind: 'port', portId: acc[1]!.id, interfaceName: acc[1]!.label } },
        { target: { kind: 'port', portId: acc[2]!.id, interfaceName: acc[2]!.label } },
      ],
    },
    { actor: me },
  );
  working = addRoute(working, { deviceId: ch('edge-fw').deviceId, destination: 'default', via: '203.0.113.1' }, { actor: me }).doc;
  working = addRoute(working, { deviceId: ch('edge-fw').deviceId, destination: '10.10.0.0/16', via: '10.255.255.1' }, { actor: me }).doc;
  working = addRoute(working, { deviceId: ch('core-sw').deviceId, destination: 'default', via: '10.255.255.0' }, { actor: me }).doc;
  working = addRoute(working, { deviceId: ch('srv-01').deviceId, destination: 'default', via: '10.10.11.1' }, { actor: me }).doc;
  return working;
}

/** The Links lens drive (sign-off r109): the core-sw to acc-sw1 uplink carries VLANs 10 and 20 at 10G, so it
 * draws as a trunk; srv-01 and nas-01 are in VLAN 20 (Servers) at 10G and 1G; edge-fw's uplink is in VLAN 10
 * (Users) at 1G; VLAN 30 (Wi-Fi) is on an uncabled port, so it shows only in the key. Speeds are set on the
 * interfaces, as a paste or an engineer would. A tagged trunk can't be made through document/networks.ts. */
export function seedLinksScene(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me, 20);
  const find = (model: string) => catalogue.find((c) => c.model === model)!;
  let working = place(doc, catalogue, rackId, find('SRX300'), 1, 'edge-fw', me);
  working = place(working, catalogue, rackId, find('EX4300-48P'), 3, 'core-sw', me);
  working = place(working, catalogue, rackId, find('USW-24-PoE'), 5, 'acc-sw1', me);
  working = place(working, catalogue, rackId, find('R740xd'), 8, 'srv-01', me);
  working = place(working, catalogue, rackId, find('RS822+'), 11, 'nas-01', me);
  const ch = (host: string) => firstRack(working, catalogue).chassis.find((c) => c.hostname === host)!;
  const rj = (host: string) =>
    ch(host).ports.filter((p) => p.connector.toLowerCase() === 'rj45').sort((x, y) => naturalLabelCompare(x.label, y.label));
  const fw = rj('edge-fw');
  const core = rj('core-sw');
  const acc = rj('acc-sw1');
  const srv = rj('srv-01');
  const nas = rj('nas-01');
  const link = (a: string, b: string, sheath: Sheath) => {
    working = connectPorts(working, a, b, { sheath }, { actor: me });
  };
  link(fw[1]!.id, core[0]!.id, 'green');
  link(core[1]!.id, acc[0]!.id, 'blue');
  link(acc[1]!.id, srv[0]!.id, 'blue');
  link(acc[2]!.id, nas[0]!.id, 'blue');
  const at = (port: { id: string; label: string }) => ({ target: { kind: 'port' as const, portId: port.id, interfaceName: port.label } });
  working = addVlan(working, { vlanId: 10, name: 'Users', attach: [at(fw[1]!), at(core[0]!), at(core[1]!)] }, { actor: me });
  working = addVlan(working, { vlanId: 20, name: 'Servers', attach: [at(acc[0]!), at(acc[1]!), at(acc[2]!)] }, { actor: me });
  working = addVlan(working, { vlanId: 30, name: 'Wi-Fi', attach: [at(acc[3]!)] }, { actor: me });
  const speeds: [{ id: string }, string][] = [
    [fw[1]!, '1G'],
    [core[0]!, '1G'],
    [core[1]!, '10G'],
    [acc[0]!, '10G'],
    [acc[1]!, '10G'],
    [srv[0]!, '10G'],
    [acc[2]!, '1G'],
    [nas[0]!, '1G'],
  ];
  for (const [port, speed] of speeds) working = setPortSpeed(working, port.id, speed, { actor: me });
  return working;
}

/** The Diagram's By network arrangement (ADR-0095, card d42): the Links scene, plus a router on a stick (edge-fw's
 * third port a gateway on VLANs 20 and 30 at once, so one line through two bands), a management subnet with no
 * VLAN, a Docker host (srv-01) with one network and two containers, and a WireGuard mesh on edge-fw and nas-01. */
export function seedByNetworkScene(catalogue: CatalogueModel[], me: string): Document {
  let working = seedLinksScene(catalogue, me);
  const ch = (host: string) => firstRack(working, catalogue).chassis.find((c) => c.hostname === host)!;
  const rj = (host: string) =>
    ch(host).ports.filter((p) => p.connector.toLowerCase() === 'rj45').sort((x, y) => naturalLabelCompare(x.label, y.label));
  const fw = rj('edge-fw');
  const srv = rj('srv-01');
  const at = (port: { id: string; label: string }) => ({ target: { kind: 'port' as const, portId: port.id, interfaceName: port.label } });
  working = addVlan(working, { vlanId: 40, name: 'Guests', attach: [{ ...at(fw[2]!), gateway: true }], subnet: '10.0.40.0/24', gatewayAddress: '10.0.40.1/24' }, { actor: me });
  working = addVlan(working, { vlanId: 50, name: 'Cameras', attach: [{ target: attachTargetForPort(working, fw[2]!.id, fw[2]!.label), gateway: true }], subnet: '10.0.50.0/24', gatewayAddress: '10.0.50.1/24' }, { actor: me });
  working = addSubnet(working, { prefix: '10.99.0.0/24', attach: [{ ...at(fw[3]!), address: '10.99.0.1/24' }, { ...at(srv[1]!), address: '10.99.0.20/24' }] }, { actor: me });
  const srvDevice = ch('srv-01').deviceId;
  working = addContainerNetwork(working, { hostDeviceId: srvDevice, name: 'app_net', driver: 'bridge', subnets: ['172.18.0.0/16'] }, { actor: me });
  const net = working.nodes.find((n) => parseNodeId(n.id).kind === 'ContainerNetwork')!.id;
  for (const [name, address] of [['gitea', '172.18.0.3/16'], ['postgres', '172.18.0.4/16']] as const) {
    const had = new Set(working.nodes.map((n) => n.id));
    working = addContainer(working, { hostDeviceId: srvDevice, name }, { actor: me });
    const id = working.nodes.find((n) => !had.has(n.id) && parseNodeId(n.id).kind === 'Container')!.id;
    working = attachContainerToNetwork(working, { networkId: net, container: { kind: 'existing', containerId: id }, address }, { actor: me });
  }
  working = addOverlay(working, { name: 'wg-sites', provider: 'wireguard', range: '10.200.0.0/24', members: [{ deviceId: ch('edge-fw').deviceId, address: '10.200.0.1' }, { deviceId: ch('nas-01').deviceId, address: '10.200.0.2' }] }, { actor: me }).doc;
  return working;
}

/** The port strip (sign-off r109, item 4): two racks. A-04 holds edge-fw and two switches, core-sw (48 ports)
 * and acc-sw1 (24); B-01 holds two servers and a NAS. The switches carry role switch, so the Diagram draws
 * their strips; six cables leave them from scattered ports, to the box beside, below and across. */
export function seedStripScene(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId, premisesId } = oneRack(catalogue, me, 20);
  const find = (model: string) => catalogue.find((c) => c.model === model)!;
  let working = createRack(doc, premisesId, { label: 'B-01', heightU: 20, unitNumbering: 'ascending', actor: me });
  const rackB = viewOf(working, catalogue).racks.find((r) => r.id !== rackId)!.id;
  working = place(working, catalogue, rackId, find('SRX300'), 1, 'edge-fw', me);
  working = place(working, catalogue, rackId, find('EX4300-48P'), 3, 'core-sw', me);
  working = place(working, catalogue, rackId, find('USW-24-PoE'), 5, 'acc-sw1', me);
  working = place(working, catalogue, rackB, find('R740xd'), 8, 'srv-01', me);
  working = place(working, catalogue, rackB, find('R740xd'), 5, 'srv-02', me);
  working = place(working, catalogue, rackB, find('RS822+'), 2, 'nas-01', me);
  const all = () => viewOf(working, catalogue).racks.flatMap((r) => r.chassis);
  const ch = (host: string) => all().find((c) => c.hostname === host)!;
  for (const host of ['core-sw', 'acc-sw1']) working = setDeviceField(working, ch(host).deviceId, 'role', 'switch', { actor: me });
  const rj = (host: string) =>
    ch(host).ports.filter((p) => p.connector.toLowerCase() === 'rj45').sort((x, y) => naturalLabelCompare(x.label, y.label));
  const [fw, core, acc, s1, s2, nas] = ['edge-fw', 'core-sw', 'acc-sw1', 'srv-01', 'srv-02', 'nas-01'].map(rj) as PortView[][];
  const link = (a: string, b: string) => {
    working = connectPorts(working, a, b, { sheath: 'blue' }, { actor: me });
  };
  link(fw![1]!.id, core![0]!.id);
  link(core![5]!.id, acc![0]!.id);
  link(core![12]!.id, s1![0]!.id);
  link(core![30]!.id, s2![0]!.id);
  link(acc![7]!.id, nas![0]!.id);
  link(acc![15]!.id, s1![1]!.id);
  return working;
}

/** Successive versions of one design, for the History drive: two devices, a colleague's second device,
 * a cable, then a rename. Each document extends the one before it. */
export function seedHistoryVersions(catalogue: CatalogueModel[], me: string, colleague: string): Document[] {
  const { doc, rackId } = oneRack(catalogue, me);
  const core = catalogue.find((m) => m.model === 'EX4300-48P');
  const acc = catalogue.find((m) => m.model === 'EX2300-48P');
  if (!core || !acc) throw new Error('the drive catalogue fixture has no EX4300-48P or EX2300-48P');
  const v1 = place(doc, catalogue, rackId, core, 40, 'core-01', me);
  const v2 = place(v1, catalogue, rackId, acc, 38, 'acc-01', colleague);
  const a = frontRj45(v2, catalogue, 'core-01');
  const b = frontRj45(v2, catalogue, 'acc-01');
  const v3 = connectPorts(v2, a.portId, b.portId, { sheath: 'blue' as Sheath }, { actor: me });
  const v4 = setDeviceField(v3, a.deviceId, 'hostname', 'core-02', { actor: me });
  return [v1, v2, v3, v4];
}

/** The firmware drive's image ids: real-looking ulids the stubbed server and the chosen versions agree on. */
export const fwImageId = (n: number): string => `01K8FW${String(n).padStart(20, '0')}`;

/** The hashes the stubbed server reports (64 lowercase hex), by image number. */
export const FW_SHA: Record<number, string> = {
  1: '9f2c4b7d1e8a3055c6d9e0f1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3a41e',
  2: '17be6a02c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c03d9',
  3: '44d1a0b9c8d7e6f5a4b3c2d1e0f9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3b2f0',
  4: 'e83a5f4e3d2c1b0a99887766554433221100ffeeddccbbaa99887766554f5c6b',
  5: '2b70c9d8e7f6a5b4c3d2e1f0091827364554637281900a1b2c3d4e5f6a7b91aa',
};

/**
 * ADR-0064's drive: one rack of captured switches. EX2300-24P: switch-2 on the chosen 23.4R2, switch-1/3/4 behind on
 * 21.4R3-S5, switch-5 held (also 21.4R3-S5), switch-6 never read. An EX2300-48P on the chosen version, two C9300-48P
 * (IOS XE 17.9.4 chosen, one still on 17.9.3) and a DCS-7050SX3-48YC8 (EOS 4.30.2F, chosen). NX-OS has an image and no device.
 */
export function seedFirmwareScene(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me, 24);
  const find = (model: string) => {
    const m = catalogue.find((c) => c.model === model);
    if (!m) throw new Error(`the drive catalogue fixture has no ${model}`);
    return m;
  };
  let working = doc;
  let u = 2;
  const add = (model: string, hostname: string, platform: string, osVersion: string) => {
    working = place(working, catalogue, rackId, find(model), u, hostname, me);
    u += 1;
    const dev = firstRack(working, catalogue).chassis.find((c) => c.hostname === hostname)!.deviceId;
    const b = begin(working, { actor: me });
    if (platform) setNodeField(b, dev, 'Device.platform', platform);
    if (osVersion) setNodeField(b, dev, 'Device.os_version', osVersion);
    working = finish(b, 'drive: captured');
    return dev;
  };
  add('EX2300-24P', 'switch-1', 'junos-ex', '21.4R3-S5');
  add('EX2300-24P', 'switch-2', 'junos-ex', '23.4R2');
  add('EX2300-24P', 'switch-3', 'junos-ex', '21.4R3-S5');
  add('EX2300-24P', 'switch-4', 'junos-ex', '21.4R3-S5');
  const held = add('EX2300-24P', 'switch-5', 'junos-ex', '21.4R3-S5');
  add('EX2300-24P', 'switch-6', 'junos-ex', '');
  add('EX2300-48P', 'switch-7', 'junos-ex', '23.4R2');
  add('C9300-48P', 'dist-1', 'ios-xe', '17.9.3');
  add('C9300-48P', 'dist-2', 'ios-xe', '17.9.4');
  add('DCS-7050SX3-48YC8', 'leaf-1', 'eos', '4.30.2F');
  const choose = (model: string, version: string, platform: string, n: number) => {
    working = setTarget(working, model, { version, platform, image: fwImageId(n), imageSha256: FW_SHA[n]! }, { actor: me });
  };
  choose('EX2300-24P', '23.4R2', 'junos-ex', 1);
  choose('EX2300-48P', '23.4R2', 'junos-ex', 1);
  choose('C9300-48P', '17.9.4', 'ios-xe', 3);
  choose('DCS-7050SX3-48YC8', '4.30.2F', 'eos', 5);
  working = setFirmwareHold(working, held, 'Lab rig, kept on old version for a class', { actor: me });
  return working;
}

/** INV-4 (#377): the firmware scene with spares on the shelf. EX2300-24P's chosen version is 23.4R2: one spare is
 * behind it, one is on it, one has no version recorded; a C9300-48P spare is behind 17.9.4. */
export function seedSpareFirmwareScene(catalogue: CatalogueModel[], me: string): Document {
  let doc = seedFirmwareScene(catalogue, me);
  const store = addStore(doc, { name: 'Comms cupboard', place: '2nd floor' }, { actor: me });
  doc = addStock(
    store.doc,
    [
      { part: 'device', model: 'EX2300-24P', name: 'Spare access switch', serial: 'HW0218AF0101', storeId: store.id, bin: 'bin 1', version: '21.4R3-S5' },
      { part: 'device', model: 'EX2300-24P', name: 'Spare access switch', serial: 'HW0218AF0102', storeId: store.id, bin: 'bin 1', version: '23.4R2' },
      { part: 'device', model: 'EX2300-24P', name: 'Spare access switch', serial: 'HW0218AF0103', storeId: store.id, bin: 'bin 2' },
      { part: 'device', model: 'C9300-48P', name: 'Spare distribution switch', serial: 'FOC2231X0AB', storeId: store.id, bin: 'bin 4', version: '17.9.3' },
    ],
    { actor: me },
  ).doc;
  return doc;
}

/** Who is plugged in where (r29-autofill-a): switch-1 with four ports and nas-1, whose eth0 already carries its
 * MAC, as boxes on the canvas with no cables. */
export function seedHostsScene(me: string): Document {
  let doc = createPremises(emptyDocument(), { actor: me }).doc;
  const sw = createFreeBox(doc, { hostname: 'switch-1', x: 80, y: 80, actor: me });
  doc = sw.doc;
  for (const label of ['Gi1/0/1', 'Gi1/0/5', 'Gi1/0/7', 'Gi1/0/24']) doc = addSketchPort(doc, sw.chassisId, { label, connector: 'rj45', face: 'front' }, { actor: me });
  const nas = createFreeBox(doc, { hostname: 'nas-1', x: 520, y: 80, actor: me });
  doc = addSketchPort(nas.doc, nas.chassisId, { label: 'eth0', connector: 'rj45', face: 'front' }, { actor: me });
  const port = doc.nodes.find((n) => parseNodeId(n.id).kind === 'PhysicalPort' && !nas.doc.nodes.some((m) => m.id === n.id))!;
  return setPortMac(doc, port.id, '000f.fe84.bb73', { actor: me });
}

/** MOD-8: two boxes on the canvas, blackopal (a server, the host a Docker paste goes to) and switch-1 (not one). */
export function seedDockerPasteScene(me: string): Document {
  let doc = createPremises(emptyDocument(), { actor: me }).doc;
  doc = createFreeBox(doc, { hostname: 'blackopal', role: 'server', x: 120, y: 120, actor: me }).doc;
  return createFreeBox(doc, { hostname: 'switch-1', role: 'switch', x: 560, y: 120, actor: me }).doc;
}

/** A dropped folder of configs (r29-pull A): srx-edge is drawn with no config yet, nas-1 beside it. */
export function seedFolderScene(me: string): Document {
  let doc = createPremises(emptyDocument(), { actor: me }).doc;
  doc = createFreeBox(doc, { hostname: 'srx-edge', x: 80, y: 80, actor: me }).doc;
  return createFreeBox(doc, { hostname: 'nas-1', x: 520, y: 80, actor: me }).doc;
}

/** The cable-suggestions mockup (r15-f3): switch-1 and four neighbours as boxes on the canvas, no cables yet.
 * ap-office has a numbered port, so its line from an LLDP list is left for the person. */
export function seedSuggestScene(me: string): Document {
  let doc = createPremises(emptyDocument(), { actor: me }).doc;
  const boxes: [string, number, number, string[]][] = [
    ['switch-1', 80, 80, ['ge-0/0/1', 'ge-0/0/4', 'ge-0/0/7', 'ge-0/0/9']],
    ['router-1', 520, 40, ['ether2']],
    ['ap-lobby', 500, 280, ['eth0']],
    ['nas-1', 120, 420, ['eth0']],
    ['ap-office', 600, 480, ['1']],
  ];
  for (const [hostname, x, y, ports] of boxes) {
    const made = createFreeBox(doc, { hostname, x, y, actor: me });
    doc = made.doc;
    for (const label of ports) doc = addSketchPort(doc, made.chassisId, { label, connector: 'rj45', face: 'front' }, { actor: me });
  }
  return doc;
}

/** The owner's "sweetch" (2026-10-31): a switch typed by hand in a 12U rack at U10, thirteen `Et` ports, its note
 * naming the model, two cables out. The "sweetch" scene, for `drive-model-guess.mjs`. */
/** Sweetch with one more cable, from its first port down to a second port on painite, so the lead
 * crosses sweetch's own plate: the quick card's drive checks it draws over the plate, not under. */
export function seedSweetchCrossScene(catalogue: CatalogueModel[], me: string): Document {
  let doc = seedSweetchScene(catalogue, me);
  const chassis = () => viewOf(doc, catalogue).racks[0]!.chassis;
  const fw = chassis().find((c) => c.hostname === 'painite')!;
  doc = addSketchPort(doc, fw.id, { label: 'LAN', connector: 'sfp_plus', face: 'front' }, { actor: me });
  const sw = chassis().find((c) => c.hostname === 'sweetch')!;
  const lan = chassis().find((c) => c.id === fw.id)!.ports.find((p) => p.label === 'LAN')!.id;
  return connectPorts(doc, sw.ports.find((p) => p.label === 'Et3')!.id, lan, { label: 'Et3 to painite LAN' }, { actor: me });
}

export function seedSweetchScene(catalogue: CatalogueModel[], me: string): Document {
  const { doc: base, rackId } = oneRack(catalogue, me, 12);
  const sw = newSketchDevice(base, 'sweetch', me);
  let doc = movePlacement(sw.doc, sw.chassisId, { kind: 'rack', rackId, positionU: 10, face: 'front' }, { actor: me });
  const labels = ['Et3', 'Et4', 'Et6', 'Et7', 'Et8', 'Et11', 'Et12', 'Et13', 'Et15', 'Et34', 'Et39', 'Et49', 'Et51'];
  for (const label of labels) doc = addSketchPort(doc, sw.chassisId, { label, connector: 'sfp_plus', face: 'front' }, { actor: me });
  const deviceId = viewOf(doc, catalogue).racks[0]!.chassis.find((c) => c.id === sw.chassisId)!.deviceId;
  doc = addNote(doc, deviceId, { text: 'Arista DCS-7050S-52 (48x SFP+ and 4x SFP+, 1U), EOS 4.18.11M. Managed at 10.10.255.100/16.', how: 'typed', actor: me });
  const fw = newSketchDevice(doc, 'painite', me);
  doc = movePlacement(fw.doc, fw.chassisId, { kind: 'rack', rackId, positionU: 8, face: 'front' }, { actor: me });
  doc = addSketchPort(doc, fw.chassisId, { label: '10G to Arista', connector: 'sfp_plus', face: 'front' }, { actor: me });
  const portOf = (chassisId: string, label: string) =>
    viewOf(doc, catalogue).racks[0]!.chassis.find((c) => c.id === chassisId)!.ports.find((p) => p.label === label)!.id;
  return connectPorts(doc, portOf(sw.chassisId, 'Et49'), portOf(fw.chassisId, '10G to Arista'), { label: 'Arista Et49 to Painite, 10G DAC 3 m' }, { actor: me });
}

/** The Routing lens's scene with a VRF (r101's table picker): edge-fw also keeps VRF guest, whose port 3
 * reaches guest-host on 10.99.0.0/24. Nothing else is in guest. */
export function seedRoutingVrfScene(catalogue: CatalogueModel[], me: string): Document {
  let working = seedRoutingScene(catalogue, me);
  const rackId = firstRack(working, catalogue).id;
  working = place(working, catalogue, rackId, catalogue.find((c) => c.model === 'RS822+')!, 14, 'guest-host', me);
  const ch = (host: string) => firstRack(working, catalogue).chassis.find((c) => c.hostname === host)!;
  const rj = (host: string) =>
    ch(host).ports.filter((p) => p.connector.toLowerCase() === 'rj45').sort((x, y) => naturalLabelCompare(x.label, y.label));
  const fw = rj('edge-fw')[2]!;
  const guest = rj('guest-host')[0]!;
  working = connectPorts(working, fw.id, guest.id, { sheath: 'yellow' }, { actor: me });
  working = addSubnet(working, { prefix: '10.99.0.0/24', attach: [{ target: { kind: 'port', portId: fw.id, interfaceName: fw.label }, address: '10.99.0.1/24' }] }, { actor: me });
  working = addSubnet(working, { prefix: '10.99.0.0/24', attach: [{ target: { kind: 'port', portId: guest.id, interfaceName: guest.label }, address: '10.99.0.10/24' }] }, { actor: me });
  working = addRoute(working, { deviceId: ch('guest-host').deviceId, destination: 'default', via: '10.99.0.1' }, { actor: me }).doc;
  const fwDevice = ch('edge-fw').deviceId;
  const b = begin(working, { actor: me });
  // edge-fw already keeps its default table (its routes by hand are in it); guest is the second.
  const guestTable = addNode(b, 'RoutingInstance', { 'RoutingInstance.name': identifier('guest'), 'RoutingInstance.isolation': token('routing_table_only') });
  addEdge(b, 'HasRoutingInstance', fwDevice, guestTable);
  const iface = edgesOut(working, fwDevice, 'HasInterface').map((e) => findNode(working, e.to)!).find((n) => n.fields['Interface.name']?.value === fw.label)!;
  addEdge(b, 'InRoutingInstance', edgesOut(working, iface.id, 'HasUnit')[0]!.to, guestTable);
  return finish(b, 'VRF guest on edge-fw');
}

/** The Routing lens's scene with NAT on edge-fw (sign-off r104): zone inside on its link to core-sw,
 * zone outside on its internet port. Source NAT hides 10.10.0.0/16 behind the outside interface;
 * destination NAT publishes 203.0.113.2 port 443 to srv-01, and a second rule says not to translate
 * the NAS. Three rules, so the box reads `NAT · 3 RULES`. */
export function seedRoutingNatScene(catalogue: CatalogueModel[], me: string): Document {
  const working = seedRoutingScene(catalogue, me);
  const ch = firstRack(working, catalogue).chassis.find((c) => c.hostname === 'edge-fw')!;
  const fwDevice = ch.deviceId;
  const ports = ch.ports.filter((p) => p.connector.toLowerCase() === 'rj45').sort((x, y) => naturalLabelCompare(x.label, y.label));
  const unitOf = (label: string) => {
    const iface = edgesOut(working, fwDevice, 'HasInterface').map((e) => findNode(working, e.to)!).find((n) => n.fields['Interface.name']?.value === label)!;
    return edgesOut(working, iface.id, 'HasUnit')[0]!.to;
  };
  const b = begin(working, { actor: me });
  const zone = (name: string, unit: string) => {
    const z = addNode(b, 'Zone', { 'Zone.name': identifier(name) });
    addEdge(b, 'HasZone', fwDevice, z);
    addEdge(b, 'ZoneMember', z, unit);
    return parseNodeId(z).ulid;
  };
  const outside = zone('outside', unitOf(ports[0]!.label));
  const inside = zone('inside', unitOf(ports[1]!.label));
  const ruleSet = (name: string, type: string, scope: Record<string, unknown>) => {
    const s = addNode(b, 'NatRuleSet', { 'NatRuleSet.name': identifier(name), 'NatRuleSet.nat_type': token(type), ...scope });
    addEdge(b, 'HasNatRuleSet', fwDevice, s);
    return s;
  };
  const rule = (set: string, ordinal: number, name: string, fields: Record<string, unknown>) => {
    const r = addNode(b, 'NatRule', { 'NatRule.name': identifier(name), 'NatRule.ordinal': ordinal, ...fields });
    addEdge(b, 'HasNatRule', set, r);
  };
  const out = ruleSet('inside-out', 'source', { 'NatRuleSet.from': { zone: inside }, 'NatRuleSet.to': { zone: outside } });
  rule(out, 0, 'hide', { 'NatRule.match_source': ['10.10.0.0/16'], 'NatRule.then': 'interface' });
  const pool = addNode(b, 'NatPool', { 'NatPool.name': identifier('web'), 'NatPool.nat_type': token('destination'), 'NatPool.address': '10.10.11.20/32', 'NatPool.port': '443' });
  addEdge(b, 'HasNatPool', fwDevice, pool);
  const inbound = ruleSet('from-internet', 'destination', { 'NatRuleSet.from': { zone: outside } });
  rule(inbound, 0, 'web', { 'NatRule.match_destination': ['203.0.113.2/32'], 'NatRule.match_destination_port': ['443'], 'NatRule.then': { pool: 'web' } });
  rule(inbound, 1, 'keep-nas', { 'NatRule.match_destination': ['10.10.11.30/32'], 'NatRule.then': 'off' });
  return finish(b, 'NAT on edge-fw');
}

/**
 * The Verify drive (ADR-0094): a closet of two racks. R1 holds sw-a, sw-b and a shelf; R2 holds fw-c.
 * Every box has a serial, and a store called Spares holds an optic. Counting R1 can then land one thing in
 * each bucket: sw-a found, fw-c somewhere else, a stranger not in Fathom, sw-a again already counted;
 * sw-b and the shelf are left not seen.
 */
export function seedVerifyScene(me: string): Document {
  const premises = createPremises(emptyDocument(), { actor: me });
  let doc = premises.doc;
  const rackIds: Record<string, string> = {};
  for (const label of ['R1', 'R2']) {
    const before = doc;
    doc = createRack(doc, premises.premisesId, { label, heightU: 42, unitNumbering: 'ascending', actor: me });
    rackIds[label] = newestNode(before, doc, 'Rack');
  }
  const box = (hostname: string, rack: string, positionU: number, serial: string) => {
    const made = newSketchDevice(doc, hostname, me);
    doc = movePlacement(made.doc, made.chassisId, { kind: 'rack', rackId: rackIds[rack]!, positionU, face: 'front' }, { actor: me });
    doc = setChassisField(doc, made.chassisId, 'serial', serial, { actor: me });
  };
  box('sw-a', 'R1', 40, 'SN-AAA-1');
  box('sw-b', 'R1', 38, 'SN-BBB-2');
  box('fw-c', 'R2', 30, 'SN-CCC-3');
  doc = createShelf(doc, rackIds.R1!, { positionU: 10, label: 'Shelf 1', actor: me });
  const store = addStore(doc, { name: 'Spares' }, { actor: me });
  doc = addStock(store.doc, [{ part: 'optic', name: 'SFP+ LR', serial: 'OPT-1', storeId: store.id, bin: 'bin 3' }], { actor: me }).doc;
  return doc;
}

/** MOD-7's drive: a 12U rack with a UPS feeding a PDU and a NAS, the PDU feeding the firewall and one of the core
 * switch's two inlets (so it is single-fed), and an NVR cabled to nothing: the Power lens and Power section scene. */
export function seedPowerScene(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me, 12);
  const find = (model: string) => catalogue.find((c) => c.model === model)!;
  let working = place(doc, catalogue, rackId, find('SRX340'), 11, 'fw-01', me);
  working = place(working, catalogue, rackId, find('RS822+'), 6, 'nas-01', me);
  const sketch = (hostname: string, role: string, positionU: number, ports: [string, string, 'front' | 'rear'][]) => {
    const made = newSketchDevice(working, hostname, me);
    working = made.doc;
    working = movePlacement(working, made.chassisId, { kind: 'rack', rackId, positionU, face: 'front' }, { actor: me });
    const deviceId = findDevice(working, made.chassisId);
    working = setDeviceField(working, deviceId, 'role', role, { actor: me });
    const ids: Record<string, string> = {};
    for (const [label, connector, face] of ports) {
      const before = working;
      working = addSketchPort(working, made.chassisId, { label, connector, service: connector === 'rj45' ? 'ethernet' : 'power', face }, { actor: me });
      ids[label] = newestNode(before, working, 'PhysicalPort');
    }
    return ids;
  };
  const ups = sketch('ups-01', 'ups', 1, [['1', 'c13', 'rear'], ['2', 'c13', 'rear'], ['3', 'c13', 'rear'], ['4', 'c13', 'rear'], ['IN', 'c14', 'rear']]);
  const pdu = sketch('pdu-a', 'pdu', 4, [['IN', 'c14', 'rear'], ['1', 'c13', 'rear'], ['2', 'c13', 'rear'], ['3', 'c13', 'rear'], ['4', 'c13', 'rear'], ['5', 'c13', 'rear'], ['6', 'c13', 'rear']]);
  const sw = sketch('core-sw1', 'switch', 9, [['1', 'rj45', 'front'], ['2', 'rj45', 'front'], ['3', 'rj45', 'front'], ['4', 'rj45', 'front'], ['PSU1', 'c14', 'rear'], ['PSU2', 'c14', 'rear']]);
  const nvr = sketch('nvr-01', 'server', 8, [['eth0', 'rj45', 'front'], ['PSU', 'c14', 'rear']]);
  void nvr;
  const inlet = (host: string) => {
    const chassis = firstRack(working, catalogue).chassis.find((c) => c.hostname === host)!;
    return chassis.psuInlets[0]!.id;
  };
  const lead = (a: string, b: string) => {
    working = connectPorts(working, a, b, {}, { actor: me });
  };
  lead(ups['1']!, pdu['IN']!);
  lead(ups['2']!, inlet('nas-01'));
  lead(pdu['3']!, sw['PSU1']!);
  lead(pdu['4']!, inlet('fw-01'));
  return working;
}

/** The bench (ADR-0102): the power scene's rack with a shelf of two boxes at U2, an ONT on a wall, and an
 * unplaced eight-port switch to bring in. */
export function seedBenchScene(catalogue: CatalogueModel[], me: string): Document {
  let working = seedPowerScene(catalogue, me);
  const rack = firstRack(working, catalogue);
  const premisesId = working.nodes.find((n) => parseNodeId(n.id).kind === 'Premises')!.id;
  const before = working;
  working = createShelf(working, rack.id, { positionU: 2, label: 'Shelf A', actor: me });
  const shelfId = newestNode(before, working, 'PassiveNode');
  working = resizeShelf(working, shelfId, { slots: 2 }, { actor: me, catalogue });
  for (const [name, slot, count] of [['nuc-01', 1, 2], ['nas-02', 2, 4]] as const) {
    const t = newSketchDevice(working, name, me);
    working = placeOnShelf(t.doc, t.chassisId, shelfId, slot, { actor: me });
    for (let i = 0; i < count; i += 1) working = addSketchPort(working, t.chassisId, { label: `eth${i}`, connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
    working = addSketchPort(working, t.chassisId, { label: 'DC', connector: 'c14', service: 'power', face: 'rear' }, { actor: me });
  }
  const wall = newSurface(working, premisesId, { label: 'Study wall', form: 'wall', actor: me });
  working = wall.doc;
  const ont = newSketchDevice(working, 'ont-01', me);
  working = fixTo(ont.doc, ont.chassisId, wall.surfaceId, { xMm: 200, yMm: 800 }, { actor: me });
  working = addSketchPort(working, ont.chassisId, { label: 'eth0', connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
  working = addSketchPort(working, ont.chassisId, { label: 'pon', connector: 'sc', service: 'pon', face: 'front' }, { actor: me });
  working = addSketchPort(working, ont.chassisId, { label: 'reset', connector: 'other', service: 'other', face: 'left' }, { actor: me });
  const spare = newSketchDevice(working, 'switch-8', me);
  working = spare.doc;
  for (let i = 1; i <= 8; i += 1) working = addSketchPort(working, spare.chassisId, { label: String(i), connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
  return working;
}

function findDevice(doc: Document, chassisId: string): string {
  const e = doc.edges.find((x) => x.to === chassisId && x.id.startsWith('has-chassis:'));
  if (!e) throw new Error(`no device holds ${chassisId}`);
  return e.from;
}

/** F5-3's drive (ADR-0093): edge-fw hands 172.16.0.0/24 to f5-dmz, an F5 r4000 whose virtual address 172.16.0.10
 * port 443 (TCP) sends to pool web: web-1 and web-2 behind sw-srv, plus 10.50.0.23, a member the design does not
 * hold, so one walk stops. Source address automap, so each reply comes back to f5-dmz's inside address. */
export function seedLbScene(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId } = oneRack(catalogue, me, 14);
  const find = (model: string) => catalogue.find((c) => c.model === model)!;
  let working = place(doc, catalogue, rackId, find('SRX300'), 1, 'edge-fw', me);
  working = place(working, catalogue, rackId, find('r4000'), 3, 'f5-dmz', me);
  working = place(working, catalogue, rackId, find('USW-24-PoE'), 5, 'sw-srv', me);
  working = place(working, catalogue, rackId, find('R740xd'), 8, 'web-1', me);
  working = place(working, catalogue, rackId, find('R740xd'), 11, 'web-2', me);
  const ch = (host: string) => firstRack(working, catalogue).chassis.find((c) => c.hostname === host)!;
  working = setDeviceField(working, ch('f5-dmz').deviceId, 'role', 'load_balancer', { actor: me });
  const rj = (host: string) =>
    ch(host).ports.filter((p) => p.connector.toLowerCase() === 'rj45').sort((x, y) => naturalLabelCompare(x.label, y.label));
  const f5 = (label: string) => ch('f5-dmz').ports.find((p) => p.label === label)!;
  const fw = rj('edge-fw');
  const sw = rj('sw-srv');
  const link = (a: string, b: string, sheath: Sheath) => {
    working = connectPorts(working, a, b, { sheath }, { actor: me });
  };
  link(fw[1]!.id, f5('1.0').id, 'green');
  link(f5('2.0').id, sw[0]!.id, 'blue');
  link(sw[1]!.id, rj('web-1')[0]!.id, 'blue');
  link(sw[2]!.id, rj('web-2')[0]!.id, 'blue');
  const put = (prefix: string, address: string, port: { id: string; label: string }) => {
    working = addSubnet(working, { prefix, attach: [{ target: { kind: 'port', portId: port.id, interfaceName: port.label }, address }] }, { actor: me });
  };
  put('172.16.0.0/24', '172.16.0.1/24', fw[1]!);
  put('172.16.0.0/24', '172.16.0.5/24', f5('1.0'));
  put('10.50.0.0/24', '10.50.0.5/24', f5('2.0'));
  put('10.50.0.0/24', '10.50.0.21/24', rj('web-1')[0]!);
  put('10.50.0.0/24', '10.50.0.22/24', rj('web-2')[0]!);
  working = addVlan(
    working,
    { vlanId: 50, name: 'Web', attach: [0, 1, 2].map((i) => ({ target: { kind: 'port' as const, portId: sw[i]!.id, interfaceName: sw[i]!.label } })) },
    { actor: me },
  );
  working = addVirtualServer(
    working,
    ch('f5-dmz').deviceId,
    {
      name: 'web',
      address: '172.16.0.10',
      port: '443',
      protocol: 'tcp',
      enabled: true,
      translation: 'automap',
      members: '10.50.0.21:443\n10.50.0.22:443\n10.50.0.23:443',
    },
    { actor: me },
  ).doc;
  return working;
}

/** #59's drive: the power scene (core-sw1 fed by ups-01 through pdu-a) with core-sw1 cabled to fw-01, nas-01 and
 * nvr-01, a management address, and docs: core-sw1's page with its text filled in, a runbook saved three times
 * (by `me` and `colleague`) that links to core-sw1 and fw-01, an incident and an overview. nas-01 has no page. */
export function seedDocsScene(catalogue: CatalogueModel[], me: string, colleague: string): Document {
  let doc = seedPowerScene(catalogue, me);
  const chassis = firstRack(doc, catalogue).chassis;
  const host = (name: string) => chassis.find((c) => c.hostname === name)!;
  const rj = (name: string) =>
    host(name)
      .ports.filter((p) => p.connector.toLowerCase() === 'rj45')
      .sort((x, y) => naturalLabelCompare(x.label, y.label));
  const sw = host('core-sw1');
  doc = connectPorts(doc, rj('core-sw1')[0]!.id, rj('fw-01')[0]!.id, { sheath: 'green' }, { actor: me });
  doc = connectPorts(doc, rj('core-sw1')[1]!.id, rj('nas-01')[0]!.id, { sheath: 'blue' }, { actor: me });
  doc = connectPorts(doc, rj('core-sw1')[2]!.id, rj('nvr-01')[0]!.id, { sheath: 'blue' }, { actor: me });
  doc = setDeviceField(doc, sw.deviceId, 'management_address', '10.0.10.2', { actor: me });
  let t = Date.UTC(2026, 10, 18, 14, 40);
  const by = (who: string) => ({ actor: who, now: (t += 86_400_000) });
  const fw = host('fw-01').deviceId;
  const runbook = addDoc(
    doc,
    { kind: 'design' },
    {
      title: 'Core switch swap',
      body: `1. Move the trunk from [[${sw.deviceId}]] port 1 to the spare.\n2. Reboot [[${fw}]].\n3. Check VLAN 10 on the NAS.`,
      how: 'typed',
      kind: 'runbook',
    },
    by(colleague),
  );
  doc = runbook.doc;
  doc = editDoc(doc, runbook.id, { body: `1. Move the trunk from [[${sw.deviceId}]] port 1 to the spare.\n2. Check VLAN 10 on the NAS.` }, by(colleague));
  doc = editDoc(
    doc,
    runbook.id,
    { body: `1. Move the trunk from [[${sw.deviceId}]] port 1 to the spare.\n2. Check VLAN 10 on the NAS.\n3. Tell the house in the group chat.` },
    by(me),
  );
  const incident = addDoc(
    doc,
    { kind: 'design' },
    { title: '3 Dec power cut', body: `[[${sw.deviceId}]] dropped when pdu-a lost its feed. [[${fw}]] stayed up on its own supply.`, how: 'typed', kind: 'incident' },
    by(me),
  );
  doc = incident.doc;
  doc = addDoc(doc, { kind: 'design' }, { title: 'The house network', body: `Everything hangs off [[${sw.deviceId}]].`, how: 'typed', kind: 'overview' }, by(me)).doc;
  const page = startDevicePage(doc, sw.deviceId, by(me));
  doc = page.doc;
  const body = (findNode(doc, page.id)!.fields['Doc.body']!.value as string)
    .replace('## What it does\n\n', `## What it does\nCore switch for the house. Every VLAN is carried here; the trunk to [[${fw}]] is port 1.\n`)
    .replace('## If it goes down\n\n', `## If it goes down\nFollow [[${runbook.id}]].\n`);
  doc = editDoc(doc, page.id, { body }, by(me));
  return doc;
}
/** d62's drive: a hand-typed 1U firewall in a rack with its ports typed in, two empty hand-typed boxes
 * under it to draw from the saved model, and a free-standing tower on a desk. The "faces" scene. */
export function seedFacesScene(catalogue: CatalogueModel[], me: string): Document {
  const { doc, rackId, premisesId } = oneRack(catalogue, me, 24);
  let working = doc;
  const racked = (name: string, u: number) => {
    const t = newSketchDevice(working, name, me);
    working = movePlacement(t.doc, t.chassisId, { kind: 'rack', rackId, positionU: u, face: 'front' }, { actor: me });
    return t.chassisId;
  };
  const fw = racked('fw-01', 20);
  for (let i = 0; i < 8; i += 1) working = addSketchPort(working, fw, { label: `igc${i}`, connector: 'rj45', service: 'ethernet', face: 'front' }, { actor: me });
  for (let i = 0; i < 4; i += 1) working = addSketchPort(working, fw, { label: `xe${i}`, connector: 'sfp_plus', service: 'ethernet', face: 'front' }, { actor: me });
  working = addSketchPort(working, fw, { label: 'psu1', connector: 'c14', service: 'power', face: 'rear' }, { actor: me });
  racked('fw-02', 18);
  racked('fw-03', 16);
  const desk = newSurface(working, premisesId, { label: 'Desk 1', form: 'desk', actor: me });
  working = desk.doc;
  const tower = newSketchDevice(working, 'tower-01', me);
  working = fixTo(tower.doc, tower.chassisId, desk.surfaceId, { xMm: 300, yMm: 100 }, { actor: me });
  working = addSketchPort(working, tower.chassisId, { label: 'eth0', connector: 'rj45', service: 'ethernet', face: 'rear' }, { actor: me });
  working = addSketchPort(working, tower.chassisId, { label: 'psu', connector: 'c14', service: 'power', face: 'rear' }, { actor: me });
  return working;
}
