//! **What an AI key is shown of a design** (ADR-0072 decision 6).
//!
//! A design reaches an AI as a *reading*: a purpose-built JSON document listing
//! the nodes and edges an allowlist names, each with only the fields the
//! allowlist names. It is built field by field from the stored graph. A kind,
//! an edge kind or a field nobody listed here does not leave, so a schema
//! release that adds a field adds nothing to what an AI sees until someone
//! lists it here on purpose.
//!
//! Three tiers, matching the key's ticks:
//!
//! * `layout`, always: places, racks, devices and their models, ports, cables,
//!   tags, interfaces by name, containers; maintenance plans and "It's down"
//!   issues with their steps (what, when, where each stands, what it touches);
//!   and spares on hand (ADR-0076): each store's name, each spare's sort, model,
//!   state, count and bin, and the levels kept.
//! * `addresses`: what pasted configs set and an AI needs to reason about a
//!   network: IP addresses, VLANs, logical units, interface descriptions, a
//!   device's management address and domain, overlay networks (a NetBird or
//!   Tailscale network and its members, MOD-4), Wi-Fi networks, public hostnames and
//!   DNS servers and zones (MOD-10 to MOD-12; never a passphrase), and the
//!   organisation's IP plan (`ai_ipam`, MOD-3).
//! * `notes`: shared notes, free-text labels and the notes fields on ports,
//!   cables and premises; what a plan's steps say before and after, what was
//!   typed while doing a plan or answering an issue, and where an issue pointed;
//!   a store's place and note, a spare's note, and the custom-field values on
//!   spares (prices and suppliers, r38-stock-how).
//!
//! **Never, at any tier:** history, provenance, the batch log, file contents,
//! serial numbers, street addresses and coordinates, contacts (who a spare is
//! lent to), RMA numbers, custom-field values on anything but a spare, who wrote
//! a plan or ran an issue, a plan step's stored edit, and every security, NAT,
//! IKE and IPsec kind ([`KEPT_FROM_AI`]). A tombstoned element is not shown.
//!
//! **Saying why something is missing** (MOD-1 and MOD-2, sign-off r-model-gaps). A reading's
//! `hidden` names the kinds the design holds that it left out, in three piles: kept from AI
//! apps on purpose, waiting on a level the key was not given, and not offered to AI apps yet.
//! An AI that reports a gap can then tell a policy from a missing tick from a missing feature.
//!
//! **Belt and braces on text.** Every string value that leaves is run through
//! the redaction gate's bare check (`fathom_ingest::redact::looks_like_credential_bare`),
//! the same check a cable correction's text passes. A value it flags is
//! replaced by `null` and counted in `withheld`, so a credential that reached a
//! note despite the save-time gate still does not reach an AI vendor.
//!
//! The graph type holds `Rc`s and is not `Send`: everything here is synchronous
//! and returns plain [`Json`], so no graph is held across an `.await`.

use std::collections::{BTreeMap, BTreeSet};

use fathom_canon::Json;
use fathom_graph::{EdgeSnap, FieldSnap, Graph, NodeSnap, Snapshot};
use fathom_ir::bag::FieldKey;
use fathom_ir::generated::ir_types::{
    AddressField, AggregateInterfaceField, CableField, CableRunField, CableTieField, CardField,
    ChassisField, ContainerField, ContainerNetworkField, DeviceField, DnsServerField, DnsZoneField,
    DocField, EdgeKind, ExternalPeerField, FieldValueField, FirmwareTargetField, FixedToField,
    ForwardsField, HostnameField, InterfaceField, IssueField, IssueStepField, LabelField,
    LbPoolField, LbPoolMemberField, LineEndField, LineField, LogicalUnitField,
    MaintenancePlanField, MountedInField, NodeKind, NoteField, OccupiesField, OverlayMemberField,
    OverlayNetworkField, PassiveNodeField, PhysicalPortField, PlanStepField, PowerSupplyField,
    PremisesField, PublishedPortField, RackField, RoutedViaField, SiteField, SitsOnField,
    StockItemField, StockLevelField, StoreField, SurfaceField, TagField, TerminatesField,
    VirtualServerField, VlanField, VlanMemberField, WifiNetworkField,
};

/// The three things a key may be allowed to see.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Layout,
    Addresses,
    Notes,
}

impl Tier {
    pub const ALL: [Tier; 3] = [Tier::Layout, Tier::Addresses, Tier::Notes];

    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Layout => "layout",
            Tier::Addresses => "addresses",
            Tier::Notes => "notes",
        }
    }

    pub fn parse(text: &str) -> Option<Tier> {
        Tier::ALL.into_iter().find(|t| t.as_str() == text)
    }
}

/// One allowlist row: a node kind and the fields of it a tier shows.
struct NodeRow {
    tier: Tier,
    kind: NodeKind,
    fields: &'static [(FieldKey, &'static str)],
}

/// One allowlist row for an edge kind.
struct EdgeRow {
    tier: Tier,
    kind: EdgeKind,
    fields: &'static [(FieldKey, &'static str)],
}

macro_rules! fields {
    ($ty:ident: $($variant:ident),* $(,)?) => {
        &[$(($ty::$variant.key(), $ty::$variant.name())),*]
    };
}

/// Every node kind and field an AI may be shown, by tier. A kind listed in a
/// higher tier with no layout row appears only at that tier.
const NODES: &[NodeRow] = &[
    // ---- layout ----
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Site,
        fields: fields!(SiteField: Name, Code),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Premises,
        fields: fields!(PremisesField: Label, Form),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Rack,
        fields: fields!(RackField: Label, HeightU, UnitNumbering, Row, Bay),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Surface,
        fields: fields!(SurfaceField: Label, Form, WidthMm, HeightMm),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Device,
        fields: fields!(DeviceField: Hostname, Platform, OsVersion, Role, FirmwareHold, FirmwareTarget),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Chassis,
        fields: fields!(ChassisField: MemberIndex, Model, Slots),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::PowerSupply,
        fields: fields!(PowerSupplyField: Slot, Model),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Card,
        fields: fields!(CardField: Slot, Name, Model),
    },
    // Spares on hand (ADR-0076). Never the serial, the RMA number or who it is lent to; never a
    // shipment's carrier or tracking number (ADR-0096). Its firmware version and scheme read as a
    // device's do (INV-4). Why it was written off, whether it was wiped and its condition are
    // fixed words and read where the state does (ADR-0110).
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Store,
        fields: fields!(StoreField: Name),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::StockItem,
        fields: fields!(
            StockItemField: Part, Model, Name, Count, State, Bin, Optic, Due, CameFrom, Version, Platform,
            OffReason, Wiped, Condition
        ),
    },
    // The version chosen for a model (ADR-0045). `image` (an id of a file the server holds) and its
    // SHA-256 are left out: the bare credential check withholds any 32-hex-or-longer token, so a
    // digest would never arrive, and the gate is not loosened for it.
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::FirmwareTarget,
        fields: fields!(FirmwareTargetField: Model, Version, Platform, Note),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::StockLevel,
        fields: fields!(StockLevelField: Model, AtLeast),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::ExternalPeer,
        fields: fields!(ExternalPeerField: Label, PlatformGuess),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::PhysicalPort,
        fields: fields!(PhysicalPortField: Label, Position, Connector, Service, Face, SpeedMax, Transceiver),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Cable,
        fields: fields!(CableField: Label, Assembly, Media, LengthM, Sheath, NeedsFinishing),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::CableRun,
        fields: fields!(CableRunField: Form, Side, Label),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::CableTie,
        fields: fields!(CableTieField: At),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::PassiveNode,
        fields: fields!(PassiveNodeField: Label, Form, SplitRatio, Model, Slots),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Interface,
        fields: fields!(InterfaceField: Name, Form, AdminUp, Speed),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::AggregateInterface,
        fields: fields!(AggregateInterfaceField: Name, AdminUp, LinkSpeed, MinimumLinks),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Container,
        fields: fields!(ContainerField: Name),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::ContainerNetwork,
        fields: fields!(ContainerNetworkField: Name, Driver),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::PublishedPort,
        fields: fields!(PublishedPortField: Protocol, ContainerPort, HostPort),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Tag,
        fields: fields!(TagField: Name),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Line,
        fields: fields!(LineField: Label),
    },
    // A load balancer's virtual servers and pools (ADR-0093): their shape at layout, every
    // address at addresses. A SNAT pool is a NatPool, kept from AI with the rest of NAT.
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::VirtualServer,
        fields: fields!(VirtualServerField: Name, Port, Protocol, Enabled),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::LbPool,
        fields: fields!(LbPoolField: Name),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::LbPoolMember,
        fields: fields!(LbPoolMemberField: Port),
    },
    // ---- addresses, VLANs and what configs set ----
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::VirtualServer,
        fields: fields!(VirtualServerField: Destination, SourceTranslation),
    },
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::LbPoolMember,
        fields: fields!(LbPoolMemberField: Address),
    },
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::Device,
        fields: fields!(DeviceField: DomainName, ManagementAddress),
    },
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::Interface,
        fields: fields!(InterfaceField: Description, Mtu, Duplex, VlanTagging),
    },
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::AggregateInterface,
        fields: fields!(AggregateInterfaceField: Description, LacpMode, Mtu),
    },
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::LogicalUnit,
        fields: fields!(LogicalUnitField: Index, Description, VlanId, Families, AdminUp),
    },
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::Address,
        fields: fields!(AddressField: Value, Family, IsPrimary),
    },
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::Vlan,
        fields: fields!(VlanField: VlanId, Name, Description),
    },
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::ContainerNetwork,
        fields: fields!(ContainerNetworkField: Subnet, Gateway),
    },
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::PublishedPort,
        fields: fields!(PublishedPortField: HostAddress),
    },
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::PhysicalPort,
        fields: fields!(PhysicalPortField: Mac),
    },
    // A VPN and its members (MOD-4, sign-off r-model-gaps, 2026-12-09). The schema forbids it
    // ever holding a key, token or preshared secret; security policy, NAT and IPsec stay hidden.
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::OverlayNetwork,
        fields: fields!(OverlayNetworkField: Name, Provider, Range),
    },
    // Wi-Fi networks, public hostnames and DNS (MOD-10 to MOD-12, schema 0.47), beside the
    // VLANs and overlay networks. WifiNetwork has no passphrase field and may never gain one
    // (ADR-0042): a test holds that. A hostname is text and is never resolved.
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::WifiNetwork,
        fields: fields!(WifiNetworkField: Ssid, Bands, VlanId, Security, Hidden),
    },
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::Hostname,
        fields: fields!(HostnameField: Name, Public),
    },
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::DnsServer,
        fields: fields!(DnsServerField: Software, Role, Forwarders),
    },
    NodeRow {
        tier: Tier::Addresses,
        kind: NodeKind::DnsZone,
        fields: fields!(DnsZoneField: Name),
    },
    // ---- layout: maintenance plans and "It's down" issues (ADR-0061) ----
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::MaintenancePlan,
        fields: fields!(MaintenancePlanField: Title, WindowStart, WindowEnd, Stage, Outcome, Checks),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::PlanStep,
        fields: fields!(PlanStepField: Ordinal, Kind, Targets, Change, State, DoneAt, IfWhen, BranchOf, IfTaken, Issue),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::Issue,
        fields: fields!(IssueField: Title, Device, OpenedAt, Stage, Plan, Step, Due),
    },
    NodeRow {
        tier: Tier::Layout,
        kind: NodeKind::IssueStep,
        fields: fields!(IssueStepField: Ordinal, Topic, Question, Targets, Answer, AnsweredAt),
    },
    // ---- notes ----
    // A doc (a runbook, an incident write-up, a device page): its title and text are typed
    // prose, so a key reads and drafts them at notes. A view link never carries one
    // ([`public_snapshot`]). `DocFile` stays kept from AI, and `DocLink` is not offered.
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::Doc,
        fields: fields!(DocField: Title, Body, How, Model, Kind),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::Store,
        fields: fields!(StoreField: Place, Note),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::StockItem,
        fields: fields!(StockItemField: Note, Ticket),
    },
    // Only a spare's custom-field values: [`reading`] drops any other owner's.
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::FieldValue,
        fields: fields!(FieldValueField: Definition, Value),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::MaintenancePlan,
        fields: fields!(MaintenancePlanField: Record, ReleaseNotes, Ticket),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::PlanStep,
        fields: fields!(PlanStepField: Before, After, Note),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::Issue,
        fields: fields!(IssueField: Outcome, Ticket),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::IssueStep,
        fields: fields!(IssueStepField: Detail, Note),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::Note,
        fields: fields!(NoteField: Text),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::OverlayNetwork,
        fields: fields!(OverlayNetworkField: Note),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::WifiNetwork,
        fields: fields!(WifiNetworkField: Note),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::Hostname,
        fields: fields!(HostnameField: Note),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::DnsServer,
        fields: fields!(DnsServerField: Note),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::DnsZone,
        fields: fields!(DnsZoneField: Note),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::Label,
        fields: fields!(LabelField: Text),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::PhysicalPort,
        fields: fields!(PhysicalPortField: Notes),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::Cable,
        fields: fields!(CableField: Notes),
    },
    NodeRow {
        tier: Tier::Notes,
        kind: NodeKind::Premises,
        fields: fields!(PremisesField: Notes),
    },
];

