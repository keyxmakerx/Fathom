//! **Reading an outside system: Zabbix** (ADR-0089 §9.3 and §9.4; sign-off
//! research-discovery-status, #56 and #58, A and A, 11 Dec 2026).
//!
//! A source is a system, not a device. The reader calls it, never the server, with the same two
//! locks as a device read: the source's address must be inside a range a Steward listed, and the
//! calls are fixed here. The job names a purpose, never a method:
//!
//! - `hosts`: the hosts in the named host groups, with their addresses, groups and the few
//!   inventory fields below, for the Found list (#56).
//! - `status`: the same hosts' interface availability, for the up/down dot (#58). Fathom polls
//!   nothing itself; Zabbix already knows.
//!
//! **Only named fields come back** (§9.3). The request asks Zabbix for a fixed output list, and
//! the answer is copied field by field from that list, so whatever else Zabbix sends is dropped,
//! never passed on. A host interface's SNMP `details` (which can hold a community string or
//! SNMPv3 passphrases) is never asked for and never copied. Every string copied then passes the
//! redaction gate's detector before it leaves, and the server checks again.
//!
//! Facts, read on 2026-12-11 from Zabbix's own source (github.com/zabbix/zabbix, branch
//! `release/7.0`): the API is JSON-RPC 2.0 over `POST …/api_jsonrpc.php` with Content-Type
//! `application/json-rpc` (`ui/api_jsonrpc.php`); a token goes in `Authorization: Bearer`
//! (`CHttpRequest::getAuthBearerValue`); `apiinfo.version` must be called without one
//! (`CLocalApiClient::requiresAuthentication`); `host.get` takes `selectHostGroups` (its
//! `selectGroups` is deprecated), `selectInterfaces` and `selectInventory` (`CHost.php`); an
//! interface's `available` is 0 unknown, 1 available, 2 unavailable, with `error` and
//! `errors_from` (`create/src/schema.tmpl`, `defines.inc.php`). Branch `release/6.0` has neither
//! the Bearer header nor `selectHostGroups`, so Zabbix 7.0 or later is required, and an older one
//! is refused by name.

use std::io::Write;
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

/// The systems a source can be.
pub const SYSTEMS: [&str; 1] = ["zabbix"];
/// What a source job may ask for.
pub const PURPOSES: [&str; 2] = ["hosts", "status"];
/// The most hosts one read passes on. More is said, not dropped silently.
pub const MAX_HOSTS: usize = 4000;
/// The most host groups a job names.
pub const MAX_GROUPS: usize = 50;
/// The largest answer read from the system, before the fields are picked out.
const MAX_ANSWER: usize = 32 * 1024 * 1024;
/// Connecting, and each read or write after that.
const STEP: Duration = Duration::from_secs(10);
/// The oldest Zabbix the fixed calls are written for.
const OLDEST_MAJOR: u64 = 7;

/// What the reader says in place of a string the detector stopped.
pub const WITHHELD: &str = "[withheld: it looked like a password]";

/// Why a source read failed, for a person: a code the server files and words it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
}

fn fail(code: &'static str, message: impl Into<String>) -> Failure {
    Failure {
        code,
        message: message.into(),
    }
}

/// Where the system is, as the job says. The server already checked the Steward's ranges; the
/// reader checks them again ([`crate::target`]).
pub struct Place {
    pub address: IpAddr,
    pub port: u16,
    /// The path the API is served at, ending `api_jsonrpc.php`.
    pub path: String,
    /// The name its certificate carries, when it is not the address.
    pub tls_name: Option<String>,
    /// PEM certificates to trust for this source, beside Mozilla's roots.
    pub ca: Option<String>,
}

/// A path the job may name: printable, starting with `/`, ending with the API's file, no query.
pub fn path_ok(path: &str) -> bool {
    path.starts_with('/')
        && path.ends_with("/api_jsonrpc.php")
        && path.len() <= 200
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-._~".contains(&b))
        && !path.contains("..")
}

/// A certificate name the job may name: letters, digits, dots and hyphens.
pub fn tls_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

