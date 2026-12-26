//! #524's sixth security round asked for this: random tmsh-shaped pastes, with nested quotes,
//! braces, long lines, prompts and prose around them, and a secret planted under every
//! credential key the BIG-IP reader knows, in the place tmsh prints it. Whatever surrounds it,
//! no piece of the secret may survive the gate. Its seventh round widened the shapes (one-line
//! objects whose quotes run over lines, terminal wraps, CRLF, tabs, `\"`, comments, typed
//! `create`, deeper nesting) and the keys. The seeds that once found a leak and 10,000 fixed
//! cases run in CI, then 10,000 from a seed
//! drawn per run and printed; set `FATHOM_BIGIP_CASES` to run more, and `FATHOM_BIGIP_SEED` to
//! replay one.
//!
//! The secrets are what a person types or a device writes: letters, digits and the punctuation
//! a password field takes, never a quote, a brace, a backslash or a space (a bare value cannot
//! hold one, and a quoted one is what the prose around it already exercises).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use fathom_ingest::bigip::ingest_bigip;
use fathom_ingest::dict::Dictionary;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate lives two levels under the repo root")
        .to_path_buf()
}

/// xorshift64*: no crate, the same stream on every machine.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, in_ten: usize) -> bool {
        self.below(10) < in_ten
    }
    fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.below(of.len())]
    }
}

const SECRET_CHARS: &[u8] =
    b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789!@#%^&*_+=.-";

/// A secret of 8 to 24 characters, marked at both ends so that any surviving piece is found.
fn secret(rng: &mut Rng) -> String {
    let len = 8 + rng.below(17);
    let body: String = (0..len)
        .map(|_| SECRET_CHARS[rng.below(SECRET_CHARS.len())] as char)
        .collect();
    format!("Sq7k{body}Zp4w")
}

/// Prose a person writes in a description: words, and now and then a brace, a prompt's words,
/// a credential-shaped phrase, or a line long enough to have wrapped.
fn prose(rng: &mut Rng) -> String {
    let words = [
        "restart",
        "the",
        "pool",
        "members",
        "one",
        "at",
        "a",
        "time",
        "and",
        "wait",
        "for",
        "health",
        "checks",
        "owner:",
        "netops",
        "see",
        "ticket",
        "CHG-2291",
        "before",
        "after",
        "{",
        "}",
        "{}",
        "(tmos)#",
        "root@(bigip1)(tmos)#",
        "list",
        "ltm",
        "monitor",
        "Basic",
        "Bearer",
        "Authorization:",
        "password",
        "x:y",
        "10.1.20.5",
        "#",
        "--",
        "C:\\dir",
    ];
    let n = 1 + rng.below(14);
    let mut out: Vec<String> = (0..n).map(|_| rng.pick(&words).to_owned()).collect();
    if rng.chance(2) {
        out.push("x".repeat(60 + rng.below(140)));
    }
    out.join(" ")
}

/// A quoted value: on one line, or over several, its close on a line of its own now and then,
/// and now and then a `\"` inside it.
fn quoted(rng: &mut Rng, inner: &str) -> String {
    match rng.below(7) {
        0 => format!("\"{inner}\""),
        1 => format!("\"{}\n{inner}\n\"", prose(rng)),
        2 => format!("\"{}\n{inner}\nend\"", prose(rng)),
        3 => format!("\"{inner} {}\"", prose(rng)),
        4 => format!("\"{} \\\" {inner} \\\" {}\"", prose(rng), prose(rng)),
        5 => format!("\"C:\\dir\\\" {inner}\""),
        _ => format!("\"{}\n{}\n{inner}\"", prose(rng), prose(rng)),
    }
}

