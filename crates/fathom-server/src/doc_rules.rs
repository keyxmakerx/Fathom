//! What the server holds a doc to (#59), whichever way it arrives: a change applied to the
//! head ([`crate::heads`]) or a whole design saved ([`crate::design_api`]).
//!
//! A doc's title is drawn as a link chip inside other docs, so an invisible or
//! direction-changing character in it could make one runbook's text read as another's. Title
//! and text are refused on [`is_unsafe_char`], the server's one list (the text keeps its line
//! breaks and tabs). The client strips the same set and keeps the same caps, so a person meets
//! these only through a client that skipped them. The credential check is elsewhere
//! (`fathom_workspace::find_credential`).

use fathom_graph::{ElementId, Graph, Op};
use fathom_ir::generated::ir_types::{
    DocField, NodeKind, OverlayNetworkField, OverlayNetworkProvider, OverlayPolicyField,
    OverlayPolicyProtocol, OverlayServiceField, OverlayServiceMode,
};
use fathom_ir::scalar::Text;
use fathom_workspace::Change;

use crate::field_defs::is_unsafe_char;

/// A doc's title, in characters (the client's `MAX_TITLE`).
pub const MAX_TITLE_CHARS: usize = 120;
/// A doc's text, in characters (the client's `MAX_BODY`).
pub const MAX_BODY_CHARS: usize = 50_000;
/// Docs a design may hold, removed ones not counted.
pub const MAX_DOCS: usize = 5_000;

/// Why `text`, written to a doc's `field`, is refused.
fn refuse_text(field: DocField, text: &str) -> Option<String> {
    let (what, max, keeps) = match field {
        DocField::Title => ("A doc's title", MAX_TITLE_CHARS, &[][..]),
        DocField::Body => ("A doc's text", MAX_BODY_CHARS, &['\n', '\r', '\t'][..]),
        _ => return None,
    };
    if text.chars().count() > max {
        return Some(format!("{what} is longer than {max} characters."));
    }
    if text
        .chars()
        .any(|c| !keeps.contains(&c) && is_unsafe_char(c))
    {
        return Some(format!(
            "{what} holds an invisible or direction-changing character."
        ));
    }
    None
}

fn field_of(key: fathom_ir::bag::FieldKey) -> Option<DocField> {
    [DocField::Title, DocField::Body]
        .into_iter()
        .find(|f| f.key() == key)
}

fn live_docs(graph: &Graph) -> usize {
    graph
        .nodes_of_kind(NodeKind::Doc)
        .filter(|n| n.absent_since.is_none())
        .count()
}

/// A change, applied to `before` to give `after`: every doc title and text it writes, and the
/// count when it adds docs.
pub fn check_change(before: &Graph, after: &Graph, change: &Change) -> Result<(), String> {
    for op in &change.batch.ops {
        let Op::SetField {
            element: ElementId::Node(id),
            key,
            ..
        } = op
        else {
            continue;
        };
        if matches!(
            id.kind,
            NodeKind::OverlayService | NodeKind::OverlayPolicy | NodeKind::OverlayNetwork
        ) {
            if let Some(why) = refuse_enum(after, *id) {
                return Err(why);
            }
            continue;
        }
        if id.kind != NodeKind::Doc {
            continue;
        }
        let Some(field) = field_of(*key) else {
            continue;
        };
        let Some(node) = after.node(*id) else {
            continue;
        };
        if let Ok(text) = fathom_ir::bag::typed::<Text, _>(node, *key) {
            if let Some(why) = refuse_text(field, &text.0) {
                return Err(why);
            }
        }
    }
    let now = live_docs(after);
    if now > MAX_DOCS && now > live_docs(before) {
        return Err(format!("A design holds at most {MAX_DOCS} docs."));
    }
    Ok(())
}

