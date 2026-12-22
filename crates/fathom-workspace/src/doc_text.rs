//! The credential check for a doc's title and text (#59).
//!
//! A doc is written by a person, so most of it is prose, and prose has to pass. "Rotate the
//! admin password, then reboot fw-01" and "replaced the key switch" are ordinary runbook lines.
//! But a runbook is also where people paste the commands they ran, and a real device takes a
//! credential with a bare space and no `:` or `=`: `enable password Hunter2!`,
//! `snmp-server community Pub1icRW RW`. The delimiter-only check (`looks_like_credential`)
//! misses those, and the bare check (`looks_like_credential_bare`) refuses half of all prose.
//!
//! So each line is read three ways, with nothing judged here but which tokens to keep. The
//! detectors themselves are only ever called:
//!
//! 1. The whole line, links to things in this design taken out, through the delimiter check.
//!    A `[[...]]` that names nothing in this design is screened as the text it holds, so link
//!    syntax cannot hide a value.
//! 2. Code (a fenced block, or a span in backticks) through the bare check, as device output is
//!    read. Placeholders like `<yours>` and one- or two-digit type numbers (`secret 5`) are
//!    dropped first, so `enable secret <yours>` stays a template.
//! 3. Prose through the bare check, after dropping the tokens that cannot be a value: ordinary
//!    words, short numbers, addresses, dates and times, placeholders, and the names of things in
//!    this design. What is left is the secret words and anything value-shaped
//!    (`Hunter2!`, `Pub1icRW`), and the bare check decides.
//!
//! A gap, recorded rather than claimed closed: a password that is itself an ordinary word
//! (`the wifi password is sunshine`) reads as prose and is not caught in prose. In a code
//! block it is.

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::net::IpAddr;

use fathom_graph::{Graph, NodeId};
use fathom_ingest::redact::{looks_like_credential, looks_like_credential_bare, names_a_secret};
use fathom_ir::bag::FieldKey;
use fathom_ir::generated::ir_types::{
    CableField, CardField, ContainerField, DeviceField, InterfaceField, NodeKind, PassiveNodeField,
    PhysicalPortField, PremisesField, RackField, RoomField, SiteField, VlanField, ZoneField,
};
use fathom_ir::scalar::{Identifier, InterfaceName, Text};

/// The 1-based line of a doc's title or text that looks like it holds a credential.
pub(crate) fn doc_credential_line(graph: &Graph, text: &str) -> Option<usize> {
    let names: OnceCell<BTreeSet<String>> = OnceCell::new();
    let mut fenced = false;
    // A name/value pair over two lines, read on the raw lines (#525).
    let across = crate::change::first_line(text, |_| false);
    for (idx, line) in text.lines().enumerate() {
        if across == Some(idx + 1) {
            return across;
        }
        let opens = {
            let t = line.trim_start();
            t.starts_with("```") || t.starts_with("~~~")
        };
        let line = unlink(graph, line);
        let hit = if fenced || opens {
            looks_like_credential(&line) || looks_like_credential_bare(&code(&line))
        } else {
            looks_like_credential(&line)
                || code_spans(&line).any(|span| looks_like_credential_bare(&code(span)))
                || looks_like_credential_bare(&prose(&line, || {
                    names.get_or_init(|| design_names(graph))
                }))
        };
        if opens {
            fenced = !fenced;
        }
        if hit {
            return Some(idx + 1);
        }
    }
    None
}

/// `line` with every `[[...]]` that names a node of this design taken out, and every other one
/// left as the text it holds, brackets gone, to be screened like any other word.
fn unlink(graph: &Graph, line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find("[[") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        let Some(close) = after.find("]]") else {
            out.push_str(&rest[open..]);
            return out;
        };
        let inner = &after[..close];
        let id = inner
            .strip_prefix("facts:summary ")
            .or_else(|| inner.strip_prefix("facts:ports "))
            .or_else(|| inner.strip_prefix("facts "))
            .unwrap_or(inner);
        let real = NodeId::parse(id).is_ok_and(|id| graph.node(id).is_some());
        out.push(' ');
        if !real {
            out.push_str(inner);
            out.push(' ');
        }
        rest = &after[close + 2..];
    }
    out.push_str(rest);
    out
}

