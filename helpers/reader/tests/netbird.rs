//! The NetBird reader against a stand-in host: a real TLS server (rustls) with a test PKI
//! (`tests/fixtures/netbird/gen.sh`: a root and two issuing keys standing for two of a public CA's),
//! answering NetBird's own API shapes with every field the reader must never copy filled in at
//! the length a real one has. ADR-0114 §8 lists the cases.
//!
//! The stand-in listens on loopback, which the job layer refuses as it should, so these call
//! [`fathom_reader::netbird`] directly, below the address check.

use std::cell::Cell;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fathom_reader::netbird::{self, Kind, Login, Outcome, Plan, Resolver, Site, Trust};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::RootCertStore;
use serde_json::{json, Value};

const HOST: &str = "nb.test";
const TOKEN: &str = "nbp_Xq7LmP2vT9rKc4Wz8NhB1sDfG6jY3aEu5RtV";

// Values the reader must never copy, at the length a real one has (CLAUDE.md rule 2).
const SETUP_KEY: &str = "B7F3A1C2-9D4E-4A68-8C1B-2E5F70A93D14";
const PROXY_TOKEN: &str = "nbx_aK9mQ3xV7nB2pL5cR8tY1wZ4hD6gJ0sFeUoI";
const PASSWORD: &str = "Tr0ub4dor&3-horse-staple";
const PIN: &str = "482913";
const HEADER_VALUE: &str = "Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.abc123def456ghi789";
const CUSTOM_HEADER: &str = "Basic dXNlcjpwYXNzd29yZDEyMzQ1Ng==";
const PUBLIC_IP: &str = "35.64.17.9";
const SERIAL: &str = "C02XJ0J0JGH7";
const CITY: &str = "Berlin";
const MAC: &str = "00:93:37:bd:83:0f";
const USER: &str = "google-oauth2|104857393746";
const EMAIL: &str = "ann.keller@example.com";
const OS: &str = "Ubuntu 24.04.1 LTS";
const CIDR: &str = "203.0.113.77/32";

fn fixture(name: &str) -> String {
    format!(
        "{}/tests/fixtures/netbird/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn der(file: &str) -> CertificateDer<'static> {
    CertificateDer::from_pem_file(fixture(&format!("{file}.pem"))).unwrap()
}

fn fp(file: &str) -> String {
    std::fs::read_to_string(fixture(file))
        .unwrap()
        .trim()
        .to_string()
}

fn roots() -> RootCertStore {
    let mut r = RootCertStore::empty();
    r.add(der("root")).unwrap();
    r
}

/// What the stand-in was sent: the first line of each request and its Authorization header.
type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;

type Answers = Arc<dyn Fn(&str) -> (u16, Vec<u8>) + Send + Sync>;

fn json_answers(f: impl Fn(&str) -> (u16, Value) + Send + Sync + 'static) -> Answers {
    Arc::new(move |p| {
        let (s, v) = f(p);
        (s, serde_json::to_vec(&v).unwrap())
    })
}

/// Starts a stand-in host sending `chain` (leaf first) with the leaf's key.
fn host(chain: &[&str], answers: Answers) -> (SocketAddr, Seen) {
    let certs: Vec<_> = chain.iter().map(|c| der(c)).collect();
    let key_file = if chain[0] == "self" {
        "self-key.pem"
    } else {
        "leaf-key.pem"
    };
    let key = PrivateKeyDer::from_pem_file(fixture(key_file)).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let config = Arc::clone(&config);
            let log = Arc::clone(&log);
            let answers = Arc::clone(&answers);
            std::thread::spawn(move || {
                let conn = rustls::ServerConnection::new(config).unwrap();
                let mut tls = rustls::StreamOwned::new(conn, stream);
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..end]).to_string();
                        let mut lines = head.split("\r\n");
                        let first = lines.next().unwrap_or("").to_string();
                        let auth = lines
                            .find_map(|l| l.strip_prefix("Authorization: "))
                            .map(str::to_string);
                        log.lock().unwrap().push((first.clone(), auth));
                        let path = first.split(' ').nth(1).unwrap_or("");
                        let (status, body) = answers(path);
                        let head = format!(
                            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = tls.write_all(head.as_bytes());
                        let _ = tls.write_all(&body);
                        let _ = tls.flush();
                        tls.conn.send_close_notify();
                        let _ = tls.conn.complete_io(&mut tls.sock);
                        return;
                    }
                    match tls.read(&mut chunk) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
            });
        }
    });
    (addr, seen)
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

fn plan() -> Plan {
    Plan {
        routes: false,
        pace: Duration::ZERO,
    }
}

fn site(addr: SocketAddr, kind: Kind, confirmed: &[String]) -> Site {
    Site::new(
        HOST,
        addr,
        Trust {
            kind,
            confirmed: confirmed.to_vec(),
        },
        roots(),
    )
    .ok()
    .unwrap()
}

fn login() -> Login {
    Login::new(TOKEN).ok().unwrap()
}