/// A property that holds no secret, with prose that tests the reader's quote and brace state.
fn noise(rng: &mut Rng, ind: &str) -> String {
    match rng.below(10) {
        0 | 1 => {
            let p = prose(rng);
            format!("{ind}description {}\n", quoted(rng, &p))
        }
        2 => format!("{ind}interval {}\n", 1 + rng.below(30)),
        3 => format!("{ind}app-service none\n"),
        4 => format!("{ind}description \"{}\"\n", "y".repeat(70 + rng.below(60))),
        5 => format!("{ind}description {}\n", prose(rng).replace(['{', '}'], "x")),
        // A comment, which tmsh never prints inside a block but a person's paste may hold.
        6 => format!("{ind}# {}\n", prose(rng)),
        // A block of its own, nested.
        7 => format!(
            "{ind}metadata {{\n{ind}    m1 {{\n{ind}        value none\n{ind}    }}\n{ind}}}\n"
        ),
        _ => format!("{ind}defaults-from /Common/http\n"),
    }
}

/// How a credential's value is written under its key.
#[derive(Clone, Copy, PartialEq)]
enum Val {
    /// A word: bare, or quoted.
    Word,
    /// Free text, quoted, over lines or not.
    Free,
    /// An HTTP request or header carrying it as a Basic credential.
    Auth,
}

/// A secret's value as written.
fn value(rng: &mut Rng, s: &str, kind: Val) -> String {
    match kind {
        Val::Free => quoted(rng, s),
        Val::Auth => {
            let req = format!("GET / HTTP/1.1\\r\\nAuthorization: Basic {s}\\r\\n");
            quoted(rng, &req)
        }
        Val::Word if rng.chance(3) => format!("\"{s}\""),
        // A secret line long enough to have been wrapped, or a value long enough that a wrap
        // falls inside the secret.
        Val::Word if rng.chance(2) => format!("{s}{}", "k".repeat(70 + rng.below(40))),
        Val::Word if rng.chance(2) => format!("{}{s}", "k".repeat(40 + rng.below(60))),
        Val::Word => s.to_owned(),
    }
}

/// One object with a secret planted under one of its credential keys, and noise around it.
fn object(rng: &mut Rng, s: &str) -> String {
    use Val::{Auth, Free, Word};
    let name = format!("/Common/o{}", rng.below(100));
    // (opening words, blocks to nest in, the key, how its value is written)
    let shapes: [(&str, &[&str], &str, Val); 36] = [
        ("auth user", &[], "encrypted-password", Word),
        ("auth user", &[], "password", Word),
        ("auth radius-server", &[], "secret", Word),
        ("auth tacacs", &[], "secret", Word),
        ("auth ldap", &[], "bind-pw", Word),
        ("ltm monitor http", &[], "password", Word),
        ("ltm monitor http", &[], "send", Free),
        ("ltm monitor http", &[], "send", Auth),
        ("ltm monitor http", &[], "recv", Free),
        ("ltm monitor http", &[], "recv-disable", Free),
        ("ltm monitor radius", &[], "secret", Word),
        ("ltm monitor external", &[], "args", Free),
        ("ltm monitor external", &[], "user-defined HDR1", Free),
        ("ltm data-group internal", &["records", "k1"], "data", Free),
        ("ltm profile client-ssl", &[], "passphrase", Word),
        (
            "ltm profile client-ssl",
            &["cert-key-chain", "c1"],
            "passphrase",
            Word,
        ),
        ("ltm profile client-ssl", &[], "proxy-ca-passphrase", Word),
        ("ltm profile server-ssl", &[], "passphrase", Word),
        ("ltm profile server-ssl", &[], "c3d-ca-passphrase", Word),
        ("ltm profile http", &[], "header-insert", Free),
        ("ltm profile http", &[], "header-insert", Auth),
        (
            "ltm policy",
            &["rules", "r1", "actions", "0"],
            "location",
            Free,
        ),
        (
            "ltm policy",
            &["rules", "r1", "conditions", "0"],
            "expression",
            Free,
        ),
        (
            "apm policy agent variable-assign",
            &["variables", "v1"],
            "expression",
            Free,
        ),
        (
            "sys application service",
            &["variables", "v1"],
            "value",
            Free,
        ),
        ("net ipsec ike-peer", &[], "preshared-key", Word),
        ("net ipsec ike-peer", &[], "preshared-key-encrypted", Word),
        ("sys file ssl-key", &[], "passphrase", Word),
        ("sys smtp-server", &[], "password", Word),
        ("sys snmp", &["communities", "c1"], "community-name", Word),
        ("sys snmp", &["users", "u1"], "auth-password", Word),
        ("sys snmp", &["users", "u1"], "privacy-password", Word),
        ("sys snmp", &["traps", "t1"], "community", Word),
        ("sys snmp", &[], "trap-community", Word),
        ("sys snmp", &[], "include", Free),
        ("sys syslog", &[], "include", Free),
    ];
    let (opener, nest, key, kind) = shapes[rng.below(shapes.len())];
    let named = !opener.starts_with("sys snmp") && !opener.starts_with("sys syslog");
    let head = if named {
        format!("{opener} {name} {{")
    } else {
        format!("{opener} {{")
    };
    // tmsh's `one-line` form: the whole object on its line, though a quoted value in it may
    // still run over lines.
    if rng.chance(2) {
        let mut line = head + " ";
        if rng.chance(4) {
            let p = prose(rng);
            line += &format!("description {} ", quoted(rng, &p));
        }
        for b in nest {
            line += &format!("{b} {{ ");
        }
        line += &format!("{key} {} ", value(rng, s, kind));
        for _ in nest {
            line += "} ";
        }
        return line + "}\n";
    }
    let mut text = head + "\n";
    if rng.chance(5) {
        text += &noise(rng, "    ");
    }
    let mut ind = String::from("    ");
    for b in nest {
        text += &format!("{ind}{b} {{\n");
        ind += "    ";
        if rng.chance(3) {
            text += &noise(rng, &ind);
        }
    }
    text += &format!("{ind}{key} {}\n", value(rng, s, kind));
    if rng.chance(5) {
        text += &noise(rng, &ind);
    }
    for _ in nest {
        ind.truncate(ind.len() - 4);
        text += &format!("{ind}}}\n");
    }
    if rng.chance(5) {
        text += &noise(rng, "    ");
    }
    text + "}\n"
}

