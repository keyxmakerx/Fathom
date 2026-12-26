/**
 * The view contract this drawing builds against. `client/src/document/view.ts`
 * is the one definition of these four shapes in spirit, but this session
 * grows `PortView` a cable field that document/view.ts does not carry yet
 * (session 5 builds cabling against the drawing side of the seam only —
 * see the session brief), and `document/view.ts` is off limits to edit
 * here. So all four — `PortView`, `ChassisView`, `RackView`, `ClosetView`
 * — are declared locally below rather than re-exported: `PortView` grows
 * `cable`; `ChassisView` and `RackView` are otherwise byte-for-byte
 * `document/view.ts`'s own shapes (the brief's "`ChassisView` is
 * unchanged" — true of every field it already had), redeclared only so
 * their nested `ports: PortView[]` reaches the new `PortView` rather than
 * document/view.ts's own older one. Once the document side grows the same
 * field, the lead switches this file back to a plain re-export. The
 * drawing itself still never imports `document/` directly for anything but
 * these types — it goes through this module.
 *
 * `cable` and `cables` are typed optional (not the bare `CableEndView |
 * null` / `CableView[]` the brief's snippet shows) for two reasons that
 * both come down to the same seam: a `ClosetView`/`PortView` literal
 * written before this session — `Editor.render.test.ts`, owned by another
 * builder and off limits here — still type-checks without naming them; and
 * `racks/RacksPlace.tsx` (also off limits) hands this drawing a `ClosetView`
 * built by `document/view.ts`'s own `viewOf`, which does not set `cable`/
 * `cables` at all — TypeScript accepts a value missing an optional property,
 * so that still satisfies this file's `ClosetView`/`PortView` structurally.
 * Every reader in this drawing treats a missing one exactly as an explicit
 * empty one (`port.cable ?? null`, `view.cables ?? []`), so the two
 * spellings carry the same meaning throughout.
 */

/** One end of a cable, as seen from the port it plugs into. `farPortId`
 * and `farChassisId` are both `null` exactly when `outsideCloset` is true —
 * UI-SPEC "Portals": a cable leaving the closet names where it goes, not a
 * port on this side's estate. */
// The view the drawing renders has ONE definition, `document/view.ts`
// (ADR-0046 §2: one editor, one graph — and one shape of it). These are
// re-exported here so the drawing's callers import from one place; the
// seam that once redeclared them locally was collapsed on 2026-09-16 once
// the document carried cables.
import type { Placement, Sheath } from '../../document/view';
// ADR-0053 §5/§6 — the Notes section shared by
// a device, a port and a rack's own editor panel (`document/notes.ts`'s
// `NOTABLE_KINDS`): `NoteView` is the one read-side shape a caller hands
// back from `EditorActions.notesOf` below, the same "re-export the one
// document/ shape" precedent `Placement`/`Sheath` above already set for this
// file.
import type { NoteHow, NoteView } from '../../document/notes';
// ADR-0059 — tag chips on a device, a port, a
// cable and a rack: `TagChip`/`TagSummary` are the read-side shapes
// `EditorActions.tagsOf`/`.allTags` below hand back, `NoteView`'s own
// precedent for re-exporting the one `document/` shape a caller needs.
import type { TagChip, TagSummary } from '../../document/tags';
import type { FieldFor, FieldRow, FieldType } from '../../document/fields';
import type { PortFace } from '../../document/compat';
import type { ModelGuess } from '../../document/guessModel';
import type { SwapPlan } from '../../document/swapModel';
import type { CardPorts, Optic } from '../../document/cards';
import type { DeviceHostnames, HostnameChange, HostnameRef } from '../../document/hostnames';
import type { DeviceWifi, WifiChange } from '../../document/wifi';
import type { DeviceDns, DnsChange, DnsServerRef, DnsZoneView } from '../../document/dns';
import type { ProxmoxReading } from '../reading/proxmoxReview';

export type {
  CableEnd,
  CableEndView,
  InletView,
  RowView,
  CableKind,
  CableView,
  ChassisView,
  ClosetView,
  PortView,
  RackView,
  Sheath,
} from '../../document/view';
export type { CardView, Optic } from '../../document/cards';
export type { NoteHow, NoteView } from '../../document/notes';
export type { TagChip, TagSummary } from '../../document/tags';
export type { FieldRow } from '../../document/fields';