/// A NetBird account with every secret the API can return filled in.
fn account(path: &str) -> (u16, Value) {
    let body = match path {
        "/api/peers" => json!([
            {"id": "ch8i4ug6lnn4g9hqv7m1", "name": "core-sw-01", "hostname": "core-sw-01", "ip": "100.80.1.2",
             "ipv6": "fd00:4e42:ab12::1", "connection_ip": PUBLIC_IP, "serial_number": SERIAL, "city_name": CITY,
             "country_code": "DE", "geoname_id": 2950159, "user_id": USER, "last_seen": "2026-12-25T10:11:12Z",
             "os": OS, "kernel_version": "6.8.0", "version": "0.62.0", "ssh_enabled": true,
             "local_flags": {"rosenpass_enabled": false},
             "network_addresses": [{"net_ip": "192.168.1.20", "mac": MAC}],
             "groups": [{"id": "ch8i4ug6lnn4g9hqv7m0", "name": "servers", "peers_count": 1, "resources_count": 0}]},
            {"id": "ch8i4ug6lnn4g9hqv7m2", "name": "fw-01", "hostname": "fw-01", "ip": "100.80.1.1",
             "groups": [{"id": "ch8i4ug6lnn4g9hqv7m3", "name": "staff"}]},
        ]),
        "/api/groups" => json!([
            {"id": "ch8i4ug6lnn4g9hqv7m0", "name": "servers", "peers_count": 1, "resources_count": 0,
             "peers": [{"id": "ch8i4ug6lnn4g9hqv7m1", "name": "core-sw-01"}], "resources": []},
            {"id": "ch8i4ug6lnn4g9hqv7m3", "name": "staff", "peers_count": 1, "resources_count": 0,
             "peers": [{"id": "ch8i4ug6lnn4g9hqv7m2", "name": "fw-01"}], "resources": []},
        ]),
        "/api/policies" => json!([
            {"id": "p1", "name": "staff-ssh", "enabled": true, "source_posture_checks": [], "rules": [
                {"id": "r1", "name": "ssh", "enabled": true, "action": "accept", "bidirectional": false,
                 "protocol": "tcp", "ports": ["22"], "port_ranges": [{"start": 8000, "end": 8100}],
                 "sources": [{"id": "ch8i4ug6lnn4g9hqv7m3", "name": "staff"}],
                 "destinations": [{"id": "ch8i4ug6lnn4g9hqv7m0", "name": "servers"}]},
                {"id": "r2", "name": "deny", "enabled": true, "action": "drop", "bidirectional": false,
                 "protocol": "all", "sources": [], "destinations": []},
                {"id": "r3", "name": "nbssh", "enabled": true, "action": "accept", "bidirectional": false,
                 "protocol": "netbird-ssh", "sources": [], "destinations": [],
                 "authorized_groups": {"ch8i4ug6lnn4g9hqv7m0": ["root"]}},
                {"id": "r4", "name": "from res", "enabled": true, "action": "accept", "bidirectional": false,
                 "protocol": "all", "sourceResource": {"id": "res1", "type": "host"}, "sources": [], "destinations": []},
            ]},
        ]),
        "/api/networks" => {
            json!([{"id": "net1", "name": "office", "resources": ["res1"], "routers": ["rt1"], "policies": ["p1"]}])
        }
        "/api/networks/net1/resources" => json!([
            {"id": "res1", "name": "nas", "type": "host", "address": "10.20.0.5", "enabled": true,
             "groups": [{"id": "ch8i4ug6lnn4g9hqv7m0", "name": "servers"}]}]),
        "/api/networks/net1/routers" => json!([
            {"id": "rt1", "peer": "ch8i4ug6lnn4g9hqv7m1", "peer_groups": null, "metric": 100, "masquerade": true, "enabled": true}]),
        "/api/reverse-proxies/services" => json!([
            {"id": "s1", "name": "wiki", "domain": "wiki.example.com", "mode": "http", "enabled": true, "private": false,
             "targets": [{"target_id": "ch8i4ug6lnn4g9hqv7m1", "target_type": "peer", "protocol": "http", "host": "10.20.0.5",
                          "port": 8080, "enabled": true, "access_action": "inherit",
                          "options": {"custom_headers": {"Authorization": CUSTOM_HEADER, "X-Setup": SETUP_KEY}}},
                         {"target_id": "t2", "target_type": "subnet", "protocol": "http", "port": 9090, "enabled": true,
                          "access_action": "bypass"}],
             "auth": {"password_auth": {"enabled": true, "password": PASSWORD},
                      "pin_auth": {"enabled": false, "pin": PIN},
                      "bearer_auth": {"enabled": true, "distribution_groups": ["ch8i4ug6lnn4g9hqv7m3"]},
                      "link_auth": {"enabled": false},
                      "header_auths": [{"enabled": true, "header": "X-API-Key", "value": HEADER_VALUE}]},
             "access_restrictions": {"allowed_cidrs": [CIDR], "blocked_countries": ["RU"], "crowdsec_mode": "off"}},
            {"id": "s2", "name": "open", "domain": "open.example.com", "mode": "http", "enabled": true,
             "targets": [], "auth": {}},
        ]),
        _ => return (404, json!(null)),
    };
    (200, body)
}

