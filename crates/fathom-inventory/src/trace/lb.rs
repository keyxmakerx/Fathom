//! Load balancers in a trace (schema 0.43, ADR-0093).
//!
//! A walk that arrives on a device holding a virtual server for its destination ends there with
//! a pool hop. Each member of the pool is then walked from the device onward, with the reply's
//! way back, and none is ranked: which member gets a flow depends on health and balancing
//! settings Fathom does not record. A virtual address answers ARP by default (F5, tmsh reference
//! v16, ltm virtual-address, read 2026-12-11), so the device counts as holding it on the wire.

use std::net::IpAddr;

use fathom_graph::NodeId;
use fathom_ir::generated::accessors::{lb_pool, lb_pool_member, nat_pool, virtual_server};
use fathom_ir::generated::ir_types::{EdgeKind, NatPoolNatType, VirtualServerSourceTranslation};

use super::{children, dev_name, proto_word, walk_for, Flow, Hop, Trace, Walk};
use crate::element::display_name;

/// The line every pool hop carries (ADR-0093 decision 3).
pub const NOT_RECORDED: &str =
    "Which member gets a flow depends on health and balancing settings Fathom does not record.";

/// A member walk that meets another load balancer's virtual address stops there and says so:
/// the wire carries one level of member walks, and walking a chain would multiply the walks
/// (every member of the first pool times every member of the second).
const MAX_DEPTH: u8 = 1;

/// One pool member's walk from a load balancer (ADR-0093 decision 2).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MemberWalk {
    /// `10.0.2.11:443 · web-1`.
    pub label: String,
    /// From the load balancer to the member.
    pub to: Trace,
    /// The reply, from the member back (ADR-0093 decision 4).
    pub back: Trace,
    /// One sentence: where the reply goes, and why.
    pub back_note: String,
}

/// What a walk found when it ended on a virtual address; the member walks start from it.
pub(super) struct PoolStop {
    dev: NodeId,
    vs: NodeId,
    /// The flow's source as it arrived, when known.
    src: Option<IpAddr>,
    /// The table the flow was in on the device, by name, when it was a VRF.
    table: Option<String>,
}

struct Member {
    addr: IpAddr,
    port: Option<u16>,
}