export interface DrawingActions {
  onPlace(rackId: string, catalogueRef: { vendor: string; model: string; role?: string }, positionU: number): void;
  onMove(chassisId: string, rackId: string, positionU: number): void;
  onSelect(selection: Selection | null): void;
  /** UI-SPEC "Drag-to-connect": raised only on a drop the picker actually
   * confirmed — nothing is recorded for a cancelled drag. Optional for the
   * same reason `PortView.cable` is (file header): `racks/RacksPlace.tsx`,
   * off limits this session, builds a `Drawing` without it yet. Drag-to-
   * connect is simply inert (the lead never droops into a live drop) until
   * a caller supplies it. */
  onConnect?(fromPortId: string, toPortId: string, sheath: Sheath): void;
  /** Missing links: a drag from a free port dropped on the port of a one-ended cable plugs that
   * cable's second end in (`document/cables.ts`'s `completeCable`). Absent for a reader. */
  onFinishCable?(cableId: string, toPortId: string): void;
  /** UI-SPEC "Delete/Backspace on a selected cable" — raised after nothing
   * else; undo is the caller's concern, not this drawing's. Optional, same
   * reason as `onConnect`. */
  onDisconnect?(cableId: string): void;
  /** UI-SPEC's cable-delete rule — Delete/Backspace on a selected device
   * (`Selection`'s `'chassis'` kind always, `'occupant'`/`'fixture'` when
   * they name a Chassis rather than a passive fixture) removes it exactly
   * the way `onDisconnect` removes a cable: nothing else first, no dialog;
   * undo is the caller's job. Optional, same reading as `onConnect`/
   * `onDisconnect`. */
  onRemoveDevice?(chassisId: string): void;
  /** The right-click menu's actions (ADR-0060 decision 4). Each is optional,
   * and an absent one leaves its item out of the menu, so a reader's menu
   * offers only Details. */
  onDuplicateDevice?(chassisId: string): void;
  /** Ctrl+V: a copy of `chassisId` in the next free units of `rackId`. */
  onPasteDevice?(chassisId: string, rackId: string): void;
  /** A name double-clicked on the canvas and typed over: a device or box (by chassis id) or a rack. Blank clears a device's name. */
  onRename?(target: { kind: 'chassis' | 'rack'; id: string }, value: string): void;
  /** Adds a sketch device at the highest free unit of `rackId`. */
  onAddDevice?(rackId: string): void;
  /** Round 15: slide everything in a rack up to close the gaps. */
  onCloseRackGaps?(rackId: string): void;
  /** Round 15: a copy of the whole rack with its cables. */
  onCopyRack?(rackId: string): void;
  onAddRack?(heightU: number): void;
  onAddWall?(): void;
  /** ADR-0061 §7: read a device config from the clipboard (the card then asks what to do). */
  onPasteConfig?(): void;
  /** Open goes into a device (jot mode). `at` is its place on this canvas, when it has one. Without this, Open shows the config drawer. */
  onOpenDevice?(chassisId: string, inside: boolean, at: { x: number; y: number } | null): void;
  /** Steps into a shelf: its things drawn large, front-on, with the bar's path leading back to the rack.
   * A double-click on the shelf, its "+N", or Open shelf in its menu. Without this, those only select it. */
  onOpenShelf?(shelfId: string): void;
  /** ADR-0053 §1/§3 — Ctrl Z, at the same
   * `keydown` listener `onDisconnect` above already uses, ignored while
   * focus sits in an input/textarea/select (the drawing's own cable delete
   * key already carries no such guard, since nothing else on this canvas
   * reads a keystroke while typing; Ctrl Z would collide with an ordinary
   * text undo in a field otherwise). Optional, same reason as `onConnect` —
   * a caller with nothing undoable simply never wires it, and the listener
   * calls nothing. */
  onUndo?(): void;
  /** Ctrl Shift Z, the same site. */
  onRedo?(): void;
  /** ADR-0060 step 7, free boxes, lines and areas. Each is optional, and a place that cannot do it
   * leaves its control out. `fromBoxId` joins the new box to that box with a line. Return the id of
   * the new chassis, or nothing when the add was refused. */
  onAddFreeBox?(role: string | null, x: number, y: number, fromBoxId?: string, model?: { vendor: string; model: string }): string | void;
  /** A dropped item fixed to a wall, floor, desk or ceiling where it landed. */
  onPlaceOnSurface?(surfaceId: string, ref: { vendor: string; model: string; role?: string }, xMm: number | null, yMm: number | null): void;
  /** A device into a free unit of a rack, by role (the edge squares on a racked device). */
  onAddDeviceAt?(rackId: string, positionU: number, role: string | null): void;
  /** One undo step: every moved box, label or area, by the id it is selected by, at its new top-left. */
  onMoveFree?(moves: readonly { id: string; x: number; y: number }[]): void;
  onConnectBoxes?(aChassisId: string, bChassisId: string): void;
  /** Returns the new label's id. */
  onAddLabel?(form: 'text' | 'area' | 'note', text: string, x: number, y: number, w?: number, h?: number): string | void;
  /** A new hand-typed box that starts from a saved faceplate template (one undo step). Returns the new chassis's id. */
  onAddFreeBoxFromTemplate?(templateId: string, x: number, y: number, fromBoxId?: string): string | void;
  onSetLabel?(labelId: string, patch: { text?: string; w?: number; h?: number }): void;
  /** Removes boxes, labels, areas and lines together. */
  onRemoveFree?(ids: readonly string[]): void;
  /** Copies the named boxes, labels and areas, and the lines between them, offset by (dx, dy). Returns the copies' ids. */
  onDuplicateFree?(ids: readonly string[], dx: number, dy: number): string[] | void;
  /** A shelf resized by its grips; refused with a message that names what is in the way. */
  onResizeShelf?(shelfId: string, change: { heightU?: number; slots?: number }, preview: boolean): { refused: string } | void;
}