fn read_ok(site: &Site) -> (Value, Vec<String>, serde_json::Map<String, Value>, usize) {
    match netbird::read(site, Some(login()), &plan(), soon()) {
        Ok(Outcome::Read {
            reading,
            incomplete,
            not_modelled,
            drops,
            ..
        }) => (reading, incomplete, not_modelled, drops),
        Ok(_) => panic!("learned instead of read"),
        Err(f) => panic!("{}: {}", f.code, f.message),
    }
}

fn read_err(site: &Site) -> fathom_reader::proxmox::Failure {
    match netbird::read(site, Some(login()), &plan(), soon()) {
        Err(f) => f,
        Ok(_) => panic!("the read went through"),
    }
}

fn learn(site: &Site) -> netbird::Seen {
    match netbird::read(site, None, &plan(), soon()) {
        Ok(Outcome::Learned(s)) => s,
        Ok(_) => panic!("a first contact read"),
        Err(f) => panic!("{}: {}", f.code, f.message),
    }
}

fn sent_tokens(seen: &Seen) -> usize {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(_, a)| a.is_some())
        .count()
}

// --- The certificate ---------------------------------------------------------------------------

#[test]
fn a_first_contact_shows_the_issuing_key_and_sends_nothing() {
    let (addr, seen) = host(&["leaf-a", "int-a"], json_answers(account));
    let s = learn(&site(addr, Kind::PublicCa, &[]));
    assert_eq!(s.certificate.as_deref(), Some(fp("leaf-a.fp").as_str()));
    assert_eq!(s.issuers.len(), 1, "{:?}", s.issuers);
    assert_eq!(
        s.issuers[0].key,
        fp("int-a.key-fp"),
        "openssl's own hash of the key"
    );
    assert_eq!(s.issuers[0].name, "Test Issuer A");
    assert!(seen.lock().unwrap().is_empty(), "no request was sent");
}

#[test]
fn a_certificate_issued_straight_from_a_root_shows_the_roots_key() {
    let (addr, _) = host(&["leaf-root"], json_answers(account));
    let s = learn(&site(addr, Kind::PublicCa, &[]));
    assert_eq!(s.issuers.len(), 1, "{:?}", s.issuers);
    assert_eq!(s.issuers[0].key, fp("root.key-fp"));
}

#[test]
fn a_renewal_under_any_confirmed_key_is_read_and_one_under_another_stops_before_the_token() {
    let both = [fp("int-a.key-fp"), fp("int-b.key-fp")];
    for leaf in [["leaf-a", "int-a"], ["leaf-b", "int-b"]] {
        let (addr, seen) = host(&leaf, json_answers(account));
        let (reading, ..) = read_ok(&site(addr, Kind::PublicCa, &both));
        assert!(reading["peers"].as_array().unwrap().len() == 2);
        assert!(sent_tokens(&seen) > 0);
    }
    // Only A is confirmed; the host now renews under B.
    let (addr, seen) = host(&["leaf-b", "int-b"], json_answers(account));
    let f = read_err(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]));
    assert_eq!(f.code, "issuer_not_confirmed");
    assert!(
        f.message.contains(&fp("int-b.key-fp")) && f.message.contains("Test Issuer B"),
        "the stop names the issuer and the key so it can be added: {}",
        f.message
    );
    assert_eq!(sent_tokens(&seen), 0, "no token reached an unconfirmed key");
}

#[test]
fn an_appended_certificate_with_a_confirmed_key_is_not_an_issuer() {
    // The host sends the leaf and a certificate it appended: same subject as the leaf's issuer,
    // a different key, and the Steward has "confirmed" that key (the director's round-2 probe).
    let cases: [(&str, &[&str], &str); 3] = [
        (
            "decoy instead of the intermediate",
            &["leaf-a", "decoy-a"],
            "decoy-a",
        ),
        (
            "decoy after the real intermediate",
            &["leaf-a", "int-a", "decoy-a"],
            "decoy-a",
        ),
        (
            "decoy named as the root",
            &["leaf-root", "decoy-root"],
            "decoy-a",
        ),
    ];
    for (what, chain, key) in cases {
        let (addr, seen) = host(chain, json_answers(account));
        let f = read_err(&site(addr, Kind::PublicCa, &[fp(&format!("{key}.key-fp"))]));
        assert!(
            f.code == "issuer_not_confirmed" || f.code == "certificate_untrusted",
            "{what}: {} {}",
            f.code,
            f.message
        );
        assert_eq!(
            sent_tokens(&seen),
            0,
            "{what}: a token reached the decoy's key"
        );
    }
    // First contact does not show the decoy's key as an issuer either.
    let (addr, _) = host(&["leaf-a", "int-a", "decoy-a"], json_answers(account));
    let s = learn(&site(addr, Kind::PublicCa, &[]));
    assert_eq!(s.issuers.len(), 1, "{:?}", s.issuers);
    assert_eq!(s.issuers[0].key, fp("int-a.key-fp"));
}