/// A terminal's wrap: every line longer than `width` broken at it.
fn wrap(text: &str, width: usize) -> String {
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        let mut col = 0;
        for c in line.chars() {
            if col == width && c != '\n' {
                out.push('\n');
                col = 0;
            }
            out.push(c);
            col += 1;
        }
    }
    out
}

/// A paste: objects, now and then after a prompt or a header, around one with a planted secret;
/// now and then typed at a prompt, wrapped by a terminal, indented with tabs or ended with CRLF.
/// With it, every word of the objects the reader understands (a pool with its members, a VLAN
/// with its tag): only these may survive the gate (#524's eighth round).
fn paste(rng: &mut Rng, s: &str) -> (String, BTreeSet<String>) {
    let mut out = String::new();
    let mut allowed: BTreeSet<String> = BTreeSet::new();
    if rng.chance(2) {
        out += "#TMSH-VERSION: 17.1.0\n";
    }
    let before = rng.below(3);
    let after = rng.below(3);
    let mut filler = |rng: &mut Rng| -> String {
        let n = rng.below(100);
        // #524's ninth round: the secret in prose, in every string an object the reader
        // understands can carry: a description on a VLAN, an interface, a pool or a virtual, on
        // one line or over lines, and a quoted name. None of it may survive.
        if rng.chance(3) {
            let prose = [
                format!("the root login is {s}"),
                format!("switch enable is {s}"),
                format!("login netops {s} for console"),
                format!("{s}\nis the password"),
                format!("notes:\n  {s}\nend"),
                s.to_owned(),
            ];
            let text = prose
                .get(rng.below(prose.len()))
                .cloned()
                .unwrap_or_default();
            let (head, body, tail) = match rng.below(5) {
                0 => (format!("net vlan /Common/v{n} {{"), format!("    tag {}", 1 + n), ""),
                1 => (format!("net interface 1.{} {{", 1 + n % 8), "    disabled".to_owned(), ""),
                2 => (
                    format!("ltm virtual /Common/vs{n} {{"),
                    format!("    destination /Common/10.9.{n}.1:443\n    ip-protocol tcp"),
                    "",
                ),
                3 => (
                    format!("ltm pool /Common/p{n} {{"),
                    format!("    members {{\n        10.1.{n}.9:80 {{\n            address 10.1.{n}.9\n        }}\n    }}"),
                    "",
                ),
                _ => {
                    // A quoted name holding the prose, read nowhere.
                    let one = text.replace('\n', " ");
                    (format!("net vlan \"/Common/{one}\" {{"), format!("    tag {}", 1 + n), "x")
                }
            };
            allowed.extend(
                head.split_whitespace()
                    .filter(|_| tail.is_empty())
                    .map(str::to_owned),
            );
            allowed.extend(body.split_whitespace().map(str::to_owned));
            if !tail.is_empty() {
                return format!("{head}\n{body}\n}}\n");
            }
            let desc = format!("    description \"{text}\"");
            return if rng.chance(2) {
                format!("{head}\n{desc}\n{body}\n}}\n")
            } else {
                format!("{head}\n{body}\n{desc}\n}}\n")
            };
        }
        // #539's check: route domains, with the secret as an id, after a `%` (spaced or joined),
        // as the name a script's or a description's route-domain line gives, and quoted.
        if rng.chance(2) {
            let id = 1 + n;
            let block = format!("net route-domain /Common/rd{id} {{\n    id {id}\n}}\n");
            let self_ip = format!(
                "net self /Common/s{n} {{\n    address 10.2.{n}.2%{id}/24\n    vlan /Common/v{n}\n}}\n"
            );
            allowed.extend(block.split_whitespace().map(str::to_owned));
            allowed.extend(self_ip.split_whitespace().map(str::to_owned));
            let planted = match rng.below(7) {
                0 => format!("net route-domain /Common/rdx{n} {{\n    id {s}\n}}\n"),
                1 => format!("net self /Common/t{n} {{\n    address 10.3.{n}.2/24 % {s}\n}}\n"),
                2 => format!("net route /Common/r{n} {{\n    gw 10.3.{n}.1 % {s}\n    network 0.0.0.0%{s}/0\n}}\n"),
                3 => format!("net self /Common/t{n} {{\n    address 10.3.{n}.2%{s}/24\n}}\n"),
                4 => format!("ltm rule /Common/r{n} {{\nwhen HTTP_REQUEST {{\nnet route-domain {s} {{\n    id {id}\n}}\n}}\n}}\n"),
                5 => format!("net vlan /Common/w{n} {{\n    description \"net route-domain {s} {{\n    id {id}\n}}\"\n    tag {id}\n}}\n"),
                _ => format!("net route-domain \"/Common/{s}\" {{\n    id {id}\n}}\n"),
            };
            // The planted object's own name is one the reader reads: only the secret may not stay.
            let head = planted.lines().next().unwrap_or_default();
            // And the description case's VLAN tag.
            allowed.extend(["tag".to_owned(), id.to_string()]);
            allowed.extend(
                head.split_whitespace()
                    .filter(|w| !w.contains(s))
                    .map(str::to_owned),
            );
            return match rng.below(3) {
                0 => format!("{planted}{block}{self_ip}"),
                1 => format!("{block}{planted}{self_ip}"),
                _ => format!("{block}{self_ip}{planted}"),
            };
        }
        // The security round on #540: HA pairs, with the secret as a value a group's line binds no
        // field from, as a unit-id or failback value, as a type, as a member, and in text and
        // lists the reader does not read. A secret in a name the reader keeps as a name (a group's
        // own) is not planted: a name is kept as written.
        if rng.chance(2) {
            let id = 1 + n % 15;
            let group = format!(
                "cm device-group /Common/pair{n} {{\n    type sync-failover\n}}\ncm traffic-group /Common/tg{n} {{\n    auto-failback-enabled disabled\n    unit-id {id}\n}}\nnet self /Common/f{n} {{\n    address 10.4.{n}.2/24\n    traffic-group /Common/tg{n}\n}}\n"
            );
            allowed.extend(group.split_whitespace().map(str::to_owned));
            let local = "cm traffic-group /Common/traffic-group-local-only {";
            let planted = match rng.below(9) {
                0 => format!("{local}\n    unit-id {s}\n}}\n"),
                1 => format!("{local}\n    auto-failback-enabled {s}\n}}\n"),
                2 => format!("cm traffic-group /Common/tx{n} {{\n    unit-id {s}\n}}\n"),
                3 => format!("cm traffic-group /Common/tx{n} {{\n    auto-failback-enabled {s}\n}}\n"),
                4 => format!("cm device-group /Common/dx{n} {{\n    type {s}\n}}\n"),
                5 => format!("cm device-group /Common/dx{n} {{\n    devices {{\n        /Common/{s} {{ }}\n    }}\n    type sync-failover\n}}\n"),
                6 => format!("cm device-group /Common/dx{n} {{\n    description \"{s}\"\n    type sync-failover\n}}\n"),
                7 => format!("cm traffic-group /Common/tx{n} {{\n    ha-order {{ /Common/{s} }}\n    unit-id {id}\n}}\n"),
                _ => format!("net self /Common/f{n} {{\n    traffic-group /Common/tg{n}\n    traffic-group {s}\n}}\n"),
            };
            let head = planted.lines().next().unwrap_or_default();
            allowed.extend([
                "unit-id".to_owned(),
                id.to_string(),
                "type".to_owned(),
                "sync-failover".to_owned(),
            ]);
            allowed.extend(
                head.split_whitespace()
                    .filter(|w| !w.contains(s))
                    .map(str::to_owned),
            );
            return if rng.chance(2) {
                format!("{planted}{group}")
            } else {
                format!("{group}{planted}")
            };
        }
        if rng.chance(5) {
            let t = format!("net vlan /Common/v{n} {{\n    tag {}\n}}\n", 1 + n);
            allowed.extend(t.split_whitespace().map(str::to_owned));
            return t;
        }
        let addr = format!("10.1.{n}.{}", 1 + rng.below(250));
        let known = format!(
            "ltm pool /Common/p{n} {{\n    members {{\n        {addr}:80 {{\n            address {addr}\n        }}\n    }}\n}}\n"
        );
        allowed.extend(known.split_whitespace().map(str::to_owned));
        // The same pool with a description, which is not a key the reader keeps for a pool.
        if rng.chance(6) {
            let (head, rest) = known.split_once('\n').unwrap_or_default();
            return format!("{head}\n{}{rest}", noise(rng, "    "));
        }
        known
    };
    const PROMPT: &str = "root@(bigip1)(cfg-sync Standalone)(Active)(/Common)(tmos)# ";
    for _ in 0..before {
        if rng.chance(2) {
            out += PROMPT;
            out += "list\n";
        }
        out += &filler(rng);
    }
    let object = object(rng, s);
    if rng.chance(1) {
        // Typed at a prompt: `create` or `modify`, then the object.
        out += PROMPT;
        out += rng.pick(&["create ", "modify "]);
    }
    out += &object;
    for _ in 0..after {
        out += &filler(rng);
    }

    if rng.chance(2) {
        out = out.replace("    ", "\t");
    }
    if rng.chance(2) {
        out = wrap(&out, *[80usize, 100, 132].get(rng.below(3)).unwrap_or(&80));
    }
    if rng.chance(2) {
        out = out.replace('\n', "\r\n");
    }
    (out, allowed)
}