/// The text inside each pair of backticks.
fn code_spans(line: &str) -> impl Iterator<Item = &str> {
    line.split('`').skip(1).step_by(2)
}

/// Code with its placeholders and one- or two-digit type numbers dropped.
fn code(text: &str) -> String {
    let type_number = |t: &str| t.len() <= 2 && t.chars().all(|c| c.is_ascii_digit());
    text.split_whitespace()
        .filter(|t| !(placeholder(t) || type_number(t)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Prose thinned to its secret words and the tokens that could be a value.
fn prose<'a>(text: &str, names: impl Fn() -> &'a BTreeSet<String>) -> String {
    text.split_whitespace()
        .filter(|t| {
            let w = trimmed(t);
            names_a_secret(w) || !cannot_be_a_value(w, &names)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn trimmed(token: &str) -> &str {
    token.trim_matches(|c: char| ".,;:!?()[]{}\"'*_`".contains(c))
}

fn placeholder(token: &str) -> bool {
    let t = trimmed(token);
    t.len() > 2 && t.starts_with('<') && t.ends_with('>')
}

/// A token no device would take as a credential, read in a sentence.
fn cannot_be_a_value<'a>(w: &str, names: &impl Fn() -> &'a BTreeSet<String>) -> bool {
    if !w.chars().any(char::is_alphanumeric) || placeholder(w) || plain_words(w) {
        return true;
    }
    if w.chars().all(|c| c.is_ascii_digit()) {
        return w.len() <= 5;
    }
    // Dates, times and versions: digits with at least one separator, nothing else.
    if w.chars().all(|c| c.is_ascii_digit() || ".:-/".contains(c))
        && w.chars().any(|c| ".:-/".contains(c))
    {
        return true;
    }
    if w.split('/')
        .next()
        .is_some_and(|a| a.parse::<IpAddr>().is_ok())
    {
        return true;
    }
    names().contains(&w.to_lowercase())
}

/// One word or a hyphened run of them, each all lower case, all capitals, or Capitalised.
fn plain_words(w: &str) -> bool {
    w.split(['-', '\'', '\u{2019}']).all(|part| {
        let mut chars = part.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        let rest: Vec<char> = chars.collect();
        first.is_alphabetic()
            && rest.iter().all(|c| c.is_alphabetic())
            && (rest.iter().all(|c| c.is_lowercase())
                || (first.is_uppercase() && rest.iter().all(|c| c.is_uppercase())))
    })
}

/// What things in this design are called, lower-cased: hostnames, ports, racks, cables and the
/// rest a runbook names. A word that is the name of a thing here is a name, not a value.
fn design_names(graph: &Graph) -> BTreeSet<String> {
    let fields: [(NodeKind, FieldKey); 13] = [
        (NodeKind::Device, DeviceField::Hostname.key()),
        (NodeKind::PhysicalPort, PhysicalPortField::Label.key()),
        (NodeKind::Interface, InterfaceField::Name.key()),
        (NodeKind::Rack, RackField::Label.key()),
        (NodeKind::PassiveNode, PassiveNodeField::Label.key()),
        (NodeKind::Cable, CableField::Label.key()),
        (NodeKind::Vlan, VlanField::Name.key()),
        (NodeKind::Site, SiteField::Name.key()),
        (NodeKind::Premises, PremisesField::Label.key()),
        (NodeKind::Room, RoomField::Label.key()),
        (NodeKind::Container, ContainerField::Name.key()),
        (NodeKind::Card, CardField::Name.key()),
        (NodeKind::Zone, ZoneField::Name.key()),
    ];
    let mut out = BTreeSet::new();
    for (kind, key) in fields {
        for node in graph.nodes_of_kind(kind) {
            // A name is typed text, an identifier (a hostname) or an interface name.
            let name = fathom_ir::bag::typed::<Text, _>(node, key)
                .map(|t| t.0.as_str())
                .or_else(|_| {
                    fathom_ir::bag::typed::<Identifier, _>(node, key).map(|t| t.0.as_str())
                })
                .or_else(|_| {
                    fathom_ir::bag::typed::<InterfaceName, _>(node, key).map(|t| t.0.as_str())
                });
            if let Ok(name) = name {
                out.insert(name.trim().to_lowercase());
            }
        }
    }
    out
}