#[test]
fn a_set_holds_at_most_four_keys() {
    let five: Vec<String> = (0..5).map(|_| fp("int-a.key-fp")).collect();
    let (addr, _) = host(&["leaf-a", "int-a"], json_answers(account));
    let r = Site::new(
        HOST,
        addr,
        Trust {
            kind: Kind::PublicCa,
            confirmed: five,
        },
        roots(),
    );
    assert!(r.is_err());
}

#[test]
fn a_certificate_no_shipped_root_vouches_for_never_gets_a_token() {
    let cases: [(&str, &[&str], &str); 4] = [
        ("self-signed", &["self"], HOST),
        ("expired", &["leaf-expired", "int-a"], HOST),
        ("another name", &["leaf-other", "int-a"], HOST),
        ("no intermediate sent", &["leaf-a"], HOST),
    ];
    for (what, chain, name) in cases {
        let (addr, seen) = host(chain, json_answers(account));
        let s = Site::new(
            name,
            addr,
            Trust {
                kind: Kind::PublicCa,
                confirmed: vec![fp("int-a.key-fp")],
            },
            roots(),
        )
        .ok()
        .unwrap();
        let f = read_err(&s);
        assert_eq!(f.code, "certificate_untrusted", "{what}: {}", f.message);
        assert_eq!(sent_tokens(&seen), 0, "{what}");
    }
    // The same chain with a root list that does not hold the test root.
    let (addr, seen) = host(&["leaf-a", "int-a"], json_answers(account));
    let s = Site::new(
        HOST,
        addr,
        Trust {
            kind: Kind::PublicCa,
            confirmed: vec![fp("int-a.key-fp")],
        },
        {
            // A list that does not hold the test root: some other certificate.
            let mut other = RootCertStore::empty();
            other.add(der("self")).unwrap();
            other
        },
    )
    .ok()
    .unwrap();
    assert_eq!(read_err(&s).code, "certificate_untrusted");
    assert_eq!(sent_tokens(&seen), 0);
}

#[test]
fn an_exact_pin_reads_its_certificate_and_stops_on_another() {
    let (addr, seen) = host(&["leaf-a", "int-a"], json_answers(account));
    let pinned = site(addr, Kind::Exact, &[fp("leaf-a.fp")]);
    let (reading, ..) = read_ok(&pinned);
    assert_eq!(reading["peers"].as_array().unwrap().len(), 2);
    let (addr, seen2) = host(&["leaf-b", "int-b"], json_answers(account));
    let f = read_err(&site(addr, Kind::Exact, &[fp("leaf-a.fp")]));
    assert_eq!(f.code, "certificate_changed");
    assert_eq!(f.certificate.as_deref(), Some(fp("leaf-b.fp").as_str()));
    assert_eq!(sent_tokens(&seen2), 0);
    assert!(sent_tokens(&seen) > 0);
}

// --- What is sent ------------------------------------------------------------------------------

#[test]
fn a_read_is_the_fixed_get_list_with_the_token_and_nothing_else() {
    let (addr, seen) = host(&["leaf-a", "int-a"], json_answers(account));
    let s = site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]);
    let _ = read_ok(&s);
    let sent = seen.lock().unwrap().clone();
    let lines: Vec<&str> = sent.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(
        lines,
        [
            "GET /api/peers HTTP/1.1",
            "GET /api/groups HTTP/1.1",
            "GET /api/policies HTTP/1.1",
            "GET /api/networks HTTP/1.1",
            "GET /api/networks/net1/resources HTTP/1.1",
            "GET /api/networks/net1/routers HTTP/1.1",
            "GET /api/reverse-proxies/services HTTP/1.1",
        ],
        "routes are not read unless a Steward ticks them"
    );
    for (_, auth) in &sent {
        assert_eq!(auth.as_deref(), Some(format!("Token {TOKEN}").as_str()));
    }
}

#[test]
fn routes_are_read_only_when_the_plan_says_so() {
    let (addr, seen) = host(
        &["leaf-a", "int-a"],
        json_answers(|p| {
            if p == "/api/routes" {
                (
                    200,
                    json!([{"network": "10.9.0.0/24", "network_id": "lab", "peer": "ch8i4ug6lnn4g9hqv7m1", "metric": 9, "masquerade": false, "enabled": true, "access_control_groups": []}]),
                )
            } else {
                account(p)
            }
        }),
    );
    let s = site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]);
    let out = netbird::read(
        &s,
        Some(login()),
        &Plan {
            routes: true,
            pace: Duration::ZERO,
        },
        soon(),
    )
    .ok()
    .unwrap();
    let Outcome::Read { reading, .. } = out else {
        panic!("learned")
    };
    assert_eq!(reading["routes"][0]["network"], "10.9.0.0/24");
    assert_eq!(reading["routes"][0]["aclGroups"], 0);
    assert!(seen
        .lock()
        .unwrap()
        .iter()
        .any(|(l, _)| l.starts_with("GET /api/routes ")));
}

// --- What comes back: the never-copy list -------------------------------------------------------