/// The stored words that are not a marker, a brace or a quote, nor a word of an object the
/// reader understands: each one is a byte kept that no allowlisted key holds.
fn strays(stored: &str, allowed: &BTreeSet<String>) -> Vec<String> {
    // Markers: `<REDACTED:…>` and the sweep's sketches (`<word>`, `<quoted:12>`).
    let mut plain = String::with_capacity(stored.len());
    let mut inside = false;
    for c in stored.chars() {
        match c {
            '<' => inside = true,
            '>' if inside => {
                inside = false;
                plain.push(' ');
            }
            _ if inside => {}
            _ => plain.push(c),
        }
    }
    plain
        .split_whitespace()
        .filter(|w| !w.chars().all(|c| matches!(c, '{' | '}' | '"')))
        .filter(|w| !allowed.contains(*w))
        .map(str::to_owned)
        .collect()
}

/// Whether any piece of the secret is in the stored text: its marked head, its marked tail, or
/// its middle, with line breaks taken out so that a piece split by a wrap is found too.
fn kept(stored: &str, s: &str) -> bool {
    let joined: String = stored
        .chars()
        .filter(|c| *c != '\n' && *c != '\r')
        .collect();
    let middle = &s[4..s.len() - 4];
    [&s[..8], &s[s.len() - 8..], middle]
        .iter()
        .any(|p| joined.contains(p))
}

