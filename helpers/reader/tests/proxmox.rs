//! The Proxmox reader against a stand-in node: a real TLS server (rustls, the same library
//! pveproxy's clients meet) answering the API's own shapes, with a guest config that holds the
//! secrets Proxmox keeps there. It checks what the reader sends, and what it never answers.
//!
//! The stand-in listens on loopback, which `proxmox_read` refuses as it should, so these call
//! [`fathom_reader::proxmox::read`] directly, below the address check.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fathom_reader::proxmox::{self, Login, Outcome};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::{json, Value};

const TOKEN: &str = "fathom@pve!reader";
const SECRET: &str = "5b1e9c3a-0f4d-4b8e-9a71-2c6d8e0f1a23";

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn cert_der(which: &str) -> CertificateDer<'static> {
    CertificateDer::from_pem_file(fixture(&format!("{which}-cert.pem"))).unwrap()
}

/// What the stand-in was sent: each request's first line and its Authorization header.
type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;

/// A guest config as `qm config` gives it, secrets included (qm(1): cipassword, sshkeys, ciuser,
/// description). A real cloud-init password of a length people choose.
fn answer(path: &str) -> (u16, Value) {
    let body = match path {
        "/api2/json/version" => json!({"version": "9.1.2", "release": "9.1"}),
        "/api2/json/cluster/status" => json!([
            {"type": "cluster", "name": "lab", "nodes": 2, "quorate": 1},
            {"type": "node", "name": "pve-01", "online": 1, "local": 1, "ip": "10.0.10.5"},
            {"type": "node", "name": "pve-02", "online": 1, "local": 0, "ip": "10.0.10.6"},
        ]),
        "/api2/json/cluster/resources?type=vm" => json!([
            {"id": "qemu/104", "vmid": 104, "name": "gitea", "node": "pve-01", "type": "qemu", "status": "running", "template": 0, "tags": "web;prod"},
            {"id": "lxc/201", "vmid": 201, "name": "pihole", "node": "pve-01", "type": "lxc", "status": "running"},
            {"id": "qemu/110", "vmid": 110, "name": "immich", "node": "pve-02", "type": "qemu", "status": "stopped"},
            {"id": "storage/pve-01/local", "type": "storage", "node": "pve-01"},
        ]),
        "/api2/json/nodes/pve-01/network" => json!([
            {"iface": "enp1s0f0", "type": "eth", "active": 1},
            {"iface": "enp1s0f1", "type": "eth", "active": 1},
            {"iface": "bond0", "type": "bond", "slaves": "enp1s0f0 enp1s0f1", "bond_mode": "802.3ad", "active": 1},
            {"iface": "vmbr0", "type": "bridge", "bridge_ports": "bond0", "bridge_vlan_aware": 1, "cidr": "10.0.10.5/24", "gateway": "10.0.10.1", "comments": "uplink, admin pw Winter2026!", "active": 1},
        ]),
        "/api2/json/nodes/pve-02/network" => json!([
            {"iface": "vmbr0", "type": "bridge", "bridge_ports": "eno1", "active": 1},
        ]),
        "/api2/json/nodes/pve-01/qemu/104/config" => json!({
            "name": "gitea",
            "net0": "virtio=BC:24:11:AA:BB:3A,bridge=vmbr0,firewall=1,tag=10",
            "ipconfig0": "ip=10.0.10.31/24,gw=10.0.10.1",
            "cipassword": "Summer2024!",
            "ciuser": "admin",
            "sshkeys": "ssh-ed25519%20AAAAC3NzaC1lZDI1NTE5AAAAIGq0%20admin%40laptop",
            "description": "root password is Summer2024!",
            "args": "-fw_cfg name=opt/secret,string=hunter2",
        }),
        "/api2/json/nodes/pve-01/lxc/201/config" => json!({
            "hostname": "pihole",
            "net0": "name=eth0,bridge=vmbr0,hwaddr=BC:24:11:00:00:53,ip=10.0.30.53/24,gw=10.0.30.1,tag=30,type=veth",
            "description": "web password admin123",
        }),
        "/api2/json/nodes/pve-02/qemu/110/config" => json!({
            "name": "immich",
            "net0": "virtio=BC:24:11:00:01:10,bridge=vmbr0",
        }),
        _ => return (404, json!(null)),
    };
    (200, json!({ "data": body }))
}

/// Starts a stand-in node with `cert`'s certificate. `refuse` answers 401 to every call.
fn node(cert: &str, refuse: bool) -> (SocketAddr, Seen) {
    let certs = vec![cert_der(cert)];
    let key = PrivateKeyDer::from_pem_file(fixture(&format!("{cert}-key.pem"))).unwrap();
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
            std::thread::spawn(move || {
                let conn = rustls::ServerConnection::new(config).unwrap();
                let mut tls = rustls::StreamOwned::new(conn, stream);
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..end]).to_string();
                        buf.drain(..end + 4);
                        let mut lines = head.split("\r\n");
                        let first = lines.next().unwrap_or("").to_string();
                        let auth = lines
                            .find_map(|l| l.strip_prefix("Authorization: "))
                            .map(str::to_string);
                        log.lock().unwrap().push((first.clone(), auth));
                        let path = first.split(' ').nth(1).unwrap_or("");
                        let (status, body) = if refuse {
                            (401, json!({"data": null}))
                        } else {
                            answer(path)
                        };
                        let body = serde_json::to_vec(&body).unwrap();
                        let head = format!(
                            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                            body.len()
                        );
                        if tls.write_all(head.as_bytes()).is_err() || tls.write_all(&body).is_err()
                        {
                            return;
                        }
                        let _ = tls.flush();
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
    Instant::now() + Duration::from_secs(20)
}