#[test]
fn nothing_on_the_never_copy_list_comes_back() {
    let (addr, _) = host(&["leaf-a", "int-a"], json_answers(account));
    let (reading, _, not_modelled, _) = read_ok(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]));
    let all =
        serde_json::to_string(&reading).unwrap() + &serde_json::to_string(&not_modelled).unwrap();
    for (what, secret) in [
        ("setup key", SETUP_KEY),
        ("proxy token", PROXY_TOKEN),
        ("service password", PASSWORD),
        ("service PIN", PIN),
        ("header auth value", HEADER_VALUE),
        ("custom header", CUSTOM_HEADER),
        ("peer's public address", PUBLIC_IP),
        ("serial number", SERIAL),
        ("city", CITY),
        ("MAC", MAC),
        ("user id", USER),
        ("e-mail", EMAIL),
        ("operating system", OS),
        ("restriction CIDR", CIDR),
        ("the token itself", TOKEN),
        ("country", "RU"),
        ("last seen", "2026-12-25"),
        ("kernel", "6.8.0"),
    ] {
        assert!(!all.contains(secret), "{what} came back: {all}");
    }
    // What is kept is what the design holds.
    assert_eq!(reading["peers"][0]["ip"], "100.80.1.2");
    assert_eq!(reading["peers"][0]["groups"], json!(["servers"]));
}

#[test]
fn a_services_sign_in_is_booleans_and_the_public_line_stays_honest() {
    let (addr, _) = host(&["leaf-a", "int-a"], json_answers(account));
    let (reading, _, not_modelled, _) = read_ok(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]));
    let wiki = &reading["services"][0];
    assert_eq!(wiki["ssoOn"], true);
    assert_eq!(wiki["passwordOn"], true);
    assert_eq!(wiki["pinOn"], false);
    assert_eq!(wiki["linkOn"], false);
    assert_eq!(wiki["headerOn"], true);
    assert_eq!(wiki["restrictedOn"], true);
    let open = &reading["services"][1];
    for k in [
        "ssoOn",
        "passwordOn",
        "pinOn",
        "linkOn",
        "headerOn",
        "restrictedOn",
    ] {
        assert_eq!(open[k], false, "{k}");
    }
    assert_eq!(not_modelled["service targets that bypass sign-in"], 1);
}

#[test]
fn a_service_guarded_only_by_a_header_a_link_a_restriction_or_private_is_not_public() {
    let one = |auth: Value, restrictions: Value, private: bool| {
        let (addr, _) = host(
            &["leaf-a", "int-a"],
            json_answers(move |p| {
                if p == "/api/reverse-proxies/services" {
                    (
                        200,
                        json!([{"domain": "x.example.com", "mode": "http", "enabled": true, "targets": [], "auth": auth.clone(),
                              "access_restrictions": restrictions.clone(), "private": private}]),
                    )
                } else {
                    account(p)
                }
            }),
        );
        let (reading, ..) = read_ok(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]));
        let s = reading["services"][0].clone();
        [
            "ssoOn",
            "passwordOn",
            "pinOn",
            "linkOn",
            "headerOn",
            "restrictedOn",
        ]
        .iter()
        .any(|k| s[k] == true)
    };
    assert!(one(
        json!({"header_auths": [{"enabled": true, "header": "X-Key", "value": HEADER_VALUE}]}),
        json!({}),
        false
    ));
    assert!(one(
        json!({"link_auth": {"enabled": true}}),
        json!({}),
        false
    ));
    assert!(one(json!({}), json!({"allowed_countries": ["DE"]}), false));
    assert!(one(json!({}), json!({"crowdsec_mode": "enforce"}), false));
    assert!(one(json!({}), json!({}), true));
    assert!(!one(
        json!({"header_auths": [{"enabled": false, "header": "X", "value": "y"}]}),
        json!({"allowed_cidrs": [], "crowdsec_mode": "off"}),
        false
    ));
}

#[test]
fn rules_the_model_has_no_place_for_are_counted_and_never_guessed() {
    let (addr, _) = host(&["leaf-a", "int-a"], json_answers(account));
    let (reading, _, not_modelled, _) = read_ok(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]));
    let rules = reading["policies"][0]["rules"].as_array().unwrap();
    assert_eq!(
        rules.len(),
        1,
        "only the accept rule between groups is kept"
    );
    assert_eq!(rules[0]["protocol"], "tcp");
    assert_eq!(rules[0]["ports"], json!(["22"]));
    assert_eq!(rules[0]["portRanges"], json!([[8000, 8100]]));
    assert_eq!(rules[0]["sources"], json!(["staff"]));
    assert_eq!(rules[0]["destinations"], json!(["servers"]));
    assert_eq!(not_modelled["rules that are not accept"], 1);
    assert_eq!(
        not_modelled["rules for a protocol the design has no word for"],
        1
    );
    assert_eq!(not_modelled["rules from a resource"], 1);
}