fn tls_config(ca: Option<&str>) -> Result<rustls::ClientConfig, Failure> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::CertificateDer;
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(pem) = ca {
        let mut added = 0;
        for cert in CertificateDer::pem_slice_iter(pem.as_bytes()) {
            let cert =
                cert.map_err(|_| fail("refused", "the source's CA certificate is not PEM"))?;
            roots.add(cert).map_err(|_| {
                fail(
                    "refused",
                    "the source's CA certificate is not one Fathom can use",
                )
            })?;
            added += 1;
        }
        if added == 0 {
            return Err(fail(
                "refused",
                "the source's CA certificate holds no certificate",
            ));
        }
    }
    rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| fail("refused", "TLS could not be set up"))
        .map(|b| b.with_root_certificates(roots).with_no_client_auth())
}

/// One JSON-RPC call over its own TLS connection. `token` is `None` only for `apiinfo.version`.
fn call(
    place: &Place,
    config: &Arc<rustls::ClientConfig>,
    token: Option<&str>,
    method: &str,
    params: Value,
    deadline: Instant,
) -> Result<Value, Failure> {
    use rustls::pki_types::ServerName;
    if Instant::now() >= deadline {
        return Err(fail("timeout", "the source took too long to answer"));
    }
    let name: ServerName<'static> = match &place.tls_name {
        Some(n) => ServerName::try_from(n.clone())
            .map_err(|_| fail("refused", "the source's certificate name is not a name"))?,
        None => ServerName::IpAddress(place.address.into()),
    };
    let peer = SocketAddr::new(place.address, place.port);
    let tcp = TcpStream::connect_timeout(&peer, STEP)
        .map_err(|_| fail("unreachable", format!("could not reach {peer}")))?;
    let left = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(1));
    let _ = tcp.set_read_timeout(Some(STEP.min(left)));
    let _ = tcp.set_write_timeout(Some(STEP.min(left)));
    let conn = rustls::ClientConnection::new(Arc::clone(config), name)
        .map_err(|_| fail("refused", "TLS could not be set up"))?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);

    let body =
        serde_json::to_vec(&json!({"jsonrpc": "2.0", "method": method, "params": params, "id": 1}))
            .map_err(|_| fail("refused", "the call could not be written"))?;
    let host = match &place.tls_name {
        Some(n) => n.clone(),
        None => match place.address {
            IpAddr::V4(a) => a.to_string(),
            IpAddr::V6(a) => format!("[{a}]"),
        },
    };
    let host = if place.port == 443 {
        host
    } else {
        format!("{host}:{}", place.port)
    };
    let bearer = token.map(|t| format!("Bearer {t}"));
    let mut headers = vec![("Content-Type", "application/json-rpc")];
    if let Some(b) = &bearer {
        headers.push(("Authorization", b.as_str()));
    }
    let mut out = fathom_http1::request("POST", &host, &place.path, &headers, &body)
        .map_err(|_| fail("refused", "the source's token holds a line break"))?;
    drop(bearer);
    let wrote = tls.write_all(&out).and_then(|()| tls.flush());
    out.iter_mut().for_each(|b| *b = 0);
    wrote.map_err(|e| tls_failure(&e))?;
    let raw = fathom_http1::read_to_close(&mut tls, MAX_ANSWER).map_err(|e| match e {
        fathom_http1::ReadFailed::TooLarge => {
            fail("too_large", "the source answered more than Fathom reads")
        }
        fathom_http1::ReadFailed::TimedOut => fail("timeout", "the source took too long to answer"),
        fathom_http1::ReadFailed::Broken => {
            fail("unreachable", "the connection to the source broke")
        }
    })?;
    let answer = fathom_http1::parse_answer(&raw, MAX_ANSWER).map_err(|r| match r {
        fathom_http1::Refusal::Redirect => fail(
            "refused",
            "the source's address redirects; give Fathom the address of api_jsonrpc.php itself",
        ),
        fathom_http1::Refusal::TooLarge => {
            fail("too_large", "the source answered more than Fathom reads")
        }
        _ => fail("malformed", "the source's answer was not HTTP Fathom reads"),
    })?;
    match answer.status {
        200 => {}
        401 | 403 => return Err(fail("login_refused", "the source refused the token")),
        404 => return Err(fail("refused", "there is no Zabbix API at that path")),
        s => return Err(fail("refused", format!("the source answered HTTP {s}"))),
    }
    let v: Value = serde_json::from_slice(&answer.body)
        .map_err(|_| fail("malformed", "the source's answer was not JSON"))?;
    if let Some(e) = v.get("error") {
        let text = [e.get("message"), e.get("data")]
            .iter()
            .filter_map(|x| x.and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        let lower = text.to_ascii_lowercase();
        // Zabbix says "Not authorized" or "Session terminated" for a token it will not take.
        if lower.contains("not authori")
            || lower.contains("session terminated")
            || lower.contains("api token")
        {
            return Err(fail("login_refused", "the source refused the token"));
        }
        if lower.contains("no permissions") {
            return Err(fail(
                "refused",
                "the token's user may not call that; its role needs host.get and hostgroup.get",
            ));
        }
        return Err(fail("refused", "the source refused the call"));
    }
    v.get("result")
        .cloned()
        .ok_or_else(|| fail("malformed", "the source's answer had no result"))
}