const NO_FIELDS: &[(FieldKey, &str)] = &[];

/// Every edge kind an AI may be shown, by tier. An edge leaves only when both
/// its ends do.
const EDGES: &[EdgeRow] = &[
    // ---- layout: a plan's and an issue's steps ----
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasStep,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasIssueStep,
        fields: NO_FIELDS,
    },
    // ---- layout: containment, placement and cabling ----
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasPremises,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::AtPremises,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::AtLocation,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasRack,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasSurface,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasDevice,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasChassis,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasExternalPeer,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasPassiveNode,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasPort,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasCable,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasInterface,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::MemberOfAggregate,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::MountedIn,
        fields: fields!(MountedInField: PositionU, HeightU, Face),
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::FittedIn,
        fields: NO_FIELDS,
    },
    // A card in its slot, and the ports on it (ADR-0073).
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasCard,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::OnCard,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::SitsOn,
        fields: fields!(SitsOnField: Slot, XMm, YMm),
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::FixedTo,
        fields: fields!(FixedToField: XMm, YMm),
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::Terminates,
        fields: fields!(TerminatesField: End, Lane),
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::Occupies,
        fields: fields!(OccupiesField: Lane),
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::PassThrough,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasCableRun,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasCableTie,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::Ties,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasTag,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::TaggedWith,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasContainer,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasContainerNetwork,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasPublishedPort,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasLine,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::LineEnd,
        fields: fields!(LineEndField: End),
    },
    // ---- layout: a load balancer's virtual servers and pools (ADR-0093) ----
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasVirtualServer,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasLbPool,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::HasPoolMember,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::UsesPool,
        fields: NO_FIELDS,
    },
    // ---- addresses ----
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::HasUnit,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::HasAddress,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::HasVlan,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::VlanMember,
        fields: fields!(VlanMemberField: Mode),
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::AttachedTo,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::HasOverlay,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::OverlayMember,
        fields: fields!(OverlayMemberField: Address, ExitNode, Routes),
    },
    // MOD-10 to MOD-12 (schema 0.47): who broadcasts a Wi-Fi network, what answers a name and
    // what sits in front of it, and which DNS server answers and forwards for what.
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::HasWifiNetwork,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::Broadcasts,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::HasHostname,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::ServedBy,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::RoutedVia,
        fields: fields!(RoutedViaField: Tls),
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::HasDnsServer,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::HasDnsZone,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::Serves,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Addresses,
        kind: EdgeKind::Forwards,
        fields: fields!(ForwardsField: Domain),
    },
    EdgeRow {
        tier: Tier::Layout,
        kind: EdgeKind::InStore,
        fields: NO_FIELDS,
    },
    // ---- notes ----
    EdgeRow {
        tier: Tier::Notes,
        kind: EdgeKind::HasFieldValue,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Notes,
        kind: EdgeKind::HasNote,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Notes,
        kind: EdgeKind::DocOn,
        fields: NO_FIELDS,
    },
    EdgeRow {
        tier: Tier::Notes,
        kind: EdgeKind::HasLabel,
        fields: NO_FIELDS,
    },
];

/// What [`reading`] hands back besides the document.
pub struct Reading {
    pub document: Json,
    /// String values the credential check replaced with `null`.
    pub withheld: usize,
}

/// Whether a node field is one an AI reading at `Layout` and `Addresses` may show: the vetted
/// list log shipping's `values` level also sends from (sign-off d49). Notes, serial numbers,
/// street addresses, contacts and every kind kept from AI are not on it.
pub(crate) fn layout_or_address_field(kind: NodeKind, key: FieldKey) -> bool {
    NODES
        .iter()
        .filter(|r| matches!(r.tier, Tier::Layout | Tier::Addresses) && r.kind == kind)
        .any(|r| r.fields.iter().any(|(k, _)| *k == key))
}

fn allowed_nodes(tiers: &BTreeSet<Tier>) -> BTreeMap<NodeKind, BTreeMap<FieldKey, &'static str>> {
    let mut out: BTreeMap<NodeKind, BTreeMap<FieldKey, &'static str>> = BTreeMap::new();
    for row in NODES.iter().filter(|r| tiers.contains(&r.tier)) {
        let entry = out.entry(row.kind).or_default();
        for (key, name) in row.fields {
            entry.insert(*key, name);
        }
    }
    out
}

fn allowed_edges(tiers: &BTreeSet<Tier>) -> BTreeMap<EdgeKind, BTreeMap<FieldKey, &'static str>> {
    let mut out: BTreeMap<EdgeKind, BTreeMap<FieldKey, &'static str>> = BTreeMap::new();
    for row in EDGES.iter().filter(|r| tiers.contains(&r.tier)) {
        let entry = out.entry(row.kind).or_default();
        for (key, name) in row.fields {
            entry.insert(*key, name);
        }
    }
    out
}

/// The tiers an AI change may set fields at (ADR-0077 decision 4): the key's own. Step 2 of
/// the build held addresses back until the sweep had looked at what a changed address can
/// break; the sweep was done on 27 October 2026, and MOD-6 (sign-off r-model-gaps,
/// 2026-12-09) needs an AI to offer a VLAN membership or an address back as a proposal. A
/// person still accepts every one, and the work levels still apply.
fn settable_tiers(tiers: &BTreeSet<Tier>) -> BTreeSet<Tier> {
    let mut out = tiers.clone();
    out.insert(Tier::Layout);
    out
}

/// Kinds Fathom keeps from AI apps **on purpose**, at every tier and whatever a key says:
/// firewall policy, NAT, IKE and IPsec (what an attacker most wants mapped), captured device
/// output and attached files (they carry what the redaction gate has not seen), and a
/// device's system settings (users, name servers, login banners). A test holds every
/// allowlist row off these, and a refusal names them as a policy, not a missing tick (MOD-2).
pub const KEPT_FROM_AI: &[NodeKind] = &[
    NodeKind::SecurityPolicy,
    NodeKind::PolicySet,
    NodeKind::Zone,
    NodeKind::NatRule,
    NodeKind::NatRuleSet,
    NodeKind::NatPool,
    NodeKind::IkeGateway,
    NodeKind::IkePolicy,
    NodeKind::IkeProposal,
    NodeKind::IpsecPolicy,
    NodeKind::IpsecProposal,
    NodeKind::IpsecVpn,
    NodeKind::Capture,
    NodeKind::DocFile,
    NodeKind::SystemSettings,
];

/// The words a refusal or a reading gives for a kind kept on purpose.
pub const KEPT_WHY: &str = "kept from AI apps on purpose: firewall policy, NAT, IKE and IPsec, \
    captured device output, attached files and system settings never reach an AI, at any \
    access level";

/// The IP plan's kinds an addresses-level key reads through `read_ip_plan` (MOD-3). They live
/// in the organisation's IP plan store, never in a design, so they have no allowlist row here.
pub const IP_PLAN_KINDS: &[NodeKind] = &[
    NodeKind::IpamVrf,
    NodeKind::IpamPrefix,
    NodeKind::IpamRange,
    NodeKind::IpamAddress,
    NodeKind::IpamReservation,
    NodeKind::IpamVlanGroup,
    NodeKind::IpamVlan,
    NodeKind::IpamAsnRange,
    NodeKind::IpamAsn,
];