#[test]
fn a_field_netbird_adds_is_ignored_and_a_secret_shaped_name_is_dropped_and_counted() {
    let (addr, _) = host(
        &["leaf-a", "int-a"],
        json_answers(|p| {
            if p == "/api/peers" {
                (
                    200,
                    json!([{"id": "p1", "name": TOKEN, "hostname": "a-new-field-host", "ip": "100.80.1.9",
                          "a_field_from_the_future": SETUP_KEY, "groups": [{"name": SETUP_KEY}]}]),
                )
            } else {
                account(p)
            }
        }),
    );
    let (reading, _, _, drops) = read_ok(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]));
    let all = serde_json::to_string(&reading).unwrap();
    assert!(!all.contains(TOKEN) && !all.contains(SETUP_KEY), "{all}");
    assert!(drops >= 1);
    assert_eq!(reading["peers"][0]["hostname"], "a-new-field-host");
}

// --- Bounds and what is refused ------------------------------------------------------------------

#[test]
fn only_fifty_networks_are_read_and_the_reading_says_it_is_incomplete() {
    let nets: Vec<Value> = (0..51)
        .map(|i| json!({"id": format!("n{i}"), "name": format!("net{i}")}))
        .collect();
    let (addr, seen) = host(
        &["leaf-a", "int-a"],
        json_answers(move |p| {
            if p == "/api/networks" {
                (200, json!(nets.clone()))
            } else if p.starts_with("/api/networks/") {
                (200, json!([]))
            } else {
                account(p)
            }
        }),
    );
    let (reading, incomplete, ..) = read_ok(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]));
    assert_eq!(reading["networks"].as_array().unwrap().len(), 50);
    assert!(incomplete.iter().any(|w| w == "networks"));
    assert_eq!(
        seen.lock().unwrap().len(),
        4 + 100 + 1,
        "fewer than the 120 a minute Cloud allows"
    );
}

#[test]
fn a_network_id_that_could_climb_a_path_is_never_used() {
    let (addr, seen) = host(
        &["leaf-a", "int-a"],
        json_answers(|p| {
            if p == "/api/networks" {
                (
                    200,
                    json!([{"id": "../../users", "name": "x"}, {"id": "a/b", "name": "y"}, {"id": "ok-1", "name": "z"}]),
                )
            } else if p.starts_with("/api/networks/") {
                (200, json!([]))
            } else {
                account(p)
            }
        }),
    );
    let (reading, incomplete, ..) = read_ok(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]));
    assert_eq!(reading["networks"].as_array().unwrap().len(), 1);
    assert!(incomplete.iter().any(|w| w == "networks"));
    assert!(seen
        .lock()
        .unwrap()
        .iter()
        .all(|(l, _)| !l.contains("..") && !l.contains("a/b")));
}

#[test]
fn an_answer_over_four_mib_a_redirect_and_a_refused_token_each_stop_the_read() {
    let (addr, _) = host(
        &["leaf-a", "int-a"],
        Arc::new(|_| (200, vec![b' '; 5 * 1024 * 1024])),
    );
    assert_eq!(
        read_err(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")])).code,
        "too_large"
    );
    let (addr, seen) = host(&["leaf-a", "int-a"], json_answers(|_| (302, json!(null))));
    let f = read_err(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]));
    assert_eq!(f.code, "refused");
    assert_eq!(seen.lock().unwrap().len(), 1, "a redirect is not followed");
    let (addr, seen) = host(
        &["leaf-a", "int-a"],
        json_answers(|_| (401, json!({"message": TOKEN}))),
    );
    let f = read_err(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]));
    assert_eq!(f.code, "login_refused");
    assert!(!f.message.contains(TOKEN), "no body is repeated");
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "a refused token is answered, not retried"
    );
    let (addr, _) = host(&["leaf-a", "int-a"], json_answers(|_| (403, json!(null))));
    assert_eq!(
        read_err(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")])).code,
        "not_allowed"
    );
}

#[test]
fn the_token_must_be_shaped_as_netbird_makes_one() {
    assert!(Login::new(TOKEN).is_ok());
    for bad in [
        "",
        "nbp_",
        "nbp_short",
        &format!("{TOKEN}\r\nX-Evil: 1"),
        &format!("{TOKEN} x"),
        "Bearer abc",
        SETUP_KEY,
        PROXY_TOKEN,
        &"nbp_".repeat(40),
    ] {
        assert!(Login::new(bad).is_err(), "{bad:?}");
    }
    assert!(netbird::host_ok("api.netbird.io"));
    for bad in [
        "",
        "localhost",
        "10.0.0.1",
        "a..b",
        "-a.b",
        "A.com",
        "a b.com",
        "x.com/../",
    ] {
        assert!(!netbird::host_ok(bad), "{bad:?}");
    }
}

// --- Where it may connect ------------------------------------------------------------------------

struct Rebinding {
    calls: Cell<usize>,
    answers: Vec<IpAddr>,
}

impl Resolver for Rebinding {
    fn lookup(&self, _: &str) -> std::io::Result<Vec<IpAddr>> {
        let n = self.calls.get();
        self.calls.set(n + 1);
        Ok(vec![self.answers[n.min(self.answers.len() - 1)]])
    }
}