impl Walk<'_> {
    /// Every address the device answers for without holding it on an interface: its virtual
    /// servers' addresses and the SNAT pools they translate to.
    pub(super) fn answers_for(&self, dev: NodeId, ip: IpAddr) -> bool {
        children(self.g, dev, EdgeKind::HasVirtualServer)
            .into_iter()
            .any(|vs| self.vs_addr(vs) == Some(ip) || self.snat_addr(vs) == Some(ip))
    }

    fn vs_addr(&self, vs: NodeId) -> Option<IpAddr> {
        self.g
            .node(vs)
            .and_then(|n| virtual_server::destination(n).ok())
            .map(|a| a.0)
    }

    fn vs_name(&self, vs: NodeId) -> String {
        self.g
            .node(vs)
            .and_then(|n| virtual_server::name(n).ok())
            .map_or_else(|| "unnamed".to_owned(), |n| n.0.clone())
    }

    fn vs_port(&self, vs: NodeId) -> Option<u16> {
        self.g
            .node(vs)
            .and_then(|n| virtual_server::port(n).ok())
            .map(|p| p.0)
    }

    fn vs_protocol(&self, vs: NodeId) -> Option<u8> {
        self.g
            .node(vs)
            .and_then(|n| virtual_server::protocol(n).ok())
            .map(|p| p.0)
    }

    fn vs_translation(&self, vs: NodeId) -> VirtualServerSourceTranslation {
        self.g
            .node(vs)
            .and_then(|n| virtual_server::source_translation(n).ok())
            .cloned()
            .unwrap_or(VirtualServerSourceTranslation::None)
    }

    /// The first address of the source NAT pool a `snat_pool` virtual server names.
    fn snat_addr(&self, vs: NodeId) -> Option<IpAddr> {
        if self.vs_translation(vs) != VirtualServerSourceTranslation::SnatPool {
            return None;
        }
        let p = children(self.g, vs, EdgeKind::SnatFrom)
            .into_iter()
            .next()?;
        let n = self.g.node(p)?;
        if nat_pool::nat_type(n).ok() != Some(&NatPoolNatType::Source) {
            return None;
        }
        nat_pool::address(n).ok().map(|a| a.addr)
    }

    /// "10.1.1.10 port 443 (tcp)".
    fn vs_words(&self, vs: NodeId) -> String {
        let addr = self.vs_addr(vs).map_or("?".to_owned(), |a| a.to_string());
        let port = self
            .vs_port(vs)
            .map_or(" any port".to_owned(), |p| format!(" port {p}"));
        let proto = self
            .vs_protocol(vs)
            .map_or(String::new(), |p| format!(" ({})", proto_word(p)));
        format!("virtual address {addr}{port}{proto}")
    }

    /// Whether a virtual server takes this flow: `Some(true)` it does, `Some(false)` it does not,
    /// `None` the flow gave no port and the virtual server takes one port only.
    fn takes(&self, vs: NodeId, flow: Option<Flow>) -> Option<bool> {
        let (port, proto) = (self.vs_port(vs), self.vs_protocol(vs));
        match flow {
            Some(f) => {
                Some(port.is_none_or(|p| p == f.port) && proto.is_none_or(|p| p == f.protocol))
            }
            None => port.is_none().then_some(true),
        }
    }

    /// The pool stop at `dev` for a flow to `dest`, if the device answers for it: `Ok(None)` when
    /// it does not, a hop for the walk when a virtual server takes the flow, and an error (the
    /// walk's stop) when the design does not settle which, or says it goes nowhere.
    pub(super) fn pool_at(
        &mut self,
        dev: NodeId,
        ingress: Option<NodeId>,
        src: Option<IpAddr>,
        dest: IpAddr,
        lines: &[String],
    ) -> Result<Option<Hop>, Box<(Hop, String)>> {
        let here: Vec<NodeId> = children(self.g, dev, EdgeKind::HasVirtualServer)
            .into_iter()
            .filter(|vs| self.vs_addr(*vs) == Some(dest))
            .collect();
        if here.is_empty() {
            return Ok(None);
        }
        let name = dev_name(self.g, dev);
        let mut hop = self.arrival(dev, ingress);
        hop.detail.extend(lines.iter().cloned());
        let flow_words = self.t.flow.clone();
        let taking: Vec<NodeId> = here
            .iter()
            .copied()
            .filter(|vs| self.takes(*vs, self.flow) == Some(true))
            .collect();
        let vs = match taking.as_slice() {
            [one] => *one,
            [] if self.flow.is_none() => {
                let ports: Vec<String> = here
                    .iter()
                    .filter_map(|vs| self.vs_port(*vs))
                    .map(|p| p.to_string())
                    .collect();
                if let ([_], [one]) = (ports.as_slice(), here.as_slice()) {
                    *one
                } else {
                    return Err(Box::new((
                        hop,
                        format!(
                            "{dest} has virtual servers on ports {} on {name}; give a port to follow one",
                            ports.join(" and ")
                        ),
                    )));
                }
            }
            [] => {
                return Err(Box::new((
                    hop,
                    format!("{name} answers for {dest}, and none of its virtual servers there takes {flow_words}"),
                )))
            }
            several => {
                let names: Vec<String> = several.iter().map(|v| self.vs_name(*v)).collect();
                return Err(Box::new((
                    hop,
                    format!(
                        "{} on {name} all take this flow to {dest}; which one does depends on the load balancer's own precedence, which Fathom does not apply",
                        names.join(", ")
                    ),
                )));
            }
        };
        let vs_name = self.vs_name(vs);
        hop.detail.push(self.vs_words(vs));
        hop.nodes.push(vs.to_string());
        hop.source = self.source_of(vs, "VirtualServer.destination");
        let enabled = self
            .g
            .node(vs)
            .and_then(|n| virtual_server::enabled(n).ok())
            .copied()
            .unwrap_or(true);
        if !enabled {
            return Err(Box::new((
                hop,
                format!("virtual server {vs_name} on {name} is disabled in the design, so the trace does not follow it to a pool"),
            )));
        }
        if self.depth >= MAX_DEPTH {
            return Err(Box::new((
                hop,
                format!("{name} is a load balancer behind another one; the trace follows one load balancer's pool, not a chain of them"),
            )));
        }
        let Some(pool) = children(self.g, vs, EdgeKind::UsesPool).into_iter().next() else {
            return Err(Box::new((
                hop,
                format!("virtual server {vs_name} on {name} names no pool in the design; where it sends the flow is not recorded"),
            )));
        };
        let pool_name = self
            .g
            .node(pool)
            .and_then(|n| lb_pool::name(n).ok())
            .map_or_else(|| "unnamed".to_owned(), |n| n.0.clone());
        let members = self.members(pool);
        if members.is_empty() {
            return Err(Box::new((
                hop,
                format!("pool {pool_name} on {name} has no members in the design"),
            )));
        }
        hop.kind = "pool";
        hop.detail.push(format!(
            "pool {pool_name} ({} member{})",
            members.len(),
            if members.len() == 1 { "" } else { "s" }
        ));
        if self.vs_port(vs).is_some() && self.flow.is_none() {
            hop.detail
                .push("it takes one port only, and no flow was given".to_owned());
        }
        hop.detail.push(match self.vs_translation(vs) {
            VirtualServerSourceTranslation::Automap => {
                "source translation: automap (the load balancer's own address)".to_owned()
            }
            VirtualServerSourceTranslation::SnatPool => match self.snat_addr(vs) {
                Some(a) => format!("source translation: SNAT pool, from {a}"),
                None => "source translation: a SNAT pool not in the design".to_owned(),
            },
            _ => "no source translation".to_owned(),
        });
        hop.detail.push(NOT_RECORDED.to_owned());
        hop.nodes.push(pool.to_string());
        hop.why =
            "A load balancer hands each flow for a virtual address to one member of its pool."
                .to_owned();
        // The members are walked in the table the flow was in. On a device with VRFs the default
        // table is named too: unnamed, each member's walk would start on the device itself and ask
        // which table again (a BIG-IP with a route domain, #445).
        let table = match self.flow_table(dev, ingress) {
            Ok(Some(t)) => Some(self.table_name(Some(t))),
            Ok(None) if self.has_vrfs(dev) => Some("default".to_owned()),
            _ => None,
        };
        self.pool_stop = Some(PoolStop {
            dev,
            vs,
            src,
            table,
        });
        Ok(Some(hop))
    }

    fn members(&self, pool: NodeId) -> Vec<Member> {
        let mut out: Vec<Member> = children(self.g, pool, EdgeKind::HasPoolMember)
            .into_iter()
            .filter_map(|m| self.g.node(m))
            .filter_map(|m| {
                let addr = lb_pool_member::address(m).ok()?.0;
                let port = lb_pool_member::port(m).ok().map(|p| p.0);
                Some(Member { addr, port })
            })
            .collect();
        out.sort_by(|a, b| (a.addr, a.port).cmp(&(b.addr, b.port)));
        out
    }

    /// One walk per member of the pool the walk stopped at, each with its reply.
    pub(super) fn member_walks(&self, stop: &PoolStop) -> Vec<MemberWalk> {
        let Some(pool) = children(self.g, stop.vs, EdgeKind::UsesPool)
            .into_iter()
            .next()
        else {
            return Vec::new();
        };
        let lb = stop.dev;
        let lb_id = lb.to_string();
        let lb_name = display_name(self.g, lb);
        let translation = self.vs_translation(stop.vs);
        let mut out = Vec::new();
        for m in self.members(pool) {
            let port = m
                .port
                .or(self.flow.map(|f| f.port))
                .or(self.vs_port(stop.vs));
            let flow = match (self.flow, port, self.vs_protocol(stop.vs)) {
                (Some(f), Some(p), _) => Some(Flow { port: p, ..f }),
                (None, Some(p), Some(proto)) => Some(Flow {
                    protocol: proto,
                    port: p,
                }),
                (f, _, _) => f,
            };
            let holder = match self.holders_of(m.addr).as_slice() {
                [(d, _)] => Some(*d),
                _ => None,
            };
            let mut label = match port {
                Some(p) => format!("{}:{p}", m.addr),
                None => m.addr.to_string(),
            };
            if let Some(h) = holder {
                label = format!("{label} · {}", display_name(self.g, h));
            }
            let to_text = m.addr.to_string();
            let walk = |src: Option<IpAddr>| {
                let mut w = walk_for(self.g, flow, stop.table.as_deref(), &lb_id, &to_text, None);
                w.depth = self.depth + 1;
                w.src_pick = src;
                w.go(&lb_id, &to_text)
            };
            // Where the reply goes: the load balancer's own address, or the client.
            let (to, reply_to, note) = match translation {
                VirtualServerSourceTranslation::Automap => {
                    let first = walk(None);
                    match self.automap_addr(&first, m.addr) {
                        Ok(a) => (
                            walk(Some(a)),
                            Ok(a),
                            format!("{lb_name} rewrites the source to its own address {a} (automap), so the server replies to {lb_name}, which sends the reply on to the client."),
                        ),
                        Err(e) => (first, Err(e), String::new()),
                    }
                }
                VirtualServerSourceTranslation::SnatPool => match self.snat_addr(stop.vs) {
                    Some(a) => (
                        walk(Some(a)),
                        Ok(a),
                        format!("{lb_name} rewrites the source to {a} from its SNAT pool, so the server replies to {lb_name}, which sends the reply on to the client."),
                    ),
                    None => (
                        walk(None),
                        Err(format!("the SNAT pool of virtual server {} is not in the design", self.vs_name(stop.vs))),
                        String::new(),
                    ),
                },
                _ => match stop.src {
                    Some(a) => (
                        walk(Some(a)),
                        Ok(a),
                        format!("No source translation: the server replies to the client's own address {a}, so its route back must pass through {lb_name}."),
                    ),
                    None => (
                        walk(None),
                        Err("the client's address is not known (the trace started on a device with several), so the reply is not traced".to_owned()),
                        String::new(),
                    ),
                },
            };
            let back = match (reply_to, holder) {
                (Err(e), _) => stopped_trace(&e),
                (Ok(_), None) if to.stopped.is_empty() => stopped_trace(&format!(
                    "could not establish which one device holds {}, so the reply is not traced",
                    m.addr
                )),
                (Ok(_), None) => {
                    stopped_trace("the walk to the member stopped, so the reply is not traced")
                }
                (Ok(a), Some(h)) => {
                    let (from, text) = (h.to_string(), a.to_string());
                    // A reply's destination port is the client's own, which the design does not hold.
                    let mut w = walk_for(self.g, None, None, &from, &text, None);
                    w.depth = self.depth + 1;
                    let mut t = w.go(&from, &text);
                    let through = t
                        .hops
                        .iter()
                        .any(|h| h.kind != "start" && h.nodes.first() == Some(&lb_id));
                    if translation == VirtualServerSourceTranslation::None
                        && t.stopped.is_empty()
                        && !through
                    {
                        let why = format!(
                            "the reply from {} to {a} does not pass through {lb_name} in the design. Without source translation it must, or the client drops it",
                            display_name(self.g, h)
                        );
                        t.stopped = why.clone();
                        t.hops.push(stop_hop(&why));
                    }
                    t
                }
            };
            out.push(MemberWalk {
                label,
                to,
                back,
                back_note: note,
            });
        }
        out
    }

    /// Automap's address: the load balancer's own address on the unit the member walk left by,
    /// the one whose network holds the next hop, else its only one of the member's family.
    fn automap_addr(&self, first: &Trace, member: IpAddr) -> Result<IpAddr, String> {
        let unit = first
            .hops
            .iter()
            .find(|h| h.kind == "device")
            .and_then(|h| h.nodes.get(1))
            .and_then(|id| match crate::element::parse_display_id(self.g, id) {
                Some(fathom_graph::ElementId::Node(n)) => Some(n),
                _ => None,
            })
            .ok_or("the walk to the member did not leave the load balancer, so its automap address could not be established")?;
        let same: Vec<(IpAddr, u8)> = self
            .unit_prefixes(unit)
            .into_iter()
            .filter(|(a, _)| a.is_ipv4() == member.is_ipv4())
            .collect();
        if let Some((a, _)) = same.iter().find(|(a, l)| super::prefix_has(*a, *l, member)) {
            return Ok(*a);
        }
        match same.as_slice() {
            [(a, _)] => Ok(*a),
            [] => Err(format!("{} holds no address, so the automap address could not be established", display_name(self.g, unit))),
            _ => Err(format!("{} holds several addresses; which one automap uses (F5 prefers a floating self IP) is not in the design", display_name(self.g, unit))),
        }
    }
}

fn stop_hop(why: &str) -> Hop {
    Hop {
        kind: "stop",
        title: "could not establish".to_owned(),
        detail: vec![why.to_owned()],
        why: "The trace stops at the first step the design does not state.".to_owned(),
        ..Hop::default()
    }
}

fn stopped_trace(why: &str) -> Trace {
    Trace {
        stopped: why.to_owned(),
        hops: vec![stop_hop(why)],
        ..Trace::default()
    }
}
