//! `OP_DOCKER_READ` (MOD-8), through the wire: a Docker paste in, containers, networks and
//! published ports out, and nothing from `environment`, labels or commands on the way.

use fathom_wasm::protocol::{
    decode_reply, ReplyView, FACE_DOCKER_CONTAINER, FACE_DOCKER_HEAD, FACE_DOCKER_NETWORK,
    FACE_DOCKER_NOTE,
};
use fathom_wasm::shell::Shell;
use fathom_wasm::OP_DOCKER_READ;

fn rows(reply: &[u8]) -> Vec<(u8, Vec<String>)> {
    match decode_reply(reply) {
        Ok(ReplyView::FaceRows(rows)) => {
            rows.iter().map(|r| (r.role, r.strings.to_vec())).collect()
        }
        other => panic!("{other:?}"),
    }
}

const PS: &str = concat!(
    r#"{"Command":"\"/entrypoint.sh --api-key=Zk9mQ2xS8pLw4VnR7tYb\"","ID":"a1b2c3d4e5f6","Image":"jellyfin/jellyfin:10.9","Labels":"com.example.token=Zk9mQ2xS8pLw4VnR7tYb","Names":"jellyfin","Networks":"media_default","Ports":"0.0.0.0:8096->8096/tcp, [::]:8096->8096/tcp, 8920/tcp","State":"running"}"#,
    "\n",
    r#"{"Command":"\"/init\"","ID":"b2c3d4e5f6a7","Image":"x","Labels":"","Names":"web","Networks":"bridge","Ports":"127.0.0.1:8080->80/tcp","State":"running"}"#,
    "\n",
);

#[test]
fn a_docker_ps_paste_reads_back_as_rows_with_no_secret_in_the_bytes() {
    // No estate, no dictionary: the op is pure.
    let mut shell = Shell::new();
    let reply = shell.handle(OP_DOCKER_READ, PS.as_bytes());
    for secret in [
        "Zk9mQ2xS8pLw4VnR7tYb",
        "api-key",
        "a1b2c3d4e5f6",
        "jellyfin/jellyfin",
    ] {
        assert!(
            !reply.windows(secret.len()).any(|w| w == secret.as_bytes()),
            "{secret} reached the reply"
        );
    }
    let got = rows(&reply);
    assert_eq!(got[0].0, FACE_DOCKER_HEAD);
    assert_eq!(got[0].1[0], "ps");
    assert_eq!(got[0].1[2], "1", "one label destroyed");
    assert_eq!(got[0].1[3], "2", "two commands destroyed");
    assert_eq!(got[0].1[6], "1", "8920/tcp is exposed, not published");
    let nets: Vec<_> = got
        .iter()
        .filter(|r| r.0 == FACE_DOCKER_NETWORK)
        .map(|r| (r.1[0].as_str(), r.1[1].as_str(), r.1[2].as_str()))
        .collect();
    assert_eq!(
        nets,
        vec![("media_default", "bridge", "1"), ("bridge", "bridge", "")]
    );
    let boxes: Vec<_> = got
        .iter()
        .filter(|r| r.0 == FACE_DOCKER_CONTAINER)
        .collect();
    assert_eq!(boxes.len(), 2);
    assert_eq!(boxes[0].1[0], "jellyfin");
    assert_eq!(boxes[0].1[2], "tcp\t8096\t8096\t");
    assert_eq!(boxes[1].1[2], "tcp\t80\t8080\t127.0.0.1");
}

#[test]
fn a_compose_paste_lists_what_it_left_out() {
    let mut shell = Shell::new();
    let compose = "name: lab\nservices:\n  app:\n    environment:\n      DB_PASSWORD: Tr0ub4dor&3xKq9Zm\n    ports:\n      - \"${PORT}:80\"\n";
    let got = rows(&shell.handle(OP_DOCKER_READ, compose.as_bytes()));
    assert_eq!(got[0].1[0], "compose");
    assert_eq!(got[0].1[1], "1", "one environment value destroyed");
    let skipped: Vec<_> = got
        .iter()
        .filter(|r| r.0 == FACE_DOCKER_NOTE && r.1[0] == "skipped")
        .collect();
    assert_eq!(skipped.len(), 1);
    assert!(skipped[0].1[2].contains("interpolation"));
}

#[test]
fn something_else_is_refused_not_guessed() {
    let mut shell = Shell::new();
    let reply = shell.handle(OP_DOCKER_READ, b"set system host-name fw1\n");
    assert!(
        matches!(decode_reply(&reply), Ok(ReplyView::Error(_))),
        "{reply:?}"
    );
}