/// What each level opens, in words a person and an AI both read (MOD-1). The key form in
/// Settings › AI apps says the same under each tick (`client/src/components/ai/parts.tsx`, `TIER_OPENS`).
pub fn tier_opens(tier: Tier) -> &'static str {
    match tier {
        Tier::Layout => {
            "places, racks, devices and their cards, power supplies and optics, ports, cables, \
             tags, interfaces by name, containers, a load balancer's virtual servers and pools \
             without their addresses, maintenance plans, issues, spares and the firmware chosen for each model"
        }
        Tier::Addresses => {
            "VLANs and VLAN membership, interface addresses and logical units, management \
             addresses and domains, virtual addresses and pool member addresses, overlay networks such as NetBird or Tailscale and their \
             members, Wi-Fi networks (the name, bands, VLAN and security mode, never a \
             passphrase), public hostnames, DNS servers and zones, and the IP plan (prefixes, ranges, addresses, reservations, VRFs, VLAN \
             groups and ASNs)"
        }
        Tier::Notes => {
            "shared notes, free-text labels, the notes on ports, cables, premises, overlay \
             networks, Wi-Fi networks, hostnames and DNS, what a plan's steps say, docs (runbooks and device pages), and a spare's price and supplier"
        }
    }
}

/// The lowest tier whose reading shows nodes of `kind`, or `None` if none does.
pub fn needed_tier_node(kind: NodeKind) -> Option<Tier> {
    NODES
        .iter()
        .filter(|r| r.kind == kind)
        .map(|r| r.tier)
        .min()
}

/// The lowest tier whose reading shows edges of `kind`, or `None` if none does.
pub fn needed_tier_edge(kind: EdgeKind) -> Option<Tier> {
    EDGES
        .iter()
        .filter(|r| r.kind == kind)
        .map(|r| r.tier)
        .min()
}

/// Why a reading left a kind out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hidden {
    /// On [`KEPT_FROM_AI`]: a policy no key changes.
    OnPurpose,
    /// Shown at a level this key was not given.
    NeedsLevel(Tier),
    /// On no list yet: a kind nobody has offered to AI apps.
    NotOffered,
}

/// Why a reading at `tiers` leaves out nodes of `kind`, or `None` when it shows them.
pub fn why_hidden(kind: NodeKind, tiers: &BTreeSet<Tier>) -> Option<Hidden> {
    if KEPT_FROM_AI.contains(&kind) {
        return Some(Hidden::OnPurpose);
    }
    if shows_node_kind(tiers, kind) {
        return None;
    }
    Some(match needed_tier_node(kind) {
        Some(t) => Hidden::NeedsLevel(t),
        None => Hidden::NotOffered,
    })
}

/// [`why_hidden`] for an edge kind: kept on purpose when either end is.
pub fn why_hidden_edge(kind: EdgeKind, tiers: &BTreeSet<Tier>) -> Option<Hidden> {
    let kept =
        |ends: &[NodeKind]| !ends.is_empty() && ends.iter().all(|k| KEPT_FROM_AI.contains(k));
    if kept(kind.from_kinds()) || kept(kind.to_kinds()) {
        return Some(Hidden::OnPurpose);
    }
    if shows_edge_kind(tiers, kind) {
        return None;
    }
    Some(match needed_tier_edge(kind) {
        Some(t) => Hidden::NeedsLevel(t),
        None => Hidden::NotOffered,
    })
}

/// The sentence a refused add gives, by why the kind is hidden (MOD-2).
pub fn refusal_words(kind_name: &str, why: Option<Hidden>) -> String {
    match why {
        Some(Hidden::OnPurpose) => format!(
            "adds a {kind_name}, which Fathom keeps from AI apps on purpose; no access level \
             opens it, so describe it in an idea's steps instead"
        ),
        Some(Hidden::NeedsLevel(t)) => format!(
            "adds a {kind_name}, which needs the {} access level; this connection was not \
             given it (whoami lists what each level opens)",
            t.as_str()
        ),
        Some(Hidden::NotOffered) => format!(
            "adds a {kind_name}, which Fathom does not offer to AI apps yet; describe it in an \
             idea's steps instead"
        ),
        None => format!("adds a {kind_name}, which this connection may not add"),
    }
}

/// whoami's `levels` (MOD-1): each level, whether this connection has it, what it opens, and
/// for one it lacks whether the organisation would allow it. `org_allows` says whether the
/// organisation's ceiling lets a key have a level.
pub fn levels_report(has: &BTreeSet<Tier>, org_allows: impl Fn(Tier) -> bool) -> Json {
    let mut rows = Vec::new();
    for tier in Tier::ALL {
        let mut kinds: BTreeSet<&'static str> = NODES
            .iter()
            .filter(|r| r.tier == tier && needed_tier_node(r.kind) == Some(tier))
            .map(|r| r.kind.name())
            .collect();
        if tier == Tier::Addresses {
            kinds.extend(IP_PLAN_KINDS.iter().map(|k| k.name()));
        }
        let held = tier == Tier::Layout || has.contains(&tier);
        let mut m = BTreeMap::new();
        m.insert("level".to_string(), Json::Str(tier.as_str().to_string()));
        m.insert("has".to_string(), Json::Bool(held));
        m.insert("opens".to_string(), Json::Str(tier_opens(tier).to_string()));
        m.insert(
            "kinds".to_string(),
            Json::Arr(
                kinds
                    .into_iter()
                    .map(|k| Json::Str(k.to_string()))
                    .collect(),
            ),
        );
        if !held {
            m.insert(
                "toGetIt".to_string(),
                Json::Str(if org_allows(tier) {
                    "the person who signed in can sign in again with this level ticked".into()
                } else {
                    "the organisation does not allow this level; a Steward can change that in \
                     Organisation › AI"
                        .into()
                }),
            );
        }
        rows.push(Json::Obj(m));
    }
    Json::Arr(rows)
}

/// whoami's `keptFromAI` (MOD-2): the kinds no level opens, and why.
pub fn kept_report() -> Json {
    let mut m = BTreeMap::new();
    m.insert(
        "kinds".to_string(),
        Json::Arr(
            KEPT_FROM_AI
                .iter()
                .map(|k| Json::Str(k.name().to_string()))
                .collect(),
        ),
    );
    m.insert("why".to_string(), Json::Str(KEPT_WHY.to_string()));
    Json::Obj(m)
}

/// Whether the reading at `tiers` shows nodes of `kind` at all.
pub fn shows_node_kind(tiers: &BTreeSet<Tier>, kind: NodeKind) -> bool {
    let mut tiers = tiers.clone();
    tiers.insert(Tier::Layout);
    allowed_nodes(&tiers).contains_key(&kind)
}

/// The field named `name` on a node of `kind`, when an AI change may set it: it is on this
/// allowlist at a tier the key sees (ADR-0077 decision 4). `None` for anything else, so a
/// field nobody listed here cannot be written by an AI any more than it can be read.
pub fn settable_node_field(tiers: &BTreeSet<Tier>, kind: NodeKind, name: &str) -> Option<FieldKey> {
    allowed_nodes(&settable_tiers(tiers))
        .get(&kind)?
        .iter()
        .find(|(_, n)| **n == name)
        .map(|(k, _)| *k)
}

/// Whether an AI change may add a node of `kind`: the reading shows it at a tier changes
/// reach (ADR-0077 decision 4).
pub fn settable_node_kind(tiers: &BTreeSet<Tier>, kind: NodeKind) -> bool {
    allowed_nodes(&settable_tiers(tiers)).contains_key(&kind)
}

/// Whether an AI change may add an edge of `kind`.
pub fn settable_edge_kind(tiers: &BTreeSet<Tier>, kind: EdgeKind) -> bool {
    allowed_edges(&settable_tiers(tiers)).contains_key(&kind)
}

/// Whether the reading at `tiers` shows edges of `kind` at all.
pub fn shows_edge_kind(tiers: &BTreeSet<Tier>, kind: EdgeKind) -> bool {
    let mut tiers = tiers.clone();
    tiers.insert(Tier::Layout);
    allowed_edges(&tiers).contains_key(&kind)
}

/// What an AI change may add and set at `tiers`, for the reading to hand an AI that may
/// change designs: each node kind with its settable fields, and each edge kind with the
/// node kinds at its ends that the reading shows, and its settable fields.
pub fn change_vocabulary(tiers: &BTreeSet<Tier>) -> Json {
    let settable = settable_tiers(tiers);
    let names = |fields: &BTreeMap<FieldKey, &'static str>| {
        let mut n: Vec<&str> = fields.values().copied().collect();
        n.sort_unstable();
        Json::Arr(n.into_iter().map(|f| Json::Str(f.to_string())).collect())
    };
    let nodes = allowed_nodes(&settable);
    let ends = |kinds: &[NodeKind]| {
        Json::Arr(
            kinds
                .iter()
                .filter(|k| nodes.contains_key(k))
                .map(|k| Json::Str(k.name().to_string()))
                .collect(),
        )
    };
    let mut edges = BTreeMap::new();
    for (kind, fields) in allowed_edges(&settable) {
        let mut m = BTreeMap::new();
        m.insert("from".to_string(), ends(kind.from_kinds()));
        m.insert("to".to_string(), ends(kind.to_kinds()));
        m.insert("fields".to_string(), names(&fields));
        edges.insert(kind.name().to_string(), Json::Obj(m));
    }
    let mut out = BTreeMap::new();
    out.insert(
        "nodes".to_string(),
        Json::Obj(
            nodes
                .iter()
                .map(|(k, f)| (k.name().to_string(), names(f)))
                .collect(),
        ),
    );
    out.insert("edges".to_string(), Json::Obj(edges));
    Json::Obj(out)
}

