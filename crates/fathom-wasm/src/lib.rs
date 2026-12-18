//! fathom-wasm: 41 §3.7's raw (ptr, len) ABI over the finder — slice one of
//! the browser core. Safe Rust throughout: both buffers are module-owned
//! `Vec`s; the host writes into a buffer whose address the module published,
//! and the module reads it back only inside a later export call, so no raw
//! pointer is ever dereferenced on this side of the boundary.
//!
//! Import section: empty — the finder needs neither entropy nor time
//! (41 §3.2's X13/X14 serve sealing and provenance, which are not linked
//! here). `tests/artifact_gates.rs` pins that fact against the built module.
//!
//! `#![forbid(unsafe_code)]` cannot be carried by this crate: `#[no_mangle]`
//! is rejected under it (symbol-collision hazard). deny + three per-item
//! allows is the narrowest working form; there is no `unsafe` block to allow.
#![deny(unsafe_code)]

pub mod barcode;
pub mod checks;
pub mod dictframe;
pub mod plan;
pub mod protocol;
mod reqbytes;
pub mod shell;
pub mod vaultkdf;
pub mod wasmbin;

use std::cell::RefCell;

use crate::shell::Shell;

/// 41 §3.7's opcode table. Stable forever; a new call is a new opcode, never
/// a changed one. Only the two this slice implements are named — an
/// unimplemented opcode is refused by number (protocol::ERR_UNKNOWN_OP).
pub const OP_INIT: u32 = 1;
pub const OP_QUERY: u32 = 4;

/// The inventory face's four opcodes (WO-08 §4.4). 41 §3.7's table holds
/// 1–10; these take the next free numbers. A new call is a new opcode, never
/// a changed one — 2, 3 and 5–10 stay refused by number.
///
/// **11 is reserved but not implemented by the shipping module.** The demo
/// estate it loaded was a development fixture costing 35,095 bytes of `44`
/// §5.2's ceiling, and it now builds only under the `demo-estate` feature,
/// which only test targets enable. The number stays declared here — and stays
/// unusable by anything else — because 41 §3.7's table is append-only: an
/// opcode that once meant "load the demo estate" may never come to mean
/// something else. Without the feature, a call to 11 returns `ERR_UNKNOWN_OP`.
pub const OP_ESTATE_DEMO: u32 = 11;
pub const OP_INV_ROWS: u32 = 12;
pub const OP_ELEMENT: u32 = 13;
pub const OP_EQUIPMENT: u32 = 14;

/// Paste in, estate out: the on-ramp opcode. Takes `14`'s pasted text, runs
/// ingest and the weld, and replaces the held estate with what it understood.
///
/// The host supplies the clock and the entropy **in the frame**, because the
/// module has none of either and must not acquire either: `wasmbin`'s import
/// allowlist is empty and this opcode does not grow it. That is not a
/// workaround — it is `fathom-weld`'s own `Manifest` contract (invariant 9),
/// which exists precisely so the weld cannot read a clock.
pub const OP_PASTE: u32 = 15;

/// Add one piece of equipment by hand: no config, no paste, no parser.
///
/// This is the **second door into the estate**, and the first one that does not
/// destroy what is already there. Every write before it — `OP_ESTATE_DEMO` and
/// `OP_PASTE` alike — installs a fresh `Graph` over whatever was held. This one
/// mutates in place, and creates an estate only when none exists, so a person
/// can start from an empty page and build.
///
/// It carries the same 24-byte host clock-and-entropy prefix `OP_PASTE` does,
/// for the same reason: the module has no clock and no RNG and must acquire
/// neither (`wasmbin::IMPORT_ALLOWLIST` is empty and stays empty). Hand entry
/// is not a special case of that rule; it is the same rule.
///
/// The provenance it writes is `Origin::Hand` — the first variant of the enum,
/// present since the beginning and until now produced nowhere a user could
/// reach. What a hand-entered field is *worth* is therefore recorded honestly
/// and is legible everywhere a parsed one is.
pub const OP_EQUIP_ADD: u32 = 16;

