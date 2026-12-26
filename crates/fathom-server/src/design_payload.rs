//! A design payload at the door: the checks every save and design-creation route runs on the
//! bytes before anything is stored (ADR-0049), in one place so the routes cannot drift. Moved out
//! of `design_api.rs` unchanged, except that it also answers the payload's last batch (#140).

use std::collections::BTreeSet;

use crate::design_api::RouteError;
use crate::designs::DesignError;
use crate::sessions::SessionError;

/// What [`validate_payload`] answers: the wire schema number, the payload, the platforms its
/// captures were read as (for `unproven_refusal` once the write's grant is checked, ADR-0044
/// Rule 2), and the id of the last batch it carries (#140).
pub(crate) type ValidPayload<'a> = (u32, &'a [u8], BTreeSet<String>, Option<String>);

/// Everything ADR-0049 and the brief require of a wire payload before it is
/// written, by a save or a design-creation route (shared, so they cannot drift).
///
/// # The server reads every payload back before storing it (ADR-0049 #2)
///
/// `payload` is parsed with [`fathom_workspace::read_plain`] before the database is
/// touched. A design payload is a `fathom-plain 1` document (ADR-0049 #1), the one
/// graph format the engine reads, so unreadable bytes are refused at the door, not
/// stored opaque. This runs before the session is verified, like [`read_u32_le`]:
/// a malformed request costs the database nothing.
///
/// ADR-0049 #4: the wire prefix and the payload's declared schema version (line 3)
/// must agree. `read_plain` already refused a line 3 that is not this build's
/// version, so [`declared_schema_version`] reads it back from the same bytes.
/// [`schema_version_as_u32`] defines the wire number: strip the fixed `"0."` from
/// `SCHEMA_VERSION` and parse the minor.
///
/// # The payload's own text fields, checked once more, at the door
///
/// The redaction gate runs client-side (`fathom-ingest`, compiled for the browser;
/// CLAUDE.md rule 3), so every `Capture.text`, `Note.text` and the text of a `Doc` and its links here should already
/// have had credential shapes destroyed. A hit means an old client that predates
/// the gate or a hostile one that skipped it: the write is refused, naming field
/// kind and line, before anything is stored.
///
/// [`fathom_workspace::find_credential`] uses `fathom_ingest::redact::looks_like_credential_bare` for
/// `Capture.text`, not a second detector: the gate's `looks_like_credential` plus
/// its `raw_walk`/`gate_unshaped` bare-adjacency rule, restated because this caller
/// has no lexed token list. Plain `looks_like_credential` needs a `:`/`=` beside a
/// secret word and misses most real device output (`keyword <secret>` with a bare
/// space; CLAUDE.md rule 2). `Note.text` stays on the plain predicate, since a note
/// may be hand-typed prose and bare adjacency flags "replaced the key switch"
/// (ADR-0053 §5). Both are hints over unstructured text, not the dictionary-driven
/// path, so a keyword missing from the static list (SNMPv3's `auth`/`priv`) is not
/// caught: a residual gap, not claimed closed.
/// Also answers the id of the payload's last batch, which the version row keeps so History can
/// tell what a save changed without downloading it (#140, migration 0146).
pub(crate) fn validate_payload(body: &[u8]) -> Result<ValidPayload<'_>, RouteError> {
    let (schema_version, payload) =
        read_u32_le(body).ok_or(SessionError::Malformed("design payload body"))?;

    // ADR-0049 #2: refuse anything the engine cannot read, before the session is
    // verified or the database touched. This function is not `async`, and
    // `fathom_graph::Graph` boxes values as `dyn Any` with no `Send` bound, so the
    // `Graph` is built, scanned and dropped before return; nothing crosses an
    // `.await`.
    let graph = fathom_workspace::read_plain(payload).map_err(DesignError::InvalidPlainPayload)?;

    // ADR-0049 #4: the wire prefix and the payload's declared schema version must
    // agree. `read_plain` already proved line 3 is a well-formed `schema <version>`
    // line.
    let declared = declared_schema_version(payload)
        .expect("read_plain already validated a well-formed line 3");
    if schema_version_as_u32(declared) != Some(schema_version) {
        return Err(DesignError::SchemaVersionPrefixMismatch {
            prefix: schema_version,
            declared: declared.to_owned(),
        }
        .into());
    }

    if let Some((kind, line)) = fathom_workspace::find_long_line(&graph) {
        return Err(DesignError::LineTooLong { kind, line }.into());
    }
    if let Some((kind, line)) = fathom_workspace::find_credential(&graph) {
        return Err(DesignError::CredentialInPayload { kind, line }.into());
    }
    crate::doc_rules::check_graph(&graph).map_err(DesignError::ChangeRefused)?;
    // A drawn face's marks are bounded and plain (ADR-0101 §3): the one check `heads.rs` runs
    // on every change, run here on every whole version and every new design.
    if let Some(why) = crate::drawn_models::bad_marks_in(&graph) {
        return Err(DesignError::ChangeRefused(why.to_string()).into());
    }

    let batch_tail = graph.log().last().map(|b| b.id.0.encode());
    Ok((
        schema_version,
        payload,
        fathom_workspace::capture_platforms(&graph),
        batch_tail,
    ))
}