/// Seeds that once kept a secret, run first on every run. A change to the generator changes what
/// a seed draws, so each also has a written case in `tests/bigip.rs`.
const REGRESSIONS: &[u64] = &[
    // Main at b2b5e592: a repeated `net self` block's second `traffic-group` kept the password
    // (`a_repeated_self_block_keeps_no_second_traffic_group` in tests/bigip.rs).
    1_797_971_350_735_088_162,
];

/// Runs the cases from `seeds` and returns what any kept, at most five.
fn run(dict: &Dictionary, seeds: impl Iterator<Item = u64>) -> Vec<String> {
    let mut leaks = Vec::new();
    for seed in seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let s = secret(&mut rng);
        let (text, allowed) = paste(&mut rng, &s);
        let out = ingest_bigip(text.as_bytes(), dict).expect("within the caps");
        let stored = out.capture.text();
        let stray = strays(stored, &allowed);
        if kept(stored, &s) || !stray.is_empty() {
            leaks.push(format!(
                "seed {seed}, secret {s}, kept outside the allowlist: {stray:?}\n{text}---\n{stored}"
            ));
            if leaks.len() >= 5 {
                break;
            }
        }
    }
    leaks
}

#[test]
fn a_planted_secret_never_survives_a_generated_paste() {
    let dict =
        Dictionary::load_platform(&repo_root(), "bigip").expect("the bigip dictionary loads");
    let cases: u64 = std::env::var("FATHOM_BIGIP_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000);
    if let Some(seed) = std::env::var("FATHOM_BIGIP_SEED")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        let leaks = run(&dict, seed..=seed);
        assert!(leaks.is_empty(), "{}", leaks.join("\n=====\n"));
        return;
    }
    // The fixed seeds, the same on every run, then as many again from a seed this run draws,
    // printed so that a failure can be replayed with FATHOM_BIGIP_SEED.
    let mut leaks = run(&dict, REGRESSIONS.iter().copied().chain(1..=cases));
    let base = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
        | (1 << 40);
    println!("bigip_generated: random seeds {base}..{}", base + cases);
    if leaks.is_empty() {
        leaks = run(&dict, base..base + cases);
    }
    assert!(leaks.is_empty(), "{}", leaks.join("\n=====\n"));
}

