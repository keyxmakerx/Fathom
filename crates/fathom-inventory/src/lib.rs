//! fathom-inventory: the inventory face's projections (`76` §7.2's S4 slice,
//! part one).
//!
//! **Every join, walk and count happens in this crate.** The JS in the browser
//! artifact renders the strings these functions return into the prototype's
//! markup and computes nothing — ADR-0019's *"Views are pure functions of
//! typed data"* made mechanically checkable, because the projections run under
//! native `cargo test` with no browser and the boundary stays one crossing per
//! user intention.
//!
//! Nothing here writes the graph except `demo_estate()`, and nothing here
//! reads a clock, draws entropy, or touches a network: the estate is
//! constructed in code with every ULID and timestamp pinned (invariant 9).
//!
//! `demo_estate()` is behind the off-by-default `demo-estate` feature and is
//! **not in the shipping module**: it is a development fixture and it was
//! costing 35,095 of `44` §5.2's 900,000 bytes. That ceiling was removed on
//! 2026-08-21 (`49` §1) and it was never the main reason: the paste sheet gives
//! a person a real estate in two seconds. See this crate's Cargo.toml for why
//! the feature is off by default and how the test targets still get it.

#![forbid(unsafe_code)]

mod author;
#[cfg(feature = "demo-estate")]
mod demo;
mod element;
mod equipment;
mod gaps;
mod inside;
mod inventory;
mod rack;
mod render;
mod trace;
mod work;

pub use author::{is_authorable, parse_into_slot, AuthorError};
#[cfg(feature = "demo-estate")]
pub use demo::demo_estate;
pub use element::{display_name, element_page, parse_display_id, role_word, ElementPage, FieldRow};
pub use equipment::{equipment_page, CabledPeer, EquipmentPage, IfaceRow, PortRow};
pub use gaps::{findings, EmptyKind, Findings, Gap, GapExample, EXAMPLES_PER_GAP};
pub use inside::{
    inside, Inside, PolicyRow, ProtoRow, RouteBand, SetBand, TunnelBand, Unit, Way, ZoneBand,
};
pub use inventory::{column_keys, columns, rows, InvKind, Row};
pub use rack::{elevation, rack_label, Elevation, Slot};
pub use render::field_text;
pub use trace::{trace, trace_in, Flow, Hop, MemberWalk, PolicyLine, Trace, NOT_RECORDED};
pub use work::{
    held_clashes, open_reach, plan_clashes, plan_span, running_on, window_is_zoned, window_span,
    window_text, Clash, ClashKind, Held, HeldClash, PlanClashes, Reach, Running, Span,
};