/// [`settable_node_field`] for an edge.
pub fn settable_edge_field(tiers: &BTreeSet<Tier>, kind: EdgeKind, name: &str) -> Option<FieldKey> {
    allowed_edges(&settable_tiers(tiers))
        .get(&kind)?
        .iter()
        .find(|(_, n)| **n == name)
        .map(|(k, _)| *k)
}

fn why_key(why: Hidden) -> String {
    match why {
        Hidden::OnPurpose => "keptFromAI".into(),
        Hidden::NeedsLevel(t) => format!("needs:{}", t.as_str()),
        Hidden::NotOffered => "notOfferedYet".into(),
    }
}

/// A reading's `hidden` (MOD-2): what the design holds that the reading left out, counted by
/// kind, in piles that say why. Counts and kind names only, never a value.
fn hidden_report(piles: BTreeMap<String, BTreeMap<&'static str, i64>>) -> Json {
    let mut out = BTreeMap::new();
    let mut needs = BTreeMap::new();
    for (key, kinds) in piles {
        let counted = Json::Obj(
            kinds
                .into_iter()
                .map(|(k, n)| (k.to_string(), Json::Int(n)))
                .collect(),
        );
        match key.strip_prefix("needs:") {
            Some(level) => {
                needs.insert(level.to_string(), counted);
            }
            None => {
                out.insert(key, counted);
            }
        }
    }
    if !needs.is_empty() {
        out.insert("needsLevel".to_string(), Json::Obj(needs));
    }
    out.insert(
        "about".to_string(),
        Json::Str(format!(
            "What this design holds that the reading left out, by kind. keptFromAI: {KEPT_WHY}. \
             needsLevel: shown only at an access level this connection was not given; whoami \
             says what each level opens. notOfferedYet: kinds Fathom has not offered to AI apps \
             yet. None of these is missing from the design."
        )),
    );
    Json::Obj(out)
}

/// A value as it may leave: every string inside it checked, a flagged one
/// replaced by `null`.
pub(crate) fn screened(value: &Json, withheld: &mut usize) -> Json {
    match value {
        Json::Str(s) => {
            if fathom_ingest::redact::looks_like_credential_bare(s) {
                *withheld += 1;
                Json::Null
            } else {
                Json::Str(s.clone())
            }
        }
        Json::Arr(items) => Json::Arr(items.iter().map(|v| screened(v, withheld)).collect()),
        Json::Obj(map) => Json::Obj(
            map.iter()
                .map(|(k, v)| (k.clone(), screened(v, withheld)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// One listed field as it may leave: its snapshot, the name the allowlist gives it, its value
/// with every string screened, and how many strings that screening withheld.
struct ShownField<'s> {
    snap: &'s FieldSnap,
    name: &'static str,
    value: Json,
    withheld: usize,
}

/// What the allowlist lets out of one snapshot at `tiers`: the live nodes and edges it lists,
/// each with only its listed fields, screened. The one selection [`reading`] (an AI key) and
/// [`public_snapshot`] (a view link, #50) both stand on, so the two can never let out different
/// things at the same tiers.
struct Shown<'s> {
    nodes: Vec<(&'s NodeSnap, Vec<ShownField<'s>>)>,
    edges: Vec<(&'s EdgeSnap, Vec<ShownField<'s>>)>,
    hidden: BTreeMap<String, BTreeMap<&'static str, i64>>,
}

fn shown_fields<'s>(
    fields: &'s [FieldSnap],
    allowed: &BTreeMap<FieldKey, &'static str>,
) -> Vec<ShownField<'s>> {
    let mut out = Vec::new();
    for field in fields {
        if let (Some(name), Some(value)) = (allowed.get(&field.key), &field.value) {
            let mut withheld = 0usize;
            let mut value = screened(value, &mut withheld);
            // An optic's serial is a serial number (ADR-0073): the rest of it may leave.
            if field.key == PhysicalPortField::Transceiver.key()
                || field.key == StockItemField::Optic.key()
            {
                if let Json::Obj(m) = &mut value {
                    m.remove("serial");
                }
            }
            out.push(ShownField {
                snap: field,
                name,
                value,
                withheld,
            });
        }
    }
    out
}

fn shown<'s>(snap: &'s Snapshot, tiers: &BTreeSet<Tier>) -> Shown<'s> {
    let node_rows = allowed_nodes(tiers);
    let edge_rows = allowed_edges(tiers);

    // A custom-field value leaves only when it is on a spare (a price, a supplier).
    let spare_values: BTreeSet<String> = snap
        .edges
        .iter()
        .filter(|e| {
            e.absent_since.is_none()
                && e.id.kind == EdgeKind::HasFieldValue
                && e.from.kind == NodeKind::StockItem
        })
        .map(|e| e.to.to_string())
        .collect();

    let mut hidden: BTreeMap<String, BTreeMap<&'static str, i64>> = BTreeMap::new();
    let mut shown_ids = BTreeSet::new();
    let mut nodes = Vec::new();
    for node in &snap.nodes {
        if node.absent_since.is_some() {
            continue;
        }
        if node.id.kind == NodeKind::FieldValue && !spare_values.contains(&node.id.to_string()) {
            continue;
        }
        let Some(allowed) = node_rows.get(&node.id.kind) else {
            if let Some(why) = why_hidden(node.id.kind, tiers) {
                *hidden
                    .entry(why_key(why))
                    .or_default()
                    .entry(node.id.kind.name())
                    .or_insert(0) += 1;
            }
            continue;
        };
        shown_ids.insert(node.id);
        nodes.push((node, shown_fields(&node.fields, allowed)));
    }

    let mut edges = Vec::new();
    for edge in &snap.edges {
        if edge.absent_since.is_some() {
            continue;
        }
        let Some(allowed) = edge_rows.get(&edge.id.kind) else {
            continue;
        };
        if !shown_ids.contains(&edge.from) || !shown_ids.contains(&edge.to) {
            continue;
        }
        edges.push((edge, shown_fields(&edge.fields, allowed)));
    }
    Shown {
        nodes,
        edges,
        hidden,
    }
}

/// The maintenance plans and "It's down" issues assigned to `owner` (an account id), each as the
/// reading shows it, with its steps (ADR-0086 decision 1). Nothing unassigned, assigned to
/// someone else or assigned to nobody is returned, and the assignee is never part of an item.
/// Every field is the reading's own, so screened and cut to `tiers` exactly as `read_design`.
/// `only` narrows to one item by its id.
pub fn assigned_work(
    graph: &Graph,
    tiers: &BTreeSet<Tier>,
    owner: &str,
    only: Option<&str>,
) -> Result<Vec<Json>, &'static str> {
    if owner.is_empty() {
        return Ok(Vec::new());
    }
    let snap = graph
        .to_snapshot()
        .map_err(|_| "the design could not be read")?;
    let mine: BTreeSet<String> = snap
        .nodes
        .iter()
        .filter(|n| n.absent_since.is_none())
        .filter_map(|n| {
            let key = match n.id.kind {
                NodeKind::MaintenancePlan => MaintenancePlanField::AssignedTo.key(),
                NodeKind::Issue => IssueField::AssignedTo.key(),
                _ => return None,
            };
            let set = n
                .fields
                .iter()
                .any(|f| f.key == key && f.value == Some(Json::Str(owner.to_string())));
            set.then(|| n.id.to_string())
        })
        .filter(|id| only.is_none_or(|o| o == id))
        .collect();
    if mine.is_empty() {
        return Ok(Vec::new());
    }
    let doc = reading(graph, tiers)?.document;
    let Json::Obj(doc) = doc else {
        return Err("a reading that is not an object");
    };
    let list = |k: &str| match doc.get(k) {
        Some(Json::Arr(a)) => a.clone(),
        _ => Vec::new(),
    };
    let text = |m: &BTreeMap<String, Json>, k: &str| match m.get(k) {
        Some(Json::Str(s)) => s.clone(),
        _ => String::new(),
    };
    let nodes = list("nodes");
    let edges = list("edges");
    let mut out = Vec::new();
    for node in &nodes {
        let Json::Obj(n) = node else { continue };
        let id = text(n, "id");
        if !mine.contains(&id) {
            continue;
        }
        let mut item = n.clone();
        // An issue's links to a plan or step name items that may be someone else's.
        if let Some(Json::Obj(f)) = item.get_mut("fields") {
            f.remove("plan");
            f.remove("step");
        }
        // How many strings the screening left out of this design's reading, so a cut item is
        // not mistaken for a whole one.
        if let Some(w) = doc.get("withheld") {
            item.insert("withheld".into(), w.clone());
        }
        let step_edge = if text(n, "kind") == "Issue" {
            "HasIssueStep"
        } else {
            "HasStep"
        };
        let step_ids: BTreeSet<String> = edges
            .iter()
            .filter_map(|e| match e {
                Json::Obj(e) if text(e, "kind") == step_edge && text(e, "from") == id => {
                    Some(text(e, "to"))
                }
                _ => None,
            })
            .collect();
        let steps: Vec<Json> = nodes
            .iter()
            .filter(|s| matches!(s, Json::Obj(s) if step_ids.contains(&text(s, "id"))))
            .cloned()
            .map(|mut step| {
                // A step's link to an issue may name an item that is someone else's.
                if let Json::Obj(m) = &mut step {
                    if let Some(Json::Obj(f)) = m.get_mut("fields") {
                        f.remove("issue");
                    }
                }
                step
            })
            .collect();
        item.insert("steps".into(), Json::Arr(steps));
        out.push(Json::Obj(item));
    }
    Ok(out)
}