/// Whether any value `key` of `id` holds now, or held before in this batch or an earlier one, is an
/// enum token this build does not know. An enum field stores whatever token it is sent (the generated
/// `Unknown` arm keeps it for a newer client), and a token is text a key could be typed into; the
/// history is read too, so a token set and then overwritten is still refused (the director's checks of
/// #576, 2026-12-26 and round 2).
fn holds_unknown<T: 'static>(
    graph: &Graph,
    id: fathom_graph::NodeId,
    key: fathom_ir::bag::FieldKey,
    unknown: fn(&T) -> bool,
) -> bool {
    let Some(node) = graph.node(id) else {
        return false;
    };
    if fathom_ir::bag::typed::<T, _>(node, key).is_ok_and(unknown) {
        return true;
    }
    graph.history(id.into(), key).is_some_and(|h| {
        h.entries().iter().any(|e| {
            e.value
                .as_ref()
                .and_then(|v| v.downcast_ref::<T>())
                .is_some_and(unknown)
        })
    })
}

/// Why a NetBird record's enum field is refused: a service's mode, a policy's protocol, a network's
/// provider. Only the words each field has are held.
fn refuse_enum(graph: &Graph, id: fathom_graph::NodeId) -> Option<String> {
    match id.kind {
        NodeKind::OverlayService => {
            holds_unknown::<OverlayServiceMode>(graph, id, OverlayServiceField::Mode.key(), |v| {
                matches!(v, OverlayServiceMode::Unknown(_))
            })
            .then(|| "A service's mode is one of http, tcp, udp or tls.".to_owned())
        }
        NodeKind::OverlayPolicy => holds_unknown::<OverlayPolicyProtocol>(
            graph,
            id,
            OverlayPolicyField::Protocol.key(),
            |v| matches!(v, OverlayPolicyProtocol::Unknown(_)),
        )
        .then(|| "A policy's protocol is one of all, tcp, udp or icmp.".to_owned()),
        NodeKind::OverlayNetwork => holds_unknown::<OverlayNetworkProvider>(
            graph,
            id,
            OverlayNetworkField::Provider.key(),
            |v| matches!(v, OverlayNetworkProvider::Unknown(_)),
        )
        .then(|| "A VPN's provider is one of the providers Fathom lists.".to_owned()),
        _ => None,
    }
}

/// A whole design: every doc's current title and text, and the count.
pub fn check_graph(graph: &Graph) -> Result<(), String> {
    for kind in [
        NodeKind::OverlayService,
        NodeKind::OverlayPolicy,
        NodeKind::OverlayNetwork,
    ] {
        for node in graph.nodes_of_kind(kind) {
            if let Some(why) = refuse_enum(graph, node.id) {
                return Err(why);
            }
        }
    }
    for node in graph.nodes_of_kind(NodeKind::Doc) {
        for field in [DocField::Title, DocField::Body] {
            if let Ok(text) = fathom_ir::bag::typed::<Text, _>(node, field.key()) {
                if let Some(why) = refuse_text(field, &text.0) {
                    return Err(why);
                }
            }
        }
    }
    if live_docs(graph) > MAX_DOCS {
        return Err(format!("A design holds at most {MAX_DOCS} docs."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bidi_or_invisible_character_is_refused_and_line_breaks_are_not() {
        // U+202E RIGHT-TO-LEFT OVERRIDE turns "Restart fw-01" round on screen; U+200B ZERO
        // WIDTH SPACE splits a word without showing.
        for bad in [
            "Swap \u{202E}10-wf tratseR",
            "core\u{200B}-sw1",
            "Swap\nnight",
        ] {
            assert!(refuse_text(DocField::Title, bad).is_some(), "{bad:?}");
        }
        assert!(refuse_text(DocField::Body, "line one\u{202E}").is_some());
        assert_eq!(
            refuse_text(DocField::Body, "## Steps\r\n\n\t1. Reboot fw-01."),
            None
        );
        assert_eq!(refuse_text(DocField::Title, "Core switch swap"), None);
    }

    #[test]
    fn the_caps_count_characters() {
        assert_eq!(
            refuse_text(DocField::Title, &"é".repeat(MAX_TITLE_CHARS)),
            None
        );
        assert!(refuse_text(DocField::Title, &"é".repeat(MAX_TITLE_CHARS + 1)).is_some());
        assert_eq!(
            refuse_text(DocField::Body, &"a".repeat(MAX_BODY_CHARS)),
            None
        );
        assert!(refuse_text(DocField::Body, &"a".repeat(MAX_BODY_CHARS + 1)).is_some());
    }
}