/// #540's final check: for every key the reader takes one value of, a second line giving it a
/// secret, after a first line that said anything (nothing, an empty or spaced quote, a block, a
/// name outside ASCII, a name, a number, a word the device itself prints), in one block, in the
/// block said again, and in the whole paste said twice. The second line never survives.
#[test]
fn a_second_line_for_a_one_value_key_never_keeps_a_secret() {
    let dict =
        Dictionary::load_platform(&repo_root(), "bigip").expect("the bigip dictionary loads");
    let paths = fathom_ingest::bigip::one_value_paths(&dict);
    // The keys the final check named are among them, so the family cannot quietly shrink.
    for want in [
        "net self $s traffic-group $t",
        "net self $s vlan $v",
        "sys global-settings hostname $h",
    ] {
        assert!(
            paths.iter().any(|p| p.join(" ") == want),
            "{want} is not a one-value key: {paths:?}"
        );
    }
    // A wrapped line is compared by its first words alone, so no key may be longer.
    for p in &paths {
        assert!(
            p.len() <= fathom_ingest::bigip::WRAPPED_WORDS,
            "{} is longer than a wrapped line is compared",
            p.join(" ")
        );
    }
    let firsts = [
        "",
        "\"\"",
        "\"two words\"",
        "{ }",
        "é-x",
        "v1",
        "/Common/v1",
        "traffic-group-local-only",
        "0",
        "enabled",
    ];
    let mut rng = Rng(0x5eed_0540);
    let mut leaks = Vec::new();
    let mut cases = 0;
    for path in &paths {
        // The object: words up to its last name; the key: the words after it up to the value.
        // The object: the words up to its last name; the key: the words after it, up to the
        // value. A path with a name inside its key (a pool's member) is not one this family
        // writes.
        let key_end = path.iter().rposition(|w| !w.starts_with('$')).unwrap_or(0);
        let object_end = path[..key_end]
            .iter()
            .rposition(|w| w.starts_with('$'))
            .map_or(0, |i| i + 1);
        if path[object_end..=key_end]
            .iter()
            .any(|w| w.starts_with('$'))
        {
            continue;
        }
        let head: Vec<String> = path[..object_end]
            .iter()
            .map(|w| match w.as_str() {
                "$i" => "1.1".to_owned(),
                w if w.starts_with('$') => "/Common/o1".to_owned(),
                w => w.to_owned(),
            })
            .collect();
        let quoted_head: Vec<String> = head
            .iter()
            .map(|w| {
                if w == "/Common/o1" {
                    "\"/Common/o1\"".to_owned()
                } else {
                    w.clone()
                }
            })
            .collect();
        let head = head.join(" ");
        let quoted_head = quoted_head.join(" ");
        let key = path[object_end..=key_end].join(" ");
        let long = format!("password {}", "x".repeat(120));
        for first in firsts {
            for layout in 0..6 {
                let s = secret(&mut rng);
                let one = format!("{key} {first}").trim_end().to_owned();
                let two = format!("{key} {s}");
                let block_of = |head: &str, lines: &[&str]| {
                    let body: String = lines.iter().map(|l| format!("    {l}\n")).collect();
                    format!("{head} {{\n{body}}}\n")
                };
                let block = |lines: &[&str]| block_of(&head, lines);
                // #560's shapes: both on one line; the object named quoted, then not; and the
                // first line after a long one, destroyed as its wrapped rest.
                let both = format!("{one} {two}");
                let text = match layout {
                    0 => block(&[&one, &two]),
                    1 => format!("{}{}", block(&[&one]), block(&[&two])),
                    2 => block(&[&one, &two]).repeat(2),
                    3 => block(&[&both]),
                    4 => format!("{}{}", block_of(&quoted_head, &[&one]), block(&[&two])),
                    _ => block(&[&long, &one, &two]),
                };
                let mut allowed: BTreeSet<String> = BTreeSet::new();
                allowed.extend(head.split_whitespace().map(str::to_owned));
                allowed.extend(quoted_head.split_whitespace().map(str::to_owned));
                allowed.extend(long.split_whitespace().map(str::to_owned));
                allowed.extend(one.split_whitespace().map(str::to_owned));
                let out = ingest_bigip(text.as_bytes(), &dict).expect("within the caps");
                let stored = out.capture.text();
                let stray = strays(stored, &allowed);
                cases += 1;
                if kept(stored, &s) || !stray.is_empty() {
                    leaks.push(format!("{text}---\n{stored}\nstray: {stray:?}"));
                }
            }
        }
    }
    assert!(cases > 100, "only {cases} cases");
    assert!(
        leaks.is_empty(),
        "{}",
        leaks[..leaks.len().min(5)].join("\n=====\n")
    );
}