#[test]
fn a_name_is_looked_up_once_and_a_second_answer_cannot_steer_the_connection() {
    for second in ["127.0.0.1", "169.254.169.254", "10.0.0.5"] {
        let r = Rebinding {
            calls: Cell::new(0),
            answers: vec!["35.64.17.9".parse().unwrap(), second.parse().unwrap()],
        };
        let chosen = netbird::resolve_public("api.netbird.io", &r).ok().unwrap();
        assert_eq!(chosen, "35.64.17.9".parse::<IpAddr>().unwrap());
        assert_eq!(r.calls.get(), 1, "one lookup; {second} was never asked for");
    }
}

#[test]
fn an_answer_that_is_not_public_stops_the_read_whatever_its_class() {
    for ip in [
        "127.0.0.1",
        "169.254.169.254",
        "10.1.2.3",
        "172.16.0.9",
        "172.31.255.255",
        "192.168.1.1",
        "100.64.0.1",
        "100.127.255.254",
        "0.0.0.0",
        "224.0.0.1",
        "240.0.0.1",
        "192.0.2.5",
        "198.51.100.5",
        "203.0.113.5",
        "198.18.0.1",
        "::1",
        "::",
        "fe80::1",
        "fc00::1",
        "fd12::1",
        "ff02::1",
        "2001:db8::1",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        // Wrapped and tunnelled forms (the director's round-2 probe).
        "2002:7f00:1::",
        "2002:a9fe:a9fe::1",
        "2002:a00:1::",
        "::7f00:1",
        "::a9fe:a9fe",
        "::a00:1",
        "2001::1",
        "2001:0:4136:e378:8000:63bf:3fff:fdd2",
        "fec0::1",
        "3fff::1",
        "64:ff9b::7f00:1",
    ] {
        let r = Rebinding {
            calls: Cell::new(0),
            answers: vec![ip.parse().unwrap()],
        };
        let f = netbird::resolve_public("api.netbird.io", &r).err().unwrap();
        assert_eq!(f.code, "address_refused", "{ip}");
    }
    // What is public stays public.
    for ip in [
        "2606:4700::1111",
        "2a00:1450:4001:80b::200e",
        "35.64.17.9",
        "2001:4860:4860::8888",
    ] {
        let r = Rebinding {
            calls: Cell::new(0),
            answers: vec![ip.parse().unwrap()],
        };
        assert!(
            netbird::resolve_public("api.netbird.io", &r).is_ok(),
            "{ip}"
        );
    }
    // Every address in the answer is checked, not only the one connected to.
    struct Two;
    impl Resolver for Two {
        fn lookup(&self, _: &str) -> std::io::Result<Vec<IpAddr>> {
            Ok(vec![
                "35.64.17.9".parse().unwrap(),
                "127.0.0.1".parse().unwrap(),
            ])
        }
    }
    assert_eq!(
        netbird::resolve_public("api.netbird.io", &Two)
            .err()
            .unwrap()
            .code,
        "address_refused"
    );
    for ip in [
        "35.64.17.9",
        "8.8.8.8",
        "1.1.1.1",
        "2606:4700::1111",
        "100.63.255.255",
        "172.32.0.1",
    ] {
        let r = Rebinding {
            calls: Cell::new(0),
            answers: vec![ip.parse().unwrap()],
        };
        assert!(
            netbird::resolve_public("api.netbird.io", &r).is_ok(),
            "{ip}"
        );
    }
}

#[test]
fn a_read_connects_only_to_the_address_it_was_given() {
    // The site holds one address and the handshake names the host; a stand-in on another port
    // that was never given is never contacted.
    let (addr, seen) = host(&["leaf-a", "int-a"], json_answers(account));
    let (other, other_seen) = host(&["leaf-a", "int-a"], json_answers(account));
    assert_ne!(addr, other);
    let _ = read_ok(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]));
    assert!(!seen.lock().unwrap().is_empty());
    assert!(other_seen.lock().unwrap().is_empty());
}

fn keys_of(v: &Value, out: &mut std::collections::BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                out.insert(k.clone());
                keys_of(x, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| keys_of(x, out)),
        _ => {}
    }
}