/// Correct one field of one element.
///
/// `52` §3.7 gives the inventory the contract *"Lets you change | Field values,
/// in place, in the cell"*, and until this opcode nothing could change a stored
/// value at all: a hostname that parsed but was wrong was permanent.
///
/// It is a **supersession, not an erasure**. `Graph::set_field_boxed` archives
/// the replaced slot and the store fills `supersedes` from the value that was
/// there, so a correction is recorded as one assertion replacing another and
/// both remain in the history. That is what lets an estate answer *"who said
/// this, and what did it say before"* rather than only *"what does it say"*.
pub const OP_FIELD_SET: u32 = 17;

/// Remove an element — a device added in error, a box that was decommissioned.
///
/// `Graph::tombstone` is the only removal this store has, and it is not a
/// delete: the element stays, marked absent from a moment, and its subtree goes
/// with it. So removing a device takes its chassis, which is right — a chassis
/// with no device is not a fact anyone asserted.
///
/// Nothing is ever hard-deleted, because an estate of record that can forget
/// silently is not a record. What this gives the operator is *"this is no longer
/// true"*, which is a different and more honest claim than *"this never was"*.
pub const OP_ELEMENT_REMOVE: u32 = 18;

/// The diagram: every live node as a positioned box, every live edge as a
/// routed line.
///
/// Layout runs HERE and not in the page — `41` §750, because it must be
/// deterministic (invariant 9), because the CLI's SVG export shares it, and
/// because `23` §6.5 already classes diagram layout as a deterministic
/// non-model task. The page receives coordinates and draws them; it computes no
/// geometry.
pub const OP_DIAGRAM: u32 = 19;

/// Hand the statement dictionary in.
///
/// The dictionary used to be `include_str!`'d into this module — 29 670 bytes
/// of YAML in the data section, against `44` §5.2's 900 000-byte ceiling, with
/// every further platform costing its own. It is corpus data, and corpus data
/// already has a door: `OP_INIT` has carried commands, explainers and rules in
/// from the page since WO-07. This is that door, used a second time, and
/// `crate::dictframe` documents the frame.
///
/// **20, not 19.** 19 is `OP_DIAGRAM`'s, taken concurrently in another branch.
/// An opcode is stable forever and a collision is worse than a gap
/// (41 §3.7: *"a new call is a new opcode, never a changed one"*), so this
/// takes the next free number rather than the next one up.
pub const OP_DICT: u32 = 20;

/// Put a box somewhere, or put it back under computed layout.
///
/// The owner asked for this three times — *"drag a device"*, *"add into
/// inventory by just drag and drop"*, *"didn't we agree we were gonna have a
/// drag and drop system?"* — and each time the answer was that there was nowhere
/// in `schema/` to store where a box sits. ADR-0035 is that decision made: **a
/// hand-placed position is graph data**, a `LayoutPin` contained by the element,
/// with `Origin::Hand` provenance like every other thing a person asserted.
///
/// It is therefore an op like any other, and that is the whole point. A position
/// kept beside the op log — in `localStorage`, in a view preference, in
/// side-state — would not survive an export, would not reach a colleague, and is
/// exactly the *"state written beside the op log"* that `75` §2.4 forbids because
/// it forecloses real-time collaboration. A position kept **in** the log is one
/// more op a CRDT converges.
///
/// It carries the same 24-byte host clock-and-entropy prefix every writing
/// opcode does, for the same reason: the module has no clock and no RNG and must
/// acquire neither (`wasmbin::IMPORT_ALLOWLIST` is empty and stays empty).
pub const OP_PLACE: u32 = 21;
/// Put one chassis in one rack, at one unit (ADR-0036).
///
/// **This is the only input a rack elevation can have today, and that is a
/// fact about the world rather than a gap in the dictionary.** No Junos
/// statement — none this project has established on any platform — says which
/// rack a box stands in or at what height. So physical placement is asserted
/// by a person or it does not exist, which makes this opcode a sibling of
/// `OP_EQUIP_ADD` rather than anything downstream of `OP_PASTE`, and makes
/// `Origin::Hand` the only provenance it can write.
///
/// The rack is found-or-created by label, which is not a shortcut: `Rack`'s
/// tier-1 identity tuple is `[owner(Premises), label]`, so matching an existing
/// rack by its label is the schema's own declared identity being used for what
/// identity is for. An engineer says "node0 is in R12 at U5"; they do not
/// create a frame and then fill it.
pub const OP_RACK_PLACE: u32 = 22;

