//! #524's sixth security round asked for this: random tmsh-shaped pastes, with nested quotes,
//! braces, long lines, prompts and prose around them, and a secret planted under every
//! credential key the BIG-IP reader knows, in the place tmsh prints it. Whatever surrounds it,
//! no piece of the secret may survive the gate. 10,000 cases run in CI; set
//! `FATHOM_BIGIP_CASES` to run more, and `FATHOM_BIGIP_SEED` to replay one.
//!
//! The secrets are what a person types or a device writes: letters, digits and the punctuation
//! a password field takes, never a quote, a brace, a backslash or a space (a bare value cannot
//! hold one, and a quoted one is what the prose around it already exercises).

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

/// A quoted value: on one line, or over several, its close on a line of its own now and then.
fn quoted(rng: &mut Rng, inner: &str) -> String {
    match rng.below(5) {
        0 => format!("\"{inner}\""),
        1 => format!("\"{}\n{inner}\n\"", prose(rng)),
        2 => format!("\"{}\n{inner}\nend\"", prose(rng)),
        3 => format!("\"{inner} {}\"", prose(rng)),
        _ => format!("\"{}\n{}\n{inner}\"", prose(rng), prose(rng)),
    }
}

/// A property that holds no secret, with prose that tests the reader's quote and brace state.
fn noise(rng: &mut Rng, ind: &str) -> String {
    match rng.below(7) {
        0 | 1 => {
            let p = prose(rng);
            format!("{ind}description {}\n", quoted(rng, &p))
        }
        2 => format!("{ind}interval {}\n", 1 + rng.below(30)),
        3 => format!("{ind}app-service none\n"),
        4 => format!("{ind}description \"{}\"\n", "y".repeat(70 + rng.below(60))),
        5 => format!("{ind}description {}\n", prose(rng).replace(['{', '}'], "x")),
        _ => format!("{ind}defaults-from /Common/http\n"),
    }
}

/// A secret's value as written: bare, or quoted (once a value can hold a space).
fn value(rng: &mut Rng, s: &str, free_text: bool) -> String {
    if free_text {
        quoted(rng, s)
    } else if rng.chance(3) {
        format!("\"{s}\"")
    } else if rng.chance(2) {
        // A secret line long enough to have been wrapped.
        format!("{s}{}", "k".repeat(70 + rng.below(40)))
    } else {
        s.to_owned()
    }
}

/// One object with a secret planted under one of its credential keys, and noise around it.
fn object(rng: &mut Rng, s: &str) -> String {
    let name = format!("/Common/o{}", rng.below(100));
    // (opening words, blocks to nest in, the key, whether its value is free text)
    let shapes: [(&str, &[&str], &str, bool); 22] = [
        ("auth user", &[], "encrypted-password", false),
        ("auth user", &[], "password", false),
        ("auth radius-server", &[], "secret", false),
        ("auth tacacs", &[], "secret", false),
        ("auth ldap", &[], "bind-pw", false),
        ("ltm monitor http", &[], "password", false),
        ("ltm monitor http", &[], "send", true),
        ("ltm monitor http", &[], "recv", true),
        ("ltm monitor radius", &[], "secret", false),
        ("ltm monitor external", &[], "args", true),
        ("ltm monitor external", &[], "user-defined TOKEN", true),
        ("ltm data-group internal", &["records", "k1"], "data", true),
        ("ltm profile client-ssl", &[], "passphrase", false),
        ("ltm profile server-ssl", &[], "passphrase", false),
        ("net ipsec ike-peer", &[], "preshared-key", false),
        ("net ipsec ike-peer", &[], "preshared-key-encrypted", false),
        ("sys smtp-server", &[], "password", false),
        ("sys snmp", &["communities", "c1"], "community-name", false),
        ("sys snmp", &["users", "u1"], "auth-password", false),
        ("sys snmp", &["traps", "t1"], "community", false),
        ("sys snmp", &[], "include", true),
        ("sys syslog", &[], "include", true),
    ];
    let (opener, nest, key, free) = shapes[rng.below(shapes.len())];
    let named = !opener.starts_with("sys snmp") && !opener.starts_with("sys syslog");
    // tmsh's `one-line` form: the whole object on its line.
    if rng.chance(2) {
        let v = value(rng, s, false);
        let mut line = if named {
            format!("{opener} {name} {{ ")
        } else {
            format!("{opener} {{ ")
        };
        for b in nest {
            line += &format!("{b} {{ ");
        }
        line += &format!("{key} {v} ");
        for _ in nest {
            line += "} ";
        }
        return line + "}\n";
    }
    let mut text = if named {
        format!("{opener} {name} {{\n")
    } else {
        format!("{opener} {{\n")
    };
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
    text += &format!("{ind}{key} {}\n", value(rng, s, free));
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

/// A paste: objects, now and then after a prompt or a header, around one with a planted secret.
fn paste(rng: &mut Rng, s: &str) -> String {
    let mut out = String::new();
    if rng.chance(2) {
        out += "#TMSH-VERSION: 17.1.0\n";
    }
    let before = rng.below(3);
    let after = rng.below(3);
    let filler = |rng: &mut Rng| -> String {
        let mut t = format!("ltm pool /Common/p{} {{\n", rng.below(100));
        if rng.chance(6) {
            t += &noise(rng, "    ");
        }
        t + "}\n"
    };
    for _ in 0..before {
        if rng.chance(2) {
            out += "root@(bigip1)(cfg-sync Standalone)(Active)(/Common)(tmos)# list\n";
        }
        out += &filler(rng);
    }
    out += &object(rng, s);
    for _ in 0..after {
        out += &filler(rng);
    }
    out
}

#[test]
fn a_planted_secret_never_survives_a_generated_paste() {
    let dict =
        Dictionary::load_platform(&repo_root(), "bigip").expect("the bigip dictionary loads");
    let cases: u64 = std::env::var("FATHOM_BIGIP_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000);
    let only: Option<u64> = std::env::var("FATHOM_BIGIP_SEED")
        .ok()
        .and_then(|v| v.parse().ok());
    let mut kept: Vec<String> = Vec::new();
    for seed in only.map_or(1..=cases, |s| s..=s) {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let s = secret(&mut rng);
        let text = paste(&mut rng, &s);
        let out = ingest_bigip(text.as_bytes(), &dict).expect("within the caps");
        let stored = out.capture.text();
        // Any piece of it: its marked head, its marked tail, or the middle.
        let middle = &s[4..s.len() - 4];
        let pieces = [&s[..8], &s[s.len() - 8..], middle];
        if pieces.iter().any(|p| stored.contains(p)) {
            kept.push(format!("seed {seed}, secret {s}\n{text}---\n{stored}"));
            if kept.len() >= 5 {
                break;
            }
        }
    }
    assert!(kept.is_empty(), "{}", kept.join("\n=====\n"));
}