/// Build the reading of `graph` for a key that sees `tiers`. `layout` is always
/// included whatever `tiers` says.
///
/// `Err` only when the graph cannot be snapshotted (an open batch), which a
/// stored design never has.
pub fn reading(graph: &Graph, tiers: &BTreeSet<Tier>) -> Result<Reading, &'static str> {
    let mut tiers = tiers.clone();
    tiers.insert(Tier::Layout);
    let snap = graph
        .to_snapshot()
        .map_err(|_| "the design could not be read")?;
    let Shown {
        nodes: shown_nodes,
        edges: shown_edges,
        hidden,
    } = shown(&snap, &tiers);

    let mut withheld = 0usize;
    let fields_of = |fields: Vec<ShownField<'_>>, withheld: &mut usize| {
        let mut out = BTreeMap::new();
        for f in fields {
            *withheld += f.withheld;
            out.insert(f.name.to_string(), f.value);
        }
        Json::Obj(out)
    };
    let mut nodes = Vec::new();
    for (node, fields) in shown_nodes {
        let mut m = BTreeMap::new();
        m.insert("id".to_string(), Json::Str(node.id.to_string()));
        m.insert(
            "kind".to_string(),
            Json::Str(node.id.kind.name().to_string()),
        );
        m.insert("fields".to_string(), fields_of(fields, &mut withheld));
        nodes.push(Json::Obj(m));
    }
    let mut edges = Vec::new();
    for (edge, fields) in shown_edges {
        let mut m = BTreeMap::new();
        m.insert("id".to_string(), Json::Str(edge.id.to_string()));
        m.insert(
            "kind".to_string(),
            Json::Str(edge.id.kind.name().to_string()),
        );
        m.insert("from".to_string(), Json::Str(edge.from.to_string()));
        m.insert("to".to_string(), Json::Str(edge.to.to_string()));
        m.insert("fields".to_string(), fields_of(fields, &mut withheld));
        edges.push(Json::Obj(m));
    }

    let mut doc = BTreeMap::new();
    doc.insert(
        "sees".to_string(),
        Json::Arr(
            tiers
                .iter()
                .map(|t| Json::Str(t.as_str().to_string()))
                .collect(),
        ),
    );
    doc.insert("nodes".to_string(), Json::Arr(nodes));
    doc.insert("edges".to_string(), Json::Arr(edges));
    doc.insert("withheld".to_string(), Json::Int(withheld as i64));
    doc.insert("hidden".to_string(), hidden_report(hidden));
    Ok(Reading {
        document: Json::Obj(doc),
        withheld,
    })
}

/// What a view link holds (#50, Sign-offs pick A): the same selection as an AI key's
/// [`reading`] at the same tiers, kept in the design's own form so the canvas can draw it.
pub struct PublicSnapshot {
    /// The design as a graph again: only the listed nodes, edges and fields; no history, no
    /// batch log, and one provenance record naming nobody, so who made what and when does not
    /// leave either.
    pub graph: Graph,
    /// Fields left out because a string in them read as a credential. A view link drops the
    /// whole field rather than blank part of it, so what it shows is always a valid design.
    pub withheld: usize,
    /// Every catalogue model the snapshot names (a device's or a passive part's `model`), so
    /// the viewer can be handed those faceplates without a sign-in.
    pub models: BTreeSet<String>,
}

/// Layout fields that are sentences a person typed rather than the name of a thing: a cable's
/// or a run's printed label, a drawn line's caption, a plan's or an issue's own words. An AI key
/// reads them at layout, but a view link is read by someone with no account, and the screening
/// below recognises a password only in the forms it knows (the attack round of 2026-12-11 got
/// `pw Winter2026!` through as a cable label). So a view link carries them only when its maker
/// ticks Notes, which the Share form names as "notes and labels" and warns about.
const WRITTEN_TEXT: &[(NodeKind, FieldKey)] = &[
    (NodeKind::Cable, CableField::Label.key()),
    (NodeKind::CableRun, CableRunField::Label.key()),
    (NodeKind::Line, LineField::Label.key()),
    (NodeKind::MaintenancePlan, MaintenancePlanField::Title.key()),
    (NodeKind::PlanStep, PlanStepField::Change.key()),
    (NodeKind::PlanStep, PlanStepField::IfWhen.key()),
    (NodeKind::PlanStep, PlanStepField::IfTaken.key()),
    (NodeKind::Issue, IssueField::Title.key()),
    (NodeKind::IssueStep, IssueStepField::Topic.key()),
    (NodeKind::IssueStep, IssueStepField::Question.key()),
    (NodeKind::IssueStep, IssueStepField::Answer.key()),
    (NodeKind::StockItem, StockItemField::Name.key()),
    (NodeKind::StockItem, StockItemField::CameFrom.key()),
    (NodeKind::FirmwareTarget, FirmwareTargetField::Note.key()),
    (NodeKind::Device, DeviceField::FirmwareHold.key()),
];

