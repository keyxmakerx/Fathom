//! Stage 5 and 6 — bind and resolve: statements become a typed graph
//! fragment (`14` §7).
//!
//! Only terminals bind; `upsert` is within the fragment, never onto a graph;
//! a scalar parse failure does not fail the line. The fragment mints no
//! ULIDs — `fathom-id` deliberately has no constructor that reads a clock or
//! an RNG, so nodes are dense indices and identity is the store weld's work
//! (§4.8).

use std::collections::{BTreeMap, BTreeSet};

use fathom_ir::bag::FieldKey;
use fathom_ir::generated::ir_types::{
    AddressFamily, DnsServerRole, DnsServerSoftware, EdgeKind, EstablishTunnels, Family,
    HostProtocol, HostService, IkePolicyMode, IpsecProposalProtocol, IpsecVpnDfBit, NatPoolNatType,
    NatRuleSetNatType, NodeKind, PolicyAction, ProtocolAdjacencyNetworkType,
    RoutingProtocolProtocol, VirtualServerSourceTranslation,
};
use fathom_ir::scalar::{self, Scalar};
use fathom_ir::value::{self, PeerSpec};

use crate::dict::{
    Dictionary, EdgeTarget, Entry, KindSpec, ListTy, Match, NatActionSpec, NatScopeSpec,
    NextHopConst, NodeSpec, SetEnumTy, ValueSpec, ValueTy,
};
use crate::frame::{ByteSpan, Diag, LineOrdinal, LineOutcome, Outcome, ShapeError};
use crate::redact;
use crate::shape::{self, Stmt, StmtTree};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct FragNodeId(pub u32); // dense index, creation order

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fragment {
    /// nodes[0] is always the implicit Device node (kind Device, no owner) —
    /// the unit a configuration file is a configuration file of (schema
    /// Device doc). Its platform field is NOT set here; that is the store
    /// weld's decision (§10 item 1).
    pub nodes: Vec<FragNode>,
    pub edges: Vec<FragEdge>,
    pub pending: Vec<PendingEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FragNode {
    pub kind: NodeKind,
    /// Containment parent within the fragment. The store weld materialises
    /// the Has* containment edges from this; the fragment does not carry
    /// them as FragEdges.
    pub owner: Option<FragNodeId>,
    pub fields: Vec<FieldAssertion>, // first-assertion order
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldAssertion {
    pub key: FieldKey,
    pub value: BoundValue,
    pub prov: BindProv,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FragEdge {
    pub kind: EdgeKind,
    pub from: FragNodeId,
    pub to: FragNodeId,
    pub fields: Vec<FieldAssertion>,
    pub prov: BindProv,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingEdge {
    pub kind: EdgeKind,
    pub from: FragNodeId,
    pub target: PendingTarget,
    pub fields: Vec<FieldAssertion>,
    pub prov: BindProv,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PendingTarget {
    ByName {
        kind: NodeKind,
        name: scalar::Identifier,
    },
    InterfaceUnit {
        kind: NodeKind,
        name: scalar::Identifier,
        unit: u32,
    },
}

/// The slice's provenance: enough for the store weld to construct
/// Origin::Parsed later; nothing invented beyond what ingest knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BindProv {
    pub line: LineOrdinal,
    pub span: ByteSpan, // post-redaction (14 §9.5)
    /// Index into the dictionary's entry list; the id string is reachable
    /// through the Dictionary.
    pub entry: u16,
}

/// Exactly the value types §4.7's tables bind — closed; a new variant is a
/// §7 trigger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundValue {
    Identifier(scalar::Identifier),
    /// The four `@interface_like` kinds declare `name: InterfaceName`, not
    /// `Identifier` (WO-09 §10 item 9's answer: where the dictionary and the
    /// schema disagree, the dictionary is wrong — ADR-0008).
    InterfaceName(scalar::InterfaceName),
    AuthMethod(scalar::AuthMethod),
    DhGroup(scalar::DhGroup),
    IntegrityAlgorithm(scalar::IntegrityAlgorithm),
    EncryptionAlgorithm(scalar::EncryptionAlgorithm),
    Seconds(scalar::Seconds),
    Kilobytes(scalar::Kilobytes),
    IkeVersion(scalar::IkeVersion),
    IpPrefix(scalar::IpPrefix),
    InterfaceAddress(scalar::InterfaceAddress),
    Secret(scalar::SecretPlaceholder),
    Peer(PeerSpec),
    U8(u8),
    U32(u32),
    IkePolicyMode(IkePolicyMode),
    IpsecProposalProtocol(IpsecProposalProtocol),
    EstablishTunnels(EstablishTunnels),
    DfBit(IpsecVpnDfBit),
    AddressFamily(AddressFamily),
    FamilySet(BTreeSet<Family>),
    HostServiceSet(BTreeSet<HostService>),
    /// Free text — an interface or unit `description`. The lexer has already
    /// stripped the quotes and resolved the escapes, so what lands here is the
    /// operator's sentence and not its Junos spelling.
    Text(scalar::Text),
    Fqdn(scalar::Fqdn),
    // ---- added 2026-08-15 by the branch-coverage widening.
    /// A flag statement's truth value (`ValueSpec::ConstBool`). Both slices of
    /// 2026-08-15 needed it; it is the first bool the binder has produced.
    Bool(bool),
    VlanId(scalar::VlanId),
    TzName(scalar::TzName),
    /// Reached from the branch-coverage widening (`NtpServer.address`) and from
    /// the routing slice alike -- one variant, because there is one scalar.
    IpAddr(scalar::IpAddr),
    U16(u16),
    HostProtocolSet(BTreeSet<HostProtocol>),
    // --- the routing slice (2026-08-15) --------------------------------------
    // One variant per slot type `RoutingProtocol`, `ProtocolAdjacency` and
    // `RoutingInstance.router_id` declare.
    Ip4Addr(scalar::Ip4Addr),
    Asn(scalar::Asn),
    OspfAreaId(scalar::OspfAreaId),
    Bandwidth(scalar::Bandwidth),
    RoutingProtocolProtocol(RoutingProtocolProtocol),
    ProtocolAdjacencyNetworkType(ProtocolAdjacencyNetworkType),
    /// Added 2026-08-15 by the OPNsense slice: a firewall rule's verdict.
    /// `SecurityPolicy.action` is the only slot of this type, and the CSV's
    /// `action` column is the only thing that reaches it today.
    PolicyAction(PolicyAction),
    // --- values that name other nodes of the fragment (2026-10-03, schema 0.17) ---
    /// `PolicySet.scope`. Holds fragment indices; the weld swaps in the store ids.
    Scope(BoundScope),
    /// `AddressObject.value`.
    Address(value::AddressValue),
    /// `StaticRoute.next_hop`, one or more, in the order the statements said them.
    NextHops(Vec<BoundNextHop>),
    // --- NAT on firewalls (schema 0.39, 2026-11-02) ---------------------------
    L4Port(scalar::L4Port),
    NatRuleSetNatType(NatRuleSetNatType),
    NatPoolNatType(NatPoolNatType),
    // --- DNS servers (schema 0.47, MOD-12) ------------------------------------
    DnsServerSoftware(DnsServerSoftware),
    DnsServerRole(DnsServerRole),
    // --- load balancers (schema 0.43, F5-4) ------------------------------------
    IpProtocol(scalar::IpProtocol),
    VirtualServerSourceTranslation(VirtualServerSourceTranslation),
    /// `DnsServer.forwarders`, in statement order.
    IpAddrs(Vec<scalar::IpAddr>),
    /// `NatRule.match_source` / `match_destination`, in statement order.
    IpPrefixes(Vec<scalar::IpPrefix>),
    /// `NatRule.match_destination_port`, in statement order.
    L4Ports(Vec<scalar::L4Port>),
    /// `NatRuleSet.from` / `.to`. Holds a fragment index; the weld swaps in the store id.
    NatScope(BoundNatScope),
    NatAction(value::NatAction),
}

/// `NatScope` as the fragment knows it. A routing-instance scope is not read:
/// the reader does not bind named routing instances at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundNatScope {
    Zone(FragNodeId),
    Interface(FragNodeId),
}

/// `PolicyScope` as the fragment knows it: zones are fragment nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundScope {
    ZonePair { from: FragNodeId, to: FragNodeId },
}

/// `NextHop` as the fragment knows it: an interface unit is a fragment node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundNextHop {
    Address(scalar::IpAddr),
    Discard,
    Reject,
    Interface(FragNodeId),
}