fn login() -> Login {
    Login::new(TOKEN, SECRET).ok().unwrap()
}

fn learn(addr: SocketAddr) -> String {
    match proxmox::read(addr, None, None, soon()) {
        Ok(Outcome::Certificate { fingerprint }) => fingerprint,
        Ok(_) => panic!("a first contact read"),
        Err(f) => panic!("{}: {}", f.code, f.message),
    }
}

#[test]
fn a_first_contact_learns_the_certificate_and_sends_nothing() {
    let (addr, seen) = node("node", false);
    let fp = learn(addr);
    assert_eq!(fp, proxmox::fingerprint(cert_der("node").as_ref()));
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        seen.lock().unwrap().is_empty(),
        "no request, so no token, went to an unconfirmed node"
    );
}

#[test]
fn another_certificate_stops_the_read_before_the_token_is_sent() {
    let (addr, seen) = node("other", false);
    let pinned = proxmox::fingerprint(cert_der("node").as_ref());
    let Err(f) = proxmox::read(addr, Some(pinned), Some(login()), soon()) else {
        panic!("a different certificate must stop the read");
    };
    assert_eq!(f.code, "certificate_changed");
    assert_eq!(
        f.certificate.as_deref(),
        Some(proxmox::fingerprint(cert_der("other").as_ref()).as_str())
    );
    std::thread::sleep(Duration::from_millis(100));
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn a_confirmed_node_is_read_with_gets_only_and_no_guest_secret_comes_back() {
    let (addr, seen) = node("node", false);
    let fp = learn(addr);
    let Ok(Outcome::Read {
        fingerprint,
        reading,
        incomplete,
        failed,
        unread,
        ..
    }) = proxmox::read(addr, Some(fp.clone()), Some(login()), soon())
    else {
        panic!("a confirmed node reads");
    };
    assert_eq!(fingerprint, fp);
    assert!(incomplete.is_empty(), "{incomplete:?}");
    assert!(failed.is_empty(), "{failed:?}");
    assert!(unread >= 8, "dropped keys are counted: {unread}");

    let text = reading.to_string();
    for secret in [
        "Summer2024!",
        "Winter2026",
        "admin123",
        "hunter2",
        "ssh-ed25519",
        "AAAAC3Nza",
        "ciuser",
        "description",
        "comments",
        SECRET,
    ] {
        assert!(
            !text.contains(secret),
            "{secret} reached the reading: {text}"
        );
    }

    assert_eq!(reading["cluster"]["name"], "lab");
    assert_eq!(reading["version"], "9.1.2");
    let nodes = reading["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 2);
    let vmbr0 = nodes[0]["interfaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == "vmbr0")
        .unwrap();
    assert_eq!(vmbr0["type"], "bridge");
    assert_eq!(vmbr0["ports"], json!(["bond0"]));
    assert_eq!(vmbr0["vlanAware"], true);
    let bond = nodes[0]["interfaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == "bond0")
        .unwrap();
    assert_eq!(bond["members"], json!(["enp1s0f0", "enp1s0f1"]));
    assert_eq!(bond["bondMode"], "802.3ad");

    let guests = reading["guests"].as_array().unwrap();
    assert_eq!(guests.len(), 3, "storage is not a guest");
    let gitea = guests.iter().find(|g| g["vmid"] == 104).unwrap();
    assert_eq!(gitea["tags"], json!(["web", "prod"]));
    assert_eq!(gitea["nics"][0]["mac"], "BC:24:11:AA:BB:3A");
    assert_eq!(gitea["nics"][0]["tag"], 10);
    assert_eq!(gitea["nics"][0]["addresses"], json!(["10.0.10.31/24"]));
    let pihole = guests.iter().find(|g| g["vmid"] == 201).unwrap();
    assert_eq!(pihole["type"], "lxc");
    assert_eq!(pihole["nics"][0]["addresses"], json!(["10.0.30.53/24"]));

    let seen = seen.lock().unwrap();
    assert!(
        seen.iter()
            .all(|(line, _)| line.starts_with("GET /api2/json/")),
        "{seen:?}"
    );
    assert!(seen
        .iter()
        .all(|(_, a)| a.as_deref() == Some(&format!("PVEAPIToken={TOKEN}={SECRET}")[..])));
    assert_eq!(
        seen.len(),
        8,
        "version, status, resources, two networks, three configs"
    );
}

#[test]
fn a_refused_token_is_answered_once_and_not_retried() {
    let (addr, seen) = node("node", true);
    let fp = learn(addr);
    let Err(f) = proxmox::read(addr, Some(fp), Some(login()), soon()) else {
        panic!("a refused token stops the read");
    };
    assert_eq!(f.code, "login_refused");
    assert_eq!(seen.lock().unwrap().len(), 1);
}

/// A node that drips the handshake one byte at a time is cut off at the read's deadline, not
/// when it stops dripping (attack round, card d57).
#[test]
fn a_slow_handshake_ends_at_the_deadline() {
    use std::io::Write as _;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        if let Ok((mut s, _)) = listener.accept() {
            // A TLS handshake record header, then the rest one byte at a time, for 20 s.
            let _ = s.write_all(&[0x16, 0x03, 0x03, 0x40, 0x00]);
            for _ in 0..200 {
                std::thread::sleep(Duration::from_millis(100));
                if s.write_all(&[0]).is_err() {
                    return;
                }
            }
        }
    });
    let started = Instant::now();
    let r = proxmox::read(addr, None, None, Instant::now() + Duration::from_secs(2));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
    match r {
        Err(f) => assert_eq!(f.code, "timeout", "{}", f.message),
        Ok(_) => panic!("a dripping node is not read"),
    }
}