/// Draw a link between two boxes by hand, or cut one.
///
/// **This is the opcode that makes a hand-built estate a network.** Before it,
/// the five write opcodes could add a device, correct a field, remove an
/// element, place a box and rack a chassis — and not one of them created an
/// EDGE. So a lab built by hand was a pile of unconnected boxes, and a diagram
/// of unconnected boxes is not a network diagram. `52` §3.6 has stated the
/// diagram's job as *"add a device, draw a link, draw a tunnel, drag for
/// layout"* since it was written; three of those four existed.
///
/// # Which edge, and why the module decides
///
/// `schema/` declares 84 edge kinds and a person pointing at two boxes is not
/// going to pick from 84. `fathom_weld::hand_link_candidates` narrows that to
/// the reference edges the schema admits between those two kinds, computed from
/// the generated tables and never from a hand-written list (ADR-0008). **When
/// exactly one is legal this opcode does not ask** — the schema has already
/// decided, and a menu of one is a question with no content. When several are,
/// it writes nothing and hands the candidates back for the page to offer,
/// because guessing writes a false fact into an estate of record. When none is,
/// it says so plainly, naming both kinds.
///
/// # Why the kind travels as a name
///
/// A hand-drawn link is journalled and an exported journal outlives the build
/// that wrote it. An index into `EdgeKind::ALL` is a number whose meaning moves
/// the next time `schema/` declares an edge; `"PeersWith"` is not, and it reads
/// as itself in the file an operator keeps.
///
/// It carries the same 24-byte host clock-and-entropy prefix every writing
/// opcode does, for the same reason: the module has no clock and no RNG and
/// must acquire neither (`wasmbin::IMPORT_ALLOWLIST` is empty and stays empty).
pub const OP_LINK: u32 = 24;

/// Read one rack's elevation — the frame, its capacity, and every box in it.
///
/// Returns numbers, not geometry. The page turns `position_u` into a `y`,
/// because that is one multiply and page bytes are artifact bytes while this
/// module is measured against `44` §5.2's ceiling.
pub const OP_RACK_ELEVATION: u32 = 23;

/// What the estate does not know yet.
///
/// The findings view's first real job (`57` §13.5 consequence 3): every field
/// `schema/schema.yaml` declares `card: "1"` against every live element that
/// has no value under it. Read-only, no clock, no entropy — it asserts
/// nothing, so it carries none of the 24-byte prefix the writing opcodes do.
///
/// # Why it is an opcode and not a page-side walk
///
/// `57` §14.1 files this as pile A, *"page-side, no module bytes"*, and that
/// classification does not survive contact with the two questions the view
/// has to ask. "Which fields are required" lives in the `card:` column and
/// reaches a reader only through `fathom-schemagen`'s generated tables
/// (ADR-0008); "which of them has no stored value" is
/// `Graph::presence`'s three-state answer, and the page has no graph — it has
/// the strings of whatever it last asked about. A page-side version would
/// need a copy of the schema in JavaScript and one `OP_ELEMENT` per element,
/// which is the exact defect `protocol::FACE_RACK` was written to stop.
///
/// So it costs module bytes, and `47`'s ceiling is the reason that is worth
/// stating out loud rather than absorbing quietly.
pub const OP_FINDINGS: u32 = 25;

/// Inside one box — the zoom ladder's fourth rung (`57` §7).
///
/// Takes a `Device` display id as raw UTF-8, like every other node-addressed
/// face, and returns the four bands `fathom_inventory::inside` projects: the
/// ways in and out, the zones, the policy sets with their policies **in the
/// order the device reads them**, and the routing instances and tunnels.
///
/// Read-only. No clock, no entropy, no 24-byte prefix.
///
/// # Why an opcode, when `57` §14.1 filed rung 4 as page-side
///
/// The same answer `OP_FINDINGS` gives one paragraph up, and for a sharper
/// reason. This rung is eight graph walks — `HasInterface`, `HasUnit`,
/// `HasAddress`, `HasZone`, `ZoneMember`, `HasPolicySet`, `HasPolicy`,
/// `HasRoutingInstance` and their two siblings — plus a sort on
/// `SecurityPolicy.ordinal` whose correctness is the whole feature. The page
/// holds strings, not a graph; a page-side version would be one `OP_ELEMENT`
/// per element and a first-match ordering computed in JavaScript.
///
/// **`57` §14.1's "page-side and therefore free" was a byte-ceiling argument
/// and the ceiling was retired on 2026-08-21 (`49` §1).** What survives it is
/// ADR-0019's rule, which points the other way: views are pure functions of
/// typed data, and every join and count happens in Rust.
pub const OP_INSIDE: u32 = 26;