// ---------------------------------------------------------------------------
// The binder
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct Deferred {
    /// The statement, by its place in the slice bound, that asked for the edge.
    stmt: usize,
    kind: EdgeKind,
    from: FragNodeId,
    target: PendingTarget,
    /// A second kind the name may belong to, tried when `target` finds nothing.
    also: Option<NodeKind>,
    fields: Vec<FieldAssertion>,
    prov: BindProv,
}

/// A next hop that names an interface unit, resolved once every statement has
/// been read (the unit's own lines may come after the route's).
struct DeferredHop {
    node: FragNodeId,
    key: FieldKey,
    target: PendingTarget,
    prov: BindProv,
    /// How far the statement was understood, for the residue row if the unit
    /// never turns up.
    consumed: u8,
    /// The unit is a NAT rule set's `from interface`, not a next hop.
    nat_scope: bool,
}

struct Builder {
    nodes: Vec<FragNode>,
    /// (kind index, owner, key text) -> node. A BTreeMap, never a HashMap:
    /// iteration order is part of the output (invariant 9).
    index: BTreeMap<(usize, Option<u32>, String), FragNodeId>,
    /// The same nodes by (kind index, key text, owner), for [`Builder::find`]: a lookup by
    /// name is then a range, not a walk over every node (the security round on #540: 20,000
    /// self IPs naming undefined traffic groups took 46 s).
    by_name: BTreeMap<(usize, String, Option<u32>), FragNodeId>,
    deferred: Vec<Deferred>,
    hops: Vec<DeferredHop>,
    /// Edges between two nodes the same statement bound (`to: { node: n0 }`):
    /// nothing to resolve, so they skip the deferred pass.
    local_edges: Vec<FragEdge>,
    /// The statement each of `local_edges` came from.
    local_stmts: Vec<usize>,
    /// The statement being bound, by its place in the slice.
    at: usize,
    /// The statements that wrote something: a node made, a field it did not have, an edge
    /// written or kept pending (#540's final check: only these are kept from a BIG-IP paste).
    used: BTreeSet<usize>,
}

pub(crate) fn bind(
    tree: &StmtTree,
    stmts: &[Stmt],
    matches: &[Match],
    dict: &Dictionary,
    outcomes: &mut [Outcome],
) -> Fragment {
    bind_with(tree, stmts, matches, dict, outcomes, None).0
}

/// [`bind`] for BIG-IP, where a second edge past a bound of one keeps the first. An HA unit
/// gives one VLAN two self IPs, its own and the floating one, and `L3Interface` is `0..1` from
/// the VLAN: without this the store refuses the whole paste. Only the edge is not written; the
/// line and its nodes stand. A second edge to a name the paste never defines (a second
/// `traffic-group` on one self) is not written either, and its line is left unread and added to
/// `unread`, so the allowlist destroys the whole line. Not shared: on Junos the last value set
/// wins, so keeping the first would be wrong there (the security round on #540).
pub(crate) fn bind_keep_first(
    tree: &StmtTree,
    stmts: &[Stmt],
    matches: &[Match],
    dict: &Dictionary,
    outcomes: &mut [Outcome],
    unread: &mut BTreeSet<u32>,
) -> Fragment {
    bind_with(tree, stmts, matches, dict, outcomes, Some(unread)).0
}

/// [`bind_keep_first`], and which statements, by their place in `stmts`, wrote something: a
/// node made, a field the node did not have, an edge written or kept pending. A statement that
/// repeats a value, conflicts with one, or asks for an edge past a bound wrote nothing.
pub(crate) fn bind_keep_first_used(
    tree: &StmtTree,
    stmts: &[Stmt],
    matches: &[Match],
    dict: &Dictionary,
    outcomes: &mut [Outcome],
    unread: &mut BTreeSet<u32>,
) -> (Fragment, BTreeSet<usize>) {
    bind_with(tree, stmts, matches, dict, outcomes, Some(unread))
}