/** The one editor's own field set (ADR-0046 §2). `value: null` is a cleared
 * field (UI-SPEC "Absent is drawn as absent" — a clear is never an empty
 * string). ADR-0050 §2/§4 add `Rack.row`/`.bay` and a chassis's power
 * supplies: `'rack'`'s `value` is always the raw text an input holds (the
 * editor deals only in strings — `EditableValue`, `Editor.tsx`); the caller
 * (`racks/RacksPlace.tsx`'s `handleEdit`) parses `bay` to a number before
 * calling `document/edit.ts`'s `setRackField`. `'supply-remove'`/
 * `'supply-fit'` are actions, not field edits — `document/supplies.ts`'s
 * `removeSupply`/`fitSupply` — and may still be refused (an unknown slot, a
 * slot already fitted, a fixed slot) the same way a field edit can. */
export type EditorChange =
  | { kind: 'device'; id: string; field: 'hostname' | 'role' | 'management_address' | 'os_version' | 'platform'; value: string | null }
  | { kind: 'chassis'; id: string; field: 'serial' | 'hostname'; value: string | null }
  | { kind: 'rack'; id: string; field: 'row' | 'bay' | 'label'; value: string | null }
  /** ADR-0060 decision 5: a rack's height in units, refused below anything mounted in it. */
  | { kind: 'rack-height'; id: string; heightU: number }
  /** ADR-0051 §1 — a shelf's own editor commits its name through
   * `document/edit.ts`'s `setPassiveNodeField` (`'shelf'` names the caller's
   * own intent; the write-side function takes any `PassiveNode`). */
  | { kind: 'shelf'; id: string; field: 'label'; value: string | null }
  | { kind: 'supply'; id: string; field: 'serial' | 'model'; value: string | null }
  | { kind: 'supply-remove'; id: string }
  | { kind: 'supply-fit'; chassisId: string; slot: string }
  /** ADR-0051 §1 — the "PLACED ON" control (Rack | Shelf | Surface): moves a
   * Chassis or PassiveNode to a new `Placement` (`document/view.ts`'s own
   * union — the read side; `document/commands.ts`'s `movePlacement` is its
   * write-side mirror, taking the same shape, so this change is passed
   * straight through unchanged). */
  | { kind: 'move-placement'; itemId: string; placement: Placement }
  /** ADR-0051 §1 — a sketch's own typed-by-hand port (`commands.ts`'s
   * `addSketchPort`). `service` is the schema's own optional field on
   * `PhysicalPort`, `null` when left blank — never an empty string standing
   * in for unset (UI-SPEC "Absent is drawn as absent"). */
  | { kind: 'add-sketch-port'; chassisId: string; label: string; connector: string; service: string | null; face: PortFace }
  /** ADR-0051 §1 — the reverse: `commands.ts`'s `removeSketchPort`. */
  | { kind: 'remove-sketch-port'; chassisId: string; portId: string }
  /** ADR-0051 §1 — a numbered range of sketch ports in one batch
   * (`commands.ts`'s `addSketchPortRange`): `labelPrefix` + each whole
   * number `first`..`last`, one shared connector/service/face. */
  | {
      kind: 'add-sketch-port-range';
      chassisId: string;
      labelPrefix: string;
      first: number;
      last: number;
      connector: string;
      service: string | null;
      face: PortFace;
    }
  /** ADR-0051 §1 — "Duplicate a device" (`commands.ts`'s `duplicateDevice`).
   * Shown only on a rack-mounted chassis's own panel. */
  | { kind: 'duplicate-device'; chassisId: string; /** Paste: put the copy in this rack's next free units. */ intoRackId?: string }
  /** ADR-0051 §1 — a rack's "+ add a shelf" (`commands.ts`'s `createShelf`);
   * `label` is required (`PassiveNode.label`, schema card "1");
   * `model` names a catalogue entry from the
   * palette's own list, `null` for an unmodelled shelf (1U, per that
   * function's own default). */
  | { kind: 'create-shelf'; rackId: string; positionU: number; label: string; model: { vendor: string; model: string } | null }
  /** Sign-off r28-swap — "Swap model…": the device keeps its record and the ports the new
   * model has by name (`document/swapModel.ts`). */
  | { kind: 'swap-model'; chassisId: string; model: { vendor: string; model: string } }
  /** ADR-0051 §1 — "+ add a surface" (`commands.ts`'s `createSurface`).
   * `form` is the raw text the control holds — the caller
   * (`racks/RacksPlace.tsx`'s `handleEdit`) validates it against
   * `SURFACE_FORMS` before calling, the same way `'rack'`'s `bay` is parsed
   * before `setRackField` gets a chance to refuse it. */
  | { kind: 'create-surface'; premisesId: string; label: string; form: string }
  /** UI-SPEC "Cables" — a selected cable's own panel :
   * `document/cables.ts`'s `setCableField` on the same live `Cable`
   * `Selection`'s `'cable'` kind names, `value: null` clearing the field
   * (`CableFieldKey`'s own subset actually offered by this panel — `media`
   * is shown, `document/cables.ts` still writes it, but nothing in this
   * panel edits it, so it is left out of this union rather than offered and
   * never used). `value` is always the raw text an input holds, same
   * reading as `'rack'`'s `bay` above — `length_m` is parsed to a number by
   * the caller (`useDesignSession.ts`'s `handleEdit`) before
   * `setCableField` gets a chance to refuse it. */
  | { kind: 'cable'; id: string; field: 'label' | 'sheath' | 'length_m' | 'ownership'; value: string | null }
  /** UI-SPEC "Cables" / "Delete/Backspace on a selected cable" — the
   * panel's own "Disconnect" action, `document/cables.ts`'s `disconnect`.
   * An action, not a field edit, the same shape `'supply-remove'` already
   * is. */
  | { kind: 'cable-disconnect'; id: string }
  /** Missing links: a cable from this free port with no far end yet (`connectOneEnd`). It starts
   * Unknown; "Needs finishing" below is how a person says it is planned or unfinished work. */
  | { kind: 'cable-one-end'; portId: string }
  /** Links between sites (ADR-0079 decision 5, schema 0.32): a cable from this free port to a
   * port in another design, picked from estate search (`SiteLink.tsx`). Only the ids and the
   * label are stored. */
  | { kind: 'cable-link-site'; portId: string; label: string; far: { design: string; element: string } }
  /** Missing links: the cable panel's and right-click menu's "Needs finishing" toggle
   * (`setCableNeedsFinishing`). One undo step. */
  | { kind: 'cable-needs-finishing'; id: string; on: boolean }
  /** UI-SPEC's cable-delete rule — the device panel's "Remove device"
   * action: `document/commands.ts`'s `removeChassis`, an action rather
   * than a field edit, the same shape `'cable-disconnect'`/
   * `'supply-remove'` already are. `chassisId` is a live `Chassis` id
   * regardless of which panel raises it (rack, shelf occupant or surface
   * fixture) — `removeChassis` itself finds the `Device` that owns it. */
  | { kind: 'device-remove'; chassisId: string }
  /** ADR-0110: a device's condition, and the "not found since" mark on a fitted thing (null: found it). */
  | { kind: 'chassis-condition'; id: string; value: 'new' | 'refurbished' | 'used' | null }
  /** `id` is a chassis, card or power supply; `value` is `YYYY-MM-DD`, or null to clear it. */
  | { kind: 'warranty'; id: string; value: string | null }
  | { kind: 'missing'; id: string; since: string | null }
  /** Sign-off rua-ui-audit: an empty rack, shelf or surface removed (`removeHolder`); refused,
   * with what is still on it, until it is empty. One undo step. */
  | { kind: 'holder-remove'; id: string }
  /** A wall, desk or ceiling's name (`setSurfaceLabel`). */
  | { kind: 'surface'; id: string; field: 'label'; value: string | null }
  /** ADR-0060 step 7: a label or area's words and an area's size; a line's words. */
  | { kind: 'label'; id: string; field: 'text'; value: string }
  | { kind: 'area-size'; id: string; w: number; h: number }
  | { kind: 'line'; id: string; field: 'label'; value: string | null }
  | { kind: 'free-remove'; id: string }
  /** A shelf's height in units or its slot count, from the details panel. */
  | { kind: 'shelf-size'; id: string; heightU?: number; slots?: number }
  /** Sign-off shelf-view: where things sit along a shelf, in millimetres from its inside left edge. */
  | { kind: 'shelf-arrange'; id: string; positions: ReadonlyArray<{ itemId: string; xMm: number; yMm?: number }> }
  /** Round 15: a port's MAC address (`document/edit.ts`'s `setPortMac`), any common spelling. ADR-0080
   * decision 10: a console port's speed (`setPortConsoleBaud`), in bits per second. */
  | { kind: 'port'; id: string; field: 'mac' | 'console_baud' | 'speed' | 'connection_point' | 'circuit' | 'carrier'; value: string | null }
  /** Round 15, ports by pattern: hand-typed ports by their labels, one batch (`plate.ts`'s `addTemplatePorts`). */
  | { kind: 'add-sketch-ports'; chassisId: string; labels: string[]; connector: string; service: string | null; face: PortFace }
  /** Round 15: slide everything in a rack up to close the gaps (`document/rackTidy.ts`). */
  | { kind: 'rack-close-gaps'; rackId: string }
  /** Round 15: a copy of a whole rack, its devices, shelves and the cables between them. */
  | { kind: 'rack-copy'; rackId: string }
  /** Cable runs and ties (schema 0.23): a tray or lacing bar on one side of a rack or wall, and
   * the ties clipped onto it (`document/cableRuns.ts`). */
  | { kind: 'cable-run-add'; hostId: string; form: 'tray' | 'lacing_bar'; side: 'left' | 'right' | 'top' | 'bottom' }
  | { kind: 'cable-run-remove'; id: string }
  | { kind: 'cable-tie-add'; runId: string; at: number; cableIds: readonly string[] }
  | { kind: 'cable-tie-move'; id: string; at: number }
  | { kind: 'cable-tie-remove'; id: string }
  /** Cards and optics (schema 0.28, `document/cards.ts`). `hostId` is a chassis or, for a
   * sub-slot, a card. */
  | {
      kind: 'card-fit';
      hostId: string;
      slot: string;
      name?: string;
      model?: string;
      serial?: string;
      ports?: CardPorts;
    }
  | { kind: 'card-remove'; id: string }
  | { kind: 'card'; id: string; field: 'name' | 'model' | 'serial'; value: string | null }
  /** `optic: null` records an empty cage. */
  | { kind: 'optic'; portId: string; optic: Optic | null }
  | { kind: 'optic-move'; fromPortId: string; toPortId: string }
  /** A cable between two free ports (`document/cables.ts`'s `connectPorts`), as device reading's
   * "Add cable" makes one from an LLDP neighbour (ADR-0082). */
  | { kind: 'cable-connect'; fromPortId: string; toPortId: string }
  /** The ticked rows of a Proxmox reading's review (ADR-0103 §4), worked out again against the
   * design and written as one undo step. `deviceId` is the node that was read. */
  | { kind: 'proxmox-accept'; deviceId: string; reading: ProxmoxReading; keys: readonly string[]; incomplete: readonly string[] }
  /** Several changes as one undo step: device reading's "Accept all" (sign-off r100). Refused whole
   * when any one is refused. */
  | { kind: 'all'; changes: readonly EditorChange[] };