/// Draw a cable between two ports by hand, or cut one (ADR-0038).
///
/// **Not `OP_LINK` one rung down.** `OP_LINK` chooses among reference edges
/// the schema already admits between two live boxes; a cable is a THIRD node
/// — `Cable`, with two `Terminates` edges out of it — so this opcode mints a
/// node and up to two edges in one batch, the same shape `OP_EQUIP_ADD` uses
/// for a device and its chassis, never a call into
/// `fathom_weld::hand_link_candidates`. The only reference edge the schema
/// admits directly between two `PhysicalPort`s is `PassThrough` — *"these two
/// holes are the same hole"*, the ODF pass-through fact — and routing this
/// gesture through `OP_LINK`'s one-candidate rule would silently write that
/// instead of a cable.
///
/// # Ports are minted by the gesture (D1, D5)
///
/// A hand-added box has a `Chassis` and no ports; a pasted box has neither.
/// So an end may name an existing port, or name a box and mint one — chassis
/// included, silently, when the box has none — because refusing to cable a
/// box with no port complement would refuse most of the estate.
///
/// # Why "unknown" is a one-ended cable and not a fourth kind
///
/// `Terminates` is `out: "0..2"`. An operator who knows a wire leaves a
/// device and does not know where it goes has a real, incomplete fact, and
/// the schema already has a shape for one: `Cable` with one `Terminates`
/// edge. Inventing a placeholder far end would assert a port that does not
/// exist; refusing would lose the fact the operator has.
///
/// # `virtual` is never offered
///
/// `Cable.media` declares a `virtual` variant for a plant that legitimately
/// has one — a pasted or imported estate may carry it — but no hand gesture
/// through this opcode ever writes it. *"No cable, these two just talk"* is
/// `OP_LINK`'s sentence, not this one's.
///
/// It carries the same 24-byte host clock-and-entropy prefix every writing
/// opcode does, for the same reason: the module has no clock and no RNG and
/// must acquire neither (`wasmbin::IMPORT_ALLOWLIST` is empty and stays
/// empty).
pub const OP_CABLE: u32 = 27;

/// The plain face in, the held estate out (ADR-0052 §4).
///
/// Request: `fathom_workspace::read_plain`'s whole input, verbatim — no host
/// clock or entropy prefix, because loading writes no new provenance. Every
/// id and every record in the file is already stamped with the moment it was
/// minted; the module invents nothing.
///
/// **REPLACES the held estate**, the same contract `OP_PASTE`'s own doc
/// states for a fresh design: opening a file is not merging one.
pub const OP_LOAD_PLAIN: u32 = 28;
/// The held estate out as the plain face (ADR-0052 §4).
///
/// Request: empty. Reply, on success, is the RAW BYTES `fathom_workspace::write_plain`
/// produces — not a `KIND_FACE_ROW` reply, because the whole point of this
/// door is that the module never reimplements the weld in JavaScript, and a
/// wrapped reply would ask the page to unwrap what it is only handing to a
/// download. A refusal is the ordinary typed error record (`ERR_PLAIN_REFUSED`
/// or `ERR_NOT_INITIALISED`), which starts `FDLT` and so is never mistaken for
/// the plain face's own `fathom-plain 1` first line.
pub const OP_EXPORT_PLAIN: u32 = 29;
/// Paste a config under a device the operator has already placed
/// (ADR-0052 §4) — the third door, beside `OP_PASTE` (a fresh device) and
/// `OP_EQUIP_ADD` (no config at all).
///
/// Frame — the same 25-byte clock/entropy/confirm prefix `OP_PASTE` carries
/// (confirm rides along for wire symmetry and is UNUSED: choosing the device
/// to paste under is already ADR-0010's human answer, so there is nothing
/// left to ask), then a 2-byte little-endian device-id length, then the
/// display id, then the pasted text to the end.
///
/// Every field the config states lands on the CHOSEN device as a
/// supersession — `fathom_weld::apply_into_device`, beside
/// `apply_new_device` — never on a freshly minted one.
pub const OP_PASTE_INTO: u32 = 30;