fn tls_failure(e: &std::io::Error) -> Failure {
    if matches!(
        e.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ) {
        return fail("timeout", "the source took too long to answer");
    }
    // rustls reports a certificate it would not trust as InvalidData.
    if e.kind() == std::io::ErrorKind::InvalidData {
        return fail("tls", "the source's certificate was not one Fathom trusts for that name; a private CA goes on the source");
    }
    fail("unreachable", "the connection to the source broke")
}

/// The major version from `apiinfo.version` ("7.0.5" is 7).
fn major(version: &str) -> Option<u64> {
    version.split('.').next()?.parse().ok()
}

/// A copied string, through the detector.
fn said(v: Option<&Value>, withheld: &mut usize) -> Value {
    match v.and_then(Value::as_str) {
        Some(s) => {
            let s: String = s.chars().filter(|c| !c.is_control()).take(512).collect();
            if fathom_ingest::redact::looks_like_credential_bare(&s) {
                *withheld += 1;
                json!(WITHHELD)
            } else {
                json!(s)
            }
        }
        None => Value::Null,
    }
}

/// A Zabbix number field, which the API writes as a string of digits.
fn number(v: Option<&Value>) -> Value {
    match v {
        Some(Value::String(s)) => s.parse::<i64>().map_or(Value::Null, |n| json!(n)),
        Some(Value::Number(n)) => json!(n),
        _ => Value::Null,
    }
}

/// The fields copied from one interface. `details` is never one of them.
fn interface(i: &Map<String, Value>, purpose: &str, withheld: &mut usize) -> Value {
    let mut o = Map::new();
    o.insert("ip".into(), said(i.get("ip"), withheld));
    o.insert("dns".into(), said(i.get("dns"), withheld));
    o.insert("type".into(), number(i.get("type")));
    o.insert("main".into(), number(i.get("main")));
    if purpose == "status" {
        o.insert("available".into(), number(i.get("available")));
        o.insert("since".into(), number(i.get("errors_from")));
        o.insert("error".into(), said(i.get("error"), withheld));
    }
    Value::Object(o)
}

/// The inventory fields copied.
const INVENTORY: [&str; 7] = [
    "type",
    "vendor",
    "model",
    "hardware",
    "os",
    "serialno_a",
    "macaddress_a",
];

/// The fields copied from one host.
fn host(h: &Map<String, Value>, purpose: &str, withheld: &mut usize) -> Value {
    let mut o = Map::new();
    o.insert("hostid".into(), said(h.get("hostid"), withheld));
    o.insert("host".into(), said(h.get("host"), withheld));
    o.insert("name".into(), said(h.get("name"), withheld));
    o.insert(
        "monitored".into(),
        json!(h.get("status").and_then(Value::as_str) == Some("0")),
    );
    let interfaces: Vec<Value> = h
        .get("interfaces")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_object)
                .take(16)
                .map(|i| interface(i, purpose, withheld))
                .collect()
        })
        .unwrap_or_default();
    o.insert("interfaces".into(), Value::Array(interfaces));
    if purpose == "hosts" {
        let groups: Vec<Value> = h
            .get("hostgroups")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_object)
                    .take(32)
                    .map(|g| said(g.get("name"), withheld))
                    .collect()
            })
            .unwrap_or_default();
        o.insert("groups".into(), Value::Array(groups));
        // Zabbix answers an empty list, not an object, for a host with inventory turned off.
        let mut inv = Map::new();
        if let Some(i) = h.get("inventory").and_then(Value::as_object) {
            for k in INVENTORY {
                let v = said(i.get(k), withheld);
                if v.as_str().is_some_and(|s| !s.trim().is_empty()) {
                    inv.insert(k.to_string(), v);
                }
            }
        }
        o.insert("inventory".into(), Value::Object(inv));
    }
    Value::Object(o)
}