/** What the editor raises. Like `DrawingActions`, it never acts on the graph
 * itself — the caller turns a change into a real edit through
 * `document/edit.ts` and finds out what happened, for an ACCEPTED edit,
 * only when a new `view` prop arrives.
 *
 * A REFUSED edit (`document/edit.ts`'s `FieldValueError` — a malformed
 * management address, a role outside the enum) is different: nothing else
 * ever tells the editor which field it was, because there is no new view to
 * derive that from — the document did not change. So `onEdit` returns the
 * refusal directly, synchronously, rather than through a callback: the
 * caller (`racks/RacksPlace.tsx`'s `handleEdit`) already resolves an edit
 * in one synchronous call (`document/edit.ts` either returns a new
 * `Document` or throws, both in the same tick), so a return value is the
 * whole answer and needs no extra plumbing — a callback would add a second
 * way to report the same fact for no round trip this contract actually has
 * to survive. `void` means the edit was accepted, or the failure is not one
 * this editor names beside a field (e.g. the document moved under us,
 * `UnknownReferenceError`) — either way the caller leaves the document as
 * it was.
 *
 * Exception: `'duplicate-device'` always writes its copy, placed or not,
 * and reuses `{ refused }` as a NOTICE when the copy landed unplaced — the
 * document did still change. */