/// The gate alone, for a pasted note (ADR-0053 §6). Request: raw pasted
/// bytes, verbatim, no host clock or entropy prefix — this door writes
/// nothing to the graph and mints no provenance, so it needs neither.
///
/// Runs `fathom_ingest::redact_only`: frame, lex, shape, **the gate**, and
/// stops there. The reply is one [`protocol::FACE_CAPTURE`] row holding the
/// gated text and the [`protocol::FACE_DROP`] rows naming what the gate
/// destroyed — the same two faces `OP_PASTE`'s own reply already carries, so
/// the page reads a pasted note's redactions exactly the way it reads a
/// pasted config's. The caller writes the returned text into the `Note`
/// itself; this opcode never touches `self.estate`.
///
/// Refuses with [`protocol::ERR_NO_DICTIONARY`] before it reads a byte if
/// `OP_DICT` has not yet handed in the set-form dictionary the gate's
/// statement path needs — the same refusal `OP_PASTE` gives for the same
/// reason.
pub const OP_REDACT_TEXT: u32 = 31;

/// Standing checks over the held estate (ADR-0061 §5). No request bytes. Reply: one
/// `FACE_CHECK_HEAD` (counts), then one `FACE_CHECK` per finding, most severe first.
/// Incremental: only rules whose read set a new batch touched run again. Not initialised
/// is `ERR_NOT_INITIALISED`, never "no problems".
pub const OP_CHECKS: u32 = 32;

/// Dry-run a gesture, change nothing: the refusals it would cause, as `FACE_CHECK` rows
/// (none = go ahead). Frame: `kind u8`; `0` cable = near end spec, far end spec (as
/// `OP_CABLE`), media (`len u8` + token, empty = unset); `1` field edit = key `u32`,
/// display-id length `u16`, id, value to the end. A frame that does not parse or names
/// nothing live answers with no rows: the write refuses those itself.
pub const OP_CHECK_GESTURE: u32 = 33;

/// Grow the held estate by the batches it has not seen, or say it cannot (ADR-0061 §5 made
/// checks incremental; this keeps the estate they read from in step without a reload).
///
/// Request: `fathom_workspace::write_delta`'s bytes. They hold a fragment of the plain face
/// (the new batches, the provenance they cite, the state of what they touched) and the id of the
/// batch the sender believes the module ends at. No host clock or entropy: nothing new is minted.
///
/// Reply on success: 8 raw bytes, the node count then the edge count of the held estate
/// (`u32` little-endian each, **live elements only**: a tombstoned one is not counted), which the
/// page checks against its own document's live counts: a count that differs is a document change
/// no batch told the module about, and the page loads the whole design. **Anything else is
/// `ERR_RESYNC` and the module is unchanged**: no estate; a frame over [`SYNC_FRAME_MAX`]; a
/// schema version other than the one the estate was loaded under; a base that is not the
/// module's last batch (`none` only for an empty estate); a frame that does not parse; a batch
/// the store refuses; a fragment that disagrees with its ops or holds an element, history or
/// provenance record no op names; or a result `OP_LOAD_PLAIN` would refuse. The page answers with
/// a full `OP_LOAD_PLAIN`. All batches apply or none do; the graph keeps its identity, so
/// `OP_CHECKS` re-runs only the rules the new batches touched.
pub const OP_SYNC: u32 = 34;