fn bind_with(
    tree: &StmtTree,
    stmts: &[Stmt],
    matches: &[Match],
    dict: &Dictionary,
    outcomes: &mut [Outcome],
    mut unread: Option<&mut BTreeSet<u32>>,
) -> (Fragment, BTreeSet<usize>) {
    let keep_first = unread.is_some();
    let mut b = Builder {
        nodes: vec![FragNode {
            kind: NodeKind::Device,
            owner: None,
            fields: Vec::new(),
        }],
        index: BTreeMap::new(),
        by_name: BTreeMap::new(),
        deferred: Vec::new(),
        hops: Vec::new(),
        local_edges: Vec::new(),
        local_stmts: Vec::new(),
        at: 0,
        used: BTreeSet::new(),
    };
    b.index.insert(
        (NodeKind::Device.index(), None, String::new()),
        FragNodeId(0),
    );
    b.by_name.insert(
        (NodeKind::Device.index(), String::new(), None),
        FragNodeId(0),
    );

    for (idx, stmt) in stmts.iter().enumerate() {
        let m = match matches.get(idx) {
            Some(m) => *m,
            None => continue,
        };
        // **A QUARANTINED LINE DOES NOT BIND. INVARIANT 3.**
        //
        // The gate quarantines by destroying a line's bytes in the capture and
        // replacing them with a shape sketch — but a quarantine `Edit` carries
        // `node: None`, so unlike a value redaction it never re-points the
        // tree's segment at a marker. The segment still holds the ORIGINAL
        // text. Bind then ran over it, stored it in the fragment, and
        // overwrote the line's outcome back to `Bound`.
        //
        // The result was a capture that reads `<quoted:89>`, a ledger that says
        // the line was understood, an empty residue list, and a fragment field
        // holding `-----BEGIN RSA PRIVATE KEY-----MIIEow…` in full. Everything
        // an operator or a reviewer would look at said the key was gone.
        //
        // Reproduced on BOTH front ends at this commit before the fix — Junos
        // `set interfaces ge-0/0/0 description "<PEM>"` and an OPNsense
        // `description` cell holding the same — so this is not the table path's
        // bug, it is a pre-existing one the table path widened by binding free
        // text out of an arbitrary vendor column.
        //
        // Skipping is the whole fix and it loses nothing silently: the line
        // keeps its `Quarantined` outcome, which is what puts it on the residue
        // list with its label and its byte count. The alternative — re-pointing
        // every node on a quarantined line inside `gate` — is more code doing
        // the same thing later, and it would still have to be trusted not to
        // miss a node.
        let quarantined = outcomes
            .get(stmt.line.0 as usize)
            .map(|o| matches!(o.outcome, LineOutcome::Quarantined { .. }))
            .unwrap_or(false);
        if quarantined {
            continue;
        }
        b.at = idx;
        bind_statement(&mut b, tree, dict, stmt, m, outcomes);
    }

    // Next hops that name an interface unit. One that does not resolve inside
    // the fragment is not written (a route to a unit nobody said exists would
    // be a guess) and is diagnosed on its own line.
    for hop in std::mem::take(&mut b.hops) {
        match resolve(&b, &hop.target) {
            Some(unit) => {
                let mut diags = Vec::new();
                let value = if hop.nat_scope {
                    BoundValue::NatScope(BoundNatScope::Interface(unit))
                } else {
                    BoundValue::NextHops(vec![BoundNextHop::Interface(unit)])
                };
                b.assert_node(hop.node, hop.key, value, hop.prov, &mut diags);
            }
            None => {
                // The route exists but its hop was not understood: the line is
                // residue (with its own bytes), never reported as read.
                if let Some(o) = outcomes.get_mut(hop.prov.line.0 as usize) {
                    o.diags.push(Diag::ValueUnparsed { key: hop.key });
                    o.outcome = LineOutcome::Unmapped {
                        known_prefix: hop.consumed,
                    };
                }
            }
        }
    }

    // 14 §7.3's deferred resolution, restricted to the fragment: scope is
    // pinned `Fragment`, so unresolved is always Pending, never Broken.
    let mut edges: Vec<FragEdge> = Vec::new();
    let mut bounds = Bounds::default();
    let local_stmts = std::mem::take(&mut b.local_stmts);
    for (edge, at) in std::mem::take(&mut b.local_edges)
        .into_iter()
        .zip(local_stmts)
    {
        let said = bounds.said(&edges, &edge);
        if said || keep_first && bounds.over(&edge) {
            if !said {
                // Past a bound, between nodes the statements made: every name in it is a node's
                // (an HA unit's floating self IP names its VLAN as the unit's own does).
                b.used.insert(at);
            }
            continue;
        }
        bounds.add(&edge);
        edges.push(edge);
        b.used.insert(at);
    }
    let mut pending_stmts: Vec<usize> = Vec::new();
    let mut pending: Vec<PendingEdge> = Vec::new();
    // Which pending edges each (kind, from, target) has, so a duplicate is found among those
    // alone: one `from` with many targets (a self with many traffic groups) is not walked.
    let mut pending_from: BTreeMap<(usize, u32, PendingTarget), Vec<usize>> = BTreeMap::new();
    let deferred_all = std::mem::take(&mut b.deferred);
    for deferred in &deferred_all {
        let found = resolve(&b, &deferred.target).or_else(|| {
            let kind = deferred.also?;
            match &deferred.target {
                PendingTarget::ByName { name, .. } => b.find(kind, &name.0),
                PendingTarget::InterfaceUnit { .. } => None,
            }
        });
        match found {
            Some(to) => {
                let edge = FragEdge {
                    kind: deferred.kind,
                    from: deferred.from,
                    to,
                    fields: deferred.fields.clone(),
                    prov: deferred.prov,
                };
                let said = bounds.said(&edges, &edge);
                if !(said || keep_first && bounds.over(&edge)) {
                    bounds.add(&edge);
                    edges.push(edge);
                    b.used.insert(deferred.stmt);
                } else if !said {
                    // Past a bound, to a node the bound statements define: the name is one the
                    // paste gives an object, so the line says nothing that is not read elsewhere
                    // (an HA unit's floating self IP names its VLAN as the unit's own does).
                    b.used.insert(deferred.stmt);
                }
            }
            None if deferred.also == Some(NodeKind::AddressSet) => {
                // A policy names an address the paste never defines (a zone-scoped
                // book, a predefined name). Dropping the edge would store a smaller
                // match than the device has, so the name gets a node with no value:
                // the match is there, and a reader can only say it could not
                // establish what it covers. The line is residue, not read.
                if let PendingTarget::ByName { name, .. } = &deferred.target {
                    let (to, _) = b.upsert(NodeKind::AddressObject, None, &name.0);
                    if let (Some(k), Ok(ident)) = (
                        dict.field_key("AddressObject", "name"),
                        scalar::Identifier::parse(&name.0),
                    ) {
                        let mut diags = Vec::new();
                        b.assert_node(
                            to,
                            FieldKey(k),
                            BoundValue::Identifier(ident),
                            deferred.prov,
                            &mut diags,
                        );
                    }
                    let edge = FragEdge {
                        kind: deferred.kind,
                        from: deferred.from,
                        to,
                        fields: deferred.fields.clone(),
                        prov: deferred.prov,
                    };
                    if !bounds.said(&edges, &edge) {
                        bounds.add(&edge);
                        edges.push(edge);
                    }
                    b.used.insert(deferred.stmt);
                    if let Some(o) = outcomes.get_mut(deferred.prov.line.0 as usize) {
                        o.outcome = LineOutcome::Unmapped { known_prefix: 0 };
                    }
                }
            }
            None => {
                let edge = PendingEdge {
                    kind: deferred.kind,
                    from: deferred.from,
                    target: deferred.target.clone(),
                    fields: deferred.fields.clone(),
                    prov: deferred.prov,
                };
                // Past a bound of one, a repeat is not folded into the edge it repeats: only the
                // first stands below, so a repeat of a later one is not kept for being a repeat.
                let bounded = keep_first && out_bound_one(edge.kind);
                let from = pending_from
                    .entry((edge.kind.index(), edge.from.0, edge.target.clone()))
                    .or_default();
                if bounded
                    || !from
                        .iter()
                        .any(|at| pending.get(*at).is_some_and(|e| same_pending(e, &edge)))
                {
                    from.push(pending.len());
                    pending.push(edge);
                    pending_stmts.push(deferred.stmt);
                }
            }
        }
    }
    if keep_first {
        // An edge to a name the paste never defines does not count against the bound: every
        // resolved edge was written above. Past a bound of one, a pending edge is not kept when
        // its `from` already has a resolved one, or an earlier pending one; its line is unread.
        let mut kept: Vec<PendingEdge> = Vec::new();
        let mut kept_stmts: Vec<usize> = Vec::new();
        for (edge, at) in pending.into_iter().zip(std::mem::take(&mut pending_stmts)) {
            if out_bound_one(edge.kind) && !bounds.out.insert((edge.kind.index(), edge.from.0)) {
                if let Some(o) = outcomes.get_mut(edge.prov.line.0 as usize) {
                    o.outcome = LineOutcome::Unmapped { known_prefix: 0 };
                }
                if let Some(lines) = unread.as_deref_mut() {
                    lines.insert(edge.prov.line.0);
                }
                continue;
            }
            kept.push(edge);
            kept_stmts.push(at);
        }
        pending = kept;
        pending_stmts = kept_stmts;
    }
    b.used.extend(pending_stmts);

    (
        Fragment {
            nodes: b.nodes,
            edges,
            pending,
        },
        b.used,
    )
}

/// The `from` and `to` ends the written edges already use, for each kind with a bound of one,
/// so a bound is checked without a walk over every edge.
/// It also holds which written edges each (kind, from, to) has, so a duplicate is found among
/// those alone and not by a walk over every edge (as for pending ones).
#[derive(Default)]
struct Bounds {
    out: BTreeSet<(usize, u32)>,
    inn: BTreeSet<(usize, u32)>,
    from: BTreeMap<(usize, u32, u32), Vec<usize>>,
    written: usize,
}

impl Bounds {
    /// Whether `edge` is already written, as [`same_edge`] says.
    fn said(&self, edges: &[FragEdge], edge: &FragEdge) -> bool {
        self.from
            .get(&(edge.kind.index(), edge.from.0, edge.to.0))
            .is_some_and(|ats| {
                ats.iter()
                    .any(|at| edges.get(*at).is_some_and(|e| same_edge(e, edge)))
            })
    }

    /// Would `edge` give its `from` more edges of its kind than the schema's upper bound, or its
    /// `to` more than the inward one? Only a bound of one is checked: it is the only one a
    /// statement-by-statement reader meets.
    fn over(&self, edge: &FragEdge) -> bool {
        let k = edge.kind.index();
        (out_bound_one(edge.kind) && self.out.contains(&(k, edge.from.0)))
            || (edge.kind.in_bound_l0().max == Some(1) && self.inn.contains(&(k, edge.to.0)))
    }

    /// Records `edge`, which the caller pushes onto the written edges next.
    fn add(&mut self, edge: &FragEdge) {
        let k = edge.kind.index();
        self.from
            .entry((k, edge.from.0, edge.to.0))
            .or_default()
            .push(self.written);
        self.written += 1;
        if out_bound_one(edge.kind) {
            self.out.insert((k, edge.from.0));
        }
        if edge.kind.in_bound_l0().max == Some(1) {
            self.inn.insert((k, edge.to.0));
        }
    }
}