/** One Docker container on a host, as the device panel lists it (MOD-8). */
export interface ContainerView {
  id: string;
  name: string;
  networks: string[];
  /** `8080→80/tcp`, `127.0.0.1:8443→443/tcp`. */
  ports: string[];
}

/** The Wi-Fi section's two members, grouped like `NotesActions`; `onWifi` is absent for a reader. */
export interface WifiActions {
  /** Read fresh off the held `Document`, `notesOf`'s own contract. */
  wifiOf(id: string): DeviceWifi | null;
  /** Makes one change as one undo step, after the Rust guards have looked at it; resolves with the words that refused
   * it. Absent where the person may only look. */
  onWifi?(change: WifiChange): Promise<{ refused: string } | void>;
  /** The IP plan's name for each VLAN ID, shown beside the number; absent or empty until the plan answers. */
  vlanNames?: ReadonlyMap<number, string>;
}

/** The hostnames' members (MOD-11), grouped like `WifiActions`; `onHostname` is absent for a reader. */
export interface HostnameActions {
  /** Read fresh off the held `Document`, `notesOf`'s own contract. */
  hostnamesOf(deviceId: string): DeviceHostnames | null;
  /** What a proxy can be: every container and device in the design. Asked for only when a form opens. */
  proxies(): { containers: HostnameRef[]; devices: HostnameRef[] };
  /** Makes one change as one undo step, after the Rust guards have looked at it; resolves with the words that refused
   * it. Absent where the person may only look. */
  onHostname?(change: HostnameChange): Promise<{ refused: string } | void>;
}