/// Build a view link's snapshot of `graph` at `tiers` (`layout` always), stamped `at_ms`.
pub fn public_snapshot(
    graph: &Graph,
    tiers: &BTreeSet<Tier>,
    at_ms: u64,
) -> Result<PublicSnapshot, &'static str> {
    use fathom_graph::{
        Actor, Confidence, Origin, ProvenanceId, ProvenanceRecord, Timestamp, UserId,
    };
    let mut tiers = tiers.clone();
    tiers.insert(Tier::Layout);
    let snap = graph
        .to_snapshot()
        .map_err(|_| "the design could not be read")?;
    let selection = shown(&snap, &tiers);

    let prov = ProvenanceRecord {
        id: ProvenanceId(fathom_id::Ulid(1)),
        origin: Origin::Hand,
        asserted_at: Timestamp(at_ms),
        asserted_by: Actor::User(UserId::LOCAL),
        confidence: Confidence::Asserted,
        supersedes: None,
    };
    let mut withheld = 0usize;
    let mut models = BTreeSet::new();
    let with_notes = tiers.contains(&Tier::Notes);
    let mut keep = |kind: NodeKind, fields: Vec<ShownField<'_>>, withheld: &mut usize| {
        let mut out = Vec::new();
        for f in fields {
            if !with_notes && WRITTEN_TEXT.contains(&(kind, f.snap.key)) {
                continue;
            }
            if f.withheld > 0 {
                *withheld += 1;
                continue;
            }
            if f.name == "model" {
                if let Json::Str(m) = &f.value {
                    models.insert(m.clone());
                }
            }
            out.push(FieldSnap {
                key: f.snap.key,
                presence: f.snap.presence,
                value: Some(f.value),
                prov: prov.id,
            });
        }
        out
    };
    let mut nodes = Vec::new();
    // A doc is never in a view link, at any tier: its text is prose written for the team.
    for (node, fields) in selection
        .nodes
        .into_iter()
        .filter(|(n, _)| n.id.kind != NodeKind::Doc)
    {
        nodes.push(NodeSnap {
            id: node.id,
            existence: prov.id,
            absent_since: None,
            fields: keep(node.id.kind, fields, &mut withheld),
        });
    }
    let mut edges = Vec::new();
    for (edge, fields) in selection
        .edges
        .into_iter()
        .filter(|(e, _)| e.from.kind != NodeKind::Doc && e.to.kind != NodeKind::Doc)
    {
        // No edge field is written text; the node kind only selects from WRITTEN_TEXT.
        edges.push(EdgeSnap {
            id: edge.id,
            from: edge.from,
            to: edge.to,
            prov: prov.id,
            absent_since: None,
            fields: keep(edge.from.kind, fields, &mut withheld),
        });
    }
    let out = Snapshot {
        nodes,
        edges,
        provenance: vec![prov],
        history: Vec::new(),
        batches: Vec::new(),
    };
    let graph = Graph::from_snapshot(&out).map_err(|_| "the design could not be narrowed")?;
    Ok(PublicSnapshot {
        graph,
        withheld,
        models,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_security_nat_or_vpn_kind_is_on_any_list() {
        for kind in [
            NodeKind::SecurityPolicy,
            NodeKind::PolicySet,
            NodeKind::Zone,
            NodeKind::NatRule,
            NodeKind::NatRuleSet,
            NodeKind::NatPool,
            NodeKind::IkeGateway,
            NodeKind::IkePolicy,
            NodeKind::IkeProposal,
            NodeKind::IpsecPolicy,
            NodeKind::IpsecProposal,
            NodeKind::IpsecVpn,
            NodeKind::Capture,
            NodeKind::DocFile,
            NodeKind::SystemSettings,
        ] {
            assert!(KEPT_FROM_AI.contains(&kind), "{} must be kept", kind.name());
        }
        for row in NODES {
            assert!(
                !KEPT_FROM_AI.contains(&row.kind),
                "{} must never reach an AI",
                row.kind.name()
            );
        }
        for row in EDGES {
            for end in row.kind.from_kinds().iter().chain(row.kind.to_kinds()) {
                assert!(
                    !KEPT_FROM_AI.contains(end),
                    "{} touches a kind kept from AI",
                    row.kind.name()
                );
            }
        }
    }

    /// MOD-4: a VPN reaches an AI at the addresses level, with its members; never at layout,
    /// and the schema gives it no field that could hold a secret.
    #[test]
    fn an_overlay_network_is_read_at_addresses_only() {
        let layout: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
        let addresses: BTreeSet<Tier> = [Tier::Addresses].into_iter().collect();
        assert!(!shows_node_kind(&layout, NodeKind::OverlayNetwork));
        assert!(shows_node_kind(&addresses, NodeKind::OverlayNetwork));
        assert!(shows_edge_kind(&addresses, EdgeKind::OverlayMember));
        assert_eq!(
            needed_tier_node(NodeKind::OverlayNetwork),
            Some(Tier::Addresses)
        );
        assert!(settable_edge_field(&addresses, EdgeKind::OverlayMember, "address").is_some());
        assert!(settable_node_kind(&addresses, NodeKind::OverlayNetwork));
        assert!(!settable_node_kind(&layout, NodeKind::OverlayNetwork));
    }

    /// ADR-0093: a virtual server, its pool and the pool's members leave at layout with their
    /// names, ports and protocol only; the virtual address, each member's address and how the
    /// source is translated wait for the addresses level, and a SNAT pool (NAT) never leaves.
    #[test]
    fn a_load_balancer_pool_leaves_its_addresses_behind_at_layout() {
        use fathom_graph::BatchId;
        use fathom_ir::scalar;
        let mut g = Graph::new();
        g.begin_batch(BatchId(fathom_id::Ulid(90)), "ai_reading pool fixture")
            .expect("open batch");
        let device = g
            .insert_node(NodeKind::Device, fathom_id::Ulid(91), prov(9))
            .expect("device");
        let vs = g
            .insert_node(NodeKind::VirtualServer, fathom_id::Ulid(92), prov(9))
            .expect("virtual server");
        g.set_field(
            vs.into(),
            VirtualServerField::Name.key(),
            scalar::Identifier("web-vs".into()),
            prov(9),
        )
        .expect("name");
        g.set_field(
            vs.into(),
            VirtualServerField::Destination.key(),
            scalar::IpAddr("172.16.0.10".parse().unwrap()),
            prov(9),
        )
        .expect("destination");
        g.set_field(
            vs.into(),
            VirtualServerField::Port.key(),
            scalar::L4Port(443),
            prov(9),
        )
        .expect("port");
        let pool = g
            .insert_node(NodeKind::LbPool, fathom_id::Ulid(93), prov(9))
            .expect("pool");
        g.set_field(
            pool.into(),
            LbPoolField::Name.key(),
            scalar::Identifier("web-pool".into()),
            prov(9),
        )
        .expect("pool name");
        let member = g
            .insert_node(NodeKind::LbPoolMember, fathom_id::Ulid(94), prov(9))
            .expect("member");
        g.set_field(
            member.into(),
            LbPoolMemberField::Address.key(),
            scalar::IpAddr("10.50.0.21".parse().unwrap()),
            prov(9),
        )
        .expect("member address");
        g.set_field(
            member.into(),
            LbPoolMemberField::Port.key(),
            scalar::L4Port(8443),
            prov(9),
        )
        .expect("member port");
        let snat = g
            .insert_node(NodeKind::NatPool, fathom_id::Ulid(95), prov(9))
            .expect("snat pool");
        for (i, (kind, a, b)) in [
            (EdgeKind::HasVirtualServer, device, vs),
            (EdgeKind::HasLbPool, device, pool),
            (EdgeKind::HasPoolMember, pool, member),
            (EdgeKind::UsesPool, vs, pool),
            (EdgeKind::SnatFrom, vs, snat),
        ]
        .into_iter()
        .enumerate()
        {
            g.insert_edge(kind, fathom_id::Ulid(96 + i as u128), a, b, prov(9))
                .expect("edge");
        }
        g.end_batch().expect("close batch");

        let layout: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
        let text = String::from_utf8(
            reading(&g, &layout)
                .expect("a reading")
                .document
                .to_canonical_bytes(),
        )
        .unwrap();
        for word in [
            "web-vs",
            "web-pool",
            "443",
            "8443",
            "\"UsesPool\"",
            "\"HasPoolMember\"",
        ] {
            assert!(text.contains(word), "{word} missing at layout: {text}");
        }
        for word in [
            "172.16.0.10",
            "10.50.0.21",
            "destination",
            "address",
            "source_translation",
            "SnatFrom",
            "\"kind\":\"NatPool\"",
        ] {
            assert!(!text.contains(word), "{word} leaked at layout: {text}");
        }

        let both: BTreeSet<Tier> = [Tier::Layout, Tier::Addresses].into_iter().collect();
        let text = String::from_utf8(
            reading(&g, &both)
                .expect("a reading")
                .document
                .to_canonical_bytes(),
        )
        .unwrap();
        for word in ["172.16.0.10", "10.50.0.21"] {
            assert!(text.contains(word), "{word} missing at addresses: {text}");
        }
        assert!(
            !text.contains("SnatFrom") && !text.contains("\"kind\":\"NatPool\""),
            "NAT leaked: {text}"
        );
    }

    #[test]
    fn a_kind_is_hidden_for_one_reason() {
        assert_eq!(
            why_hidden(NodeKind::Zone, &BTreeSet::new()),
            Some(Hidden::OnPurpose)
        );
        let layout: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
        assert_eq!(
            why_hidden(NodeKind::Vlan, &layout),
            Some(Hidden::NeedsLevel(Tier::Addresses))
        );
        assert_eq!(why_hidden(NodeKind::Device, &layout), None);
        assert_eq!(
            why_hidden(NodeKind::Lesson, &layout),
            Some(Hidden::NotOffered)
        );
    }

    /// MOD-1: whoami's levels say what each tick opens, and which the key lacks.
    #[test]
    fn the_levels_say_what_each_opens() {
        let layout: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
        let doc = levels_report(&layout, |_| true);
        let text = String::from_utf8(doc.to_canonical_bytes()).unwrap();
        for word in [
            "\"addresses\"",
            "VLANs",
            "IP plan",
            "IpamPrefix",
            "OverlayNetwork",
            "\"notes\"",
        ] {
            assert!(text.contains(word), "{word}: {text}");
        }
        let Json::Arr(rows) = doc else { panic!() };
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn no_serial_street_coordinate_contact_author_or_stored_edit_field_is_listed() {
        let banned = [
            ChassisField::Serial.key(),
            FirmwareTargetField::Image.key(),
            FirmwareTargetField::ImageSha256.key(),
            PassiveNodeField::Serial.key(),
            PowerSupplyField::Serial.key(),
            CardField::Serial.key(),
            PremisesField::Street.key(),
            PremisesField::Coordinates.key(),
            ExternalPeerField::Contact.key(),
            ExternalPeerField::Address.key(),
            StockItemField::Serial.key(),
            StockItemField::Rma.key(),
            StockItemField::LentTo.key(),
            // ADR-0096: a shipment's tracking number is an RMA number's kin; the carrier is not needed.
            StockItemField::Tracking.key(),
            StockItemField::Carrier.key(),
            MaintenancePlanField::Author.key(),
            IssueField::Author.key(),
            PlanStepField::Edit.key(),
        ];
        for row in NODES {
            for (key, name) in row.fields {
                assert!(!banned.contains(key), "{name} must never reach an AI");
            }
        }
    }

    #[test]
    fn where_a_thing_sits_on_a_shelf_is_read_and_changed_like_its_slot() {
        // Sign-off shelf-view: an AI sees and may propose how far along and how far back a thing
        // sits on a shelf, as the shelf view drags it, at layout alone.
        let layout: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
        for name in ["slot", "x_mm", "y_mm"] {
            assert!(
                settable_edge_field(&layout, EdgeKind::SitsOn, name).is_some(),
                "{name}"
            );
        }
        // A port's side, which the shelf view turns to, and a cable between two ports.
        assert!(settable_node_field(&layout, NodeKind::PhysicalPort, "face").is_some());
        assert!(settable_node_kind(&layout, NodeKind::Cable));
        assert!(settable_edge_kind(&layout, EdgeKind::Terminates));
    }

    #[test]
    fn a_tier_is_spelled_three_ways_only() {
        for t in Tier::ALL {
            assert_eq!(Tier::parse(t.as_str()), Some(t));
        }
        assert_eq!(Tier::parse("passwords"), None);
        assert_eq!(Tier::parse("Layout"), None);
    }

    fn prov(seed: u128) -> fathom_graph::ProvenanceRecord {
        use fathom_graph::{
            Actor, Confidence, Origin, ProvenanceId, ProvenanceRecord, Timestamp, UserId,
        };
        ProvenanceRecord {
            id: ProvenanceId(fathom_id::Ulid(seed * 10 + 2)),
            origin: Origin::Hand,
            asserted_at: Timestamp(0),
            asserted_by: Actor::User(UserId(fathom_id::Ulid(seed * 10 + 3))),
            confidence: Confidence::Asserted,
            supersedes: None,
        }
    }

    /// Belt and braces: a value that slipped past the gate on the way in, in a field the
    /// allowlist does let out, still does not leave. Device syntax, as a real device takes it.
    #[test]
    fn a_listed_field_that_reads_as_a_credential_is_withheld_and_counted() {
        use fathom_graph::BatchId;
        use fathom_ir::generated::ir_types::{CableField, DeviceField};
        use fathom_ir::scalar;
        let mut g = Graph::new();
        g.begin_batch(BatchId(fathom_id::Ulid(70)), "ai_reading fixture")
            .expect("open batch");
        let device = g
            .insert_node(NodeKind::Device, fathom_id::Ulid(71), prov(7))
            .expect("device");
        g.set_field(
            device.into(),
            DeviceField::Hostname.key(),
            scalar::Identifier("core-sw1".into()),
            prov(7),
        )
        .expect("hostname");
        let cable = g
            .insert_node(NodeKind::Cable, fathom_id::Ulid(74), prov(7))
            .expect("cable");
        g.set_field(
            cable.into(),
            CableField::Label.key(),
            scalar::Text("snmp-server community s3cr3tR0 RO".into()),
            prov(7),
        )
        .expect("label");
        g.end_batch().expect("close batch");

        let tiers: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
        let out = reading(&g, &tiers).expect("a reading");
        let text = String::from_utf8(out.document.to_canonical_bytes()).unwrap();
        assert!(text.contains("core-sw1"), "{text}");
        assert!(!text.contains("s3cr3tR0"), "{text}");
        assert_eq!(out.withheld, 1);
    }

    /// A card, the slot it sits in and the ports on it all leave at the layout tier; the
    /// card's serial does not (ADR-0073).
    #[test]
    fn a_card_and_its_ports_leave_without_the_serial() {
        use fathom_graph::BatchId;
        use fathom_ir::generated::ir_types::PhysicalPortField;
        use fathom_ir::scalar;
        let mut g = Graph::new();
        g.begin_batch(BatchId(fathom_id::Ulid(80)), "ai_reading card fixture")
            .expect("open batch");
        let chassis = g
            .insert_node(NodeKind::Chassis, fathom_id::Ulid(81), prov(8))
            .expect("chassis");
        let card = g
            .insert_node(NodeKind::Card, fathom_id::Ulid(82), prov(8))
            .expect("card");
        g.set_field(
            card.into(),
            CardField::Model.key(),
            scalar::Identifier("NM-4X".into()),
            prov(8),
        )
        .expect("model");
        g.set_field(
            card.into(),
            CardField::Serial.key(),
            scalar::Identifier("FOC2231X0QZ".into()),
            prov(8),
        )
        .expect("serial");
        let port = g
            .insert_node(NodeKind::PhysicalPort, fathom_id::Ulid(83), prov(8))
            .expect("port");
        g.set_field(
            port.into(),
            PhysicalPortField::Label.key(),
            scalar::Text("1/1".into()),
            prov(8),
        )
        .expect("label");
        g.insert_edge(
            EdgeKind::HasCard,
            fathom_id::Ulid(84),
            chassis,
            card,
            prov(8),
        )
        .expect("has card");
        g.insert_edge(
            EdgeKind::HasPort,
            fathom_id::Ulid(85),
            chassis,
            port,
            prov(8),
        )
        .expect("has port");
        g.insert_edge(EdgeKind::OnCard, fathom_id::Ulid(86), port, card, prov(8))
            .expect("on card");
        g.end_batch().expect("close batch");

        let tiers: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
        let out = reading(&g, &tiers).expect("a reading");
        let text = String::from_utf8(out.document.to_canonical_bytes()).unwrap();
        for word in ["NM-4X", "\"HasCard\"", "\"OnCard\"", "\"HasPort\""] {
            assert!(text.contains(word), "{word} missing: {text}");
        }
        assert!(!text.contains("FOC2231X0QZ"), "{text}");
    }

    /// #50 attack round, 2026-12-11: the screening missed these real-device lines typed as a
    /// cable's label, and a layout-only view link carried them to someone with no account. A
    /// view link now carries a cable's label only when its maker ticks Notes.
    #[test]
    fn a_layout_only_view_link_carries_no_cable_label_whatever_it_says() {
        use fathom_graph::BatchId;
        use fathom_ir::scalar;
        let lines = [
            "pw Winter2026!",
            "vrrp 1 authentication text vrrpPW",
            "standby 1 authentication hsrpPW",
            "C-0142",
        ];
        let mut g = Graph::new();
        g.begin_batch(BatchId(fathom_id::Ulid(90)), "view link cable fixture")
            .expect("open batch");
        for (n, line) in lines.iter().enumerate() {
            let cable = g
                .insert_node(NodeKind::Cable, fathom_id::Ulid(91 + n as u128), prov(9))
                .expect("cable");
            g.set_field(
                cable.into(),
                CableField::Label.key(),
                scalar::Text((*line).into()),
                prov(9),
            )
            .expect("label");
        }
        g.end_batch().expect("close batch");

        let canon = |out: &PublicSnapshot| {
            String::from_utf8(fathom_workspace::write_plain(&out.graph).expect("plain")).unwrap()
        };
        let layout: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
        let out = public_snapshot(&g, &layout, 1).expect("a snapshot");
        let text = canon(&out);
        for line in lines {
            assert!(!text.contains(line), "{line} left at layout: {text}");
        }
        assert_eq!(out.graph.to_snapshot().unwrap().nodes.len(), lines.len());

        // Ticked, the label that is only a label leaves; what the screening knows stays out.
        let notes: BTreeSet<Tier> = [Tier::Layout, Tier::Notes].into_iter().collect();
        let text = canon(&public_snapshot(&g, &notes, 1).expect("a snapshot"));
        assert!(text.contains("C-0142"), "{text}");

        // An AI key's reading is unchanged by this: it still reads a cable's label at layout.
        let read = reading(&g, &layout).expect("a reading");
        let read = String::from_utf8(read.document.to_canonical_bytes()).unwrap();
        assert!(read.contains("C-0142"), "{read}");
    }

    /// Every text field any tier lists goes through the same screening in a view link as in an
    /// AI key's reading, so whatever the shared detector learns to recognise, a view link
    /// leaves out too. Each listed field of each listed kind is given a line the detector
    /// knows; none of them may reach the snapshot, at every tier at once.
    #[test]
    fn every_listed_field_of_a_view_link_is_screened_like_an_ai_reading() {
        use fathom_graph::BatchId;
        use fathom_ir::scalar;
        const LINE: &str = "snmp-server community s3cr3tR0 RO";
        let mut g = Graph::new();
        g.begin_batch(BatchId(fathom_id::Ulid(700)), "every listed field")
            .expect("open batch");
        let mut set = 0usize;
        for (n, row) in NODES.iter().enumerate() {
            let Ok(node) = g.insert_node(row.kind, fathom_id::Ulid(701 + n as u128), prov(7))
            else {
                continue;
            };
            for (key, _) in row.fields {
                if g.set_field(node.into(), *key, scalar::Text(LINE.into()), prov(7))
                    .is_ok()
                {
                    set += 1;
                }
            }
        }
        g.end_batch().expect("close batch");
        assert!(set >= 40, "only {set} text fields could be set");

        let every: BTreeSet<Tier> = Tier::ALL.into_iter().collect();
        let out = public_snapshot(&g, &every, 1).expect("a snapshot");
        let text =
            String::from_utf8(fathom_workspace::write_plain(&out.graph).expect("plain")).unwrap();
        assert!(!text.contains("s3cr3tR0"), "{text}");
        assert!(
            out.withheld >= set - WRITTEN_TEXT.len(),
            "{} of {set}",
            out.withheld
        );
    }

    /// ADR-0076: a spare reaches an AI by sort, model and state, never by serial; its price
    /// (a custom-field value) only at the notes tier, and no other owner's custom field at all.
    #[test]
    fn a_spare_shows_without_its_serial_and_its_price_only_at_notes() {
        use fathom_graph::BatchId;
        use fathom_ir::generated::ir_types::{DeviceField, StockItemPart, StockItemState};
        use fathom_ir::{scalar, value};
        let mut g = Graph::new();
        g.begin_batch(BatchId(fathom_id::Ulid(80)), "ai_reading spares")
            .expect("open batch");
        let spare = g
            .insert_node(NodeKind::StockItem, fathom_id::Ulid(81), prov(8))
            .expect("spare");
        g.set_field(
            spare.into(),
            StockItemField::Part.key(),
            StockItemPart::from_token("optic"),
            prov(8),
        )
        .expect("part");
        g.set_field(
            spare.into(),
            StockItemField::State.key(),
            StockItemState::from_token("spare"),
            prov(8),
        )
        .expect("state");
        g.set_field(
            spare.into(),
            StockItemField::Model.key(),
            scalar::Identifier("SFP-10G-SR".into()),
            prov(8),
        )
        .expect("model");
        g.set_field(
            spare.into(),
            StockItemField::Serial.key(),
            scalar::Identifier("AVP19230XYZ".into()),
            prov(8),
        )
        .expect("serial");
        g.set_field(
            spare.into(),
            StockItemField::Optic.key(),
            value::Transceiver {
                r#type: Some(scalar::Text("10GBASE-SR".into())),
                serial: Some(scalar::Identifier("AVP19230XYZ".into())),
                ..Default::default()
            },
            prov(8),
        )
        .expect("optic");
        g.set_field(
            spare.into(),
            StockItemField::LentTo.key(),
            scalar::Text("Sam Field".into()),
            prov(8),
        )
        .expect("lent to");
        let price = g
            .insert_node(NodeKind::FieldValue, fathom_id::Ulid(82), prov(8))
            .expect("price");
        g.set_field(
            price.into(),
            FieldValueField::Definition.key(),
            scalar::Text("01JPRICE0000000000000000AA".into()),
            prov(8),
        )
        .expect("definition");
        g.set_field(
            price.into(),
            FieldValueField::Value.key(),
            scalar::Text("41.50".into()),
            prov(8),
        )
        .expect("value");
        g.insert_edge(
            EdgeKind::HasFieldValue,
            fathom_id::Ulid(83),
            spare,
            price,
            prov(8),
        )
        .expect("has price");
        let device = g
            .insert_node(NodeKind::Device, fathom_id::Ulid(84), prov(8))
            .expect("device");
        g.set_field(
            device.into(),
            DeviceField::Hostname.key(),
            scalar::Identifier("core-sw1".into()),
            prov(8),
        )
        .expect("hostname");
        let budget = g
            .insert_node(NodeKind::FieldValue, fathom_id::Ulid(85), prov(8))
            .expect("budget");
        g.set_field(
            budget.into(),
            FieldValueField::Definition.key(),
            scalar::Text("01JBUDGET000000000000000AA".into()),
            prov(8),
        )
        .expect("definition");
        g.set_field(
            budget.into(),
            FieldValueField::Value.key(),
            scalar::Text("cost-centre-77".into()),
            prov(8),
        )
        .expect("value");
        g.insert_edge(
            EdgeKind::HasFieldValue,
            fathom_id::Ulid(86),
            device,
            budget,
            prov(8),
        )
        .expect("has budget");
        g.end_batch().expect("close batch");

        let text = |tiers: &[Tier]| {
            let tiers: BTreeSet<Tier> = tiers.iter().copied().collect();
            String::from_utf8(
                reading(&g, &tiers)
                    .expect("a reading")
                    .document
                    .to_canonical_bytes(),
            )
            .unwrap()
        };
        let layout = text(&[Tier::Layout]);
        assert!(
            layout.contains("SFP-10G-SR") && layout.contains("10GBASE-SR"),
            "{layout}"
        );
        assert!(!layout.contains("AVP19230XYZ"), "{layout}");
        assert!(!layout.contains("Sam Field"), "{layout}");
        assert!(!layout.contains("41.50"), "{layout}");
        let notes = text(&[Tier::Layout, Tier::Notes]);
        assert!(notes.contains("41.50"), "{notes}");
        assert!(!notes.contains("AVP19230XYZ"), "{notes}");
        assert!(!notes.contains("cost-centre-77"), "{notes}");
    }

    /// ADR-0086 decision 1: an AI sees a plan or issue only while it is assigned to the person
    /// whose connection it is; another's, an unassigned one and a reassigned one are not there,
    /// and the assignee is never shown.
    #[test]
    fn assigned_work_is_only_what_is_assigned_to_the_owner_now() {
        use fathom_graph::BatchId;
        use fathom_ir::scalar;
        let mut g = Graph::new();
        g.begin_batch(BatchId(fathom_id::Ulid(960)), "assigned work")
            .expect("open batch");
        let mut add = |n: u128,
                       kind: NodeKind,
                       title: Option<(FieldKey, &str)>,
                       who: Option<(FieldKey, &str)>| {
            let node = g
                .insert_node(kind, fathom_id::Ulid(n), prov(9))
                .expect("node");
            for (k, v) in title.into_iter().chain(who) {
                g.set_field(node.into(), k, scalar::Text(v.into()), prov(9))
                    .expect("field");
            }
            node
        };
        let mine = add(
            961,
            NodeKind::MaintenancePlan,
            Some((MaintenancePlanField::Title.key(), "Core upgrade")),
            Some((MaintenancePlanField::AssignedTo.key(), "acct-me")),
        );
        let step = add(
            962,
            NodeKind::PlanStep,
            Some((PlanStepField::Change.key(), "Reload core-sw1")),
            None,
        );
        add(
            963,
            NodeKind::MaintenancePlan,
            Some((MaintenancePlanField::Title.key(), "Colleague's plan")),
            Some((MaintenancePlanField::AssignedTo.key(), "acct-other")),
        );
        add(
            964,
            NodeKind::Issue,
            Some((IssueField::Title.key(), "Nobody's issue")),
            None,
        );
        add(
            965,
            NodeKind::Issue,
            Some((IssueField::Title.key(), "My issue")),
            Some((IssueField::AssignedTo.key(), "acct-me")),
        );
        g.set_field(
            step.into(),
            PlanStepField::Issue.key(),
            scalar::Text("01JOTHERSISSUE0000000000AA".into()),
            prov(9),
        )
        .expect("issue link");
        g.insert_edge(EdgeKind::HasStep, fathom_id::Ulid(966), mine, step, prov(9))
            .expect("has step");
        g.end_batch().expect("close batch");

        let tiers: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
        let all = assigned_work(&g, &tiers, "acct-me", None).expect("work");
        let text = String::from_utf8(Json::Arr(all.clone()).to_canonical_bytes()).unwrap();
        assert_eq!(all.len(), 2, "{text}");
        assert!(
            text.contains("Core upgrade") && text.contains("My issue"),
            "{text}"
        );
        assert!(
            text.contains("Reload core-sw1"),
            "its steps come with it: {text}"
        );
        for left_out in [
            "Colleague's plan",
            "Nobody's issue",
            "acct-me",
            "acct-other",
        ] {
            assert!(!text.contains(left_out), "{left_out} shown: {text}");
        }
        // One item by id; a stranger's id and a person with nothing assigned get nothing.
        let one = assigned_work(&g, &tiers, "acct-me", Some(&mine.to_string())).expect("work");
        assert_eq!(one.len(), 1);
        assert!(
            assigned_work(&g, &tiers, "acct-other", Some(&mine.to_string()))
                .expect("work")
                .is_empty()
        );
        assert!(assigned_work(&g, &tiers, "", None)
            .expect("work")
            .is_empty());
    }

    /// The chosen firmware for a model is listed as model, version, platform and note, and nothing
    /// else. Listing the image id or its hash would not leak (the credential check withholds a
    /// 64-hex digest, and the id is no secret) but would claim a reading the gate cannot deliver,
    /// so this pins the allowlist itself, not what the detector happens to catch.
    #[test]
    fn a_firmware_target_lists_its_version_and_never_its_image_or_hash() {
        let row = NODES
            .iter()
            .find(|r| r.kind == NodeKind::FirmwareTarget)
            .expect("firmware targets are read");
        let mut listed: Vec<u32> = row.fields.iter().map(|(k, _)| k.0).collect();
        listed.sort_unstable();
        let mut want: Vec<u32> = [
            FirmwareTargetField::Model,
            FirmwareTargetField::Version,
            FirmwareTargetField::Platform,
            FirmwareTargetField::Note,
        ]
        .iter()
        .map(|f| f.key().0)
        .collect();
        want.sort_unstable();
        assert_eq!(listed, want);
    }

    /// A device's hold reason and a target's note are typed sentences. An AI key reads them at
    /// layout, like a cable's label; a view link carries them only when its maker ticks Notes.
    #[test]
    fn a_layout_only_view_link_carries_no_firmware_hold_or_target_note() {
        use fathom_graph::BatchId;
        use fathom_ir::scalar;
        let mut g = Graph::new();
        g.begin_batch(BatchId(fathom_id::Ulid(950)), "view link firmware fixture")
            .expect("open batch");
        let device = g
            .insert_node(NodeKind::Device, fathom_id::Ulid(951), prov(9))
            .expect("device");
        g.set_field(
            device.into(),
            DeviceField::FirmwareHold.key(),
            scalar::Text("held for the audit".into()),
            prov(9),
        )
        .expect("hold");
        let target = g
            .insert_node(NodeKind::FirmwareTarget, fathom_id::Ulid(952), prov(9))
            .expect("target");
        g.set_field(
            target.into(),
            FirmwareTargetField::Note.key(),
            scalar::Text("ship after the freeze".into()),
            prov(9),
        )
        .expect("note");
        g.end_batch().expect("close batch");

        let canon = |out: &PublicSnapshot| {
            String::from_utf8(fathom_workspace::write_plain(&out.graph).expect("plain")).unwrap()
        };
        let layout: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
        let text = canon(&public_snapshot(&g, &layout, 1).expect("a snapshot"));
        for line in ["held for the audit", "ship after the freeze"] {
            assert!(!text.contains(line), "{line} left at layout: {text}");
        }
        let notes: BTreeSet<Tier> = [Tier::Layout, Tier::Notes].into_iter().collect();
        let text = canon(&public_snapshot(&g, &notes, 1).expect("a snapshot"));
        for line in ["held for the audit", "ship after the freeze"] {
            assert!(text.contains(line), "{line} missing with notes: {text}");
        }
        let read = reading(&g, &layout).expect("a reading");
        let read = String::from_utf8(read.document.to_canonical_bytes()).unwrap();
        assert!(read.contains("held for the audit"), "{read}");
        assert!(read.contains("firmware_hold"), "{read}");
    }

    /// ADR-0096: a spare in transit reaches an AI by its state and when it is due, at every tier,
    /// and its tracking number and carrier never do.
    #[test]
    fn a_shipment_shows_its_state_and_due_but_never_its_tracking_number() {
        use fathom_graph::BatchId;
        use fathom_ir::generated::ir_types::{StockItemPart, StockItemState};
        use fathom_ir::scalar;
        let mut g = Graph::new();
        g.begin_batch(BatchId(fathom_id::Ulid(90)), "ai_reading shipment")
            .expect("open batch");
        let item = g
            .insert_node(NodeKind::StockItem, fathom_id::Ulid(91), prov(9))
            .expect("item");
        g.set_field(
            item.into(),
            StockItemField::Part.key(),
            StockItemPart::from_token("optic"),
            prov(9),
        )
        .expect("part");
        g.set_field(
            item.into(),
            StockItemField::State.key(),
            StockItemState::from_token("in_transit"),
            prov(9),
        )
        .expect("state");
        g.set_field(
            item.into(),
            StockItemField::Model.key(),
            scalar::Identifier("SFP-10G-LR".into()),
            prov(9),
        )
        .expect("model");
        g.set_field(
            item.into(),
            StockItemField::Due.key(),
            scalar::Text("2026-12-18".into()),
            prov(9),
        )
        .expect("due");
        g.set_field(
            item.into(),
            StockItemField::Carrier.key(),
            scalar::Text("Speedy Couriers".into()),
            prov(9),
        )
        .expect("carrier");
        g.set_field(
            item.into(),
            StockItemField::Tracking.key(),
            scalar::Text("1Z999AA10123456784".into()),
            prov(9),
        )
        .expect("tracking");
        g.end_batch().expect("close batch");
        let tiers: BTreeSet<Tier> = Tier::ALL.into_iter().collect();
        let all = String::from_utf8(
            reading(&g, &tiers)
                .expect("a reading")
                .document
                .to_canonical_bytes(),
        )
        .unwrap();
        assert!(
            all.contains("in_transit") && all.contains("2026-12-18"),
            "{all}"
        );
        assert!(!all.contains("1Z999AA10123456784"), "{all}");
        assert!(!all.contains("Speedy Couriers"), "{all}");
    }

    /// A plan and its steps are read at `layout`; what a step says before and after only at
    /// `notes`; who wrote it and the stored edit never.
    #[test]
    fn a_plan_is_read_without_its_author_or_stored_edit() {
        use fathom_graph::BatchId;
        use fathom_ir::scalar;
        let mut g = Graph::new();
        g.begin_batch(BatchId(fathom_id::Ulid(80)), "ai_reading plan fixture")
            .expect("open batch");
        let plan = g
            .insert_node(NodeKind::MaintenancePlan, fathom_id::Ulid(81), prov(8))
            .expect("plan");
        for (key, text) in [
            (MaintenancePlanField::Title.key(), "Move uplinks to sw2"),
            (MaintenancePlanField::Author.key(), "Dana Writer"),
        ] {
            g.set_field(plan.into(), key, scalar::Text(text.into()), prov(8))
                .expect("plan field");
        }
        let step = g
            .insert_node(NodeKind::PlanStep, fathom_id::Ulid(82), prov(8))
            .expect("step");
        for (key, text) in [
            (PlanStepField::Change.key(), "Recable port 1"),
            (PlanStepField::Before.key(), "On sw1 port 1"),
            (PlanStepField::Edit.key(), "cable\tstored-edit-line"),
        ] {
            g.set_field(step.into(), key, scalar::Text(text.into()), prov(8))
                .expect("step field");
        }
        g.insert_edge(EdgeKind::HasStep, fathom_id::Ulid(83), plan, step, prov(8))
            .expect("has step");
        g.end_batch().expect("close batch");

        let layout: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
        let text =
            String::from_utf8(reading(&g, &layout).unwrap().document.to_canonical_bytes()).unwrap();
        assert!(text.contains("Move uplinks to sw2"), "{text}");
        assert!(text.contains("Recable port 1"), "{text}");
        assert!(text.contains("HasStep"), "{text}");
        assert!(!text.contains("On sw1 port 1"), "{text}");
        assert!(!text.contains("Dana Writer"), "{text}");
        assert!(!text.contains("stored-edit-line"), "{text}");

        let notes: BTreeSet<Tier> = [Tier::Notes].into_iter().collect();
        let text =
            String::from_utf8(reading(&g, &notes).unwrap().document.to_canonical_bytes()).unwrap();
        assert!(text.contains("On sw1 port 1"), "{text}");
        assert!(!text.contains("Dana Writer"), "{text}");
        assert!(!text.contains("stored-edit-line"), "{text}");
    }
}