fn out_bound_one(kind: EdgeKind) -> bool {
    kind.out_bound_l0().max == Some(1)
}

fn same_edge(a: &FragEdge, b: &FragEdge) -> bool {
    a.kind == b.kind && a.from == b.from && a.to == b.to && a.fields == b.fields
}

fn same_pending(a: &PendingEdge, b: &PendingEdge) -> bool {
    a.kind == b.kind && a.from == b.from && a.target == b.target && a.fields == b.fields
}

fn bind_statement(
    b: &mut Builder,
    tree: &StmtTree,
    dict: &Dictionary,
    stmt: &Stmt,
    m: Match,
    outcomes: &mut [Outcome],
) {
    let slot = stmt.line.0 as usize;
    if matches!(
        outcomes.get(slot).map(|o| &o.outcome),
        Some(LineOutcome::Unshaped { .. })
    ) {
        return;
    }
    let entry_idx = match m.entry {
        Some(e) => e,
        None => {
            merge(
                outcomes,
                slot,
                LineOutcome::Unmapped {
                    known_prefix: cap_u8(m.known_prefix),
                },
                Vec::new(),
            );
            return;
        }
    };
    let entry = match dict.entry(entry_idx) {
        Some(e) => e,
        None => return,
    };
    if entry.nodes.is_empty() && entry.edges.is_empty() {
        // A secret-only entry catalogues a credential without modelling the
        // stanza: the line is residue, preserved and counted (§4.7).
        merge(
            outcomes,
            slot,
            LineOutcome::Unmapped {
                known_prefix: cap_u8(m.consumed),
            },
            Vec::new(),
        );
        return;
    }

    let prov = BindProv {
        line: stmt.line,
        span: stmt.span,
        entry: entry_idx.min(u16::MAX as usize) as u16,
    };
    let seg = |name: &str| -> Option<(String, Option<redact::RedactLabel>)> {
        let at = entry.capture_pos(name)?;
        let idx = stmt.path.get(at)?;
        Some((
            shape::seg_text(tree, *idx).to_owned(),
            redact::is_redacted(tree, *idx),
        ))
    };

    // Keys first: a node whose key capture was redacted, or does not parse as
    // an Identifier, cannot be identified — so nothing on the line may bind
    // (§4.6 rule 3). Nor can one whose key is also a closed-typed field of the
    // node and does not read as that type: `vlan internal order ascending` is
    // not VLAN `internal` (see [`key_reads_as_its_field`]).
    let mut keys: Vec<Option<String>> = Vec::new();
    for node in &entry.nodes {
        if let Some(word) = &node.key_const {
            keys.push(Some(word.clone()));
            continue;
        }
        match &node.key {
            None => keys.push(None),
            Some(names) => {
                // A composite key (more than one capture) joins the
                // resolved, already-validated component TEXTS with a NUL
                // byte: `Identifier::parse` requires printable ASCII, so a
                // NUL can never appear inside a validated component and this
                // join can never collide with a component's own text. The
                // joined string is used only as the fragment's dedup key
                // (`Builder::upsert`) — it is never stored as a field value.
                let mut parts: Vec<String> = Vec::with_capacity(names.len());
                let mut ok = true;
                for name in names {
                    match seg(name) {
                        Some((text, None))
                            if scalar::Identifier::parse(&text).is_ok()
                                && key_reads_as_its_field(dict, node, name, &text) =>
                        {
                            parts.push(text)
                        }
                        _ => {
                            ok = false;
                            break;
                        }
                    }
                }
                if !ok {
                    merge(
                        outcomes,
                        slot,
                        LineOutcome::Unshaped {
                            reason: ShapeError::KeyUnparsable,
                        },
                        Vec::new(),
                    );
                    return;
                }
                keys.push(Some(parts.join("\0")));
            }
        }
    }

    let mut diags: Vec<Diag> = Vec::new();
    let mut local: Vec<FragNodeId> = Vec::new();
    let mut fields_written = 0u16;
    let mut edges_made = 0u16;

    for (at, spec) in entry.nodes.iter().enumerate() {
        let key = keys.get(at).cloned().flatten().unwrap_or_default();
        let kind = match spec.kind {
            KindSpec::Fixed(k) => k,
            KindSpec::InterfaceLike => interface_like(&key),
        };
        let owner = spec.owner.and_then(|o| local.get(o).copied());
        let (id, is_new) = b.upsert(kind, owner, &key);
        local.push(id);
        if is_new {
            b.used.insert(b.at);
        }
        // Assign `ordinal` exactly once, at the moment the node is first
        // created — never on a later re-assertion, and never from the
        // statement's own line number, which would put the four different
        // statement forms that can each first-name a policy (bare stanza,
        // `match source-address`, `match destination-address`, `then`) in an
        // order that depends on which entry happened to run first rather
        // than on how many siblings already exist. `is_new` guarantees the
        // node has no fields yet, so this assertion can never conflict.
        if spec.ordinal_on_create && is_new {
            if let Some(k) = dict.field_key(kind.name(), "ordinal") {
                let ordinal = b
                    .nodes
                    .iter()
                    .filter(|n| n.kind == kind && n.owner == owner)
                    .count()
                    .saturating_sub(1) as u32;
                if b.assert_node(id, FieldKey(k), BoundValue::U32(ordinal), prov, &mut diags) {
                    fields_written = fields_written.saturating_add(1);
                    b.used.insert(b.at);
                }
            }
        }
        for field in &spec.fields {
            let key_id = match dict.field_key(kind.name(), &field.field) {
                Some(k) => FieldKey(k),
                None => continue,
            };
            // A next hop naming an interface unit waits for the whole paste.
            if let ValueSpec::NextHopFrom { from } = &field.value {
                if let Some(target) = hop_unit_target(entry, stmt, tree, from) {
                    b.hops.push(DeferredHop {
                        node: id,
                        key: key_id,
                        target,
                        prov,
                        consumed: cap_u8(m.consumed),
                        nat_scope: false,
                    });
                    continue;
                }
            }
            // So does a NAT rule set's `from interface ge-0/0/0.0`.
            if let ValueSpec::NatScope {
                scope: NatScopeSpec::InterfaceUnit,
                from,
            } = &field.value
            {
                match hop_unit_target(entry, stmt, tree, from) {
                    Some(target) => b.hops.push(DeferredHop {
                        node: id,
                        key: key_id,
                        target,
                        prov,
                        consumed: cap_u8(m.consumed),
                        nat_scope: true,
                    }),
                    None => diags.push(Diag::ValueUnparsed { key: key_id }),
                }
                continue;
            }
            match bound_value(b, dict, entry, stmt, tree, &field.value, prov, &mut diags) {
                Ok(value) => {
                    if b.assert_node(id, key_id, value, prov, &mut diags) {
                        fields_written = fields_written.saturating_add(1);
                        b.used.insert(b.at);
                    }
                }
                Err(()) => diags.push(Diag::ValueUnparsed { key: key_id }),
            }
        }
    }

    for spec in &entry.edges {
        let from = match local.get(spec.from).copied() {
            Some(f) => f,
            None => continue,
        };
        let also = match &spec.to {
            EdgeTarget::ByName { also, .. } => *also,
            EdgeTarget::InterfaceUnit { .. } | EdgeTarget::Node(_) => None,
        };
        let local_to = match &spec.to {
            EdgeTarget::Node(at) => match local.get(*at).copied() {
                Some(to) => Some(to),
                None => continue,
            },
            _ => None,
        };
        let target = match edge_target(entry, stmt, tree, &spec.to) {
            Some(t) => Some(t),
            None if local_to.is_some() => None,
            None => {
                if let Some(k) = dict.field_key(spec.kind.name(), "ordinal") {
                    diags.push(Diag::ValueUnparsed { key: FieldKey(k) });
                }
                continue;
            }
        };
        let mut fields: Vec<FieldAssertion> = Vec::new();
        if spec.ordinal_from_position {
            if let Some(k) = dict.field_key(spec.kind.name(), "ordinal") {
                fields.push(FieldAssertion {
                    key: FieldKey(k),
                    value: BoundValue::U8(stmt.list_pos.min(u32::from(u8::MAX)) as u8),
                    prov,
                });
            }
        }
        for field in &spec.fields {
            let key_id = match dict.field_key(spec.kind.name(), &field.field) {
                Some(k) => FieldKey(k),
                None => continue,
            };
            match bound_value(b, dict, entry, stmt, tree, &field.value, prov, &mut diags) {
                Ok(value) => {
                    merge_assertion(&mut fields, key_id, value, prov, &mut diags);
                }
                Err(()) => diags.push(Diag::ValueUnparsed { key: key_id }),
            }
        }
        match (local_to, target) {
            (Some(to), _) => {
                b.local_edges.push(FragEdge {
                    kind: spec.kind,
                    from,
                    to,
                    fields,
                    prov,
                });
                b.local_stmts.push(b.at);
            }
            (None, Some(target)) => b.deferred.push(Deferred {
                stmt: b.at,
                kind: spec.kind,
                from,
                target,
                also,
                fields,
                prov,
            }),
            (None, None) => continue,
        }
        edges_made = edges_made.saturating_add(1);
    }

    let node = local.first().copied().unwrap_or(FragNodeId(0));

    // A statement that said MORE than the entry modelled is residue, even
    // though the entry's own nodes and edges bound.
    //
    // `set security ike gateway GW-B dead-peer-detection always-send interval
    // 10 threshold 3` matches the four-segment bare-stanza entry: the gateway
    // genuinely exists and binding its name loses nothing, but `always-send
    // interval 10 threshold 3` went nowhere. Reporting that line `Bound` would
    // break `14`'s one governing rule — NOTHING PARSED IS SILENTLY LOST — by
    // taking it off the residue list the operator reads.
    //
    // The rule is stated over `consumed` vs the statement's own depth rather
    // than over `partial`, because the same loss is reachable through a
    // non-partial entry whenever a real config carries a sub-statement the
    // entry's path stops short of. Adding the bare stanzas (2026-08-15) made
    // it common; it was always possible.
    //
    // The gate is unaffected either way: `redact::gate_statement` already
    // scans `m.consumed..segs.len()` as argument tokens, so a credential in
    // the unmodelled tail is caught whichever outcome the line carries.
    if m.consumed < stmt.path.len() {
        merge(
            outcomes,
            slot,
            LineOutcome::Unmapped {
                known_prefix: cap_u8(m.known_prefix.max(m.consumed)),
            },
            diags,
        );
        return;
    }

    merge(
        outcomes,
        slot,
        LineOutcome::Bound {
            node,
            fields: fields_written,
            edges: edges_made,
        },
        diags,
    );
}