/// What one read of a source answers: the hosts, how many strings were withheld, and whether the
/// list was cut at [`MAX_HOSTS`].
pub struct Read {
    pub version: String,
    pub hosts: Vec<Value>,
    pub missing_groups: Vec<String>,
    pub cut: bool,
    pub withheld: usize,
}

/// The read itself: the version first (no token), then the groups by name, then `host.get`.
pub fn read(
    place: &Place,
    token: &str,
    purpose: &str,
    groups: &[String],
    deadline: Instant,
) -> Result<Read, Failure> {
    if !PURPOSES.contains(&purpose) {
        return Err(fail("refused", "unknown purpose"));
    }
    let config = Arc::new(tls_config(place.ca.as_deref())?);
    let version = call(place, &config, None, "apiinfo.version", json!([]), deadline)?;
    let version = version
        .as_str()
        .ok_or_else(|| fail("malformed", "the source did not say its version"))?
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.')
        .take(24)
        .collect::<String>();
    match major(&version) {
        Some(m) if m >= OLDEST_MAJOR => {}
        _ => {
            return Err(fail(
                "unsupported",
                format!("this is Zabbix {version}; Fathom reads Zabbix 7.0 and later, whose API takes a token in a header"),
            ))
        }
    }

    let mut params = Map::new();
    let mut missing_groups = Vec::new();
    if !groups.is_empty() {
        let found = call(
            place,
            &config,
            Some(token),
            "hostgroup.get",
            json!({"output": ["groupid", "name"], "filter": {"name": groups}}),
            deadline,
        )?;
        let found: Vec<(String, String)> = found
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|g| {
                        Some((
                            g.get("groupid")?.as_str()?.to_string(),
                            g.get("name")?.as_str()?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        missing_groups = groups
            .iter()
            .filter(|g| !found.iter().any(|(_, n)| n == *g))
            .cloned()
            .collect();
        if found.is_empty() {
            return Ok(Read {
                version,
                hosts: Vec::new(),
                missing_groups,
                cut: false,
                withheld: 0,
            });
        }
        params.insert(
            "groupids".into(),
            json!(found.iter().map(|(id, _)| id).collect::<Vec<_>>()),
        );
    }
    params.insert("output".into(), json!(["hostid", "host", "name", "status"]));
    params.insert("sortfield".into(), json!("hostid"));
    params.insert("limit".into(), json!(MAX_HOSTS + 1));
    if purpose == "hosts" {
        params.insert(
            "selectInterfaces".into(),
            json!(["ip", "dns", "type", "main"]),
        );
        params.insert("selectHostGroups".into(), json!(["name"]));
        params.insert("selectInventory".into(), json!(INVENTORY));
    } else {
        params.insert(
            "selectInterfaces".into(),
            json!([
                "ip",
                "dns",
                "type",
                "main",
                "available",
                "error",
                "errors_from"
            ]),
        );
    }
    let answer = call(
        place,
        &config,
        Some(token),
        "host.get",
        Value::Object(params),
        deadline,
    )?;
    let list = answer
        .as_array()
        .ok_or_else(|| fail("malformed", "the source's host list was not a list"))?;
    let mut withheld = 0;
    let cut = list.len() > MAX_HOSTS;
    let hosts = list
        .iter()
        .filter_map(Value::as_object)
        .take(MAX_HOSTS)
        .map(|h| host(h, purpose, &mut withheld))
        .collect();
    Ok(Read {
        version,
        hosts,
        missing_groups,
        cut,
        withheld,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Zabbix could send that must never come back: an SNMP interface's `details` with a
    /// community string and SNMPv3 passphrases of lengths real devices accept, and fields not on
    /// the list. CLAUDE.md rule 2: a community string is commonly short; Cisco IOS takes up to 32
    /// characters for an SNMPv3 passphrase line and net-snmp's minimum is 8 (RFC 3414 §11.2).
    #[test]
    fn only_named_fields_are_copied_and_snmp_details_never() {
        let h = json!({
            "hostid": "10501", "host": "edge-sw1", "name": "Edge switch 1", "status": "0",
            "description": "community is s3cr3t-ro",
            "macros": [{"macro": "{$SNMP_COMMUNITY}", "value": "pubLic9"}],
            "interfaces": [{
                "ip": "10.1.2.3", "dns": "", "type": "2", "main": "1",
                "available": "2", "error": "Timeout while connecting", "errors_from": "1765400000",
                "details": {"version": "3", "community": "pubLic9", "securityname": "fathom",
                            "authpassphrase": "Auth-Pass-2026", "privpassphrase": "Priv-Pass-2026"}
            }],
            "hostgroups": [{"groupid": "4", "name": "Branch 12"}],
            "inventory": {"model": "EX2300-24P", "serialno_a": "JW3619AB0123", "notes": "pw: hunter22", "macaddress_a": ""}
        });
        let mut withheld = 0;
        let out = host(h.as_object().unwrap(), "hosts", &mut withheld);
        let text = serde_json::to_string(&out).unwrap();
        for never in [
            "pubLic9",
            "Auth-Pass-2026",
            "Priv-Pass-2026",
            "hunter22",
            "s3cr3t-ro",
            "details",
            "description",
            "macros",
            "securityname",
        ] {
            assert!(!text.contains(never), "{never} leaked: {text}");
        }
        assert_eq!(out["host"], "edge-sw1");
        assert_eq!(out["interfaces"][0]["ip"], "10.1.2.3");
        assert_eq!(out["groups"][0], "Branch 12");
        assert_eq!(out["inventory"]["serialno_a"], "JW3619AB0123");
        assert!(out["inventory"].get("macaddress_a").is_none());
        // Status is not part of a hosts read.
        assert!(out["interfaces"][0].get("available").is_none());

        let out = host(h.as_object().unwrap(), "status", &mut withheld);
        assert_eq!(out["interfaces"][0]["available"], 2);
        assert_eq!(out["interfaces"][0]["since"], 1765400000);
        assert_eq!(out["interfaces"][0]["error"], "Timeout while connecting");
        assert!(out.get("inventory").is_none());
        assert_eq!(withheld, 0);
    }

    /// A field on the list that holds a credential is withheld by the detector, not passed on.
    #[test]
    fn a_listed_field_that_looks_like_a_password_is_withheld() {
        let h = json!({"hostid": "1", "host": "x", "name": "x", "status": "0", "interfaces": [],
                       "inventory": {"hardware": "snmp-server community 9xQv-ro RO"}});
        let mut withheld = 0;
        let out = host(h.as_object().unwrap(), "hosts", &mut withheld);
        assert_eq!(out["inventory"]["hardware"], WITHHELD);
        assert_eq!(withheld, 1);
    }

    #[test]
    fn paths_names_and_versions() {
        assert!(path_ok("/api_jsonrpc.php"));
        assert!(path_ok("/zabbix/api_jsonrpc.php"));
        for bad in [
            "api_jsonrpc.php",
            "/zabbix/",
            "/a/../api_jsonrpc.php",
            "/x?y=/api_jsonrpc.php",
            "/a b/api_jsonrpc.php",
        ] {
            assert!(!path_ok(bad), "{bad}");
        }
        assert!(tls_name_ok("zabbix.corp.example"));
        assert!(!tls_name_ok("zabbix corp"));
        assert!(!tls_name_ok(""));
        assert_eq!(major("7.0.5"), Some(7));
        assert_eq!(major("6.4.12"), Some(6));
        assert_eq!(major("x"), None);
    }

    #[test]
    fn a_ca_that_is_not_a_certificate_is_refused() {
        assert!(tls_config(None).is_ok());
        assert_eq!(tls_config(Some("hello")).unwrap_err().code, "refused");
    }
}