/** The DNS servers' members (MOD-12), grouped like `HostnameActions`; `onDns` is absent for a reader. */
export interface DnsActions {
  /** Read fresh off the held `Document`, `notesOf`'s own contract. */
  dnsOf(deviceId: string): DeviceDns | null;
  /** What a forward can point at: every server in the design. Asked for only when a form opens. */
  servers(): DnsServerRef[];
  /** The zones the design holds, for serving one a second server already has. Asked for only when a form opens. */
  zones(): DnsZoneView[];
  /** Makes one change as one undo step, after the Rust guards have looked at it; resolves with the words that refused
   * it. Absent where the person may only look. */
  onDns?(change: DnsChange): Promise<{ refused: string } | void>;
}

export interface EditorActions {
  /** Optional — ADR-0052 §5's view-only rendering: a caller that holds only
   * `read` capability (`RacksPlace.tsx`'s `canDraw`) omits this entirely
   * rather than supply a function that refuses every call, so `Editor.tsx`
   * can tell "nothing to write to" apart from "wrote it, refused." Every
   * field then renders as plain text with no input and no action —
   * `Editor.tsx`'s own `EditableValue`/`SupplyAction`/`PlacedOnControl` and
   * the "+ add a port"/"+ add a shelf" controls all read this the same way. */
  onEdit?(change: EditorChange): { refused: string } | void;
  /** ADR-0110: opens the write-off dialog for a device; `keep` takes it out as a spare instead. Absent for
   * a reader, as `onEdit` is. */
  onWriteOff?(chassisId: string, keep: boolean): void;
  /** ADR-0051 §1 — a shelf's own editor lists
   * its occupants by slot, each a link that selects the occupant (moves the
   * whole editor to that occupant's own panel) rather than editing
   * anything — a plain selection change, so it is its own callback, not an
   * `EditorChange` (which always ends in a write or a refusal). Optional
   * for the same reason `DrawingActions.onConnect`/`.onDisconnect` are
   * (`contract.ts`'s own file header note on that pattern): a caller that
   * does not supply one simply has no selecting links, not a crash. */
  onSelect?(selection: Selection): void;
  /** The shelf panel's Open shelf button. Absent where there is no shelf view to step into. */
  onOpenShelf?(shelfId: string): void;
  /** Where the open design sits, so a port can link to another site (ADR-0079 decision 5).
   * Absent where there is no server to search, such as a sample. */
  estate?: { organisationId: string; designId: string };
  /** ADR-0053 §5 — every live note on
   * `ownerId` (a Device, a PhysicalPort or a Rack — `document/notes.ts`'s
   * own `Notable`), re-read fresh off the caller's held `Document` on every
   * call rather than cached here: the same "no `Document` in this file"
   * contract every other `EditorActions` member already keeps. Optional —
   * absent renders no Notes section at all, not an empty one (ADR-0052 §5's
   * "no action, not a disabled one"). */
  notesOf?(ownerId: string): NoteView[];
  /** MOD-8 — the Docker containers on `deviceId`, with their networks and published ports in words, read fresh off
   * the caller's held `Document` like `notesOf`. Optional; the panel shows a Containers section only for a host that
   * has some. Read-only: containers are added by pasting `docker ps` output or a compose file. */
  containersOf?(deviceId: string): ContainerView[];
  /** MOD-10 — the device panel's Wi-Fi section. Optional; absent renders no section. */
  wifi?: WifiActions;
  /** MOD-11 — the hostnames under each container and on a device's own panel. Optional; absent renders none. */
  hostnames?: HostnameActions;
  /** MOD-12 — the DNS servers under each container and on a device's own panel. Optional; absent renders none. */
  dns?: DnsActions;
  /** Typed text is stored exactly as given; pasted text is the caller's own
   * job to run through the redaction gate FIRST (`engine.ts`'s
   * `redactText`, ADR-0053 §6) before this is ever called — this function
   * only ever sees the text that should be written, typed or already gated.
   * Async because a paste's own gate call needs the module booted, which
   * `onEdit`'s synchronous contract (this file's own doc above) has no room
   * for; Notes are the one thing in this editor with a real await in the
   * middle. Optional, same reading as `onEdit`. */
  onAddNote?(ownerId: string, opts: { text: string; how: NoteHow }): Promise<{ refused: string } | void>;
  /** The reverse — `document/notes.ts`'s `removeNote`, synchronous like
   * `onEdit` (nothing to await: a tombstone needs no gate). Optional, same
   * reading. */
  onRemoveNote?(noteId: string): { refused: string } | void;
  /** ADR-0059 — every live tag `ownerId`
   * carries (a Device, PhysicalPort, Cable or Rack — `document/tags.ts`'s
   * own `Taggable`), re-read fresh off the caller's held `Document` on every
   * call, `notesOf`'s own contract. Optional — absent renders no Tags
   * section at all (ADR-0052 §5's "no action, not a disabled one"). */
  tagsOf?(ownerId: string): TagChip[];
  /** Every live tag in the whole design, for "Add tag"'s suggestions —
   * unlike `tagsOf` this is not keyed to one owner, because a suggestion
   * offers every tag that exists, not only the ones already on `ownerId`. */
  allTags?(): TagSummary[];
  /** Tags `ownerId` with `name`, creating the tag if its fold matches no
   * live tag (decision 5) — `document/tags.ts`'s `tagObject`. Synchronous,
   * unlike `onAddNote`: a tag name never goes through the redaction gate.
   * Optional, `onEdit`'s own reading. */
  onAddTag?(ownerId: string, name: string): { refused: string } | void;
  /** The reverse — `document/tags.ts`'s `untagObject`. Optional, same
   * reading. */
  onRemoveTag?(ownerId: string, tagId: string): { refused: string } | void;
  /** `document/tags.ts`'s `renameTag` — decision 8's fourth undoable action.
   * Not keyed to an owner, `allTags`'s own reading: a tag's name is one fact
   * shared by everything that carries it. Optional, `onEdit`'s own reading. */
  onRenameTag?(tagId: string, name: string): { refused: string } | void;
  /** ADR-0062 — the custom fields that apply to `ownerId`'s kind, with this thing's value or
   * null. Optional; absent renders no "Your fields" section. */
  fieldsOf?(ownerId: string): FieldRow[];
  /** Sets one value; blank clears it. Optional, `onEdit`'s own reading. */
  onSetField?(ownerId: string, defId: string, raw: string): { refused: string } | void;
  /** Defines a new field for `ownerId`'s kind, organisation-wide. */
  onAddFieldDef?(ownerId: string, name: string, type: FieldType, choices?: readonly string[]): Promise<{ refused: string } | void>;
  /** Removes a field for the whole organisation; values already set stay, shown as removed. */
  onRemoveFieldDef?(defId: string): Promise<{ refused: string } | void>;
  /** "Hide this cable" / "Show this cable" in the cable's own panel. A view
   * choice, not an edit (never gated on `onEdit`'s own presence — a
   * read-only viewer can do it too): absent only where the caller supplies
   * no hidden-cable tracking at all. */
  isCableHidden?(cableId: string): boolean;
  onToggleCableHidden?(cableId: string): void;
  /** What "Swap model…" would carry over, before anyone confirms. Writes nothing; absent hides
   * the preview, not the swap. */
  previewSwap?(chassisId: string, model: { vendor: string; model: string }): SwapPlan | null;
  /** The catalogue model a box typed by hand most likely is (`guessModel`), offered beside "Give it a catalogue
   * model…"; null when nothing points clearly at one. Writes nothing. */
  guessModel?(chassisId: string): ModelGuess | null;
}