fn cap_u8(n: usize) -> u8 {
    n.min(u8::MAX as usize) as u8
}

/// `@interface_like`: the kind is the prefix before the first ASCII digit —
/// `st` -> TunnelInterface, `reth` -> RethInterface, `ae` ->
/// AggregateInterface, anything else -> Interface (§4.7).
fn interface_like(name: &str) -> NodeKind {
    let prefix: String = name.chars().take_while(|c| !c.is_ascii_digit()).collect();
    match prefix.as_str() {
        "st" => NodeKind::TunnelInterface,
        "reth" => NodeKind::RethInterface,
        // Arista's bundles are `Port-Channel1`.
        "ae" | "Port-Channel" => NodeKind::AggregateInterface,
        _ => NodeKind::Interface,
    }
}

impl Builder {
    /// Returns the node and whether this call just created it (`true`) or
    /// found it already in the fragment (`false`) — the signal
    /// `ordinal_on_create` needs to fire exactly once per node.
    fn upsert(
        &mut self,
        kind: NodeKind,
        owner: Option<FragNodeId>,
        key: &str,
    ) -> (FragNodeId, bool) {
        let index_key = (kind.index(), owner.map(|FragNodeId(o)| o), key.to_owned());
        if let Some(id) = self.index.get(&index_key) {
            return (*id, false);
        }
        let id = FragNodeId(self.nodes.len() as u32);
        self.nodes.push(FragNode {
            kind,
            owner,
            fields: Vec::new(),
        });
        self.by_name
            .insert((kind.index(), key.to_owned(), index_key.1), id);
        self.index.insert(index_key, id);
        (id, true)
    }

    /// True when the assertion added a field the node did not have. A
    /// conflicting second assertion never overwrites; it diagnoses.
    fn assert_node(
        &mut self,
        id: FragNodeId,
        key: FieldKey,
        value: BoundValue,
        prov: BindProv,
        diags: &mut Vec<Diag>,
    ) -> bool {
        match self.nodes.get_mut(id.0 as usize) {
            Some(node) => merge_assertion(&mut node.fields, key, value, prov, diags),
            None => false,
        }
    }

    /// The node of `kind` keyed `key` under any owner: the one with no owner, else the lowest,
    /// as the walk over [`Builder::index`] in its order found it.
    fn find(&self, kind: NodeKind, key: &str) -> Option<FragNodeId> {
        self.by_name
            .range((kind.index(), key.to_owned(), None)..)
            .next()
            .filter(|((k, text, _), _)| *k == kind.index() && text == key)
            .map(|(_, id)| *id)
    }
}

/// The upsert law (§4.8): a second assertion with an equal value is
/// idempotent; a second assertion with a different value does not overwrite —
/// the first value stands and the conflict is visible in the ledger. Set
/// fields accumulate instead, coalescing duplicates.
fn merge_assertion(
    fields: &mut Vec<FieldAssertion>,
    key: FieldKey,
    value: BoundValue,
    prov: BindProv,
    diags: &mut Vec<Diag>,
) -> bool {
    if let Some(existing) = fields.iter_mut().find(|f| f.key == key) {
        match (&mut existing.value, &value) {
            (BoundValue::FamilySet(have), BoundValue::FamilySet(add)) => {
                have.extend(add.iter().cloned());
            }
            (BoundValue::HostServiceSet(have), BoundValue::HostServiceSet(add)) => {
                have.extend(add.iter().cloned());
            }
            (BoundValue::HostProtocolSet(have), BoundValue::HostProtocolSet(add)) => {
                have.extend(add.iter().cloned());
            }
            (BoundValue::NextHops(have), BoundValue::NextHops(add)) => {
                for hop in add {
                    if !have.contains(hop) {
                        have.push(*hop);
                    }
                }
            }
            (BoundValue::IpPrefixes(have), BoundValue::IpPrefixes(add)) => {
                for p in add {
                    if !have.contains(p) {
                        have.push(*p);
                    }
                }
            }
            (BoundValue::L4Ports(have), BoundValue::L4Ports(add)) => {
                for p in add {
                    if !have.contains(p) {
                        have.push(*p);
                    }
                }
            }
            (BoundValue::IpAddrs(have), BoundValue::IpAddrs(add)) => {
                for a in add {
                    if !have.contains(a) {
                        have.push(*a);
                    }
                }
            }
            (have, add) if have == add => {}
            _ => diags.push(Diag::ValueUnparsed { key }),
        }
        return false;
    }
    fields.push(FieldAssertion { key, value, prov });
    true
}

fn merge(outcomes: &mut [Outcome], slot: usize, outcome: LineOutcome, diags: Vec<Diag>) {
    let entry = match outcomes.get_mut(slot) {
        Some(e) => e,
        None => return,
    };
    entry.diags.extend(diags);
    match (&mut entry.outcome, &outcome) {
        (
            LineOutcome::Bound {
                fields: have,
                edges: have_edges,
                ..
            },
            LineOutcome::Bound {
                fields: add,
                edges: add_edges,
                ..
            },
        ) => {
            *have = have.saturating_add(*add);
            *have_edges = have_edges.saturating_add(*add_edges);
        }
        (LineOutcome::Bound { .. }, LineOutcome::Unmapped { .. }) => {}
        _ => entry.outcome = outcome,
    }
}

