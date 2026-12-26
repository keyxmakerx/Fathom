//! The monitor reader against a stand-in Prometheus and Alertmanager: a real TLS server (rustls)
//! with the NetBird tests' PKI, answering the APIs' own shapes with every field the reader must
//! never copy filled in at the length a real one has (CLAUDE.md rule 2). ADR-0115.
//!
//! The stand-in listens on loopback, which the job layer refuses as it should, so these call
//! [`fathom_reader::monitor`] directly, below the address check.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fathom_reader::monitor::{self, Cred, Outcome};
use fathom_reader::netbird::Site;
use fathom_reader::proxmox::fingerprint;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::{json, Value};

const BEARER: &str = "proxy-token-Xq7LmP2vT9rKc4Wz8NhB1sDfG6jY3aEu5RtV";
const SECRET_LABEL: &str = "Tr0ub4dor&3-horse-staple-9921";
const SECRET_ANNOTATION: &str = "AKIAIOSFODNN7EXAMPLE";
const SECRET_ERROR: &str =
    "Get \"https://scrape:Tr0ub4dor&3-horse-staple@10.0.0.9/metrics\": connection refused";
const SILENCE_TOKEN: &str = "password=Hunter2Hunter2!";

fn fixture(name: &str) -> String {
    format!(
        "{}/tests/fixtures/netbird/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn der(file: &str) -> CertificateDer<'static> {
    CertificateDer::from_pem_file(fixture(&format!("{file}.pem"))).unwrap()
}

fn pin(file: &str) -> String {
    fingerprint(der(file).as_ref())
}

/// What the stand-in was sent: each request's first line and its Authorization header.
type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;
type Got = (Value, Vec<String>, usize, serde_json::Map<String, Value>);
type Answers = Arc<dyn Fn(&str) -> (u16, Vec<u8>) + Send + Sync>;

fn answers(f: impl Fn(&str) -> (u16, Value) + Send + Sync + 'static) -> Answers {
    Arc::new(move |p| {
        let (s, v) = f(p);
        (s, serde_json::to_vec(&v).unwrap())
    })
}

/// `chain` is one certificate file, or several joined with `+` (the first is the leaf).
fn host(chain: &str, answers: Answers) -> (SocketAddr, Seen) {
    let files: Vec<&str> = chain.split('+').collect();
    let chain = files[0];
    let key = PrivateKeyDer::from_pem_file(fixture(if chain == "self" {
        "self-key.pem"
    } else {
        "leaf-key.pem"
    }))
    .unwrap();
    let config = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(files.iter().map(|f| der(f)).collect(), key)
        .unwrap(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let (config, log, answers) =
                (Arc::clone(&config), Arc::clone(&log), Arc::clone(&answers));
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

trait Must<T> {
    fn must(self) -> T;
}

impl<T> Must<T> for Result<T, fathom_reader::proxmox::Failure> {
    fn must(self) -> T {
        self.unwrap_or_else(|f| panic!("{}: {}", f.code, f.message))
    }
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

fn site(addr: SocketAddr, confirmed: &[String]) -> Site {
    Site::pinned_at(addr, None, confirmed.to_vec(), "Prometheus")
        .ok()
        .unwrap()
}

fn read(
    addr: SocketAddr,
    confirmed: &[String],
    cred: Cred,
    system: &str,
    purpose: &str,
    jobs: &[&str],
) -> Result<Got, fathom_reader::proxmox::Failure> {
    let jobs: Vec<String> = jobs.iter().map(|j| j.to_string()).collect();
    match monitor::read(
        &site(addr, confirmed),
        cred,
        system,
        purpose,
        &jobs,
        !confirmed.is_empty(),
        soon(),
    )? {
        Outcome::Read {
            reading,
            incomplete,
            drops,
            notes,
            ..
        } => Ok((reading, incomplete, drops, notes)),
        Outcome::Learned(_) => panic!("learned instead of read"),
    }
}

/// A Prometheus with a secret in every field the reader must not copy.
fn prometheus(path: &str) -> (u16, Value) {
    if !path.starts_with("/api/v1/targets?state=active") {
        return (404, json!(null));
    }
    (
        200,
        json!({"status": "success", "data": {"activeTargets": [
            {"discoveredLabels": {"__address__": "10.20.0.5:9100", "__meta_consul_token": SECRET_LABEL, "__scheme__": "https"},
             "labels": {"instance": "core-sw-01", "job": "node", "password": SECRET_LABEL, "__basic_auth_password": SECRET_LABEL},
             "scrapePool": "node", "scrapeUrl": "https://10.20.0.5:9100/metrics", "globalUrl": "https://u:p@10.20.0.5:9100/metrics",
             "lastError": "", "lastScrape": "2026-12-26T10:11:12.123456789Z", "health": "up"},
            {"discoveredLabels": {"__address__": "snmp-exporter:9116", "__param_target": "10.20.0.1"},
             "labels": {"instance": "10.20.0.1", "job": "snmp", "community": SECRET_LABEL},
             "lastError": SECRET_ERROR, "lastScrape": "2026-12-26T10:11:10Z", "health": "down"},
            {"discoveredLabels": {"__address__": "fw-01.lab.example:9116", "__param_target": "fw-01.lab.example"},
             "labels": {"instance": "fw-01.lab.example", "job": "snmp"},
             "lastError": "context deadline exceeded", "lastScrape": "2026-12-26T10:11:11Z", "health": "down"},
            {"discoveredLabels": {"__address__": "[2001:db8::7]:9100"},
             "labels": {"instance": "[2001:db8::7]:9100", "job": "node"},
             "lastError": "", "lastScrape": "2026-12-26T10:11:12Z", "health": "weird"},
            {"discoveredLabels": {"__address__": "10.20.0.9:9090"},
             "labels": {"instance": "10.20.0.9:9090", "job": "prometheus"}, "lastError": "", "health": "up"},
        ]}}),
    )
}

fn alertmanager(path: &str) -> (u16, Value) {
    if path.starts_with("/api/v2/alerts?") {
        return (
            200,
            json!([{"labels": {"alertname": "InstanceDown", "severity": "critical", "instance": "10.20.0.1", "token": SECRET_LABEL},
                    "annotations": {"summary": "down", "runbook": SECRET_ANNOTATION}, "startsAt": "2026-12-26T09:00:00.000Z",
                    "endsAt": "2026-12-26T12:00:00.000Z", "generatorURL": "https://u:p@prom/graph", "fingerprint": "abc123",
                    "receivers": [{"name": "pager"}],
                    "status": {"state": "suppressed", "silencedBy": ["a1b2c3d4-0000-4000-8000-000000000001"], "inhibitedBy": [], "mutedBy": []}}]),
        );
    }
    if path.starts_with("/api/v2/silences?expired=false") {
        return (
            200,
            json!([{"id": "a1b2c3d4-0000-4000-8000-000000000001", "status": {"state": "active"}, "startsAt": "2026-12-26T09:05:00Z",
                    "endsAt": "2026-12-26T23:00:00Z", "createdBy": "ann", "comment": format!("window for swap {SILENCE_TOKEN}"),
                    "matchers": [{"name": "instance", "value": "10.20.0.1", "isRegex": false, "isEqual": true}],
                    "annotations": {"x": SECRET_ANNOTATION}},
                   {"id": "b1", "status": {"state": "pending"}, "startsAt": "2026-12-27T01:00:00Z", "endsAt": "2026-12-27T02:00:00Z",
                    "createdBy": "bob", "comment": "planned window",
                    "matchers": [{"name": "instance", "value": "10.20.*", "isRegex": true}]}]),
        );
    }
    (404, json!(null))
}

#[test]
fn a_first_contact_shows_the_certificate_and_sends_nothing() {
    let (addr, seen) = host("self", answers(prometheus));
    let learned = match monitor::read(
        &site(addr, &[]),
        Cred::none(),
        "prometheus",
        "jobs",
        &[],
        false,
        soon(),
    )
    .ok()
    .unwrap()
    {
        Outcome::Learned(s) => s,
        Outcome::Read { .. } => panic!("a first contact read"),
    };
    assert_eq!(learned.certificate, Some(pin("self")));
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        seen.lock().unwrap().is_empty(),
        "a request was sent: {:?}",
        seen.lock().unwrap()
    );
}

#[test]
fn a_changed_certificate_stops_before_anything_is_sent() {
    let (addr, seen) = host("leaf-a", answers(prometheus));
    let f = read(
        addr,
        &[pin("self")],
        Cred::bearer(BEARER).ok().unwrap(),
        "prometheus",
        "jobs",
        &[],
    )
    .unwrap_err();
    assert_eq!(f.code, "certificate_changed");
    assert_eq!(f.certificate, Some(pin("leaf-a")));
    std::thread::sleep(Duration::from_millis(200));
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn the_jobs_are_listed_with_their_counts_and_nothing_else() {
    let (addr, seen) = host("self", answers(prometheus));
    let (r, _, _, _) = read(
        addr,
        &[pin("self")],
        Cred::none(),
        "prometheus",
        "jobs",
        &[],
    )
    .must();
    assert_eq!(
        r,
        json!({"jobs": [{"name": "node", "targets": 2, "down": 0}, {"name": "snmp", "targets": 2, "down": 2}, {"name": "prometheus", "targets": 1, "down": 0}]})
    );
    // An open API is sent no Authorization at all.
    assert_eq!(
        seen.lock()
            .unwrap()
            .iter()
            .filter(|(_, a)| a.is_some())
            .count(),
        0
    );
}

#[test]
fn only_the_counted_jobs_come_back_and_no_label_or_error_leaks() {
    let (addr, seen) = host("self", answers(prometheus));
    let (r, _, drops, _) = read(
        addr,
        &[pin("self")],
        Cred::bearer(BEARER).ok().unwrap(),
        "prometheus",
        "status",
        &["snmp", "node"],
    )
    .must();
    let t = r["targets"].as_array().unwrap();
    assert_eq!(t.len(), 4);
    assert_eq!(
        t[0],
        json!({"job": "node", "instance": "core-sw-01", "host": "10.20.0.5", "health": "up", "error": null, "scrapedAt": "2026-12-26T10:11:12.123456789Z"})
    );
    // A probe's target address is the device, not the exporter that asked.
    assert_eq!(t[1]["host"], "10.20.0.1");
    assert_eq!(t[1]["health"], "down");
    assert_eq!(
        t[1]["error"],
        Value::Null,
        "an error that carries a password is dropped, not cut"
    );
    assert_eq!(t[2]["host"], "fw-01.lab.example");
    assert_eq!(t[2]["error"], "context deadline exceeded");
    assert_eq!(t[3]["host"], "2001:db8::7");
    assert_eq!(
        t[3]["health"], "unknown",
        "a health the reader does not know is not up"
    );
    assert!(drops >= 1);
    let all = r.to_string();
    for secret in [SECRET_LABEL, "Tr0ub4dor", "u:p@", "scrape:", "10.20.0.9"] {
        assert!(!all.contains(secret), "{secret} leaked: {all}");
    }
    // The credential went out as a Bearer header and the path is the fixed one.
    let sent = seen.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "GET /api/v1/targets?state=active HTTP/1.1");
    assert_eq!(
        sent[0].1.as_deref(),
        Some(format!("Bearer {BEARER}").as_str())
    );
}

#[test]
fn basic_auth_is_sent_as_the_user_and_password() {
    let (addr, seen) = host("self", answers(prometheus));
    read(
        addr,
        &[pin("self")],
        Cred::basic("fathom", "Pr0m-reader-pass-4471").ok().unwrap(),
        "prometheus",
        "jobs",
        &[],
    )
    .must();
    // base64("fathom:Pr0m-reader-pass-4471")
    assert_eq!(
        seen.lock().unwrap()[0].1.as_deref(),
        Some("Basic ZmF0aG9tOlByMG0tcmVhZGVyLXBhc3MtNDQ3MQ==")
    );
}

#[test]
fn a_credential_that_could_add_a_header_line_is_refused() {
    assert!(Cred::bearer("tok en").is_err());
    assert!(Cred::bearer("tok\r\nX-Evil: 1").is_err());
    assert!(Cred::bearer("").is_err());
    assert!(Cred::basic("a:b", "pw").is_err());
    assert!(Cred::basic("a", "p\nw").is_err());
    assert!(Cred::basic("", "pw").is_err());
}

#[test]
fn a_refused_credential_and_a_wrong_address_are_said_in_words() {
    let (addr, _) = host("self", answers(|_| (401, json!(null))));
    assert_eq!(
        read(
            addr,
            &[pin("self")],
            Cred::none(),
            "prometheus",
            "jobs",
            &[]
        )
        .unwrap_err()
        .code,
        "login_refused"
    );
    let (addr, _) = host("self", answers(|_| (403, json!(null))));
    assert_eq!(
        read(
            addr,
            &[pin("self")],
            Cred::none(),
            "prometheus",
            "jobs",
            &[]
        )
        .unwrap_err()
        .code,
        "not_allowed"
    );
    let (addr, _) = host("self", answers(|_| (404, json!(null))));
    assert_eq!(
        read(
            addr,
            &[pin("self")],
            Cred::none(),
            "prometheus",
            "jobs",
            &[]
        )
        .unwrap_err()
        .code,
        "answer_bad"
    );
    // No counted job is a refusal, not a read of everything.
    let (addr, _) = host("self", answers(prometheus));
    assert_eq!(
        read(
            addr,
            &[pin("self")],
            Cred::none(),
            "prometheus",
            "status",
            &[]
        )
        .unwrap_err()
        .code,
        "refused"
    );
}

#[test]
fn alerts_and_silences_keep_named_fields_and_gate_the_words() {
    let (addr, seen) = host("self", answers(alertmanager));
    let (r, _, drops, _) = read(
        addr,
        &[pin("self")],
        Cred::none(),
        "alertmanager",
        "alerts",
        &[],
    )
    .must();
    let a = &r["alerts"][0];
    assert_eq!(
        (
            a["name"].as_str(),
            a["severity"].as_str(),
            a["instance"].as_str()
        ),
        (Some("InstanceDown"), Some("critical"), Some("10.20.0.1"))
    );
    assert_eq!(a["state"], "suppressed");
    assert_eq!(
        a["silencedBy"],
        json!(["a1b2c3d4-0000-4000-8000-000000000001"])
    );
    let s = &r["silences"];
    assert!(
        s[0].get("comment").is_none(),
        "a silence's comment is never read"
    );
    assert_eq!(s[0]["by"], "ann");
    assert_eq!(
        s[0]["matchers"][0],
        json!({"name": "instance", "value": "10.20.0.1", "regex": false, "equal": true})
    );
    assert_eq!(s[1]["state"], "pending");
    assert_eq!(s[1]["matchers"][0]["regex"], true);
    let _ = drops;
    let all = r.to_string();
    for secret in [
        "Hunter2",
        "window for swap",
        SECRET_LABEL,
        SECRET_ANNOTATION,
        SILENCE_TOKEN,
        "u:p@",
        "pager",
        "abc123",
    ] {
        assert!(!all.contains(secret), "{secret} leaked: {all}");
    }
    let sent: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|(l, _)| l.clone())
        .collect();
    assert_eq!(
        sent,
        vec![
            "GET /api/v2/alerts?active=true&silenced=true&inhibited=true&unprocessed=false HTTP/1.1",
            "GET /api/v2/silences?expired=false HTTP/1.1"
        ]
    );
}

#[test]
fn a_long_list_is_cut_and_said() {
    let many: Vec<Value> = (0..3100)
        .map(|i| json!({"discoveredLabels": {"__address__": format!("10.30.{}.{}:9100", i / 250, i % 250 + 1)},
                        "labels": {"instance": format!("h{i}"), "job": "node"}, "lastError": "", "lastScrape": "2026-12-26T10:00:00Z", "health": "up"}))
        .collect();
    let (addr, _) = host(
        "self",
        answers(move |_| {
            (
                200,
                json!({"status": "success", "data": {"activeTargets": many.clone()}}),
            )
        }),
    );
    let (r, incomplete, _, notes) = read(
        addr,
        &[pin("self")],
        Cred::none(),
        "prometheus",
        "status",
        &["node"],
    )
    .must();
    assert_eq!(r["targets"].as_array().unwrap().len(), 3000);
    assert_eq!(incomplete, vec!["targets".to_string()]);
    assert!(notes.contains_key("targets past the first 3000"));
}

#[test]
fn a_userinfo_in_an_instance_never_leaves_the_reader() {
    let t = |inst: &str| {
        json!({"discoveredLabels": {"__address__": "10.20.0.5:9100"},
               "labels": {"instance": inst, "job": "node"}, "lastError": "", "lastScrape": "2026-12-26T10:00:00Z", "health": "down"})
    };
    let (addr, _) = host(
        "self",
        answers(move |_| {
            (
                200,
                json!({"status": "success", "data": {"activeTargets": [t("scrape:Tr0ub4dor&3-horse-staple@10.20.0.5:9100"), t("https://u:Tr0ub4dor&3-horse-staple@sw1.lab:9100/metrics")]}}),
            )
        }),
    );
    let (r, _, _, _) = read(
        addr,
        &[pin("self")],
        Cred::none(),
        "prometheus",
        "status",
        &["node"],
    )
    .must();
    let all = r.to_string();
    assert!(
        !all.contains("Tr0ub4dor") && !all.contains("scrape:"),
        "{all}"
    );
    assert_eq!(r["targets"][0]["instance"], "10.20.0.5:9100");
    assert_eq!(r["targets"][1]["instance"], "https://sw1.lab:9100/metrics");
}

#[test]
fn an_answer_that_would_overflow_the_frame_is_cut_short_and_said() {
    let long = "rack row seven shelf two port ".repeat(5);
    let many: Vec<Value> = (0..3000)
        .map(|i| json!({"discoveredLabels": {"__address__": format!("10.30.{}.{}:9100", i / 250, i % 250 + 1)},
                        "labels": {"instance": format!("sw{i} {long}"), "job": "node"}, "lastError": format!("connection refused at {i} {long}"),
                        "lastScrape": "2026-12-26T10:00:00Z", "health": "down"}))
        .collect();
    let (addr, _) = host(
        "self",
        answers(move |_| {
            (
                200,
                json!({"status": "success", "data": {"activeTargets": many.clone()}}),
            )
        }),
    );
    let (r, incomplete, _, _) = read(
        addr,
        &[pin("self")],
        Cred::none(),
        "prometheus",
        "status",
        &["node"],
    )
    .must();
    assert!(r.to_string().len() < 1024 * 1024, "{}", r.to_string().len());
    assert!(
        r["targets"].as_array().unwrap().len() < 3000,
        "{} targets, {} bytes, {}",
        r["targets"].as_array().unwrap().len(),
        r.to_string().len(),
        r["targets"][5]
    );
    assert_eq!(incomplete, vec!["targets".to_string()]);
}

#[test]
fn a_cut_matcher_marks_the_silences_incomplete() {
    let (addr, _) = host(
        "self",
        answers(|p| {
            if p.starts_with("/api/v2/silences") {
                (
                    200,
                    json!([{"id": "s1", "status": {"state": "active"}, "startsAt": "2026-12-26T09:05:00Z", "endsAt": "2026-12-26T23:00:00Z", "createdBy": "ann",
                    "matchers": [{"name": "instance", "value": "h".repeat(200), "isRegex": false, "isEqual": true}]}]),
                )
            } else {
                (200, json!([]))
            }
        }),
    );
    let (_, incomplete, _, _) = read(
        addr,
        &[pin("self")],
        Cred::none(),
        "alertmanager",
        "alerts",
        &[],
    )
    .must();
    assert!(
        incomplete.contains(&"silences".to_string()),
        "{incomplete:?}"
    );
}

#[test]
fn a_job_list_over_four_mebibytes_is_read_in_linear_time() {
    let many: Vec<Value> = (0..20000)
        .map(|i| json!({"discoveredLabels": {"__address__": "10.1.0.1:9100"},
                        "labels": {"instance": format!("h{i}"), "job": format!("job-{i}")}, "lastError": "", "lastScrape": "2026-12-26T10:00:00Z", "health": "up"}))
        .collect();
    let (addr, _) = host(
        "self",
        answers(move |_| {
            (
                200,
                json!({"status": "success", "data": {"activeTargets": many.clone()}}),
            )
        }),
    );
    let t = Instant::now();
    let (r, incomplete, _, _) = read(
        addr,
        &[pin("self")],
        Cred::none(),
        "prometheus",
        "jobs",
        &[],
    )
    .must();
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    assert_eq!(r["jobs"].as_array().unwrap().len(), 200);
    assert_eq!(incomplete, vec!["jobs".to_string()]);
}

/// The pin is on the leaf the server presents (ADR-0115 §3), so a certificate borrowed from the
/// chain, a decoy the server sends behind its own leaf, pins nothing: no credential is sent.
#[test]
fn a_certificate_borrowed_from_behind_the_leaf_does_not_open_the_login() {
    let (addr, seen) = host("leaf-a+decoy-a", answers(prometheus));
    let f = read(
        addr,
        &[pin("decoy-a")],
        Cred::bearer(BEARER).ok().unwrap(),
        "prometheus",
        "jobs",
        &[],
    )
    .unwrap_err();
    assert_eq!(f.code, "certificate_changed");
    assert_eq!(f.certificate, Some(pin("leaf-a")));
    std::thread::sleep(Duration::from_millis(200));
    assert!(seen.lock().unwrap().is_empty());
}