/** `EditorActions`'s three Notes members, grouped for a caller that only
 * wants to thread notes support (never `onEdit`/`onSelect`) into a place
 * component — `DesignPlace.tsx` builds exactly one of these and hands it to
 * both `RacksPlace`/`InventoryPlace`, each of which spreads it into its own
 * `EditorFor` call's `actions`. */
export type NotesActions = Required<Pick<EditorActions, 'notesOf' | 'onAddNote' | 'onRemoveNote'>>;

/** `EditorActions`'s four Tags members, grouped the same way `NotesActions`
 * groups its own three — `DesignPlace.tsx` builds exactly one of these and
 * hands it to both `RacksPlace`/`InventoryPlace`. */
export type TagsActions = Required<Pick<EditorActions, 'tagsOf' | 'allTags' | 'onAddTag' | 'onRemoveTag' | 'onRenameTag'>>;

/** `EditorActions`'s four custom-field members, grouped like `TagsActions`. */
export type FieldsActions = Required<Pick<EditorActions, 'fieldsOf' | 'onSetField' | 'onAddFieldDef' | 'onRemoveFieldDef'>>;

export type { FieldFor };

export type Selection =
  | { kind: 'rack'; id: string }
  | { kind: 'chassis'; id: string }
  | { kind: 'port'; id: string }
  | { kind: 'cable'; id: string }
  /** ADR-0051 §1 — a shelf itself (as
   * opposed to one of its occupants, `'occupant'` below), selected by
   * clicking its own plate rather than a box on it. */
  | { kind: 'shelf'; id: string }
  /** ADR-0051 §1/§2 — a shelf occupant (`OccupantView`), selected by
   * clicking its own box on the plate. */
  | { kind: 'occupant'; id: string }
  /** ADR-0051 §1/§2 — a surface fixture (`FixtureView`, a board included —
   * a board is itself a fixture), selected by clicking it on its surface. */
  | { kind: 'fixture'; id: string }
  /** ADR-0060 step 7: a text label or an area, and a line between two free boxes. */
  | { kind: 'label'; id: string }
  | { kind: 'line'; id: string }
  /** A wall, desk or ceiling itself, clicked on its own header or face (sign-off rua-ui-audit). */
  | { kind: 'surface'; id: string };

/** UI-SPEC "Absent is drawn as absent" — a dash, never an invented zero or
 * an omitted row. Shared by `ChassisNode` (the box) and `Editor` (the
 * panel) so a missing field reads the same mark in both places. */
export const ABSENT = '—';

/** A device's hostname is left unset by the command that places it, until
 * someone types one — never blank, never invented as a fact. Shared by
 * `ChassisNode` and `Editor` so the placeholder word is the same wherever a
 * hostname is drawn. */
export const UNNAMED_HOSTNAME = 'unnamed';

/** One row of the palette — the catalogue entries a rack may take, never a
 * hard-coded list (BRIEF's "no sample data in component source"). */
export interface PaletteItem {
  vendor: string;
  model: string;
  rackUnits: number;
  summary: string;
  /** Shown instead of `model` when set: the built-in items' plain names. */
  label?: string;
  /** A common device's role (`Device.role`), set when it is placed. */
  role?: string;
  /** The heading this item sits under in the equipment list. */
  group?: string;
}