pub(crate) fn read_u32_le(bytes: &[u8]) -> Option<(u32, &[u8])> {
    if bytes.len() < 4 {
        return None;
    }
    let (head, rest) = bytes.split_at(4);
    let arr: [u8; 4] = head.try_into().ok()?;
    Some((u32::from_le_bytes(arr), rest))
}

/// Line 3 of a `fathom-plain` payload, read from the raw bytes (`fathom_workspace`
/// has no policy of its own). Only called after `read_plain` accepted the same
/// bytes, so line 3 is well-formed (`schema <version>`); `None` only if that
/// breaks.
fn declared_schema_version(payload: &[u8]) -> Option<&str> {
    payload
        .split(|&b| b == b'\n')
        .nth(2)
        .and_then(|line| core::str::from_utf8(line).ok())
        .and_then(|line| line.strip_prefix("schema "))
}

/// ADR-0049 #4's wire number for `SCHEMA_VERSION` (`fathom-ir`'s `"0.N"` string).
/// Nothing else in the tree has a numeric form, so this defines it: strip the
/// fixed `"0."` (no major bump yet; `schema/schema.yaml`) and parse the minor.
/// Any other shape, such as a future major bump, returns `None`, an unconditional
/// refusal until the 1.x wire form is decided.
pub(crate) fn schema_version_as_u32(declared: &str) -> Option<u32> {
    declared
        .strip_prefix("0.")
        .and_then(|minor| minor.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fathom_graph::{
        Actor, BatchId, Confidence, Graph, Origin, ProvenanceId, ProvenanceRecord, Timestamp,
        UserId,
    };
    use fathom_id::Ulid;
    use fathom_ir::generated::ir_types::{
        EdgeKind, NodeKind, OverlayNetworkProvider, OverlayPolicyProtocol, OverlayServiceMode,
        FIELD_KEYS, SCHEMA_VERSION,
    };
    use fathom_ir::scalar::Text;

    const AT: u64 = 1_700_000_000_000;

    fn ulid(n: u128) -> Ulid {
        Ulid::from_parts(AT, n).expect("48-bit timestamp")
    }

    fn prov(n: u128) -> ProvenanceRecord {
        ProvenanceRecord {
            id: ProvenanceId(ulid(1_000_000 + n)),
            origin: Origin::Hand,
            asserted_at: Timestamp(AT),
            asserted_by: Actor::User(UserId(ulid(4))),
            confidence: Confidence::Asserted,
            supersedes: None,
        }
    }

    fn key(name: &str) -> fathom_ir::bag::FieldKey {
        let (_, k) = FIELD_KEYS
            .iter()
            .find(|(n, _)| *n == name)
            .expect("declared");
        fathom_ir::bag::FieldKey(*k)
    }

    /// A design with a NetBird network of every new kind, sign-in flags on, passes the same check a
    /// save does, unchanged (ADR-0113): the on-or-off fields look like nothing to the credential check.
    #[test]
    fn a_saved_design_with_a_netbird_service_passes_unchanged() {
        let mut g = Graph::new();
        g.begin_batch(BatchId(ulid(2)), "netbird").unwrap();
        let mut n = 10u128;
        let mut node = |g: &mut Graph, kind| {
            n += 1;
            g.insert_node(kind, ulid(n), prov(n)).unwrap()
        };
        let net = node(&mut g, NodeKind::OverlayNetwork);
        g.set_field(
            net.into(),
            key("OverlayNetwork.name"),
            Text("office".into()),
            prov(100),
        )
        .unwrap();
        g.set_field(
            net.into(),
            key("OverlayNetwork.provider"),
            OverlayNetworkProvider::Netbird,
            prov(101),
        )
        .unwrap();
        let group = node(&mut g, NodeKind::OverlayGroup);
        g.set_field(
            group.into(),
            key("OverlayGroup.name"),
            Text("staff".into()),
            prov(102),
        )
        .unwrap();
        let pol = node(&mut g, NodeKind::OverlayPolicy);
        g.set_field(
            pol.into(),
            key("OverlayPolicy.name"),
            Text("staff-ssh".into()),
            prov(103),
        )
        .unwrap();
        g.set_field(
            pol.into(),
            key("OverlayPolicy.protocol"),
            OverlayPolicyProtocol::Tcp,
            prov(104),
        )
        .unwrap();
        g.set_field(
            pol.into(),
            key("OverlayPolicy.ports"),
            Text("22\n8000-8100".into()),
            prov(105),
        )
        .unwrap();
        let res = node(&mut g, NodeKind::OverlayResource);
        g.set_field(
            res.into(),
            key("OverlayResource.name"),
            Text("lan".into()),
            prov(106),
        )
        .unwrap();
        g.set_field(
            res.into(),
            key("OverlayResource.address"),
            Text("10.20.0.0/24".into()),
            prov(107),
        )
        .unwrap();
        let svc = node(&mut g, NodeKind::OverlayService);
        g.set_field(
            svc.into(),
            key("OverlayService.name"),
            Text("wiki".into()),
            prov(108),
        )
        .unwrap();
        g.set_field(
            svc.into(),
            key("OverlayService.domain"),
            Text("wiki.example.com".into()),
            prov(109),
        )
        .unwrap();
        g.set_field(
            svc.into(),
            key("OverlayService.mode"),
            OverlayServiceMode::Http,
            prov(110),
        )
        .unwrap();
        for (i, f) in [
            "OverlayService.sso_on",
            "OverlayService.password_on",
            "OverlayService.pin_on",
        ]
        .into_iter()
        .enumerate()
        {
            g.set_field(svc.into(), key(f), true, prov(111 + i as u128))
                .unwrap();
        }
        for (i, (k, a, b)) in [
            (EdgeKind::HasOverlayGroup, net, group),
            (EdgeKind::HasOverlayPolicy, net, pol),
            (EdgeKind::HasOverlayResource, net, res),
            (EdgeKind::HasOverlayService, net, svc),
            (EdgeKind::PolicyFrom, pol, group),
            (EdgeKind::PolicyTo, pol, group),
            (EdgeKind::ServiceTarget, svc, res),
        ]
        .into_iter()
        .enumerate()
        {
            let i = i as u128;
            g.insert_edge(k, ulid(200 + i), a, b, prov(200 + i))
                .unwrap();
        }
        g.end_batch().unwrap();
        let payload = fathom_workspace::write_plain(&g).expect("writes");
        let minor: u32 = SCHEMA_VERSION.strip_prefix("0.").unwrap().parse().unwrap();
        let mut body = minor.to_le_bytes().to_vec();
        body.extend_from_slice(&payload);
        let (v, p, _, _) = validate_payload(&body).unwrap_or_else(|_| panic!("refused"));
        assert_eq!(v, minor);
        assert_eq!(p, &payload[..]);
    }

    /// The director's check of #576 (2026-12-26): a NetBird token in a name, and a mode or protocol
    /// that is not one of its words, are refused by the check every save and live change passes.
    #[test]
    fn a_netbird_token_and_an_unknown_mode_are_refused_on_save() {
        let nb_pat = "nbp_Xq7LmP2vT9rKc4Wz8NhB1sDfG6jY3aEu5RtV";
        let setup_key = "B7F3A1C2-9D4E-4A68-8C1B-2E5F70A93D14";
        let wg_key = "2WF+k/FE9kbKAlAY1+B/UTfUyDHuo2ufDyiYu17aQ+U=";
        let body_of = |build: &dyn Fn(&mut Graph)| {
            let mut g = Graph::new();
            g.begin_batch(BatchId(ulid(2)), "netbird").unwrap();
            build(&mut g);
            g.end_batch().unwrap();
            let payload = fathom_workspace::write_plain(&g).expect("writes");
            let minor: u32 = SCHEMA_VERSION.strip_prefix("0.").unwrap().parse().unwrap();
            let mut body = minor.to_le_bytes().to_vec();
            body.extend_from_slice(&payload);
            body
        };
        let named = |kind: NodeKind, field: &'static str, text: &'static str| {
            body_of(&|g: &mut Graph| {
                let n = g.insert_node(kind, ulid(11), prov(11)).unwrap();
                g.set_field(n.into(), key(field), Text(text.into()), prov(12))
                    .unwrap();
            })
        };
        for (kind, field, text) in [
            (NodeKind::OverlayNetwork, "OverlayNetwork.name", nb_pat),
            (NodeKind::OverlayGroup, "OverlayGroup.name", nb_pat),
            (NodeKind::OverlayService, "OverlayService.domain", setup_key),
            (NodeKind::OverlayResource, "OverlayResource.name", setup_key),
        ] {
            let body = named(kind, field, text);
            assert!(validate_payload(&body).is_err(), "{text} stored in {field}");
        }
        for (kind, field, token) in [
            (NodeKind::OverlayService, "OverlayService.mode", wg_key),
            (NodeKind::OverlayPolicy, "OverlayPolicy.protocol", wg_key),
        ] {
            let body = body_of(&|g: &mut Graph| {
                let n = g.insert_node(kind, ulid(11), prov(11)).unwrap();
                let v = if kind == NodeKind::OverlayService {
                    g.set_field(
                        n.into(),
                        key(field),
                        OverlayServiceMode::Unknown(token.into()),
                        prov(12),
                    )
                } else {
                    g.set_field(
                        n.into(),
                        key(field),
                        OverlayPolicyProtocol::Unknown(token.into()),
                        prov(12),
                    )
                };
                v.unwrap();
            });
            assert!(
                validate_payload(&body).is_err(),
                "{token} stored in {field}"
            );
        }
    }

    /// Round 2: a word that is not a mode, protocol or provider, set and then overwritten inside
    /// one batch, is still in the design's history and is still refused. The provider is checked too.
    #[test]
    fn an_unknown_word_set_then_overwritten_in_one_batch_is_still_refused() {
        let wg_key = "2WF+k/FE9kbKAlAY1+B/UTfUyDHuo2ufDyiYu17aQ+U=";
        let body_of = |build: &dyn Fn(&mut Graph)| {
            let mut g = Graph::new();
            g.begin_batch(BatchId(ulid(2)), "netbird").unwrap();
            build(&mut g);
            g.end_batch().unwrap();
            let payload = fathom_workspace::write_plain(&g).expect("writes");
            let minor: u32 = SCHEMA_VERSION.strip_prefix("0.").unwrap().parse().unwrap();
            let mut body = minor.to_le_bytes().to_vec();
            body.extend_from_slice(&payload);
            body
        };
        let overwritten_mode = body_of(&|g: &mut Graph| {
            let n = g
                .insert_node(NodeKind::OverlayService, ulid(11), prov(11))
                .unwrap();
            g.set_field(
                n.into(),
                key("OverlayService.mode"),
                OverlayServiceMode::Unknown(wg_key.into()),
                prov(12),
            )
            .unwrap();
            g.set_field(
                n.into(),
                key("OverlayService.mode"),
                OverlayServiceMode::Http,
                prov(13),
            )
            .unwrap();
        });
        assert!(validate_payload(&overwritten_mode).is_err(), "mode");
        let overwritten_protocol = body_of(&|g: &mut Graph| {
            let n = g
                .insert_node(NodeKind::OverlayPolicy, ulid(11), prov(11))
                .unwrap();
            g.set_field(
                n.into(),
                key("OverlayPolicy.protocol"),
                OverlayPolicyProtocol::Unknown(wg_key.into()),
                prov(12),
            )
            .unwrap();
            g.set_field(
                n.into(),
                key("OverlayPolicy.protocol"),
                OverlayPolicyProtocol::Tcp,
                prov(13),
            )
            .unwrap();
        });
        assert!(validate_payload(&overwritten_protocol).is_err(), "protocol");
        let provider = body_of(&|g: &mut Graph| {
            let n = g
                .insert_node(NodeKind::OverlayNetwork, ulid(11), prov(11))
                .unwrap();
            g.set_field(
                n.into(),
                key("OverlayNetwork.provider"),
                OverlayNetworkProvider::Unknown(wg_key.into()),
                prov(12),
            )
            .unwrap();
        });
        assert!(validate_payload(&provider).is_err(), "provider");
    }
}