#[test]
fn each_endpoint_yields_only_the_fields_the_adr_lists_and_never_holds_a_secret() {
    // ADR-0114 §8.2: the field set per endpoint. The answers carry every secret and every field
    // the model has no use for; what the projection yields is exactly this, and nothing else.
    use netbird::{GROUPS, NETWORKS, PEERS, POLICIES, RESOURCES, ROUTERS, ROUTES, SERVICES};
    let allowed: [(&str, &netbird::Shape, &[&str]); 8] = [
        (
            "/api/peers",
            &PEERS,
            &["id", "name", "hostname", "ip", "groups"],
        ),
        (
            "/api/groups",
            &GROUPS,
            &["id", "name", "peers", "resources"],
        ),
        (
            "/api/policies",
            &POLICIES,
            &[
                "name",
                "enabled",
                "rules",
                "action",
                "protocol",
                "bidirectional",
                "ports",
                "port_ranges",
                "start",
                "end",
                "sources",
                "destinations",
                "sourceResource",
                "destinationResource",
                "id",
            ],
        ),
        ("/api/networks", &NETWORKS, &["id", "name"]),
        (
            "/api/networks/net1/resources",
            &RESOURCES,
            &["id", "name", "type", "address", "enabled", "groups"],
        ),
        (
            "/api/networks/net1/routers",
            &ROUTERS,
            &[
                "peer",
                "peer_groups",
                "metric",
                "masquerade",
                "enabled",
                "id",
            ],
        ),
        (
            "/api/reverse-proxies/services",
            &SERVICES,
            &[
                "domain",
                "mode",
                "enabled",
                "private",
                "auth",
                "password_auth",
                "pin_auth",
                "bearer_auth",
                "link_auth",
                "header_auths",
                "access_restrictions",
                "allowed_cidrs",
                "blocked_cidrs",
                "allowed_countries",
                "blocked_countries",
                "crowdsec_mode",
                "targets",
                "target_id",
                "target_type",
                "host",
                "port",
                "access_action",
            ],
        ),
        ("/api/routes", &ROUTES, &[]),
    ];
    let secrets = [
        PASSWORD,
        PIN,
        HEADER_VALUE,
        CUSTOM_HEADER,
        SETUP_KEY,
        PUBLIC_IP,
        SERIAL,
        CITY,
        MAC,
        USER,
        EMAIL,
        OS,
        CIDR,
        "X-API-Key",
    ];
    for (path, shape, keep) in allowed {
        let body = serde_json::to_vec(&account(path).1).unwrap();
        if body == b"null" {
            continue;
        }
        let v = netbird::project(&body, shape).unwrap();
        let mut keys = std::collections::BTreeSet::new();
        keys_of(&v, &mut keys);
        for k in &keys {
            assert!(
                keep.contains(&k.as_str()),
                "{path} yields the unlisted field {k}"
            );
        }
        let text = v.to_string();
        for s in secrets {
            assert!(!text.contains(s), "{path} held {s}");
        }
    }
}

#[test]
fn the_gate_reads_the_whole_text_before_anything_is_cut() {
    // A setup key that starts 92 characters in: 36 characters, of which the first 35 fall inside
    // a 128-character cut. Cutting first let 35 of them through (round-2 finding 2).
    let name = format!("{} {SETUP_KEY}", "a".repeat(91));
    let long = "core switch ".repeat(20);
    let (n2, l2) = (name.clone(), long.clone());
    let answers = json_answers(move |p| {
        let (s, mut v) = account(p);
        if p == "/api/peers" {
            v[0]["name"] = json!(n2);
            v[1]["name"] = json!(l2);
        }
        (s, v)
    });
    let (addr, _) = host(&["leaf-a", "int-a"], answers);
    let (reading, _, not_modelled, drops) =
        read_ok(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]));
    let all = reading.to_string();
    assert!(
        !all.contains(&SETUP_KEY[..35]),
        "a prefix of the key came back: {all}"
    );
    assert!(drops >= 1);
    // A text that is only long is cut, and the reading says so.
    let cut = reading["peers"][1]["name"].as_str().unwrap();
    assert_eq!(cut.chars().count(), 128);
    assert!(
        not_modelled.contains_key("texts cut to 128 characters"),
        "{not_modelled:?}"
    );
}

#[test]
fn an_id_shaped_like_a_credential_is_dropped_and_counted() {
    let answers = json_answers(|p| {
        let (s, mut v) = account(p);
        if p == "/api/groups" {
            v[0]["id"] = json!(SETUP_KEY);
            v[1]["peers"] = json!([{"id": SETUP_KEY}, {"id": "ch8i4ug6lnn4g9hqv7m2"}]);
        }
        (s, v)
    });
    let (addr, _) = host(&["leaf-a", "int-a"], answers);
    let (reading, _, _, drops) = read_ok(&site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]));
    assert!(!reading.to_string().contains(SETUP_KEY));
    assert!(drops >= 2);
    assert_eq!(
        reading["groups"][1]["peers"],
        json!(["ch8i4ug6lnn4g9hqv7m2"])
    );
}

#[test]
fn a_read_that_runs_short_of_time_returns_what_it_has_and_says_what_is_missing() {
    let (addr, _) = host(&["leaf-a", "int-a"], json_answers(account));
    let s = site(addr, Kind::PublicCa, &[fp("int-a.key-fp")]);
    // 600 ms pauses and five seconds left: the four first calls fit, the networks' pairs do not.
    let plan = Plan {
        routes: false,
        pace: Duration::from_millis(600),
    };
    match netbird::read(
        &s,
        Some(login()),
        &plan,
        Instant::now() + Duration::from_secs(5),
    ) {
        Ok(Outcome::Read {
            reading,
            incomplete,
            ..
        }) => {
            assert!(incomplete.iter().any(|w| w == "networks"), "{incomplete:?}");
            assert_eq!(reading["peers"].as_array().unwrap().len(), 2);
            assert_eq!(reading["networks"].as_array().unwrap().len(), 0);
        }
        Ok(_) => panic!("learned"),
        Err(f) => panic!("{}: {}", f.code, f.message),
    }
}