/// The captured, post-gate segment behind a capture name, plus whether the
/// gate redacted it.
fn capture(
    entry: &Entry,
    stmt: &Stmt,
    tree: &StmtTree,
    name: &str,
) -> Option<(String, Option<redact::RedactLabel>)> {
    let at = entry.capture_pos(name)?;
    let idx = stmt.path.get(at)?;
    Some((
        shape::seg_text(tree, *idx).to_owned(),
        redact::is_redacted(tree, *idx),
    ))
}

#[allow(clippy::too_many_arguments)]
fn bound_value(
    b: &mut Builder,
    dict: &Dictionary,
    entry: &Entry,
    stmt: &Stmt,
    tree: &StmtTree,
    spec: &ValueSpec,
    prov: BindProv,
    diags: &mut Vec<Diag>,
) -> Result<BoundValue, ()> {
    match spec {
        ValueSpec::ZonePair { from, to } => {
            let from = zone_ref(b, dict, entry, stmt, tree, from, prov, diags)?;
            let to = zone_ref(b, dict, entry, stmt, tree, to, prov, diags)?;
            Ok(BoundValue::Scope(BoundScope::ZonePair { from, to }))
        }
        ValueSpec::AddressPrefix { from } => {
            let (text, redacted) = capture(entry, stmt, tree, from).ok_or(())?;
            if redacted.is_some() {
                return Err(());
            }
            Ok(BoundValue::Address(value::AddressValue::Prefix(parse(
                &text,
            )?)))
        }
        ValueSpec::InterfaceAddressParts { addr, len } => {
            let (a, a_red) = capture(entry, stmt, tree, addr).ok_or(())?;
            let (l, l_red) = capture(entry, stmt, tree, len).ok_or(())?;
            if a_red.is_some() || l_red.is_some() {
                return Err(());
            }
            // Each half is checked alone before they are joined, so neither
            // can carry the other's separator: an address with no `/` in it,
            // a length of digits and nothing else.
            let ip: scalar::IpAddr = parse(&a)?;
            if l.is_empty() || l.len() > 3 || !l.bytes().all(|c| c.is_ascii_digit()) {
                return Err(());
            }
            Ok(BoundValue::InterfaceAddress(parse(&format!(
                "{}/{l}",
                ip.0
            ))?))
        }
        ValueSpec::NextHopFrom { from } => {
            let (text, redacted) = capture(entry, stmt, tree, from).ok_or(())?;
            if redacted.is_some() {
                return Err(());
            }
            let addr: scalar::IpAddr = parse(&text)?;
            Ok(BoundValue::NextHops(vec![BoundNextHop::Address(addr)]))
        }
        ValueSpec::AppendScalar { ty, from } => {
            let (text, redacted) = capture(entry, stmt, tree, from).ok_or(())?;
            if redacted.is_some() {
                return Err(());
            }
            Ok(match ty {
                ListTy::IpPrefix => BoundValue::IpPrefixes(vec![parse(&text)?]),
                ListTy::L4Port => BoundValue::L4Ports(vec![parse(&text)?]),
                ListTy::IpAddr => BoundValue::IpAddrs(vec![parse(&text)?]),
            })
        }
        ValueSpec::NatScope { scope, from } => match scope {
            NatScopeSpec::Zone => {
                let zone = zone_ref(b, dict, entry, stmt, tree, from, prov, diags)?;
                Ok(BoundValue::NatScope(BoundNatScope::Zone(zone)))
            }
            // Deferred by the caller; reaching here means it was not.
            NatScopeSpec::InterfaceUnit => Err(()),
        },
        ValueSpec::NatAction { action } => Ok(BoundValue::NatAction(match action {
            NatActionSpec::Interface => value::NatAction::Interface,
            NatActionSpec::Off => value::NatAction::Off,
            NatActionSpec::Pool { from } | NatActionSpec::Static { from } => {
                let (text, redacted) = capture(entry, stmt, tree, from).ok_or(())?;
                if redacted.is_some() {
                    return Err(());
                }
                match action {
                    NatActionSpec::Pool { .. } => value::NatAction::Pool(parse(&text)?),
                    _ => value::NatAction::Static(parse(&text)?),
                }
            }
        })),
        ValueSpec::NextHopConst { token } => Ok(BoundValue::NextHops(vec![match token {
            NextHopConst::Discard => BoundNextHop::Discard,
            NextHopConst::Reject => BoundNextHop::Reject,
        }])),
        ValueSpec::Secret { .. } => redact::placeholder_of(spec)
            .map(BoundValue::Secret)
            .ok_or(()),
        // A flag statement has no argument, so there is nothing to capture,
        // nothing to redact and nothing that can fail to parse.
        ValueSpec::ConstBool { value } => Ok(BoundValue::Bool(*value)),
        ValueSpec::ConstEnum { ty, token } => scalar_value(dict, *ty, token),
        ValueSpec::AppendConst { ty, token } => set_value(*ty, token),
        ValueSpec::AppendFrom { ty, from } => {
            let (text, redacted) = capture(entry, stmt, tree, from).ok_or(())?;
            if redacted.is_some() {
                return Err(());
            }
            set_value(*ty, &text)
        }
        ValueSpec::From { from, ty } => {
            let (text, redacted) = capture(entry, stmt, tree, from).ok_or(())?;
            // A safety-net-redacted value capture never binds from marker
            // text: the flag is the authority, not the text (§4.6 rule 2).
            if redacted.is_some() {
                return Err(());
            }
            scalar_value(dict, *ty, &text)
        }
    }
}

/// The `Zone` of a captured name: found, or made with its name (a policy that
/// names a zone says the zone exists). The name is a key already vetted as an
/// `Identifier`, so a redacted or odd capture refuses the whole value.
#[allow(clippy::too_many_arguments)]
fn zone_ref(
    b: &mut Builder,
    dict: &Dictionary,
    entry: &Entry,
    stmt: &Stmt,
    tree: &StmtTree,
    name: &str,
    prov: BindProv,
    diags: &mut Vec<Diag>,
) -> Result<FragNodeId, ()> {
    let (text, redacted) = capture(entry, stmt, tree, name).ok_or(())?;
    if redacted.is_some() {
        return Err(());
    }
    let ident: scalar::Identifier = parse(&text)?;
    let (id, _) = b.upsert(NodeKind::Zone, None, &text);
    let key = dict.field_key("Zone", "name").ok_or(())?;
    b.assert_node(
        id,
        FieldKey(key),
        BoundValue::Identifier(ident),
        prov,
        diags,
    );
    Ok(id)
}

/// A next hop token that is not an address but reads as `name.unit`: the unit
/// it names, to be found once the paste is read.
fn hop_unit_target(
    entry: &Entry,
    stmt: &Stmt,
    tree: &StmtTree,
    from: &str,
) -> Option<PendingTarget> {
    let (text, redacted) = capture(entry, stmt, tree, from)?;
    if redacted.is_some() || scalar::IpAddr::parse(&text).is_ok() {
        return None;
    }
    let (name, unit) = text.rsplit_once('.')?;
    Some(PendingTarget::InterfaceUnit {
        kind: interface_like(name),
        name: scalar::Identifier::parse(name).ok()?,
        unit: unit.parse::<u32>().ok()?,
    })
}

