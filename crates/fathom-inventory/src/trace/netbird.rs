//! NetBird in a trace (schema 0.57, ADR-0113): which access policy lets a flow cross, which
//! routing peer carries it and what masquerade does to its source, and whether a reverse-proxy
//! service publishes the far end.
//!
//! What NetBird says (docs.netbird.io/manage/networks and /manage/networks/how-routing-peers-work,
//! read 2026-12-25): peers belong to groups; a policy allows traffic from groups to groups by
//! protocol and port; a network resource is reached only when a policy allows a group it is in;
//! masquerade is on by default, so the target sees the routing peer's LAN address, and off it
//! needs a return route for the VPN range. Nothing here is read from NetBird: it is what a person
//! entered. A network with no policy entered is not judged at all (it was typed in before this
//! model existed), and one with policies is judged strictly: nothing allows a flow until a policy
//! in the design does, and the trace says so rather than guess.

use std::net::IpAddr;

use fathom_graph::{Graph, NodeId};
use fathom_ir::generated::accessors::{
    overlay_group, overlay_network, overlay_policy, overlay_resource, overlay_service,
};
use fathom_ir::generated::ir_types::{EdgeKind, OverlayPolicyProtocol};
use fathom_ir::scalar::{IpPrefix, Scalar};

use super::{children, edge_field, parents, Flow};
use crate::element::display_name;

/// A routing peer of a resource: the device, and what was entered on the edge.
pub(super) struct Peer {
    pub device: NodeId,
    pub metric: Option<u16>,
    pub masquerade: Option<bool>,
}

/// A resource whose address is an IP or a prefix (a domain has none: Fathom never resolves names).
pub(super) struct Reach {
    pub resource: NodeId,
    pub prefix: IpPrefix,
    pub peers: Vec<Peer>,
}

fn name_of(g: &Graph, n: NodeId) -> String {
    match n.kind {
        fathom_ir::generated::ir_types::NodeKind::OverlayGroup => g
            .node(n)
            .and_then(|x| overlay_group::name(x).ok())
            .map(|t| t.0.clone()),
        fathom_ir::generated::ir_types::NodeKind::OverlayPolicy => g
            .node(n)
            .and_then(|x| overlay_policy::name(x).ok())
            .map(|t| t.0.clone()),
        fathom_ir::generated::ir_types::NodeKind::OverlayResource => g
            .node(n)
            .and_then(|x| overlay_resource::name(x).ok())
            .map(|t| t.0.clone()),
        _ => None,
    }
    .unwrap_or_else(|| display_name(g, n))
}

/// Whether this network holds any access policy: the switch that makes the trace judge it.
pub(super) fn judged(g: &Graph, vpn: NodeId) -> bool {
    !children(g, vpn, EdgeKind::HasOverlayPolicy).is_empty()
}

/// The resources of a network that stand for an address or prefix, with their routing peers.
pub(super) fn reaches(g: &Graph, vpn: NodeId) -> Vec<Reach> {
    let mut out = Vec::new();
    for r in children(g, vpn, EdgeKind::HasOverlayResource) {
        let Some(addr) = g
            .node(r)
            .and_then(|n| overlay_resource::address(n).ok())
            .map(|t| t.0.trim().to_owned())
        else {
            continue;
        };
        let prefix = IpPrefix::parse(&addr).ok().or_else(|| {
            addr.parse::<IpAddr>().ok().map(|a| IpPrefix {
                addr: a,
                len: if a.is_ipv4() { 32 } else { 128 },
            })
        });
        let Some(prefix) = prefix else { continue };
        let peers = g
            .out(r, EdgeKind::RoutedBy)
            .filter(|e| e.absent_since.is_none())
            .filter(|e| g.node(e.to).is_some_and(|n| n.absent_since.is_none()))
            .map(|e| Peer {
                device: e.to,
                metric: edge_field::<u16>(e, "RoutedBy.metric").copied(),
                masquerade: edge_field::<bool>(e, "RoutedBy.masquerade").copied(),
            })
            .collect();
        out.push(Reach {
            resource: r,
            prefix,
            peers,
        });
    }
    out
}

/// The groups of this network that `n` (a device or a resource) is in.
fn groups_of(g: &Graph, vpn: NodeId, n: NodeId) -> Vec<NodeId> {
    let mine = children(g, vpn, EdgeKind::HasOverlayGroup);
    parents(g, n, EdgeKind::InOverlayGroup)
        .into_iter()
        .filter(|grp| mine.contains(grp))
        .collect()
}

