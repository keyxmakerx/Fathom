//! A doc's title and text at the credential check (#59): the forms a real device takes are
//! refused, runbook prose and templates pass, and link syntax cannot hide a value.
//!
//! What a real device takes, looked up 2026-12-12 in the Cisco IOS Security Command Reference,
//! Release 12.2 (www3-realm.cisco.com/en/US/docs/ios/12_2/security/command/reference/srfpass.html):
//! `enable password` and `enable secret` take "1 to 25 uppercase and lowercase alphanumeric
//! characters", not starting with a digit, and `username name password password` takes "1 to 25
//! characters". The Configuration Fundamentals Command Reference, Release 12.2 (frf014.html), gives
//! `snmp-server community string [ro | rw]` with no length or character limit beyond avoiding `@`.
//! So every value below is one those commands accept, not one sized for the detector.

use fathom_graph::{
    Actor, BatchId, Confidence, Graph, NodeId, Origin, ProvenanceId, ProvenanceRecord, Timestamp,
    UserId,
};
use fathom_id::Ulid;
use fathom_ir::generated::ir_types::{DeviceField, DocField, NodeKind};
use fathom_ir::scalar::{Identifier, Text};

fn prov(n: u128) -> ProvenanceRecord {
    ProvenanceRecord {
        id: ProvenanceId(Ulid(n)),
        origin: Origin::Hand,
        asserted_at: Timestamp(0),
        asserted_by: Actor::User(UserId(Ulid(9_999))),
        confidence: Confidence::Asserted,
        supersedes: None,
    }
}

/// A design with fw-01 and core-sw1 in it, and one doc whose `field` holds `text`.
fn design_with(field: DocField, text: &str) -> (Graph, NodeId) {
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(1)), "fixture").unwrap();
    let fw = g.insert_node(NodeKind::Device, Ulid(2), prov(3)).unwrap();
    g.set_field(
        fw.into(),
        DeviceField::Hostname.key(),
        Identifier("fw-01".into()),
        prov(4),
    )
    .unwrap();
    let sw = g.insert_node(NodeKind::Device, Ulid(5), prov(6)).unwrap();
    g.set_field(
        sw.into(),
        DeviceField::Hostname.key(),
        Identifier("core-sw1".into()),
        prov(7),
    )
    .unwrap();
    let doc = g.insert_node(NodeKind::Doc, Ulid(8), prov(9)).unwrap();
    g.set_field(doc.into(), field.key(), Text(text.into()), prov(10))
        .unwrap();
    g.end_batch().unwrap();
    (g, fw)
}

fn body(text: &str) -> Option<(&'static str, usize)> {
    fathom_workspace::find_credential(&design_with(DocField::Body, text).0)
}

#[test]
fn a_password_a_device_takes_with_a_bare_space_is_refused() {
    for line in [
        "enable password Hunter2!",
        "enable password Hunter2x",
        "enable secret Hunter2x",
        "username admin secret Hunter2!",
        "username admin password Hunter2x",
        "snmp-server community Pub1icRW RW",
        "log in as admin with password Hunter2!",
        "- the core switch's enable password is Hunter2x",
    ] {
        assert_eq!(
            body(&format!("## If it goes down\n\n{line}")),
            Some(("Doc", 3)),
            "{line}"
        );
    }
}

#[test]
fn a_password_in_a_title_is_refused_too() {
    let (g, _) = design_with(DocField::Title, "enable password Hunter2x");
    assert_eq!(fathom_workspace::find_credential(&g), Some(("Doc", 1)));
}

#[test]
fn a_code_block_is_read_as_device_output() {
    // In code a plain word is a value: `cisco` is an alphanumeric password the command takes.
    assert_eq!(
        body("Paste this:\n\n```\nenable password cisco\n```"),
        Some(("Doc", 4))
    );
    assert_eq!(body("Run `enable password cisco` first."), Some(("Doc", 1)));
}

#[test]
fn templates_and_runbook_prose_pass() {
    for text in [
        "enable secret <yours>",
        "```\nenable secret <yours>\nusername admin privilege 15 secret 5 <yours>\n```",
        "Rotate the admin password, then reboot fw-01.",
        "Rotate the admin password, then reboot core-sw1 at 14:40 on 2026-12-12.",
        "Replaced the key switch in rack 4.",
        "Log in with the admin password from the vault.",
        "The SNMP community lives in the vault; ask Sam.",
        "Set the key on 10.0.10.2 and VLAN 10, port 443.",
        "Check the pre-shared key with the ISP before the swap.",
        "show running-config | include password",
    ] {
        assert_eq!(body(text), None, "{text}");
    }
}

#[test]
fn links_to_this_design_pass_and_link_syntax_hides_nothing() {
    // The ids are fixed, so fw-01's is the same in every design `design_with` builds.
    let fw = design_with(DocField::Body, "").1.to_string();
    let with =
        |text: String| fathom_workspace::find_credential(&design_with(DocField::Body, &text).0);
    assert_eq!(
        with(format!(
            "[[facts {fw}]]\n\n## What it does\nThe trunk to [[{fw}]] is Et49.\n\n[[facts:ports {fw}]]\nRotate the password on [[{fw}]] yearly."
        )),
        None
    );
    // A link to nothing in this design is screened as the text it holds.
    assert_eq!(
        with("password [[x:7K3MQ9ZT2W8RVBN4]]".to_owned()),
        Some(("Doc", 1))
    );
    assert_eq!(
        with("[[device:01JEXRZ8M3Q4V7T2KDN5WBYHGB]]".to_owned()),
        Some(("Doc", 1))
    );
    // And a password beside a real link is still a password.
    assert_eq!(
        with(format!("[[{fw}]] enable password Hunter2x")),
        Some(("Doc", 1))
    );
}