fn scalar_value(dict: &Dictionary, ty: ValueTy, raw: &str) -> Result<BoundValue, ()> {
    let mapped = match ty.token_map() {
        Some(map) => dict.token_map(map, raw).unwrap_or(raw),
        None => raw,
    };
    let neutral = mapped.replace('-', "_");
    Ok(match ty {
        ValueTy::Identifier => BoundValue::Identifier(parse(mapped)?),
        ValueTy::InterfaceName => BoundValue::InterfaceName(parse(mapped)?),
        ValueTy::Text => BoundValue::Text(parse(mapped)?),
        ValueTy::Fqdn => BoundValue::Fqdn(parse(mapped)?),
        ValueTy::AuthMethod => BoundValue::AuthMethod(parse(mapped)?),
        ValueTy::DhGroup => BoundValue::DhGroup(parse(mapped)?),
        ValueTy::IntegrityAlgorithm => BoundValue::IntegrityAlgorithm(parse(mapped)?),
        ValueTy::EncryptionAlgorithm => BoundValue::EncryptionAlgorithm(parse(mapped)?),
        ValueTy::Seconds => BoundValue::Seconds(parse(mapped)?),
        ValueTy::Kilobytes => BoundValue::Kilobytes(parse(mapped)?),
        ValueTy::IkeVersion => BoundValue::IkeVersion(parse(mapped)?),
        ValueTy::IpPrefix => BoundValue::IpPrefix(parse(mapped)?),
        ValueTy::InterfaceAddress => BoundValue::InterfaceAddress(parse(mapped)?),
        ValueTy::PeerAddress => BoundValue::Peer(PeerSpec::Address(parse(mapped)?)),
        ValueTy::U32 => BoundValue::U32(mapped.parse::<u32>().map_err(|_| ())?),
        // A generated `Unknown` arm is never stored: ingest refuses a vendor
        // token it does not know rather than persist a typo with Asserted
        // confidence (§12 item 8).
        ValueTy::IkePolicyMode => {
            BoundValue::IkePolicyMode(known(IkePolicyMode::from_token(&neutral), |v| {
                matches!(v, IkePolicyMode::Unknown(_))
            })?)
        }
        ValueTy::IpsecProposalProtocol => BoundValue::IpsecProposalProtocol(known(
            IpsecProposalProtocol::from_token(&neutral),
            |v| matches!(v, IpsecProposalProtocol::Unknown(_)),
        )?),
        ValueTy::EstablishTunnels => {
            BoundValue::EstablishTunnels(known(EstablishTunnels::from_token(&neutral), |v| {
                matches!(v, EstablishTunnels::Unknown(_))
            })?)
        }
        ValueTy::IpsecVpnDfBit => {
            BoundValue::DfBit(known(IpsecVpnDfBit::from_token(&neutral), |v| {
                matches!(v, IpsecVpnDfBit::Unknown(_))
            })?)
        }
        ValueTy::AddressFamily => {
            BoundValue::AddressFamily(known(AddressFamily::from_token(&neutral), |v| {
                matches!(v, AddressFamily::Unknown(_))
            })?)
        }
        ValueTy::VlanId => BoundValue::VlanId(parse(mapped)?),
        ValueTy::TzName => BoundValue::TzName(parse(mapped)?),
        ValueTy::U16 => BoundValue::U16(mapped.parse::<u16>().map_err(|_| ())?),
        ValueTy::U8 => BoundValue::U8(mapped.parse::<u8>().map_err(|_| ())?),
        ValueTy::Ip4Addr => BoundValue::Ip4Addr(parse(mapped)?),
        ValueTy::IpAddr => BoundValue::IpAddr(parse(mapped)?),
        ValueTy::Asn => BoundValue::Asn(parse(mapped)?),
        ValueTy::OspfAreaId => BoundValue::OspfAreaId(parse(mapped)?),
        ValueTy::Bandwidth => BoundValue::Bandwidth(parse(mapped)?),
        // Junos `ospf3` reaches here already mapped to `ospf_v3`; an
        // unmapped protocol word (`isis`, or a typo) is refused rather than
        // stored, the same rule as every other enum in this function.
        ValueTy::RoutingProtocolProtocol => BoundValue::RoutingProtocolProtocol(known(
            RoutingProtocolProtocol::from_token(&neutral),
            |v| matches!(v, RoutingProtocolProtocol::Unknown(_)),
        )?),
        // `p2mp-over-lan` is a real Junos interface-type with no schema
        // counterpart: it lands in `Unknown` and is therefore refused, which
        // leaves the field empty and the line diagnosed instead of storing a
        // network type the schema never declared.
        ValueTy::ProtocolAdjacencyNetworkType => BoundValue::ProtocolAdjacencyNetworkType(known(
            ProtocolAdjacencyNetworkType::from_token(&neutral),
            |v| matches!(v, ProtocolAdjacencyNetworkType::Unknown(_)),
        )?),
        // A closed spelling list, on purpose. Anything else fails to a
        // `ValueUnparsed` diagnostic the ledger shows, because the alternative
        // — defaulting — would silently claim a firewall rule is disabled
        // when nobody said so.
        ValueTy::Bool => BoundValue::Bool(match mapped {
            "1" | "true" => true,
            "0" | "false" => false,
            _ => return Err(()),
        }),
        ValueTy::PolicyAction => {
            BoundValue::PolicyAction(known(PolicyAction::from_token(&neutral), |v| {
                matches!(v, PolicyAction::Unknown(_))
            })?)
        }
        ValueTy::L4Port => BoundValue::L4Port(parse(mapped)?),
        ValueTy::NatRuleSetNatType => {
            BoundValue::NatRuleSetNatType(known(NatRuleSetNatType::from_token(&neutral), |v| {
                matches!(v, NatRuleSetNatType::Unknown(_))
            })?)
        }
        ValueTy::NatPoolNatType => {
            BoundValue::NatPoolNatType(known(NatPoolNatType::from_token(&neutral), |v| {
                matches!(v, NatPoolNatType::Unknown(_))
            })?)
        }
        ValueTy::DnsServerSoftware => {
            BoundValue::DnsServerSoftware(known(DnsServerSoftware::from_token(&neutral), |v| {
                matches!(v, DnsServerSoftware::Unknown(_))
            })?)
        }
        ValueTy::DnsServerRole => {
            BoundValue::DnsServerRole(known(DnsServerRole::from_token(&neutral), |v| {
                matches!(v, DnsServerRole::Unknown(_))
            })?)
        }
        ValueTy::IpProtocol => BoundValue::IpProtocol(parse(mapped)?),
        ValueTy::VirtualServerSourceTranslation => BoundValue::VirtualServerSourceTranslation(
            known(VirtualServerSourceTranslation::from_token(&neutral), |v| {
                matches!(v, VirtualServerSourceTranslation::Unknown(_))
            })?,
        ),
        ValueTy::FamilyOfAddress => {
            let a: scalar::InterfaceAddress = parse(mapped)?;
            BoundValue::AddressFamily(if a.addr.is_ipv4() {
                AddressFamily::Inet
            } else {
                AddressFamily::Inet6
            })
        }
        ValueTy::HostPrefix => {
            let ip: scalar::IpAddr = parse(mapped)?;
            let len = if ip.0.is_ipv4() { 32 } else { 128 };
            BoundValue::IpPrefix(parse(&format!("{}/{len}", ip.0))?)
        }
    })
}

fn set_value(ty: SetEnumTy, raw: &str) -> Result<BoundValue, ()> {
    let neutral = raw.replace('-', "_");
    Ok(match ty {
        SetEnumTy::Family => {
            let v = known(Family::from_token(&neutral), |v| {
                matches!(v, Family::Unknown(_))
            })?;
            BoundValue::FamilySet(BTreeSet::from([v]))
        }
        SetEnumTy::HostService => {
            let v = known(HostService::from_token(&neutral), |v| {
                matches!(v, HostService::Unknown(_))
            })?;
            BoundValue::HostServiceSet(BTreeSet::from([v]))
        }
        SetEnumTy::HostProtocol => {
            let v = known(HostProtocol::from_token(&neutral), |v| {
                matches!(v, HostProtocol::Unknown(_))
            })?;
            BoundValue::HostProtocolSet(BTreeSet::from([v]))
        }
    })
}