/// Trace one flow through the design (ADR-0061 item 9).
///
/// Request: UTF-8, three lines: the start (a device, port or interface unit's display id), the
/// end (a display id or an address), and the flow (`<ip protocol number> <port>`, or empty); and
/// optionally a fourth, the routing table picked on the Routing lens (`default` or a VRF's name,
/// empty for none; see `fathom_inventory::trace_in`). Reply:
/// face rows, `FACE_TR_HEAD` first, then each hop's `FACE_TR_HOP` followed by its
/// `FACE_TR_POL` rows; a walk that ended on a load balancer's virtual address then has, per pool
/// member, `FACE_TR_MEMBER` heads each followed by that walk's hops (ADR-0093). A trace that
/// stops short still replies; the head says why. No estate is
/// `ERR_NOT_INITIALISED`; a request that is not three or four lines is `ERR_BAD_FRAME`.
pub const OP_TRACE: u32 = 36;

/// The most bytes of request `OP_SYNC` reads (32 MiB), a generous ceiling, since an ordinary delta is
/// kilobytes. A bigger one is a reason to load the design whole.
pub const SYNC_FRAME_MAX: usize = 32 << 20;

/// What a maintenance plan's remaining steps would do, nothing changed (ADR-0061 round 7).
/// Request: the plan's display id. Reply: for each step still `planned`, in order, one
/// `FACE_PLAN_STEP` then one `FACE_CHECK` per finding that step ADDS to the one before it
/// (every severity; the same rows and Why? as `OP_CHECKS`). Steps run in order on a scratch
/// copy through the same writes the canvas uses, so a step that cannot apply says why and the
/// later ones still run. An id that is not a live plan answers with no rows.
pub const OP_PLAN_PREVIEW: u32 = 35;

/// The password vault's key derivation (ADR-0043 §6, ADR-0071): Argon2id over the person's
/// passphrase with the 128-bit vault key as Argon2's SECRET input, so the two are combined in
/// the derivation rather than being two ways in. The browser has no Argon2 of its own
/// (WebCrypto offers PBKDF2 only), and the redaction gate's rule that security code stays in
/// Rust applies here too, so it runs in this module.
///
/// Request: `u32_le(m_cost_kib) ‖ u32_le(t_cost) ‖ u32_le(p_cost) ‖ LP(passphrase) ‖ LP(salt)
/// ‖ LP(secret)`, `LP(x) = u32_le(len(x)) ‖ x`. Reply: one `FACE_VAULT_KEY` row, the 32-byte
/// output as 64 lowercase hex characters. Parameters outside [`vaultkdf::BOUNDS`] are
/// `ERR_BAD_FRAME`, so a hostile caller cannot ask for gigabytes. Needs no estate, writes
/// nothing, keeps nothing: the passphrase lives only for the call.
pub const OP_VAULT_KDF: u32 = 37;

/// Work that lands on the same devices (sign-off r105), read by `fathom_inventory::plan_clashes`
/// and `running_on`. Request: one mode byte, then a display id. Mode 0, a plan: one
/// `FACE_CLASH_HEAD` (a free window for the plan, or two empty strings), then for each clash a
/// `FACE_CLASH` followed by its `FACE_CLASH_WHO`. Mode 1, a device: one `FACE_RUNNING` per plan in
/// Do whose steps touch it. Mode 2 is mode 0 with what open orders hold (ADR-0084 decision 18)
/// after the plan id, each on its own line as `device id TAB port id` (the port may be empty):
/// after the plan's clashes, one `FACE_CLASH` of kind `order` and an empty `FACE_CLASH_WHO` for
/// each hold that lands on the plan's devices. An id that is not a live plan or device, or another
/// mode, answers with no rows. Never writes.
pub const OP_WORK_CLASHES: u32 = 38;

/// A Docker paste read (MOD-8): `docker ps --format json` lines or a compose file, in; the
/// containers, networks and published ports out, by `fathom_ingest::docker`. Request: the raw
/// UTF-8 text, no frame. Reply: one `FACE_DOCKER_HEAD` (source, then the counts of what the reader
/// destroyed unread), one `FACE_DOCKER_NETWORK` per network, one `FACE_DOCKER_CONTAINER` per
/// container, one `FACE_DOCKER_NOTE` per item left out or kept on an assumption. Needs no estate
/// and no dictionary, writes nothing, keeps nothing. Environment values, labels and commands are
/// never in the reply, not even their names; an input that is neither shape is `ERR_INGEST_REFUSED`.
pub const OP_DOCKER_READ: u32 = 39;