fn names(g: &Graph, ns: &[NodeId]) -> String {
    ns.iter()
        .map(|n| name_of(g, *n))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether a policy's protocol and ports hold for the flow: `Some(true)` it does, `Some(false)`
/// it does not, `None` the flow gave no protocol or port to settle it.
fn allows(g: &Graph, policy: NodeId, flow: Option<Flow>) -> Option<bool> {
    let node = g.node(policy)?;
    let proto = overlay_policy::protocol(node).ok()?;
    if matches!(proto, OverlayPolicyProtocol::All) {
        return Some(true);
    }
    let f = flow?;
    let want = match proto {
        OverlayPolicyProtocol::Tcp => 6,
        OverlayPolicyProtocol::Udp => 17,
        _ => 1,
    };
    let is_icmp = matches!(proto, OverlayPolicyProtocol::Icmp);
    let same = f.protocol == want || (is_icmp && f.protocol == 58);
    if !same {
        return Some(false);
    }
    if is_icmp {
        return Some(true);
    }
    let Ok(ports) = overlay_policy::ports(node) else {
        return Some(true);
    };
    let mut any = false;
    for l in ports.0.lines().map(str::trim).filter(|l| !l.is_empty()) {
        any = true;
        let (lo, hi) = match l.split_once('-') {
            Some((a, b)) => (a.trim().parse::<u16>(), b.trim().parse::<u16>()),
            None => (l.parse::<u16>(), l.parse::<u16>()),
        };
        match (lo, hi) {
            (Ok(lo), Ok(hi)) if lo <= f.port && f.port <= hi => return Some(true),
            (Ok(_), Ok(_)) => {}
            _ => return None,
        }
    }
    Some(!any)
}

fn proto_words(g: &Graph, policy: NodeId) -> String {
    let Some(node) = g.node(policy) else {
        return String::new();
    };
    let p = match overlay_policy::protocol(node) {
        Ok(OverlayPolicyProtocol::Tcp) => "TCP",
        Ok(OverlayPolicyProtocol::Udp) => "UDP",
        Ok(OverlayPolicyProtocol::Icmp) => "ICMP",
        _ => "any protocol",
    };
    match overlay_policy::ports(node) {
        Ok(ports) if !ports.0.trim().is_empty() && p != "any protocol" && p != "ICMP" => format!(
            "{p} {}",
            ports
                .0
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => p.to_owned(),
    }
}

/// What the flow reaches on the far side: a member device, or a resource (the routing peer is then
/// the member).
pub(super) enum Far {
    Device(NodeId),
    Resource(NodeId),
}

/// The words for a crossing that a policy allows, or the sentence the trace stops on.
pub(super) fn judge(
    g: &Graph,
    vpn: NodeId,
    src: NodeId,
    far: Far,
    flow: Option<Flow>,
) -> Result<Vec<String>, String> {
    let src_name = display_name(g, src);
    let (far_node, far_name) = match far {
        Far::Device(d) => (d, display_name(g, d)),
        Far::Resource(r) => (r, format!("the resource {}", name_of(g, r))),
    };
    let from = groups_of(g, vpn, src);
    let to = groups_of(g, vpn, far_node);
    let net = g
        .node(vpn)
        .and_then(|n| overlay_network::name(n).ok())
        .map_or_else(|| display_name(g, vpn), |t| t.0.clone());
    if from.is_empty() {
        return Err(format!(
            "{src_name} is in no group of {net} in the design, so which policy could let it reach {far_name} could not be established"
        ));
    }
    if to.is_empty() {
        return Err(format!(
            "{far_name} is in no group of {net} in the design, so which policy could let {src_name} reach it could not be established"
        ));
    }
    let mut hits: Vec<(NodeId, Option<bool>, bool)> = Vec::new();
    for p in children(g, vpn, EdgeKind::HasOverlayPolicy) {
        let pf = children(g, p, EdgeKind::PolicyFrom);
        let pt = children(g, p, EdgeKind::PolicyTo);
        let forward = pf.iter().any(|x| from.contains(x)) && pt.iter().any(|x| to.contains(x));
        let both = g
            .node(p)
            .and_then(|n| overlay_policy::bidirectional(n).ok())
            .copied()
            == Some(true);
        let back = both && pt.iter().any(|x| from.contains(x)) && pf.iter().any(|x| to.contains(x));
        if !(forward || back) {
            continue;
        }
        match allows(g, p, flow) {
            Some(false) => {}
            ok => hits.push((p, ok, back && !forward)),
        }
    }
    let Some((first, ok, reverse)) = hits.first().copied() else {
        return Err(format!(
            "no policy in the design allows {} to {} for this flow; NetBird allows nothing until a policy does, so either one is missing from the design or the flow is blocked",
            names(g, &from),
            names(g, &to)
        ));
    };
    let mut lines = vec![format!(
        "policy {} allows {} from {} to {}{}",
        name_of(g, first),
        proto_words(g, first),
        names(g, &from),
        names(g, &to),
        if reverse {
            " (it is bidirectional, so it holds this way round too)"
        } else {
            ""
        }
    )];
    if ok.is_none() {
        lines.push(
            "the flow gave no protocol or port, so whether this policy covers it is not settled"
                .to_owned(),
        );
    }
    if hits.len() > 1 {
        lines.push(format!(
            "{} more polic{} also allow it",
            hits.len() - 1,
            if hits.len() == 2 { "y" } else { "ies" }
        ));
    }
    lines.extend(services(g, vpn, far_node));
    Ok(lines)
}

/// Lines for each reverse-proxy service that points at this device or resource.
fn services(g: &Graph, vpn: NodeId, target: NodeId) -> Vec<String> {
    use fathom_ir::generated::ir_types::OverlayServiceMode as M;
    let mine = children(g, vpn, EdgeKind::HasOverlayService);
    parents(g, target, EdgeKind::ServiceTarget)
        .into_iter()
        .filter(|s| mine.contains(s))
        .filter_map(|s| {
            let n = g.node(s)?;
            let domain = overlay_service::domain(n).ok()?.0.clone();
            let mode = match overlay_service::mode(n).ok()? {
                M::Http => "http: TLS ends at the proxy",
                M::Tcp => "tcp: passed through",
                M::Udp => "udp: passed through",
                M::Tls => "tls: passed through",
                M::Unknown(_) => "mode not recognised",
            };
            let mut kinds = Vec::new();
            if overlay_service::sso_on(n).ok() == Some(&true) {
                kinds.push("SSO");
            }
            if overlay_service::password_on(n).ok() == Some(&true) {
                kinds.push("a password");
            }
            if overlay_service::pin_on(n).ok() == Some(&true) {
                kinds.push("a PIN");
            }
            // Schema 0.58 (ADR-0114): a shared link, a header value and an access restriction
            // (addresses, countries, or NetBird-only) also keep a service from being public.
            if overlay_service::link_on(n).ok() == Some(&true) {
                kinds.push("a shared link");
            }
            if overlay_service::header_on(n).ok() == Some(&true) {
                kinds.push("a header value");
            }
            let restricted = overlay_service::restricted_on(n).ok() == Some(&true);
            let guard = match (kinds.is_empty(), restricted) {
                (true, false) => "no sign-in is on: the service is public".to_owned(),
                (true, true) => {
                    "no sign-in is on, but access is restricted (to addresses or countries, or to NetBird only)".to_owned()
                }
                (false, false) => format!("sign-in on: {}", kinds.join(", ")),
                (false, true) => format!(
                    "sign-in on: {}; access is also restricted (to addresses or countries, or to NetBird only)",
                    kinds.join(", ")
                ),
            };
            Some(format!(
                "also published by NetBird's reverse proxy as {domain} ({mode}); {guard}"
            ))
        })
        .collect()
}

/// What the routing peer does to the flow's source, in words.
pub(super) fn masquerade_lines(
    g: &Graph,
    peer: NodeId,
    masq: Option<bool>,
    metric: Option<u16>,
    from_addr: Option<IpAddr>,
    range: Option<IpPrefix>,
    others: usize,
) -> Vec<String> {
    let pn = display_name(g, peer);
    let mut l = vec![format!(
        "routing peer {pn}, metric {}{}",
        metric.map_or_else(|| "not entered".to_owned(), |m| m.to_string()),
        if others > 0 {
            format!(" (lowest of {})", others + 1)
        } else {
            String::new()
        }
    )];
    let src = from_addr.map_or("the source's VPN address".to_owned(), |a| a.to_string());
    match masq {
        Some(false) => l.push(format!(
            "masquerade is off: the target sees {src}, so its network needs a return route for {}",
            range.map_or("the VPN's range".to_owned(), |r| format!("{}/{}", r.addr, r.len))
        )),
        Some(true) => l.push(format!(
            "masquerade is on: the target sees {pn}'s LAN address instead of {src}"
        )),
        None => l.push(format!(
            "masquerade is not entered; NetBird's default is on, which would show the target {pn}'s LAN address instead of {src}"
        )),
    }
    l
}