/// Whether a key capture that the same node also reads into a closed-typed
/// field (`Vlan` keyed by `$v`, whose `vlan_id` comes from `$v`) reads as that
/// type. A block config reuses an opener word for global settings (Arista's
/// `vlan internal order ascending range …` beside `vlan 10`), and a node keyed
/// by a value its own field refuses would be a node that is not there.
fn key_reads_as_its_field(dict: &Dictionary, node: &NodeSpec, name: &str, text: &str) -> bool {
    node.fields.iter().all(|f| match &f.value {
        ValueSpec::From { from, ty } if from == name && ty.is_closed() => {
            scalar_value(dict, *ty, text).is_ok()
        }
        _ => true,
    })
}

fn known<T>(value: T, is_unknown: impl Fn(&T) -> bool) -> Result<T, ()> {
    if is_unknown(&value) {
        Err(())
    } else {
        Ok(value)
    }
}

fn parse<T: Scalar>(text: &str) -> Result<T, ()> {
    T::parse(text).map_err(|_| ())
}

fn edge_target(
    entry: &Entry,
    stmt: &Stmt,
    tree: &StmtTree,
    spec: &EdgeTarget,
) -> Option<PendingTarget> {
    match spec {
        EdgeTarget::ByName {
            kind, from, prefix, ..
        } => {
            let (text, redacted) = capture(entry, stmt, tree, from)?;
            if redacted.is_some() {
                return None;
            }
            let name = match prefix {
                Some(p) => format!("{p}{text}"),
                None => text,
            };
            Some(PendingTarget::ByName {
                kind: *kind,
                name: scalar::Identifier::parse(&name).ok()?,
            })
        }
        EdgeTarget::InterfaceUnit { from } => {
            let (text, redacted) = capture(entry, stmt, tree, from)?;
            if redacted.is_some() {
                return None;
            }
            // `st0.0` -> the LogicalUnit `0` of the InterfaceLike named `st0`
            // (`14` §7.3). The split is at the LAST `.`.
            let (name, unit) = text.rsplit_once('.')?;
            Some(PendingTarget::InterfaceUnit {
                kind: interface_like(name),
                name: scalar::Identifier::parse(name).ok()?,
                unit: unit.parse::<u32>().ok()?,
            })
        }
        EdgeTarget::Node(_) => None,
    }
}

fn resolve(b: &Builder, target: &PendingTarget) -> Option<FragNodeId> {
    match target {
        PendingTarget::ByName { kind, name } => b.find(*kind, &name.0),
        PendingTarget::InterfaceUnit { kind, name, unit } => {
            let iface = b.find(*kind, &name.0)?;
            b.index
                .iter()
                .filter(|((k, owner, _), _)| {
                    *k == NodeKind::LogicalUnit.index() && *owner == Some(iface.0)
                })
                .find(|(_, id)| unit_index_is(b, **id, *unit))
                .map(|(_, id)| *id)
        }
    }
}

fn unit_index_is(b: &Builder, id: FragNodeId, unit: u32) -> bool {
    b.nodes
        .get(id.0 as usize)
        .map(|n| {
            n.fields
                .iter()
                .any(|f| matches!(&f.value, BoundValue::U32(v) if *v == unit))
        })
        .unwrap_or(false)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::{ingest, IngestOutput};

    fn dict() -> Dictionary {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("the crate lives two levels under the repo root")
            .to_path_buf();
        Dictionary::load(&root).expect("the shipped dictionary loads")
    }

    fn run(paste: &str) -> IngestOutput {
        ingest(paste.as_bytes(), &dict()).expect("within the caps")
    }

    fn node_of(out: &IngestOutput, kind: NodeKind) -> Option<&FragNode> {
        out.fragment.nodes.iter().find(|n| n.kind == kind)
    }

    #[test]
    fn two_statements_about_one_gateway_make_one_node() {
        let out = run("set security ike gateway GW-B address 203.0.113.10\nset security ike gateway GW-B version v2-only\n");
        let gateways: Vec<&FragNode> = out
            .fragment
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::IkeGateway)
            .collect();
        assert_eq!(gateways.len(), 1);
        assert_eq!(gateways[0].fields.len(), 3, "name, peer, version");
    }

    #[test]
    fn a_differing_duplicate_leaves_the_first_value_and_diagnoses() {
        let out = run("set security ike proposal P1 dh-group group14\nset security ike proposal P1 dh-group group19\n");
        let node = node_of(&out, NodeKind::IkeProposal).unwrap();
        let dh = node
            .fields
            .iter()
            .find(|f| matches!(f.value, BoundValue::DhGroup(_)))
            .unwrap();
        assert_eq!(dh.value, BoundValue::DhGroup(scalar::DhGroup(14)));
        assert!(out.ledger.lines[1]
            .diags
            .iter()
            .any(|d| matches!(d, Diag::ValueUnparsed { .. })));
    }

    #[test]
    fn interface_unit_resolves_in_fragment_and_goes_pending_otherwise() {
        let out = run("set interfaces st0 unit 0 family inet address 10.255.0.1/30\nset security ipsec vpn V bind-interface st0.0\nset security ike gateway GW external-interface reth0.0\n");
        assert_eq!(out.fragment.edges.len(), 1);
        assert_eq!(out.fragment.edges[0].kind, EdgeKind::BindsInterface);
        assert_eq!(out.fragment.pending.len(), 1);
        assert_eq!(
            out.fragment.pending[0].target,
            PendingTarget::InterfaceUnit {
                kind: NodeKind::RethInterface,
                name: scalar::Identifier("reth0".to_owned()),
                unit: 0
            }
        );
    }

    #[test]
    fn enum_tokens_map_hyphen_to_underscore() {
        let out = run("set security ipsec vpn V establish-tunnels responder-only\n");
        let node = node_of(&out, NodeKind::IpsecVpn).unwrap();
        assert!(node
            .fields
            .iter()
            .any(|f| f.value == BoundValue::EstablishTunnels(EstablishTunnels::ResponderOnly)));
    }

    #[test]
    fn an_unknown_enum_token_is_diagnosed_never_stored() {
        let out = run("set security ipsec vpn V establish-tunnels whenever\n");
        let node = node_of(&out, NodeKind::IpsecVpn).unwrap();
        assert!(!node
            .fields
            .iter()
            .any(|f| matches!(f.value, BoundValue::EstablishTunnels(_))));
        assert!(out.ledger.lines[0]
            .diags
            .iter()
            .any(|d| matches!(d, Diag::ValueUnparsed { .. })));
    }

    #[test]
    fn an_unknown_scalar_token_is_diagnosed_never_stored() {
        let out = run("set security ike proposal P1 dh-group group1444\n");
        let node = node_of(&out, NodeKind::IkeProposal).unwrap();
        assert!(!node
            .fields
            .iter()
            .any(|f| matches!(f.value, BoundValue::DhGroup(_))));
        assert!(out.ledger.lines[0]
            .diags
            .iter()
            .any(|d| matches!(d, Diag::ValueUnparsed { .. })));
    }

    #[test]
    fn a_redacted_key_capture_binds_nothing() {
        let out = run("set security ike gateway $9$EXAMPLEnotARealKey01234 ike-policy IKE-POL\n");
        assert_eq!(
            out.ledger.lines[0].outcome,
            LineOutcome::Unshaped {
                reason: ShapeError::KeyUnparsable
            }
        );
        assert!(node_of(&out, NodeKind::IkeGateway).is_none());
    }

    #[test]
    fn a_redacted_value_capture_never_binds_marker_text() {
        let out = run("set system tacplus-server 192.0.2.7 secret $9$ABCDEF\nset system host-name $9$ABCDEF\n");
        let device = &out.fragment.nodes[0];
        assert!(device.fields.is_empty(), "no hostname from marker text");
        assert!(out.ledger.lines[1]
            .diags
            .iter()
            .any(|d| matches!(d, Diag::ValueUnparsed { .. })));
    }

    #[test]
    fn the_root_device_is_node_zero() {
        let out = run("set system host-name srx-a-01\n");
        assert_eq!(out.fragment.nodes[0].kind, NodeKind::Device);
        assert_eq!(out.fragment.nodes[0].owner, None);
        assert_eq!(out.fragment.nodes[0].fields.len(), 1);
    }
}