/// The guards (`fathom_workspace::guard_change`), run on a proposed change before it is sent:
/// the same function the server runs where it accepts one, so a rule exists once. Request: one
/// change document (`fathom-change 1`, as the server receives it after the schema prefix of
/// `POST .../changes`). Reply: one `FACE_GUARD` per refusal, every refusal and not the first, none
/// for a change no guard objects to. It is judged against the held estate (an empty design when
/// none is loaded). Writes nothing, keeps nothing; a document that does not read is `ERR_BAD_FRAME`.
pub const OP_GUARD_CHECK: u32 = 40;

/// Read a striped barcode (Code 128, Code 39, EAN-13, UPC-A) from one camera frame, for a browser
/// with no barcode reader of its own (VER-R, #400). Request: `u32_le(width) ‖ u32_le(height) ‖
/// layout u8 (0 grey, 1 RGBA) ‖ pixels`, at most 2048 a side and 2,000,000 pixels. Reply: no rows
/// when nothing was read, or one `FACE_BARCODE` row. A frame of the wrong size or shape is
/// `ERR_BAD_FRAME`. Needs no estate, writes nothing, keeps nothing: the frame lives only for the
/// call, and every loop and the work one frame may cost are bounded (`fathom-barcode`'s doc).
pub const OP_BARCODE: u32 = 41;

// There is deliberately no OP_RACK_LIST. A rack is inventory -- it has a
// label, a capacity and a count of what is in it -- so it is an `InvKind` and
// `OP_INV_ROWS` already lists it. A bespoke opcode would have been a second
// way to ask the same question, and it measured 1,663 bytes of module for the
// privilege.

thread_local! {
    static SHELL: RefCell<Shell> = RefCell::new(Shell::new());
    static REQ: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static REPLY: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Allocate `len` bytes of scratch for the caller to write a request into.
/// One scratch buffer exists; a second call replaces the first. Never traps.
#[allow(unsafe_code)] // #[no_mangle] only; no unsafe block. WO-07 §3 probe 5.
#[no_mangle]
pub extern "C" fn fathom_alloc(len: u32) -> u32 {
    REQ.with(|r| {
        let mut v = r.borrow_mut();
        v.clear();
        v.resize(len as usize, 0);
        v.as_ptr() as usize as u32
    })
}

/// Release the scratch buffer. `ptr`/`len` are accepted for 41 §3.7 signature
/// fidelity and ignored: there is exactly one scratch to free.
#[allow(unsafe_code)] // as above
#[no_mangle]
pub extern "C" fn fathom_free(_ptr: u32, _len: u32) {
    REQ.with(|r| *r.borrow_mut() = Vec::new());
}

/// The one data-plane entry point (41 §3.7). Returns
/// `(reply_ptr as u64) << 32 | reply_len as u64`; 0 means "no reply". The
/// reply lives in a module-owned arena valid until the next `fathom_call`.
/// A failure is a reply with `record_kind = 0`, never a trap (41 §3.9);
/// `req_ptr` must be the live scratch address and `req_len` within it, else
/// the reply is `ERR_BAD_FRAME`.
#[allow(unsafe_code)] // as above
#[no_mangle]
pub extern "C" fn fathom_call(op: u32, req_ptr: u32, req_len: u32) -> u64 {
    let req: Option<Vec<u8>> = REQ.with(|r| {
        let v = r.borrow();
        let live = v.as_ptr() as usize as u32;
        if req_ptr == live && (req_len as usize) <= v.len() {
            Some(v[..req_len as usize].to_vec())
        } else {
            None
        }
    });
    let reply = match req {
        None => protocol::encode_error(
            protocol::ERR_BAD_FRAME,
            "request pointer is not the live scratch buffer",
        ),
        Some(bytes) => SHELL.with(|s| s.borrow_mut().handle(op, &bytes)),
    };
    REPLY.with(|r| {
        let mut v = r.borrow_mut();
        *v = reply;
        if v.is_empty() {
            0
        } else {
            ((v.as_ptr() as usize as u64) << 32) | v.len() as u64
        }
    })
}
