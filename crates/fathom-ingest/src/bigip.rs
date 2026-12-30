//! The BIG-IP front end: the nested-brace text F5's `tmsh list` prints (and `bigip.conf`
//! holds) in, the same typed graph fragment out. Built for F5-4 (#391) against sample
//! configs written from F5's tmsh reference, because no real config could be shared
//! (`corpus/dict/README-bigip.md` says what each claim rests on and what is not read).
//!
//! # Why this is a front end, the way `blockcfg.rs` is
//!
//! tmsh nests: an object opens with its module, type and name and a `{`, its properties
//! sit one to a line, and a property that holds more opens its own `{`. Nothing is
//! `set`-form. The move that solved the block configs solves this too: **a line's meaning
//! is (the words of every block it sits in, the line's words)**, every one of them real
//! bytes of the paste. This module synthesises one statement per line from them, and from
//! there the dictionary trie, the redaction gate, the binder, the line ledger and the
//! residue list are the code every other platform runs. The word reader, the credential
//! rule and the statement plumbing are `blockcfg.rs`'s own, shared, not copied.
//!
//! # The statement shape the dictionary sees
//!
//! ```text
//!   ltm pool /Common/web_pool {             [ltm, pool, web_pool]
//!       members {                           [ltm, pool, web_pool, members]
//!           /Common/10.1.20.11:80 {         [ltm, pool, web_pool, members, 10.1.20.11, 80]
//!               address 10.1.20.11          [ltm, pool, web_pool, members, 10.1.20.11, 80, address, 10.1.20.11]
//!           }
//!       }
//!   }
//!   ltm virtual vs_web {
//!       destination 203.0.113.10:https      [ltm, virtual, vs_web, destination, 203.0.113.10, https]
//!       vlans { external internal }         [ltm, virtual, vs_web, vlans, external]
//!                                           [ltm, virtual, vs_web, vlans, internal]
//!   }
//! ```
//!
//! - Every block's opening line is a statement of its own, so an entry can bind an object
//!   that has no properties (`/Common/http { }`).
//! - A leading `/Common/` is left off a name: the segment points at the bytes after it. A
//!   name in another partition keeps its path, so it can never meet a `/Common/` name.
//! - `ADDR:PORT` (and IPv6's `ADDR.PORT`) is two segments, each pointing at its own bytes.
//!   A port may be a service name (`http`); the dictionary's token map reads it. An IPv4
//!   address in a route domain (`10.1.20.11%2`) is the address, `%` and the route domain's
//!   name ([`segs_of`], #445); `%0` is the default table and adds nothing.
//! - Words between a `{` and a `}` on one line are a list: one statement per word.
//!
//! # Secrets
//!
//! A run of words that carries a credential keyword (`blockcfg::secret_from`, and every word
//! the gate's own list names, `redact::names_a_secret`) becomes one statement: its words up to
//! the keyword, then **the rest of the run as one segment, destroyed whatever any detector
//! says**. A block whose opening line carries one (`sys file ssl-key NAME {`) is destroyed
//! whole, every line of it, as is the body of anything that holds a script (`ltm rule`, whose
//! TCL can say anything). A line long enough that a terminal may have wrapped it carries the
//! rule on to the next, as `blockcfg.rs` does. Values no keyword names are destroyed by where
//! they stand ([`value_from`]: iApp variables, data-group records, APM free text), and so is an
//! HTTP credential inside a quoted string ([`auth_in`]). Every line, read or not, goes to the
//! gate's sweep before anything is stored.

use std::collections::{BTreeMap, BTreeSet};

use crate::blockcfg::{
    bare, destroy_line, joined_secret, logical_lines, node, secret_from, word_spans,
    words_escaped as words, wrappable, Seg, Word,
};
use crate::dict::Dictionary;
use crate::frame::{self, ByteSpan, LineClass, LineOrdinal, LineOutcome, Outcome};
use crate::redact;
use crate::shape::{SegId, Stmt, StmtTree, UnshapedLine};
use crate::{IngestOutput, IngestRefusal};

/// Objects whose body is a script, not properties: an iRule's TCL, an iCall or CLI script, an
/// iApp template's implementation or an APL script. Never read, always destroyed whole,
/// wherever its opening line stands (even under a block an earlier line left open). Names from
/// the tmsh reference 17.0.0 module lists (docs.f5.com/cli/tmsh-reference/17.0.0, read
/// 2026-12-19).
const SCRIPT_OBJECTS: [&[&str]; 6] = [
    &["ltm", "rule"],
    &["gtm", "rule"],
    &["sys", "icall", "script"],
    &["cli", "script"],
    &["sys", "application", "template"],
    &["sys", "application", "apl-script"],
];

/// Module words an unindented object line may start with. Such a line starts a new object
/// whatever came before it: tmsh prints every object from the left margin, so a block an
/// earlier line left open (a cut-off paste) or a quote it left open ends there.
const TOP_MODULES: [&str; 11] = [
    "ltm", "net", "sys", "auth", "cm", "gtm", "cli", "apm", "security", "pem", "ilx",
];

/// Where a run of words stands: opening a block (`members {`), a property line
/// (`address 10.1.20.11`), or words between a `{` and a `}` on one line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Opener,
    Property,
    Inline,
}

/// The module words a top-level tmsh object starts with, for the sniff.
const MODULES: [&str; 6] = ["ltm", "net", "sys", "auth", "cm", "gtm"];

/// Object types only BIG-IP writes after its module word.
const STRONG: [(&str, &str); 12] = [
    ("ltm", "virtual"),
    ("ltm", "pool"),
    ("ltm", "node"),
    ("ltm", "snatpool"),
    ("ltm", "virtual-address"),
    ("ltm", "profile"),
    ("ltm", "monitor"),
    ("net", "self"),
    ("net", "vlan"),
    ("net", "route"),
    ("sys", "global-settings"),
    ("auth", "user"),
];

/// Whether this paste is tmsh `list` output or a `bigip.conf`: an unindented line naming a
/// BIG-IP object and opening its block (`ltm virtual vs_web {`, `sys global-settings {`), or
/// the `#TMSH-VERSION:` line `bigip.conf` starts with.
pub fn looks_like_bigip(paste: &[u8]) -> bool {
    let text = String::from_utf8_lossy(paste);
    text.lines().take(20_000).any(|line| {
        if line.starts_with("#TMSH-VERSION:") {
            return true;
        }
        let mut w = line.split_whitespace();
        let (Some(module), Some(kind)) = (w.next(), w.next()) else {
            return false;
        };
        !line.starts_with(char::is_whitespace)
            && line.trim_end().ends_with('{')
            && MODULES.contains(&module)
            && STRONG.contains(&(module, kind))
    })
}

/// A prompt BIG-IP prints before a typed command: tmsh's `user@(host)(cfg-sync …)(…)(/Common)(tmos)#`
/// and bash's `[user@host:Active:Standalone] config #`. Where the typed text after it starts.
/// The forms are the ones F5's own articles print; they are not established for every version
/// (README-bigip.md, "Open").
fn prompt_end(text: &str) -> Option<usize> {
    if let Some(at) = text.find("(tmos)#") {
        // A prompt is printed before anything is typed, so it is the whole of what stands before
        // `(tmos)#`: an optional `user@`, then only `(…)` groups. Anything else is a value's
        // text (`description "from (tmos)# list"`, #524's fifth round; `description (tmos)#`,
        // its sixth), and a prompt clears the blocks around it, and the place rules with them.
        return prompt_groups(text.get(..at)?).then_some(at + "(tmos)#".len());
    }
    if text.starts_with('[') {
        let close = text.find(']')?;
        let hash = text.get(close..)?.find(['#', '$'])?;
        return Some(close + hash + 1);
    }
    None
}

/// Whether `before` is what tmsh prints ahead of `(tmos)#`: an optional `user@`, then one or
/// more `(…)` groups and nothing else (`root@(bigip1)(cfg-sync Standalone)(Active)(/Common)`).
fn prompt_groups(before: &str) -> bool {
    let rest = match before.find('@') {
        Some(at)
            if before[..at]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) =>
        {
            &before[at + 1..]
        }
        _ => before,
    };
    let mut groups = 0;
    let mut rest = rest;
    while let Some(inner) = rest.strip_prefix('(') {
        let Some(close) = inner.find(')') else {
            return false;
        };
        if inner[..close].contains(['(', '"']) {
            return false;
        }
        rest = &inner[close + 1..];
        groups += 1;
    }
    rest.is_empty() && (groups > 0 || before.is_empty())
}

/// One open block: the segments every line under it is read with.
struct Block {
    ctx: Vec<Seg>,
    /// The line it opened on: words before its `}` on that same line are a list.
    opened: LineOrdinal,
    span: ByteSpan,
    /// How many statements there were when it opened. A block inside another that closes with
    /// none added (`1.1 { }`, `/Common/http { }`) is a statement of its own, on its opening
    /// line; one that holds lines (`members {`) is only their context, and its opening line
    /// says nothing by itself.
    at: usize,
    nested: bool,
}

/// The statements built so far, and what the gate must destroy whatever it says.
struct Out {
    tree: StmtTree,
    intern: BTreeMap<String, SegId>,
    stmts: Vec<Stmt>,
    forced: Vec<(usize, usize)>,
    /// #560: each line inside a block destroyed as the wrapped rest of a long line, as its
    /// block (an index into `wrapped_ctx`) and its own words, with its line. It is no
    /// statement, but it may have said a key, so a later line giving that key a value counts as
    /// said again.
    wrapped: Vec<(usize, Vec<String>, u32)>,
    /// The words of each block a wrapped line was destroyed in, each once, with the line the
    /// block opened on: a block of any depth costs one copy, however many lines wrap in it.
    wrapped_ctx: Vec<(LineOrdinal, Vec<String>)>,
    /// How many of each statement's words are its object's (the open block's), by statement.
    obj_len: Vec<u32>,
}

impl Out {
    /// One statement: `path` read on `line`, its last segment forced when `secret`. The first
    /// `obj` segments are its object's (the open block's), the rest its own.
    fn push(
        &mut self,
        path: &[Seg],
        obj: usize,
        line: LineOrdinal,
        span: ByteSpan,
        secret: bool,
        pos: u32,
    ) {
        // A statement pushed without one (a destroyed run) has no object split.
        self.obj_len.resize(self.stmts.len(), u32::MAX);
        self.obj_len.push(u32::try_from(obj).unwrap_or(u32::MAX));
        let last = path.len().saturating_sub(1);
        let mut nodes = Vec::with_capacity(path.len());
        let mut tokens = Vec::with_capacity(path.len());
        for (at, (t, tok)) in path.iter().enumerate() {
            nodes.push(node(
                &mut self.tree,
                &mut self.intern,
                t,
                span,
                line,
                at == last,
            ));
            tokens.push(*tok);
        }
        if secret {
            self.forced.push((self.stmts.len(), last));
        }
        self.stmts.push(Stmt {
            line,
            span,
            path: nodes,
            tokens,
            list_pos: pos,
        });
    }

    /// A run of a line destroyed by [`allowlist`]: one forced statement whose one token is the
    /// run.
    fn destroy_part(&mut self, capture: &str, run: ByteSpan, line: LineOrdinal) {
        let text = frame::slice(capture, run).to_owned();
        let n = node(&mut self.tree, &mut self.intern, &text, run, line, true);
        self.forced.push((self.stmts.len(), 0));
        self.stmts.push(Stmt {
            line,
            span: run,
            path: vec![n],
            tokens: vec![bare(run)],
            list_pos: 0,
        });
    }

    fn destroy(&mut self, capture: &str, span: ByteSpan, line: LineOrdinal) {
        destroy_line(
            capture,
            span,
            line,
            &mut self.tree,
            &mut self.intern,
            &mut self.stmts,
            &mut self.forced,
        );
    }
}

/// Whether a line names an object and opens its block: a module word, at least one word after
/// it, then `{` (`ltm rule /Common/r {`, `sys global-settings {`), with or without more of the
/// object after the `{` on the same line (tmsh's `one-line` form). Two words at least, because a
/// flattened paste puts `security {` and `net {` inside other blocks; two and not three since
/// #524's tenth round, so `sys global-settings {` inside an open block stops the reading too.
fn names_object(ws: &[Word]) -> bool {
    let brace = ws.iter().position(|w| !w.quoted && w.text.starts_with('{'));
    brace.is_some_and(|b| b >= 2)
        && ws
            .first()
            .is_some_and(|w| !w.quoted && TOP_MODULES.contains(&w.text.as_str()))
}

/// Whether a line opens a top-level object, however it is indented: a block left open before
/// it (a stray `{`, a pasted fragment) is not carried into it, so a place rule matched on the
/// object's own path still holds there (#524's security round).
fn opens_object(_raw_text: &str, ws: &[Word]) -> bool {
    names_object(ws)
}

/// A list or quote marker a config pasted into a note may carry before each line (`- `, `* `,
/// `>> `, `| `, `1. `): not part of the config, so not part of what the line says.
fn is_bullet(w: &Word) -> bool {
    !w.quoted
        && (w
            .text
            .chars()
            .all(|c| matches!(c, '-' | '*' | '+' | '>' | '|' | '•'))
            || w.text
                .strip_suffix(['.', ')'])
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
}

/// The line's words without the list markers in front of them.
fn strip_bullets(mut ws: Vec<Word>) -> Vec<Word> {
    let lead = ws
        .iter()
        .take_while(|w| is_bullet(w))
        .count()
        .min(ws.len().saturating_sub(1));
    ws.drain(..lead);
    ws
}

/// Whether a note holds tmsh text, the way a person pastes a piece of one: [`looks_like_bigip`],
/// or any line that, past whatever marks it (`- `, `>> `, `| `, `1. `), starts with a module word
/// and at least one more word and then opens a block: `ltm rule /Common/r1 {`, `ltm rule r1{`,
/// and a whole object on one line (`ltm monitor http /Common/m1 { … }`).
pub fn looks_like_bigip_fragment(paste: &[u8]) -> bool {
    if looks_like_bigip(paste) {
        return true;
    }
    let text = String::from_utf8_lossy(paste);
    text.lines().take(20_000).any(|line| {
        let line = line.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
        let line = line.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ')');
        let line = line.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
        let Some((head, _)) = line.split_once('{') else {
            return false;
        };
        let words: Vec<&str> = head.split_whitespace().collect();
        words.len() >= 2 && words.first().is_some_and(|w| TOP_MODULES.contains(w))
    })
}

/// Where a run's values are destroyed because of where they stand rather than what names
/// them: the containers tmsh fills with whatever an administrator or an iApp put there. Their
/// values are destroyed here (the director's call on the 2026-12-19 review); since #524's
/// eighth round their names go too, as nothing in them is on the allowlist, and this rule stands
/// behind it. From the tmsh reference 17.0.0, read 2026-12-19:
///
/// - `value` anywhere: an iApp variable or list's value, which `encrypted yes` marks as a
///   secret (`sys application service`), and nothing this dictionary reads; and an HTTP
///   profile's `header-insert`, which can carry a key or a cookie;
/// - a monitor's `send`, `recv` and `recv-disable` strings: a request body can carry a JSON or
///   form password, an API key, a client secret or a cookie;
/// - `user-defined NAME VALUE` (`ltm monitor external`'s variables): the name kept; and that
///   monitor's `args`, the command line its script is run with;
/// - in an `ltm policy` (#519; tmsh reference 17.0.0, `ltm policy`, read 2026-12-20), the free
///   text an action or a condition carries: a `tcl set-variable`'s `expression STRING` ("Tcl
///   expression to evaluate"), a `log write`'s `message TCLSTRING`, an `http-reply redirect`'s
///   `location TCLSTRING`, an `http-uri replace`'s `query-string STRING`, `path`, `domain` and
///   a persist action's `key` (TCLSTRING each), and every condition's `values { … }`, which a
///   `query-string`, `http-header` or `http-cookie` condition fills with what a request carries;
/// - every property under `sys application service … variables | tables | lists`, under
///   `ltm data-group … records`, and under `apm` (free text: `variable-assign` expressions,
///   form-based SSO `form-field` values, AAA HTTP `hvalue` headers). The first word is kept;
///   words between braces on one line are destroyed whole.
fn value_from(ctx: &[Seg], run: &[Word], place: Place) -> Option<usize> {
    let t: Vec<&str> = ctx.iter().map(|(t, _)| t.as_str()).collect();
    // Where in the context a module's object path starts, matched anywhere rather than only
    // at its front: a block left open before it (a stray `{`) leaves its words in front, and a
    // rule matched only at the front then failed open (#524's security round).
    let at = |path: &[&str]| -> Option<usize> {
        t.windows(path.len())
            .position(|w| w.iter().zip(path).all(|(a, b)| a == b))
    };
    let monitor = at(&["ltm", "monitor"])
        .or(at(&["gtm", "monitor"]))
        .is_some();
    let external = at(&["ltm", "monitor", "external"]).is_some();
    let policy = at(&["ltm", "policy"]).is_some();
    // A keyword anywhere in the run: a flattened paste puts several properties on one line.
    let named = run.iter().enumerate().find_map(|(at, w)| {
        let after = match w.text.as_str() {
            _ if w.quoted => return None,
            // `include` hands its text to the daemon behind the object unread: net-snmp's own
            // config under `sys snmp` (`com2sec … COMMUNITY`, `createUser … PASSWORD`), syslog-ng's
            // under `sys syslog`. "The system does not validate the commands issued using the
            // include parameter" (tmsh reference 17.0.0, sys snmp and sys syslog, read 2026-12-21
            // from the fetcher's stored copies of 2026-12-18 and 2026-12-19). Destroyed wherever
            // it stands (#524's fifth round).
            "value" | "header-insert" | "include" => 1,
            "user-defined" => 2,
            "args" if external => 1,
            "send" | "recv" | "recv-disable" if monitor => 1,
            "expression" | "message" | "location" | "query-string" | "values" | "path"
            | "domain" | "key"
                if policy =>
            {
                1
            }
            _ => return None,
        };
        Some(at + after)
    });
    if place == Place::Opener {
        return named;
    }
    let container = at(&["sys", "application", "service"]).is_some_and(|i| {
        t.get(i..)
            .unwrap_or_default()
            .iter()
            .any(|w| matches!(*w, "variables" | "tables" | "lists"))
    }) || at(&["ltm", "data-group"])
        .is_some_and(|i| t.get(i..).unwrap_or_default().contains(&"records"))
        || t.contains(&"apm");
    // In a container a property keeps its first word; a word alone, or words between braces,
    // are values.
    let held = container.then_some(usize::from(place == Place::Property && run.len() > 1));
    // A policy condition's `values { … }` read as a block of its own: every word is a value.
    let held = if policy && t.last() == Some(&"values") {
        Some(0)
    } else {
        held
    };
    match (named, held) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// What starts an HTTP credential inside a quoted string: the `Authorization` header, or the
/// `Basic` and `Bearer` schemes followed by a word shaped like a credential: eight characters
/// or more of letters, digits, `-._~+/` and trailing `=` (the base64 and token characters these
/// schemes carry; the exact HTTP grammar was not established here), with a digit, a `+`, `/` or
/// `=`, or a capital after its first letter, so that `description "Basic connectivity"` is not
/// one; after `Basic`, any word that decodes to a user-id and password however short
/// ([`redact::basic_pair`], #519). Every occurrence of either scheme is read, past any run of
/// spaces and with quotes, punctuation and literal escapes taken off the word
/// ([`redact::scheme_word`], #524's security round). The `Authorization` header itself is
/// destroyed whatever follows it.
fn auth_in(text: &str) -> Option<usize> {
    let lower = text.to_ascii_lowercase();
    let header = lower.find("authorization:");
    let credential = |word: &str, basic: bool| {
        if basic && redact::basic_pair(word) {
            return true;
        }
        let token68 = word.trim_end_matches('=').bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'+' | b'/')
        });
        token68
            && word.len() >= 8
            && (word
                .bytes()
                .any(|b| b.is_ascii_digit() || matches!(b, b'+' | b'/' | b'='))
                || word.bytes().skip(1).any(|b| b.is_ascii_uppercase()))
    };
    let scheme = ["basic", "bearer"]
        .iter()
        .flat_map(|s| {
            lower.match_indices(s).filter_map(|(at, _)| {
                let rest = text.get(at + s.len()..)?;
                (rest.starts_with(char::is_whitespace)
                    && credential(redact::scheme_word(rest), *s == "basic"))
                .then_some(at)
            })
        })
        .min();
    match (header, scheme) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// The scheme a line ends in, `Basic` or `Bearer` (any case), with nothing after it: its
/// credentials may start the next line (#524's second and third rounds).
fn ends_in_scheme(text: &str) -> Option<&'static str> {
    let t = text.trim_end_matches(['"', ' ', '\t']);
    ["Basic", "Bearer"].into_iter().find(|s| {
        let n = s.len();
        t.len() >= n
            && t.get(t.len() - n..)
                .is_some_and(|w| w.eq_ignore_ascii_case(s))
            && t.get(..t.len() - n)
                .and_then(|b| b.chars().next_back())
                .is_none_or(|c| !c.is_ascii_alphanumeric())
    })
}

/// Where a quote opened plainly stands, read line by line inside a stretch ([`quote_unsettled`]
/// has more on stretches).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Plain {
    Open,
    Closed,
    /// A quote stood in the middle of a word while none was open (`end" 5" "cont`): tmsh would
    /// not open a value there, and no reading tells where the quote is from here, so the stretch
    /// is held to the end of the paste (#524's last check, B).
    Held,
}

impl Plain {
    /// The state after `text`, by the one scan ([`scan`]): a quote opened mid-word holds it.
    fn after(self, text: &str) -> Plain {
        if self == Plain::Held {
            return Plain::Held;
        }
        let sc = scan(self == Plain::Open, text);
        if sc.mid_word {
            Plain::Held
        } else if sc.quoted {
            Plain::Open
        } else {
            Plain::Closed
        }
    }
}

/// Whether a line leaves it unsettled whether a quote is open at its end: it holds `\"`, which
/// is a quote inside a value (`"a \"b\" c"`) or a backslash ending one (`"C:\dir\"`, the lone
/// `\` tmsh 11.5 printed, F5 bug ID453256), and no reading tells which. #524's third round,
/// R3-2, read only an odd count so; its fourth, R4-2, found two such quotes on a line hide each
/// other, so any one makes the line unsettled.
fn quote_unsettled(text: &str) -> bool {
    text.contains("\\\"")
}

/// Where a run's destroyed tail starts: the word it starts in, and its first byte. The
/// earliest of a credential keyword's value, a container's value and an HTTP credential.
fn cut_at(capture: &str, ctx: &[Seg], run: &[Word], place: Place) -> Option<(usize, u32)> {
    let mut cuts: Vec<(usize, u32)> = Vec::new();
    for at in [secret_at(run), value_from(ctx, run, place)]
        .into_iter()
        .flatten()
    {
        if let Some(w) = run.get(at) {
            cuts.push((at, w.raw));
        }
    }
    // Read from the run's first quote to its end, as written: an escaped `\"` inside a string
    // can end a word early, and the credential after it must still be found.
    if let (Some(q), Some(last)) = (run.iter().position(|w| w.quoted), run.last()) {
        let from = run.get(q).map_or(0, |w| w.raw);
        let tail = ByteSpan {
            start: from,
            end: last.span.end.max(from),
        };
        if let Some(k) = auth_in(frame::slice(capture, tail)) {
            let byte = from + k as u32;
            if let Some(at) = run.iter().rposition(|w| w.raw <= byte) {
                cuts.push((at, byte));
            }
        }
    }
    for (at, w) in run.iter().enumerate() {
        if !w.quoted && w.text.eq_ignore_ascii_case("authorization:") {
            if let Some(next) = run.get(at + 1) {
                cuts.push((at + 1, next.raw));
            }
        }
    }
    cuts.into_iter().min_by_key(|(_, byte)| *byte)
}

/// Where a run's credential starts: the word after the first credential keyword, by the
/// block readers' rule or by the gate's own word list, whichever comes first. A quoted word is
/// never a keyword.
fn secret_at(run: &[Word]) -> Option<usize> {
    let listed = run
        .iter()
        .position(|w| !w.quoted && redact::names_a_secret(&w.text))
        .map(|at| at + 1);
    match (secret_from(run), listed) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Whether a word is a port tmsh may print: a number, or a service name (`http`, `any`).
fn is_port(text: &str) -> bool {
    !text.is_empty()
        && (text.bytes().all(|b| b.is_ascii_digit())
            || (text.starts_with(|c: char| c.is_ascii_lowercase())
                && text
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')))
}

/// `NAME:PORT` or `IPV6.PORT`: where the port starts, and the length of the separator.
fn port_split(text: &str) -> Option<usize> {
    if text.contains('%') || text.contains("://") {
        return None;
    }
    let colons = text.matches(':').count();
    let at = if colons == 1 {
        text.find(':')?
    } else if colons >= 2 {
        let dot = text.rfind('.')?;
        text.get(..dot)?.parse::<std::net::Ipv6Addr>().ok()?;
        dot
    } else {
        return None;
    };
    (at > 0 && is_port(text.get(at + 1..)?)).then_some(at)
}

/// A route domain id: digits, as `A.B.C.D%ID` writes it (F5, BIG-IP TMOS Routing
/// Administration 14.1.0, "About route domain IDs", read 2026-12-21). Bounded, so no paste can
/// make one long.
fn is_route_domain_id(text: &str) -> bool {
    (1..=5).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

/// `A.B.C.D%ID`, `A.B.C.D%ID/LEN` or `A.B.C.D%ID:PORT`: where the `%` is, and where the id
/// ends. IPv4 only: F5's pages give the form for IPv4 alone, and an IPv6 `%` is also a zone.
fn route_domain_split(text: &str) -> Option<(usize, usize)> {
    let pct = text.find('%')?;
    text.get(..pct)?.parse::<std::net::Ipv4Addr>().ok()?;
    let rest = text.get(pct + 1..)?;
    let len = rest.find(['/', ':']).unwrap_or(rest.len());
    let id = rest.get(..len)?;
    let after = rest.get(len..)?;
    let tail_ok = after.is_empty()
        || after
            .strip_prefix('/')
            .is_some_and(|l| (1..=2).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_digit()))
        || after.strip_prefix(':').is_some_and(is_port);
    (is_route_domain_id(id) && tail_ok).then_some((pct, pct + 1 + len))
}

/// A word's segments: `/Common/` left off, and `ADDR:PORT` as two. An address in a route domain
/// (`10.1.20.11%2`) is the address (with its `/LEN`, if any), then `%` and the route domain's
/// id as written, then any port (#445); route domain 0 is the default table, so `%0` adds nothing
/// ("The BIG-IP system includes a default route domain with an ID of 0", the same page).
fn segs_of(w: &Word) -> Vec<Seg> {
    if w.quoted {
        return vec![(w.text.clone(), bare(w.span))];
    }
    let (text, start) = match w.text.strip_prefix("/Common/") {
        Some(rest) if !rest.is_empty() => (rest, w.span.start + "/Common/".len() as u32),
        _ => (w.text.as_str(), w.span.start),
    };
    let at_span = |from: usize, to: usize| ByteSpan {
        start: start + from as u32,
        end: start + to as u32,
    };
    let piece = |from: usize, to: usize| {
        (
            text.get(from..to).unwrap_or_default().to_owned(),
            bare(at_span(from, to)),
        )
    };
    if let Some((pct, id_end)) = route_domain_split(text) {
        let id = text.get(pct + 1..id_end).unwrap_or_default();
        let mut out = Vec::new();
        match text.get(id_end..) {
            Some(len) if len.starts_with('/') => {
                // The address and its length are one value: its span runs over the id.
                let addr = format!("{}{len}", text.get(..pct).unwrap_or_default());
                out.push((addr, bare(at_span(0, text.len()))));
            }
            _ => out.push(piece(0, pct)),
        }
        if id.bytes().any(|b| b != b'0') {
            out.push(piece(pct, pct + 1));
            out.push(piece(pct + 1, id_end));
        }
        if text.get(id_end..).is_some_and(|p| p.starts_with(':')) {
            out.push(piece(id_end + 1, text.len()));
        }
        return out;
    }
    match port_split(text) {
        Some(at) => vec![piece(0, at), piece(at + 1, text.len())],
        None => vec![piece(0, text.len())],
    }
}

/// A run's segments, and whether its last is a value to destroy ([`cut_at`]): the words before
/// it, then the rest of the run from its first byte as one segment, quotes and all. A cut inside
/// a quoted word keeps what comes before it there as a segment of its own.
fn run_segs(capture: &str, ctx: &[Seg], run: &[Word], place: Place) -> (Vec<Seg>, bool) {
    let found = cut_at(capture, ctx, run, place)
        .and_then(|(from, byte)| Some((from, byte, run.get(from)?, run.last()?)));
    let Some((from, byte, first, last)) = found else {
        return (run.iter().flat_map(segs_of).collect(), false);
    };
    // A quoted word's span is what is inside its quotes; take the closing quote too.
    let closes = last.quoted && capture.as_bytes().get(last.span.end as usize) == Some(&b'"');
    let tail = ByteSpan {
        start: byte,
        end: last.span.end + u32::from(closes),
    };
    let mut path: Vec<Seg> = run.iter().take(from).flat_map(segs_of).collect();
    if byte > first.span.start {
        let head = ByteSpan {
            start: first.span.start,
            end: byte,
        };
        path.push((frame::slice(capture, head).to_owned(), bare(head)));
    }
    path.push((frame::slice(capture, tail).to_owned(), bare(tail)));
    (path, true)
}

/// The braces in a line of a block read whole: `{` less `}`, a backslash-escaped one not
/// counted (TCL's rule, which is what an iRule body follows).
fn brace_delta(text: &str) -> i64 {
    let mut depth = 0i64;
    let mut escaped = false;
    for c in text.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
    }
    depth
}

/// What one line does to the quote and brace state, read from the state it starts in (#524's
/// sixth round). Every line of the paste is read by this, whatever else is done with it, so a
/// quote a line closes is closed and a `}` inside a quote never counts, on every path: a wrapped
/// rest, a block read whole, a value over lines and an ordinary line alike. tmsh's rule: a quote
/// not escaped by a backslash closes an open value wherever it is, and opens one only at the
/// start of a word; a brace counts only outside a quote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Scan {
    /// Open at the line's end.
    quoted: bool,
    /// `{` less `}`, outside quotes.
    delta: i64,
    /// Where the quote the line began in closes, when it began in one.
    close: Option<usize>,
    /// The state is not certain: a quote opened mid-word, or a `\"` that may be a quote in a
    /// value or a backslash ending one ([`quote_unsettled`]).
    unsure: bool,
    /// A quote stood in the middle of a word while none was open.
    mid_word: bool,
}

fn scan(quoted: bool, text: &str) -> Scan {
    let mut at_quote = quoted;
    let mut delta = 0i64;
    let mut close = None;
    let mut escaped = false;
    let mut word_start = true;
    let mut mid_word = false;
    for (at, c) in text.char_indices() {
        if escaped {
            escaped = false;
            word_start = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '"' if at_quote => {
                at_quote = false;
                if quoted && close.is_none() {
                    close = Some(at);
                }
            }
            '"' if word_start => at_quote = true,
            '"' => mid_word = true,
            '{' if !at_quote => delta += 1,
            '}' if !at_quote => delta -= 1,
            _ => {}
        }
        word_start = c.is_whitespace();
    }
    Scan {
        quoted: at_quote,
        delta,
        close,
        unsure: mid_word || quote_unsettled(text),
        mid_word,
    }
}

/// How deep blocks are read; a block opened deeper is read whole and destroyed. The deepest
/// object in the synthetic fixture and the reader's tests nests seven levels (an `ltm policy`'s
/// rules, conditions and values), so 32 leaves room for deeper real ones, which no real config
/// shared with this project could confirm: past it, a block fails closed, not open.
const MAX_BLOCK_DEPTH: usize = 32;

/// The longest word the allowlist keeps (#539's check: a 100,000-character name). BIG-IP's own
/// limit on an object name was not established; 255 bytes is the cap the check asked for.
const MAX_NAME: usize = 255;

/// The most bytes of names a block's path may carry (#540's check). Every line under a block is
/// read with the block's whole path, so a long name, or many nested ones, cost their length again
/// on each line: a 100,000-character trunk name over 150 KB of lines took 165 s and 2.47 GB. A
/// path past this is never kept (no word over [`MAX_NAME`] is), so its block is read whole and
/// destroyed. Real paths are a few names deep: 32 levels of the longest name would be 8 KB.
const MAX_PATH_BYTES: usize = 2 * 1024;

/// The most words, and statements, a paste is read for (#540's check). A list on one line
/// (`x { a a a … }`) gives a statement per word, and the line cap does not bound words: 32 MB of
/// one-word list items is 16 million statements, at about 3 µs a word and 20 µs a statement (the
/// credential checks) in a release build. tmsh's multi-line form gives about one statement a
/// line and a few words, so only a paste near the line cap full of one-line lists reaches either.
/// Past either, nothing more is read, and every line is destroyed whole before its words are even
/// split (fail closed). What the caps still allow is slow, measured in release builds: a pool
/// member list of 249,000 words takes about 18 s, nested in further blocks about 79 s and 679 MB,
/// against about 6 s for a real-shaped paste of 240,000 lines (#551). One self IP of 240,000
/// lines each naming an undefined traffic group took 435 s before #540's final check; 11 to 23 s
/// now, by machine.
const MAX_WORDS: usize = 4 * crate::MAX_PASTE_LINES;
const MAX_STMTS: usize = crate::MAX_PASTE_LINES;

/// Where an entry's key ends, and whether the key takes one value. The key ends at the entry's
/// last literal: `traffic-group` in `net self NAME traffic-group TG`, `hostname` in
/// `sys global-settings hostname H`, `disabled` in `ltm virtual NAME disabled`. The key takes
/// one value when the object holds one: the entry sets a field of the object from what follows
/// the key (or states it, as `disabled` does), or gives the object an edge with a bound of one
/// at the object's end (a self IP's one traffic group, its unit's one VLAN). A pool's members do
/// not: each names a node of its own, and a pool has many.
fn key_of(entry: &crate::dict::Entry) -> Option<(usize, bool)> {
    use crate::dict::{EdgeTarget, PathSeg, ValueSpec};
    let at = entry
        .path
        .iter()
        .rposition(|seg| matches!(seg, PathSeg::Literal(_)))?;
    let after = |name: &str| entry.capture_pos(name).is_some_and(|p| p > at);
    // The nodes what follows the key names, and the nodes they own (a member's unit); the rest
    // are the object's.
    let value_node = |i: usize| {
        let mut at = Some(i);
        for _ in 0..entry.nodes.len() {
            let Some(n) = at.and_then(|i| entry.nodes.get(i)) else {
                return false;
            };
            if n.key.iter().flatten().any(|name| after(name)) {
                return true;
            }
            at = n.owner;
        }
        false
    };
    let field = entry.nodes.iter().enumerate().any(|(i, n)| {
        !value_node(i)
            && n.fields.iter().any(|f| match &f.value {
                ValueSpec::From { from, .. }
                | ValueSpec::NextHopFrom { from }
                | ValueSpec::AddressPrefix { from } => after(from),
                ValueSpec::ConstEnum { .. }
                | ValueSpec::ConstBool { .. }
                | ValueSpec::NextHopConst { .. } => true,
                _ => false,
            })
    });
    let edge = entry.edges.iter().any(|e| {
        let out_one = e.kind.out_bound_l0().max == Some(1);
        let in_one = e.kind.in_bound_l0().max == Some(1);
        match &e.to {
            EdgeTarget::Node(to) => {
                (out_one && !value_node(e.from)) || (in_one && !value_node(*to))
            }
            _ => out_one && !value_node(e.from),
        }
    });
    Some((at, field || edge))
}

/// The paths of the BIG-IP entries whose key takes one value, as the dictionary writes them
/// (`$` before a capture), for the generated tests to write each key twice.
#[doc(hidden)]
pub fn one_value_paths(dict: &Dictionary) -> Vec<Vec<String>> {
    use crate::dict::PathSeg;
    (0..)
        .map_while(|i| dict.entry(i))
        .filter(|e| e.id.starts_with("bigip/") && e.secret.is_none())
        .filter(|e| key_of(e).is_some_and(|(_, one)| one))
        .map(|e| {
            e.path
                .iter()
                .map(|seg| match seg {
                    PathSeg::Literal(l) => l.clone(),
                    PathSeg::Capture(c) => format!("${}", c.trim_start_matches('$')),
                })
                .collect()
        })
        .collect()
}

/// How many words from where a key may start [`said_again`] compares (#560): no one-value key
/// the dictionary reads is longer, and a test pins that.
pub const WRAPPED_WORDS: usize = 8;

/// Paths as a tree of words, each prefix one node: a path of any length is walked in steps
/// linear in its words, never copied as each of its prefixes (#566's round 1).
#[derive(Default)]
struct Prefixes<'a> {
    kids: BTreeMap<(u32, &'a str), u32>,
    next: u32,
}

impl<'a> Prefixes<'a> {
    /// The node one word below `at` (the root is 0).
    fn step(&mut self, at: u32, word: &'a str) -> u32 {
        let next = &mut self.next;
        *self.kids.entry((at, word)).or_insert_with(|| {
            *next += 1;
            *next
        })
    }

    fn walk(&mut self, from: u32, words: &[&'a str], mut each: impl FnMut(u32)) -> u32 {
        let mut at = from;
        for w in words {
            at = self.step(at, w);
            each(at);
        }
        at
    }
}

/// The statements that give a one-value key a value again: an earlier statement of the same
/// object already said the object's words and the key, on an earlier line or the same one,
/// first on it or after other words (`address 10.0.0.3/24 traffic-group …`), whatever it said
/// after them (`traffic-group`, `traffic-group { }`, `traffic-group ""`, `traffic-group
/// traffic-group-local-only`, a quoted or non-ASCII name), and whether or not anything read it.
/// An earlier line destroyed as a long line's wrapped rest counts the same way (#560). Words
/// are compared as [`unquoted`] reads them, so `net self "/Common/f"` and `net self /Common/f`
/// are one object.
fn said_again(
    out: &Out,
    matches: &[crate::dict::Match],
    dict: &Dictionary,
    original: usize,
) -> BTreeSet<usize> {
    let mut tree = Prefixes::default();
    // What a statement said, and the first line a wrapped line said it on.
    let mut said: BTreeSet<u32> = BTreeSet::new();
    let mut wrapped: BTreeMap<u32, u32> = BTreeMap::new();
    let mut ctx_at: Vec<u32> = Vec::with_capacity(out.wrapped_ctx.len());
    for (_, ctx) in &out.wrapped_ctx {
        let words: Vec<&str> = ctx.iter().map(String::as_str).collect();
        ctx_at.push(tree.walk(0, &words, |_| {}));
    }
    for (ctx, words, line) in &out.wrapped {
        let Some(&obj) = ctx_at.get(*ctx) else {
            continue;
        };
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        for i in 0..words.len() {
            let run = words
                .get(i..(i + WRAPPED_WORDS).min(words.len()))
                .unwrap_or(&[]);
            tree.walk(obj, run, |n| {
                wrapped.entry(n).or_insert(*line);
            });
        }
    }
    let mut again = BTreeSet::new();
    let mut nodes: Vec<u32> = Vec::new();
    for (at, stmt) in out.stmts.iter().enumerate().take(original) {
        let words: Vec<&str> = stmt
            .path
            .iter()
            .map(|idx| unquoted(crate::shape::seg_text(&out.tree, *idx)))
            .collect();
        let line = stmt.line.0;
        nodes.clear();
        tree.walk(0, &words, |n| nodes.push(n));
        let key = matches
            .get(at)
            .and_then(|m| m.entry)
            .and_then(|e| dict.entry(e))
            .and_then(key_of);
        if let Some((k, true)) = key {
            if nodes
                .get(k)
                .is_some_and(|n| said.contains(n) || wrapped.get(n).is_some_and(|l| *l < line))
            {
                again.insert(at);
            }
        }
        said.extend(nodes.iter().copied());
        // A key said after other words of the statement: each later word may begin one.
        let obj = out.obj_len.get(at).map_or(usize::MAX, |o| *o as usize);
        if obj < words.len() {
            let base = obj
                .checked_sub(1)
                .and_then(|i| nodes.get(i))
                .copied()
                .unwrap_or(0);
            for i in obj + 1..words.len() {
                let run = words
                    .get(i..(i + WRAPPED_WORDS).min(words.len()))
                    .unwrap_or(&[]);
                tree.walk(base, run, |n| {
                    said.insert(n);
                });
            }
        }
    }
    again
}

/// A word as [`segs_of`] reads it unquoted: without double quotes round it, and with `/Common/`
/// left off. A quoted word keeps its partition there, so `"/Common/f"` and `/Common/f` are only
/// compared as one name through this.
fn unquoted(word: &str) -> &str {
    let bare = word
        .strip_prefix('"')
        .and_then(|w| w.strip_suffix('"'))
        .unwrap_or(word);
    match bare.strip_prefix("/Common/") {
        Some(rest) if !rest.is_empty() => rest,
        _ => bare,
    }
}

/// Whether a word is a BIG-IP interface name in its real shape: `1.1` (a port's slot and
/// number, as the synthetic sample prints them) or `mgmt`.
fn interface_shaped(name: &str) -> bool {
    name == "mgmt"
        || name.split_once('.').is_some_and(|(a, b)| {
            [a, b]
                .iter()
                .all(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|c| c.is_ascii_digit()))
        })
}

/// The captures an entry reads as free text, and those no field types (a node's key alone, or a
/// pool named by an edge): `(text, untyped)`, capture names without their `$` (#524's ninth and
/// tenth rounds).
fn untyped_captures(entry: &crate::dict::Entry) -> (bool, Vec<String>) {
    use crate::dict::{NatActionSpec, ValueSpec, ValueTy};
    let bare = |n: &str| n.trim_start_matches('$').to_owned();
    let mut typed: BTreeSet<String> = BTreeSet::new();
    let mut text = false;
    let fields = entry
        .nodes
        .iter()
        .flat_map(|n| n.fields.iter())
        .chain(entry.edges.iter().flat_map(|e| e.fields.iter()));
    for f in fields {
        match &f.value {
            ValueSpec::From {
                ty: ValueTy::Text, ..
            } => text = true,
            ValueSpec::From { from, .. }
            | ValueSpec::AppendFrom { from, .. }
            | ValueSpec::AddressPrefix { from }
            | ValueSpec::NextHopFrom { from }
            | ValueSpec::AppendScalar { from, .. }
            | ValueSpec::NatScope { from, .. }
            | ValueSpec::NatAction {
                action: NatActionSpec::Pool { from } | NatActionSpec::Static { from },
            } => {
                typed.insert(bare(from));
            }
            ValueSpec::ZonePair { from, to } => {
                typed.insert(bare(from));
                typed.insert(bare(to));
            }
            ValueSpec::InterfaceAddressParts { addr, len } => {
                typed.insert(bare(addr));
                typed.insert(bare(len));
            }
            _ => {}
        }
    }
    let untyped = entry
        .path
        .iter()
        .filter_map(|seg| match seg {
            crate::dict::PathSeg::Capture(n) if !typed.contains(&bare(n)) => Some(n.clone()),
            _ => None,
        })
        .collect();
    (text, untyped)
}

/// #524's eighth round: the F5 gate keeps only what the reader positively understands. A
/// statement is kept when a dictionary entry that names no secret matched it; it binds alone with
/// every value read as its type (an address, a name, a number, an enum) and no capture read as
/// free text, and every capture no field types reads as a name; none of its words is quoted or
/// runs over a line break; a VLAN member is an interface in its real shape or a trunk the paste
/// defines; neither generic credential check fires on its words; and, bound with the rest, it
/// asserts nothing an earlier statement set otherwise (ninth and tenth rounds). Every other byte
/// of the paste is destroyed: unknown objects and keys, free text, comments, prompts, and what the
/// reader already destroyed. The words a kept statement was read from stay, with the braces,
/// spaces and the `/Common/` or `:` between them; the rest of each line is destroyed in runs.
/// Statements that are not kept bind nothing. Returns the matches the gate and the binder read,
/// and the kept spans.
fn allowlist(
    out: &mut Out,
    capture: &str,
    lines: &[frame::LogicalLine],
    dict: &Dictionary,
    line_count: usize,
) -> (Vec<crate::dict::Match>, Vec<(u32, u32)>) {
    let mut matches = dict.match_statements(&out.tree, &out.stmts);
    let forced: BTreeSet<usize> = out.forced.iter().map(|(at, _)| *at).collect();
    let mut scratch: Vec<Outcome> = (0..line_count)
        .map(|_| Outcome::new(LineOutcome::Unmapped { known_prefix: 0 }))
        .collect();
    let original = out.stmts.len();
    // Trunks this paste defines (`net trunk NAME { … }`): a VLAN may list one as a member.
    let trunks: BTreeSet<String> = out
        .stmts
        .iter()
        .filter_map(|st| {
            let seg = |i: usize| {
                st.path
                    .get(i)
                    .map(|idx| crate::shape::seg_text(&out.tree, *idx))
            };
            (seg(0) == Some("net") && seg(1) == Some("trunk"))
                .then(|| seg(2).map(str::to_owned))
                .flatten()
        })
        .collect();
    let mut kept: Vec<(u32, u32)> = Vec::new();
    let mut keep: BTreeSet<usize> = BTreeSet::new();
    // Every statement a non-secret entry reads, kept or not: one not kept still holds its place
    // against a bound of one.
    let mut claims: Vec<usize> = Vec::new();
    for at in 0..original {
        let (Some(stmt), Some(m)) = (out.stmts.get(at), matches.get(at).copied()) else {
            continue;
        };
        if forced.contains(&at) {
            continue;
        }
        let Some(entry) = m.entry.and_then(|e| dict.entry(e)) else {
            continue;
        };
        if entry.secret.is_some() || (entry.nodes.is_empty() && entry.edges.is_empty()) {
            continue;
        }
        claims.push(at);
        // #524's ninth round: free text is never kept from a BIG-IP paste, whatever a dictionary
        // later adds, because no check can tell a note from a password written in one.
        // A capture no field types is a name only: it must read as one (printable ASCII, no
        // space), or the statement is not kept (#524's tenth round).
        let (text, untyped) = untyped_captures(entry);
        if text {
            continue;
        }
        let names = untyped.iter().all(|n| {
            entry
                .capture_pos(n)
                .and_then(|pos| stmt.tokens.get(pos))
                .is_some_and(|t| {
                    <fathom_ir::scalar::Identifier as fathom_ir::scalar::Scalar>::parse(
                        frame::slice(capture, t.span),
                    )
                    .is_ok()
                })
        });
        if !names {
            continue;
        }
        // A VLAN's member is an interface in its real shape (`1.1`, `mgmt`) or a trunk this
        // paste defines; any other word there was written by hand and is not kept (#524's
        // tenth round: `interfaces {` then `password \` then a secret read as a member).
        let members = entry
            .path
            .windows(2)
            .enumerate()
            .all(|(at, pair)| match pair {
                [crate::dict::PathSeg::Literal(l), crate::dict::PathSeg::Capture(_)]
                    if l == "interfaces" =>
                {
                    stmt.path
                        .get(at + 1)
                        .map(|idx| crate::shape::seg_text(&out.tree, *idx))
                        .is_some_and(|name| interface_shaped(name) || trunks.contains(name))
                }
                _ => true,
            });
        if !members {
            continue;
        }
        // #539's check: a route domain's id, and the id after an address's `%`, only as a
        // number; and a `%` only joined to its address (`10.1.20.2%2/24`), never a word apart.
        let tok = |name: &str| {
            entry
                .capture_pos(name)
                .and_then(|pos| stmt.tokens.get(pos))
                .map(|t| (t.span, frame::slice(capture, t.span)))
        };
        let numbered = ["$id", "$rd", "$u", "id", "rd", "u"]
            .iter()
            .all(|n| tok(n).is_none_or(|(_, t)| t.parse::<u16>().is_ok()));
        if !numbered {
            continue;
        }
        // `auto-failback-enabled` reads `enabled` or `disabled`, and nothing else (the security
        // round on #540: under traffic-group-local-only its value was a bare capture).
        let on_off = ["$onoff", "onoff"]
            .iter()
            .filter_map(|n| tok(n))
            .all(|(_, t)| matches!(t, "enabled" | "disabled"));
        if !on_off {
            continue;
        }
        let pct = entry
            .path
            .iter()
            .position(|seg| matches!(seg, crate::dict::PathSeg::Literal(l) if l == "%"));
        if let Some(at) = pct {
            let span = |i: usize| stmt.tokens.get(i).map(|t| t.span);
            let joined = match (at.checked_sub(1).and_then(span), span(at), span(at + 1)) {
                (Some(a), Some(p), Some(r)) => {
                    let from = a.start.min(p.start).min(r.start);
                    let to = a.end.max(p.end).max(r.end);
                    !frame::slice(
                        capture,
                        ByteSpan {
                            start: from,
                            end: to,
                        },
                    )
                    .contains(char::is_whitespace)
                }
                _ => false,
            };
            if !joined {
                continue;
            }
        }
        // Nor a quoted word, nor one that runs over a line break: a quoted word is free text, and
        // one whose quote does not close where it opened holds text the checks never see whole.
        // An object whose name is quoted is lost whole by this (#524's ninth round).
        let quote_at = |at: u32| capture.as_bytes().get(at as usize) == Some(&b'"');
        let whole = stmt.tokens.iter().take(m.consumed).all(|t| {
            let text = frame::slice(capture, t.span);
            t.kind != crate::lex::TokenKind::Quoted
                && text.len() <= MAX_NAME
                && !text.contains(['\n', '\r', '"'])
                && !quote_at(t.span.end)
                && !t.span.start.checked_sub(1).is_some_and(quote_at)
        });
        if !whole {
            continue;
        }
        // Bound alone, every value read as its type.
        let slot = stmt.line.0 as usize;
        let _ = crate::bind::bind_keep_first(
            &out.tree,
            std::slice::from_ref(stmt),
            &[m],
            dict,
            &mut scratch,
            &mut BTreeSet::new(),
        );
        // A statement that says more than its entry models (`1.2 { tagged }`) binds what the
        // entry reads and leaves the rest: that rest is not kept.
        let longer = m.consumed < stmt.path.len();
        let bound = scratch.get(slot).is_some_and(|o| {
            o.diags.is_empty()
                && match o.outcome {
                    LineOutcome::Bound { .. } => true,
                    LineOutcome::Unmapped { .. } => longer,
                    _ => false,
                }
        });
        if let Some(o) = scratch.get_mut(slot) {
            *o = Outcome::new(LineOutcome::Unmapped { known_prefix: 0 });
        }
        if !bound {
            continue;
        }
        let words: Vec<&str> = stmt
            .path
            .iter()
            .map(|idx| crate::shape::seg_text(&out.tree, *idx))
            .collect();
        let text = words.join(" ");
        if redact::looks_like_credential(&text) || redact::looks_like_credential_bare(&text) {
            continue;
        }
        keep.insert(at);
    }
    // A `%ID` is kept only when a kept `net route-domain NAME { id ID }` defines that id: the
    // instance then has the block's name, and no word from anywhere else names a table.
    let entry_of = |at: &usize| {
        matches
            .get(*at)
            .and_then(|m| m.entry)
            .and_then(|e| dict.entry(e))
    };
    let token_of = |at: &usize, name: &str| {
        let entry = entry_of(at)?;
        let pos = entry.capture_pos(name)?;
        out.stmts
            .get(*at)
            .and_then(|st| st.tokens.get(pos))
            .map(|t| frame::slice(capture, t.span).to_owned())
    };
    let defined: BTreeSet<String> = keep
        .iter()
        .filter(|at| entry_of(at).is_some_and(|e| e.id == "bigip/route-domain.id"))
        .filter_map(|at| token_of(at, "$id").or_else(|| token_of(at, "id")))
        .collect();
    keep.retain(|at| {
        let in_domain = entry_of(at).is_some_and(|e| {
            e.path
                .iter()
                .any(|seg| matches!(seg, crate::dict::PathSeg::Literal(l) if l == "%"))
        });
        !in_domain
            || token_of(at, "$rd")
                .or_else(|| token_of(at, "rd"))
                .is_some_and(|id| defined.contains(&id))
    });
    // Bound together, a statement that asserts what an earlier one already did with another value
    // (a second `hostname`, a second `tag`) is diagnosed, and the first value stands: the later
    // one is not kept, since nothing of the design reads it (#524's ninth round).
    let together: Vec<usize> = keep.iter().copied().collect();
    let stmts: Vec<Stmt> = together
        .iter()
        .filter_map(|at| out.stmts.get(*at).cloned())
        .collect();
    let picked: Vec<crate::dict::Match> = together
        .iter()
        .filter_map(|at| matches.get(*at).copied())
        .collect();
    let mut joint: Vec<Outcome> = (0..line_count)
        .map(|_| Outcome::new(LineOutcome::Unmapped { known_prefix: 0 }))
        .collect();
    let mut unread: BTreeSet<u32> = BTreeSet::new();
    let (_, used_together) = crate::bind::bind_keep_first_used(
        &out.tree,
        &stmts,
        &picked,
        dict,
        &mut joint,
        &mut unread,
    );
    // #540's final check: a line is kept only when the binder used it, and the rule is that way
    // round so that no shape is missed. Bound together with every statement a non-secret entry
    // reads, kept or not, a statement must still have made a node, a field its node did not
    // have, or an edge written or kept pending. A line past a bound, one that repeats or
    // contradicts an earlier one (`hostname "a.b"` then `hostname S3cretPw99`), and one an
    // earlier statement shadows writes nothing there, so it is destroyed whole.
    let claimed: Vec<Stmt> = claims
        .iter()
        .filter_map(|at| out.stmts.get(*at).cloned())
        .collect();
    let claimed_matches: Vec<crate::dict::Match> = claims
        .iter()
        .filter_map(|at| matches.get(*at).copied())
        .collect();
    let mut shadow: Vec<Outcome> = (0..line_count)
        .map(|_| Outcome::new(LineOutcome::Unmapped { known_prefix: 0 }))
        .collect();
    let (_, used_claimed) = crate::bind::bind_keep_first_used(
        &out.tree,
        &claimed,
        &claimed_matches,
        dict,
        &mut shadow,
        &mut unread,
    );
    let used: BTreeSet<usize> = used_claimed
        .iter()
        .filter_map(|i| claims.get(*i).copied())
        .filter(|at| {
            together
                .binary_search(at)
                .is_ok_and(|i| used_together.contains(&i))
        })
        .collect();
    // A key that takes one value, said again on a later line of the same object, is destroyed
    // whatever the first said: a first line that wrote nothing (`traffic-group` with no value,
    // `""`, `{ }`, a quoted or non-ASCII name, or the device's own `traffic-group-local-only`)
    // does not make the second the first. tmsh prints each such key once per object.
    let again = said_again(out, &matches, dict, original);
    keep.retain(|at| used.contains(at) && !again.contains(at));
    keep.retain(|at| {
        out.stmts
            .get(*at)
            .and_then(|s| joint.get(s.line.0 as usize).map(|o| (s, o)))
            .is_some_and(|(s, o)| {
                // A line bind left unread together, other than for being longer than its entry,
                // is not kept.
                // A line bind left unread for an edge past its bound (a second traffic group
                // naming one the paste never defines) is destroyed whole, what its entry read
                // included (the security round on #540: `traffic-group S3cretPw99 x` kept the
                // name and destroyed only `x`).
                let longer = matches.get(*at).is_some_and(|m| m.consumed < s.path.len());
                o.diags.is_empty()
                    && shadow
                        .get(s.line.0 as usize)
                        .is_some_and(|o| o.diags.is_empty())
                    && !unread.contains(&s.line.0)
                    && (longer || !matches!(o.outcome, LineOutcome::Unmapped { .. }))
            })
    });
    for (at, m) in matches.iter().enumerate().take(original) {
        if let Some(stmt) = out.stmts.get(at).filter(|_| keep.contains(&at)) {
            kept.extend(
                stmt.tokens
                    .iter()
                    .take(m.consumed)
                    .map(|t| (t.span.start, t.span.end)),
            );
        }
    }
    // What another edit already destroys under its own label (a credential the dictionary names,
    // or a run the reader forced) is left to that edit, so the manifest still says what it was;
    // the runs below are cut around it.
    let mut taken = kept.clone();
    for (at, pos) in &out.forced {
        if let Some(t) = out.stmts.get(*at).and_then(|s| s.tokens.get(*pos)) {
            taken.push((t.span.start, t.span.end));
        }
    }
    for (stmt, m) in out.stmts.iter().zip(&matches).take(original) {
        let secret = m
            .entry
            .and_then(|e| dict.entry(e))
            .filter(|e| e.secret.is_some())
            .and_then(|e| e.secret_pos());
        if let Some(t) = secret.and_then(|p| stmt.tokens.get(p)) {
            taken.push((t.span.start, t.span.end));
        }
    }
    kept.sort_unstable();
    kept.dedup();
    taken.sort_unstable();
    // What stays between two kept words, or at a line's ends: space, braces and quotes, and the
    // `/Common/` a name was read without or the `:` between an address and its port.
    let starts: BTreeSet<u32> = kept.iter().map(|(s, _)| *s).collect();
    let ends: BTreeSet<u32> = kept.iter().map(|(_, e)| *e).collect();
    let is_kept = |at: u32, end: bool| {
        if end {
            ends.contains(&at)
        } else {
            starts.contains(&at)
        }
    };
    // Space, braces and quotes stay anywhere; the `/Common/` a name was read without stays just
    // before that name, and the `:` or `.` between an address and its port just between them.
    let filler = |text: &str, gap: ByteSpan| {
        let edge = |c: char| c.is_whitespace() || matches!(c, '{' | '}' | '"');
        let after = is_kept(gap.end, false);
        let before = is_kept(gap.start, true);
        text.trim_matches(edge).is_empty()
            || (after && text.trim_start_matches(edge) == "/Common/")
            || (after && before && matches!(text, ":" | "."))
    };
    let mut cut: Vec<(ByteSpan, LineOrdinal)> = Vec::new();
    for line in lines {
        for piece in &line.pieces {
            let mut at = piece.start;
            let mut gaps: Vec<ByteSpan> = Vec::new();
            // Spans lie within their line, so only the one before this piece can reach into it.
            let from = taken
                .partition_point(|(start, _)| *start < piece.start)
                .saturating_sub(1);
            for (start, end) in taken.get(from..).unwrap_or_default() {
                if *end <= piece.start {
                    continue;
                }
                if *start >= piece.end {
                    break;
                }
                if *start > at {
                    gaps.push(ByteSpan {
                        start: at,
                        end: *start,
                    });
                }
                at = at.max(*end);
            }
            if at < piece.end {
                gaps.push(ByteSpan {
                    start: at,
                    end: piece.end,
                });
            }
            for gap in gaps {
                let text = frame::slice(capture, gap);
                if filler(text, gap) {
                    continue;
                }
                // The run from its first byte that is not space or a brace to its last.
                let edge = |c: char| c.is_whitespace() || matches!(c, '{' | '}');
                let lead = text.len() - text.trim_start_matches(edge).len();
                let core = text.trim_matches(edge);
                if core.is_empty() {
                    continue;
                }
                let span = ByteSpan {
                    start: gap.start + lead as u32,
                    end: gap.start + (lead + core.len()) as u32,
                };
                cut.push((span, line.ordinal));
            }
        }
    }
    for (span, line) in cut {
        out.destroy_part(capture, span, line);
    }
    let mut matches_all = dict.match_statements(&out.tree, &out.stmts);
    // Only a kept statement binds: the rest of what was read, and every destroyed run, is
    // left unmatched.
    for (at, m) in matches_all.iter_mut().enumerate() {
        // A credential's own entry stays, so its edit carries the entry's label; such an entry
        // binds nothing.
        let secret = m
            .entry
            .and_then(|e| dict.entry(e))
            .is_some_and(|e| e.secret.is_some() && e.nodes.is_empty() && e.edges.is_empty());
        if !keep.contains(&at) && !secret {
            m.entry = None;
        }
    }
    matches = matches_all;
    (matches, kept)
}

/// Every word that names a credential to the BIG-IP reader: the dictionary's own
/// ([`Dictionary::secret_keywords`]) and those whose value [`value_from`] destroys.
fn credential_keys(dict: &Dictionary) -> BTreeSet<String> {
    let mut keys = dict.secret_keywords();
    for k in [
        "value",
        "header-insert",
        "include",
        "user-defined",
        "args",
        "send",
        "recv",
        "recv-disable",
        "expression",
        "message",
        "location",
        "query-string",
        "values",
        "data",
    ] {
        keys.insert(k.to_owned());
    }
    keys
}

/// Whether a terminal's wrap of `long` put a credential's word across the break (`proxy-ca-p`
/// then `assphrase S`), or ended the line on the word with its value on `next`
/// (`preshared-key-encrypted` then the key). Either way `next` is the rest of a credential.
fn wrapped_key(long: &str, next: &str, keys: &BTreeSet<String>) -> bool {
    let last = long.split_whitespace().last().unwrap_or_default();
    let first = next.split_whitespace().next().unwrap_or_default();
    let named = |w: &str| keys.contains(w) || redact::names_a_secret(w);
    named(last) || (!long.ends_with(char::is_whitespace) && named(&format!("{last}{first}")))
}

/// A line's words, read from the quote state the line before left. Outside a quote, every word;
/// inside one, what the line holds up to the quote's close is one quoted word, and only what
/// follows the close is read as words. A quote that does not close on the line is the whole
/// line's.
fn line_words(capture: &str, span: ByteSpan, quoted: bool) -> Vec<Word> {
    let mut ws = Vec::new();
    line_word_spans(capture, span, quoted, |mut w| {
        w.text = frame::slice(capture, w.span).to_owned();
        ws.push(w);
    });
    ws
}

/// [`line_words`]' scan, each word in turn with its text left empty: what the word caps count,
/// so the count is always the words the reader goes on to split.
fn line_word_spans(capture: &str, span: ByteSpan, quoted: bool, mut each: impl FnMut(Word)) {
    if !quoted {
        word_spans(capture, span, true, &mut each);
        return;
    }
    let text = frame::slice(capture, span);
    let sc = scan(true, text);
    let end = sc.close.map_or(span.end, |at| span.start + at as u32);
    each(Word {
        span: ByteSpan {
            start: span.start,
            end,
        },
        raw: span.start,
        text: String::new(),
        quoted: true,
    });
    if sc.close.is_some() && end < span.end {
        word_spans(
            capture,
            ByteSpan {
                start: end + 1,
                end: span.end,
            },
            true,
            &mut each,
        );
    }
}

/// Whether a run opens a script object.
fn is_script(run: &[Word]) -> bool {
    SCRIPT_OBJECTS.iter().any(|obj| {
        obj.len() < run.len()
            && obj
                .iter()
                .zip(run)
                .all(|(want, w)| !w.quoted && w.text == *want)
    })
}

/// The whole read: tmsh `list` output in, an [`IngestOutput`] out, identical in shape to what
/// [`crate::ingest`] returns for a `set`-form paste.
pub fn ingest_bigip(paste: &[u8], dict: &Dictionary) -> Result<IngestOutput, IngestRefusal> {
    read(paste, dict, true)
}

/// [`ingest_bigip`], with the gate's line sweep left out when `sweep` is false: what the
/// reader and the dictionary destroy on their own, for the tests that guard each entry.
fn read(paste: &[u8], dict: &Dictionary, sweep: bool) -> Result<IngestOutput, IngestRefusal> {
    let framed = frame::frame(paste)?;
    let mut capture = framed.capture;
    let lines = logical_lines(&capture);

    let mut out = Out {
        tree: StmtTree {
            arena: Vec::new(),
            roots: Vec::new(),
            segs: Vec::new(),
        },
        intern: BTreeMap::new(),
        stmts: Vec::new(),
        wrapped: Vec::new(),
        wrapped_ctx: Vec::new(),
        obj_len: Vec::new(),
        forced: Vec::new(),
    };
    let mut outcomes: Vec<Outcome> = Vec::new();
    let unshaped: Vec<UnshapedLine> = Vec::new();
    let mut noise: Vec<UnshapedLine> = Vec::new();
    let mut blocks: Vec<Block> = Vec::new();
    // Inside a block read whole (a script, or a block whose opening line held a credential):
    // how many braces deep, its own included.
    let mut whole_depth: i64 = 0;
    // Whether that block is a script, whose braces follow TCL's rule, and otherwise whether a
    // quote is open in it.
    let mut whole_tcl = true;
    let mut whole_quote = false;
    // Inside a quoted value that runs on past its line (a `banner-text "…`), and whether it
    // followed a credential keyword.
    let mut in_quote: Option<bool> = None;
    // As `blockcfg.rs`: the last line held a credential and was long enough to have been wrapped.
    let mut may_continue = false;
    let mut long_line: Option<String> = None;
    let mut scheme_at_end: Option<&'static str> = None;
    // Inside an object whose quotes a line left unsettled ([`quote_unsettled`]): every line is
    // destroyed until the object's own close at its margin, or a module line at that margin.
    let mut unsettled: Option<usize> = None;
    // The last line that was not blank, and whether it began such a stretch as a whole one-line
    // object (`ltm monitor http m { description "C:\dir\" … }`).
    let mut last_text = String::new();
    let mut one_liner_began = false;
    // A stretch begun inside a quote opened plainly, with no `\"` on its line: whether that
    // quote is open, tracked exactly, and whether the last line was a lone `}` read outside it.
    let mut plain_quote: Option<Plain> = None;
    let mut closed_outside = false;
    // The margin of the last line read at the top level: the object it opens closes there.
    let mut margin = 0usize;
    // Every word that names a credential here, for a wrap that splits one (#524's seventh round).
    let keys = credential_keys(dict);
    // Words seen so far, for [`MAX_WORDS`].
    let mut words_seen = 0usize;
    // Whether a cap was reached: it latches, because a line skipped unread leaves its braces and
    // quotes untracked, so nothing after it can be read with certainty (the security round on
    // #540: a line over the statement cap, then shorter lines read again, kept a secret).
    let mut capped = false;

    for line in &lines {
        let span = line
            .pieces
            .first()
            .copied()
            .unwrap_or(ByteSpan { start: 0, end: 0 });
        if line.class == LineClass::Blank {
            may_continue = false;
            long_line = None;
            outcomes.push(Outcome::new(LineOutcome::Blank));
            continue;
        }
        // The line's words, from the state the line before left (#524's seventh round): a line
        // that begins inside a quote is that quote's to its close, and only what follows the
        // close is words. One tracker, [`scan`], says where the close is; the tokenizer never
        // guesses it from the line's start.
        let began_in_quote = !(whole_depth > 0 && whole_tcl)
            && (in_quote.is_some() || (whole_depth > 0 && whole_quote));
        // A line gives at most a statement a word. The words are counted by the very scan that
        // splits them ([`line_word_spans`]), with nothing allocated, before a huge line is split
        // (the security round on #540: a count of its own missed control characters, NBSP and
        // VT, then glued quotes, `""""…` and `"a"b`).
        let mut n = 0usize;
        line_word_spans(&capture, span, began_in_quote, |_| n += 1);
        words_seen = words_seen.saturating_add(n);
        capped |= words_seen > MAX_WORDS || out.stmts.len().saturating_add(n) > MAX_STMTS;
        if capped {
            if sweep {
                noise.push(UnshapedLine {
                    line: line.ordinal,
                    span,
                    tokens: vec![bare(span)],
                });
            }
            out.destroy(&capture, span, line.ordinal);
            outcomes.push(Outcome::new(LineOutcome::Unmapped { known_prefix: 0 }));
            continue;
        }
        let ws = line_words(&capture, span, began_in_quote);
        // Every line goes to the sweep, read or not.
        if sweep {
            noise.push(UnshapedLine {
                line: line.ordinal,
                span,
                tokens: if ws.is_empty() {
                    vec![bare(span)]
                } else {
                    ws.iter().map(|w| bare(w.span)).collect()
                },
            });
        }
        let ws = strip_bullets(ws);
        let raw_text = frame::slice(&capture, span).trim_end().to_owned();
        let text = raw_text.trim_start().to_owned();
        // A line that ends in `Basic` or `Bearer`: its credentials may start the next line.
        let scheme_before = std::mem::replace(&mut scheme_at_end, ends_in_scheme(&text));
        let indent = raw_text.len() - text.len();
        let unmapped = || Outcome::new(LineOutcome::Unmapped { known_prefix: 0 });
        let last = std::mem::replace(&mut last_text, text.clone());
        let after_one_liner = std::mem::take(&mut one_liner_began);
        let after_close = std::mem::take(&mut closed_outside);
        if let Some(at) = unsettled {
            // Quote state that cannot be settled fails closed (#524's third round, R3-2): every
            // line is destroyed whole, names too, because any of them may be inside a quoted
            // value. The stretch ends only at a module line at the object's margin right after a
            // lone `}`. Where it began inside a quote opened plainly, that quote is tracked
            // exactly, and only a `}` read once it has closed counts: nothing inside it ends the
            // stretch (#524's final check). Where it began on a line holding `\"`, no reading
            // tells where any quote is, so a lone `}` counts wherever it is, or the one-line
            // object that began the stretch does. A quoted value holds a `}` (R4-3) and
            // module-shaped lines (B1) as easily as an object does, so this heuristic leaves an
            // accepted residual: a value that runs on, opened on a line holding `\"`, then holds a
            // lone `}` followed by a module line at the margin, and what follows that is read
            // (#525).
            let closed = match plain_quote {
                Some(state) => state == Plain::Closed && after_close,
                None => last == "}" || after_one_liner,
            };
            // #524's eighth round: after a state that is not certain, nothing more is read, to the
            // end of the paste. The stretch still tracks its quote (the tests read that), but it
            // never ends.
            let _ = (closed, at);
            let ends = false;
            if let Some(state) = plain_quote.as_mut().filter(|_| !ends) {
                // Every line the stretch goes on through moves the tracker, a lone `}` read
                // outside the quote included (#524's last check, A).
                closed_outside = *state == Plain::Closed && text == "}";
                *state = state.after(&text);
            }
            if ends {
                unsettled = None;
                plain_quote = None;
                blocks.clear();
                in_quote = None;
                whole_depth = 0;
                may_continue = false;
                long_line = None;
            } else {
                out.destroy(&capture, span, line.ordinal);
                outcomes.push(unmapped());
                continue;
            }
        }
        if blocks.is_empty() && whole_depth == 0 && in_quote.is_none() {
            margin = indent;
        }
        // The one scan of this line's quotes and braces, from the state the line before left
        // (#524's sixth round): every branch below reads it, and none counts on its own. A
        // script's lines follow TCL's rule instead, and are destroyed whole whatever it says.
        let tcl = whole_depth > 0 && whole_tcl;
        let began_quoted = !tcl && (in_quote.is_some() || (whole_depth > 0 && whole_quote));
        let sc = scan(began_quoted, &text);
        // Where the state is not certain (a `\"`, or a quote in the middle of a word, which
        // tmsh never opens a value with), everything is held to the end of the object.
        if !tcl && sc.unsure {
            one_liner_began = blocks.is_empty()
                && whole_depth == 0
                && in_quote.is_none()
                && names_object(&ws)
                && text.ends_with('}');
            out.destroy(&capture, span, line.ordinal);
            unsettled = Some(margin);
            // A quote in the middle of a word holds the stretch to the end of the paste, as it
            // does inside one; only a line holding `\"` gets the `}` heuristic (#524's re-check
            // at 0c18fea8).
            plain_quote = (!quote_unsettled(&text)).then_some(Plain::Held);
            whole_depth = 0;
            in_quote = None;
            outcomes.push(unmapped());
            continue;
        }
        // A wrapped rest of a long credential line is looked for only outside a quote: inside
        // one, the quote's own rule reads the line (a value that follows a credential is
        // destroyed to its close).
        // A line at the margin inside a block, after one long enough to have been wrapped, is
        // that line's rest: tmsh indents every line inside a block (#524's seventh round). A
        // wrap can split any word, a block's name as easily as a credential's, so the rest is
        // destroyed and its braces read as the line's.
        let wrapped_rest =
            !began_quoted && indent == 0 && !blocks.is_empty() && long_line.is_some();
        let split = !began_quoted
            && long_line.take().is_some_and(|long| {
                joined_secret(&long, &text) || wrapped_key(&long, &text, &keys)
            });
        let continues =
            (std::mem::take(&mut may_continue) && !began_quoted) || split || wrapped_rest;
        long_line = (!sc.quoted && wrappable(&capture, span)).then(|| raw_text.clone());

        if whole_depth > 0 || continues {
            // A line of a block read whole, or possibly the wrapped rest of a credential:
            // destroyed whole. Its braces still count, by the one scan, so the blocks after it
            // read right.
            out.destroy(&capture, span, line.ordinal);
            if whole_depth == 0 {
                if let Some(b) = blocks.last() {
                    // Its words as the reader splits them (#566's round 1: past any `> ` or
                    // `- ` it is marked with, and at control bytes and escapes, which
                    // `split_whitespace` keeps inside a word).
                    let words: Vec<String> = ws
                        .iter()
                        .map(|w| unquoted(w.text.trim_matches(['{', '}'])).to_owned())
                        .filter(|w| !w.is_empty())
                        .collect();
                    let same = out
                        .wrapped_ctx
                        .last()
                        .is_some_and(|(at, c)| *at == b.opened && c.len() == b.ctx.len());
                    if !same {
                        let ctx = b.ctx.iter().map(|(t, _)| unquoted(t).to_owned()).collect();
                        out.wrapped_ctx.push((b.opened, ctx));
                    }
                    let at = out.wrapped_ctx.len() - 1;
                    out.wrapped.push((at, words, line.ordinal.0));
                }
            }
            if !tcl
                && !began_quoted
                && text.starts_with('#')
                && (text.contains(['{', '}', '"']) || wrappable(&capture, span))
            {
                // A `#` line whose braces may or may not count, as in a block read line by line
                // below: the rest of the object is held.
                unsettled = Some(margin);
                plain_quote = Some(if text.contains('"') {
                    Plain::Held
                } else {
                    Plain::Closed
                });
                closed_outside = false;
                whole_depth = 0;
                in_quote = None;
                outcomes.push(unmapped());
                continue;
            }
            let delta = if tcl { brace_delta(&text) } else { sc.delta };
            may_continue = !sc.quoted && wrappable(&capture, span);
            if whole_depth > 0 {
                whole_depth += delta;
                if !tcl {
                    whole_quote = sc.quoted;
                }
                if whole_depth <= 0 {
                    // It closed, and so did any blocks around it on this line; a quote still
                    // open runs on, and is a credential's, as the block was.
                    for _ in whole_depth..0 {
                        blocks.pop();
                    }
                    whole_depth = 0;
                    in_quote = (!tcl && whole_quote).then_some(true);
                    whole_quote = false;
                }
                outcomes.push(unmapped());
                continue;
            }
            if delta > 0 {
                // The object a possible continuation opens is read whole to its own close.
                whole_depth = delta;
                whole_tcl = false;
                whole_quote = sc.quoted;
                in_quote = None;
            } else {
                for _ in delta..0 {
                    blocks.pop();
                }
                // A quote it leaves open runs on, and is read as a credential's, as the line
                // was (#524's fifth round); one it closes is closed (its sixth).
                in_quote = sc.quoted.then_some(true);
            }
            outcomes.push(unmapped());
            continue;
        }

        // Inside a quote, a line is shaped as an object by its words as written, quote and all:
        // the shape decides only whether to destroy more, never what is read.
        let shaped = if began_quoted {
            strip_bullets(words(&capture, span))
        } else {
            ws.clone()
        };
        if opens_object(&raw_text, &shaped) {
            if began_quoted {
                // Inside a quoted value that runs on, a line that looks like an object is either
                // part of the value (`description "Owner notes:` then `sys ops team contact {`)
                // or a new object after a quote a paste cut off. Read neither way: destroyed (fail
                // closed; #524's second round, R2-1: reading it as a new object lost the place rules of
                // the object around it, and reading it as the value lost those of a new one).
                // Where the quote closes is unsettled too (a lone `"` line after it reopened one,
                // R4-1), so every line is destroyed to the next module line at the margin, as for
                // [`quote_unsettled`].
                out.destroy(&capture, span, line.ordinal);
                unsettled = Some(margin);
                // The quote was opened plainly (a line holding `\"` is unsettled before this), so
                // it is tracked exactly from here: open, less what this line closes.
                plain_quote = Some(Plain::Open.after(&text));
                whole_depth = 0;
                in_quote = None;
                outcomes.push(unmapped());
                continue;
            }
            if !blocks.is_empty() {
                // #524's ninth round: tmsh prints every object at depth 0, so one that opens
                // while a block is still open (`ltm profile http p {` then `net vlan v {`) is
                // inside it, or after a paste cut it off; the reader cannot tell which. Fail
                // closed, as for any state it is not certain of: nothing more is read.
                out.destroy(&capture, span, line.ordinal);
                unsettled = Some(margin);
                outcomes.push(unmapped());
                continue;
            }
            in_quote = None;
        }
        // The words this line is read from: all of them, or what follows a prompt or the
        // close of a quoted value begun on an earlier line.
        let mut from_byte = span.start;
        if let Some(secret) = in_quote {
            // A credential on a later line of a quoted value (a monitor's `send` over lines, a
            // description's `Basic YTpi`) makes the rest of the value a credential too.
            // Escape-aware: `\"` inside the value does not close it (#524's third round, R3-2).
            let close = sc.close;
            let head = close.map_or(text.as_str(), |at| text.get(..at).unwrap_or_default());
            // `Basic` or `Bearer` at the end of the line before, its credentials at the start of
            // this one (#524's second round, R2-3, and third).
            let carried = scheme_before.is_some_and(|s| auth_in(&format!("{s} {head}")).is_some());
            let secret = secret || carried || auth_in(head).is_some();
            in_quote = Some(secret);
            match close {
                None => {
                    if secret {
                        out.destroy(&capture, span, line.ordinal);
                        may_continue = wrappable(&capture, span);
                    }
                    outcomes.push(unmapped());
                    continue;
                }
                Some(at) => {
                    in_quote = None;
                    let lead = raw_text.len() - text.len();
                    let end = span.start + (lead + at) as u32;
                    if secret {
                        // The line is destroyed whole: what the value ends with, and anything
                        // after its close on the same line (`" send "S"`), which tmsh never
                        // prints and which no reading can place (#524's fifth round). A value
                        // closing on a lone `"` has nothing before it to destroy, and an empty
                        // segment is no statement (frame.rs, invariant L). A long one may have
                        // been wrapped, its rest on the next line (#524's seventh round).
                        out.destroy(&capture, span, line.ordinal);
                        may_continue = wrappable(&capture, span);
                        // Its braces after the close still count (`" }`), by the one scan.
                        if sc.delta > 0 {
                            // An object opened after it is read whole, as a long line's is.
                            whole_depth = sc.delta;
                            whole_tcl = false;
                            whole_quote = sc.quoted;
                        } else {
                            for _ in sc.delta..0 {
                                blocks.pop();
                            }
                            in_quote = sc.quoted.then_some(true);
                        }
                        outcomes.push(unmapped());
                        continue;
                    }
                    from_byte = end + 1;
                }
            }
        }
        if blocks.is_empty() && text.starts_with('#') && from_byte == span.start {
            // `#TMSH-VERSION: 15.1.8`, the line `bigip.conf` opens with.
            outcomes.push(Outcome::new(LineOutcome::Header { columns: 0 }));
            continue;
        }
        if text.starts_with('#') && from_byte == span.start {
            // A `#` line inside a block (#524's seventh round): tmsh never prints one, and no
            // reading tells whether it is a comment, whose braces and quotes do not count, or a
            // line whose do. It is destroyed; one that holds a brace or a quote holds the rest of
            // the object, the quote state tracked exactly where it holds only braces.
            out.destroy(&capture, span, line.ordinal);
            // A long one may have been wrapped, its rest holding a brace or a quote.
            if text.contains(['{', '}', '"']) || wrappable(&capture, span) {
                unsettled = Some(margin);
                plain_quote = Some(if text.contains('"') {
                    Plain::Held
                } else {
                    Plain::Closed
                });
                closed_outside = false;
                whole_depth = 0;
                in_quote = None;
            }
            outcomes.push(unmapped());
            continue;
        }
        let prompt = if began_quoted {
            None
        } else {
            prompt_end(&text)
        };
        if let Some(cut) = prompt {
            // Typed at a prompt: never config, but a credential typed there is destroyed.
            let lead = raw_text.len() - text.len();
            from_byte = span.start + (lead + cut) as u32;
            blocks.clear();
        }
        let ws: Vec<Word> = ws.into_iter().filter(|w| w.raw >= from_byte).collect();
        if prompt.is_some() {
            // Typed at a prompt: never config, and a typed `create` or `modify` carries an
            // object's properties with no place rule to read them by (#524's seventh round). The
            // line is destroyed whole, and an object it opens is read whole to its close; a quote
            // it leaves open runs on as a credential's.
            out.destroy(&capture, span, line.ordinal);
            may_continue = wrappable(&capture, span);
            if sc.delta > 0 {
                whole_depth = sc.delta;
                whole_tcl = false;
                whole_quote = sc.quoted;
                in_quote = None;
            } else {
                in_quote = sc.quoted.then_some(true);
            }
            outcomes.push(unmapped());
            continue;
        }

        if from_byte == span.start && is_script(&ws) && text.contains('{') {
            // A script, however its opening line is written (`ltm rule r1{`, or its whole body
            // on one line): the line is destroyed, and its braces open the block read whole.
            out.destroy(&capture, span, line.ordinal);
            whole_depth = brace_delta(&text).max(0);
            whole_tcl = true;
            in_quote = None;
            outcomes.push(unmapped());
            continue;
        }
        let before = out.stmts.len();
        let mut run: Vec<Word> = Vec::new();
        let mut destroyed_block = false;
        let mut line_secret = false;
        for w in ws {
            let brace = !w.quoted && matches!(w.text.as_str(), "{" | "}" | "{}");
            if !brace {
                run.push(w);
                continue;
            }
            let ctx: Vec<Seg> = blocks.last().map(|b| b.ctx.clone()).unwrap_or_default();
            if w.text.starts_with('{') {
                let (segs, secret) = run_segs(&capture, &ctx, &run, Place::Opener);
                line_secret |= secret;
                let script = is_script(&run);
                // A block deeper than any tmsh prints is read whole and destroyed (fail closed):
                // each level carries its whole path, so a paste nested 16,000 deep cost the
                // square of its depth, 31 s in a release build (#525, L5).
                let deep = blocks.len() >= MAX_BLOCK_DEPTH;
                // Nor is a block whose path holds a word over MAX_NAME or runs past
                // MAX_PATH_BYTES (#540's check): nothing under it could be kept.
                let bytes = |p: &[Seg]| p.iter().map(|(t, _)| t.len()).sum::<usize>();
                let long = segs.iter().any(|(t, _)| t.len() > MAX_NAME)
                    || bytes(&ctx).saturating_add(bytes(&segs)) > MAX_PATH_BYTES;
                let secret = secret || deep || long;
                if secret || script {
                    // A block read whole: what is left of this line counts toward its depth.
                    let mut path = ctx.clone();
                    path.extend(segs);
                    out.push(&path, ctx.len(), line.ordinal, span, secret, 0);
                    let rest = frame::slice(
                        &capture,
                        ByteSpan {
                            start: w.span.start,
                            end: span.end,
                        },
                    );
                    whole_tcl = script;
                    let rest_scan = scan(false, rest);
                    whole_quote = !script && rest_scan.quoted;
                    whole_depth = if script {
                        brace_delta(rest)
                    } else {
                        rest_scan.delta
                    };
                    // The rest of this line is inside it, or is its one-line body (`ltm rule r1 {
                    // when X { … } }`, tmsh's `one-line` output): destroyed either way.
                    let after = ByteSpan {
                        start: w.span.end,
                        end: span.start + raw_text.len() as u32,
                    };
                    if after.end > after.start && !frame::slice(&capture, after).trim().is_empty() {
                        out.destroy(&capture, after, line.ordinal);
                    }
                    if whole_depth < 0 {
                        // It closed on this line, and so did blocks around it.
                        for _ in whole_depth..0 {
                            blocks.pop();
                        }
                        whole_depth = 0;
                    }
                    destroyed_block = true;
                    run.clear();
                    break;
                }
                let mut opened = ctx.clone();
                opened.extend(segs);
                let nested = !blocks.is_empty();
                if !run.is_empty() && !nested {
                    out.push(&opened, ctx.len(), line.ordinal, span, false, 0);
                }
                blocks.push(Block {
                    ctx: opened,
                    opened: line.ordinal,
                    span,
                    at: out.stmts.len(),
                    nested: nested && !run.is_empty(),
                });
                run.clear();
            }
            if w.text.ends_with('}') {
                if !run.is_empty() {
                    let inline = blocks.last().is_some_and(|b| b.opened == line.ordinal);
                    let place = if inline {
                        Place::Inline
                    } else {
                        Place::Property
                    };
                    let (segs, secret) = run_segs(&capture, &ctx, &run, place);
                    line_secret |= secret;
                    if inline && !secret {
                        // `vlans { external internal }`: one statement per word.
                        for (pos, item) in run.iter().enumerate() {
                            let mut path = ctx.clone();
                            path.extend(segs_of(item));
                            out.push(&path, ctx.len(), line.ordinal, span, false, pos as u32);
                        }
                    } else {
                        let mut path = ctx.clone();
                        path.extend(segs);
                        out.push(&path, ctx.len(), line.ordinal, span, secret, 0);
                        if secret {
                            may_continue = wrappable(&capture, span);
                        }
                    }
                    run.clear();
                }
                if let Some(b) = blocks.pop() {
                    if b.nested && out.stmts.len() == b.at {
                        out.push(&b.ctx, b.ctx.len(), b.opened, b.span, false, 0);
                        if let Some(o) = outcomes.get_mut(b.opened.0 as usize) {
                            *o = unmapped();
                        }
                    }
                }
            }
        }
        if !run.is_empty() && !destroyed_block {
            // A property: `destination 203.0.113.10:443`, `encrypted-password $6$…`.
            let mut path: Vec<Seg> = blocks.last().map(|b| b.ctx.clone()).unwrap_or_default();
            let (segs, secret) = run_segs(&capture, &path, &run, Place::Property);
            let obj = path.len();
            path.extend(segs);
            out.push(&path, obj, line.ordinal, span, secret, 0);
            if secret {
                may_continue = wrappable(&capture, span);
            }
            line_secret |= secret;
        }
        // A quoted value with no closing quote runs on to a later line, by the one scan; it
        // is a credential's when anything on the line was.
        if whole_depth == 0 {
            in_quote = sc.quoted.then_some(line_secret || destroyed_block);
        }
        outcomes.push(if out.stmts.len() > before {
            unmapped()
        } else {
            // A line that only closes a block.
            Outcome::new(LineOutcome::Header { columns: 0 })
        });
    }

    let (matches, kept) = allowlist(&mut out, &capture, &lines, dict, outcomes.len());
    // A line with nothing kept is destroyed whole by the allowlist's runs, so the sweep would
    // only lay its shape sketch, which keeps two dictionary words, over them.
    // `kept` is sorted and its spans do not overlap, so one search per line finds the first
    // span that ends after the line starts.
    noise.retain(|l| {
        let (a, b) = (l.span.start, l.span.end);
        let from = kept.partition_point(|(_, e)| *e <= a);
        kept.get(from).is_some_and(|(s, _)| *s < b)
    });
    let gated = redact::gate_with_forced(
        &mut capture,
        &lines,
        &mut out.tree,
        &mut outcomes,
        &out.stmts,
        &unshaped,
        &noise,
        &matches,
        dict,
        &out.forced,
    );
    let fragment = crate::bind::bind_keep_first(
        &out.tree,
        &out.stmts,
        &matches,
        dict,
        &mut outcomes,
        &mut BTreeSet::new(),
    );
    Ok(crate::line_read(
        capture, &lines, gated, &outcomes, fragment,
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn root() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// #524's tenth round: the allowlist refuses an entry that reads a capture as free text, and
    /// one whose capture no field types unless that capture reads as a name. The shipped
    /// dictionary holds neither, so each is added here. Without the free-text refusal
    /// `bluehorse` is kept. A word that is not a name (`café…`) is destroyed before the name rule
    /// is reached today, so the rule stands behind that; a name read only as a key (`bob`, as a
    /// route's or a pool member's name is) is kept.
    #[test]
    #[allow(clippy::expect_used)]
    fn free_text_and_untyped_captures_are_refused_even_if_a_dictionary_adds_them() {
        let extra = r#"
  - id: test/vlan.remark
    path: [net, vlan, "$v", remark, "$d"]
    binds:
      nodes:
        - { as: n0, kind: Vlan, key: "$v", fields: [ { field: name, from: "$v", scalar: Identifier }, { field: description, from: "$d", scalar: Text } ] }
    versions: "*"
    reviewed_by: <named human>

  - id: test/pool.owner
    path: [ltm, pool, "$p", owner, "$o"]
    binds:
      nodes:
        - { as: n0, kind: LbPool, key: "$p", fields: [ { field: name, from: "$p", scalar: Identifier } ] }
        - { as: n1, kind: LbPoolMember, owner: n0, key: "$o", fields: [ { field: port, const_enum: "u16.80" } ] }
    versions: "*"
    reviewed_by: <named human>
"#;
        let dict = Dictionary::load_platform_with(&root(), "bigip", "config.yaml", extra)
            .expect("the dictionary with the test entries loads");
        let paste = "net vlan /Common/v {\n    remark bluehorse\n    tag 20\n}\nltm pool /Common/p {\n    owner caf\u{e9}horse\n    owner bob\n}\n";
        let out = ingest_bigip(paste.as_bytes(), &dict).expect("within the caps");
        let text = out.capture.text();
        assert!(!text.contains("bluehorse"), "{text}");
        assert!(!text.contains("horse"), "{text}");
        assert!(text.contains("tag 20"), "{text}");
        assert!(text.contains("owner bob"), "{text}");
    }

    #[test]
    fn interface_names_in_their_real_shapes() {
        for name in ["1.1", "1.12", "mgmt", "10.3"] {
            assert!(interface_shaped(name), "{name}");
        }
        for name in [
            "password",
            "S3cretPw99",
            "1.",
            ".1",
            "1.1.1",
            "a.b",
            "1234.1",
            "",
        ] {
            assert!(!interface_shaped(name), "{name}");
        }
    }

    #[test]
    fn a_port_is_split_off_its_address() {
        assert_eq!(port_split("10.1.20.11:80"), Some(10));
        assert_eq!(port_split("10.1.20.11:http"), Some(10));
        assert_eq!(port_split("web1:any"), Some(4));
        assert_eq!(port_split("2001:db8::11.443"), Some(12));
        // An IPv6 address with no port, a route domain, a URL and a MAC address are not.
        assert_eq!(port_split("2001:db8::11"), None);
        assert_eq!(port_split("::ffff:10.0.0.1"), None);
        assert_eq!(port_split("10.1.20.11%2:80"), None);
        assert_eq!(port_split("ftp://u:p@h/k.key"), None);
        assert_eq!(port_split("00:94:a1:00:00:01"), None);
    }

    #[test]
    fn braces_escaped_in_tcl_do_not_count() {
        assert_eq!(brace_delta("when HTTP_REQUEST {"), 1);
        assert_eq!(brace_delta("  set x \"\\{\""), 0);
        assert_eq!(brace_delta("}"), -1);
    }

    #[test]
    fn a_brace_in_quotes_does_not_count_on_any_line() {
        let a = scan(false, "    passphrase \"Ab}12\"");
        assert_eq!((a.delta, a.quoted, a.unsure), (0, false, false));
        let b = scan(false, "    note \"a \\\" }");
        assert!(
            b.quoted && b.unsure,
            "an escaped quote does not close it, and is not certain"
        );
        let c = scan(true, "still } quoted\" }");
        assert_eq!((c.delta, c.quoted, c.close), (-1, false, Some(14)));
        // A quote opened mid-word is not certain.
        assert!(scan(false, "end\" 5\" x").unsure);
    }

    #[test]
    fn an_http_credential_is_found_in_a_quoted_string() {
        assert_eq!(
            auth_in("GET / HTTP/1.1\\r\\nAuthorization: Basic YWRtaW4="),
            Some(18)
        );
        assert_eq!(auth_in("x: bearer eyJhbGciOi"), Some(3));
        // A scheme word with no credential after it is not one.
        assert_eq!(auth_in("basic uplink"), None);
        assert_eq!(auth_in("GET /health HTTP/1.0"), None);
    }

    /// The 2026-12-19 review: with the shared sweep doing the work, removing every entry from
    /// `secrets.yaml` left every test green. So each secret BIG-IP writes is listed here with
    /// the label F5's reference gives it (the README's sources), driven with the sweep left out
    /// in two nested forms, and must be destroyed under that label: the word rule alone destroys
    /// it as `unknown`, so a missing or mislabelled entry fails here, and so does an entry this
    /// list does not name. Values are the shapes BIG-IP writes: a Secure Vault cryptogram, an
    /// 86-character SHA-512 crypt hash, and short clear values a person types or a community
    /// takes.
    #[test]
    fn every_secret_entry_is_destroyed_under_its_own_label_with_no_sweep() {
        use crate::dict::PathSeg;
        use redact::RedactLabel::{CertKey, Password, Psk, SnmpCommunity, TacacsKey};
        let want = [
            ("auth user $u encrypted-password $v", Password),
            ("auth user $u password $v", Password),
            ("create auth user $u password $v", Password),
            ("modify auth user $u password $v", Password),
            ("auth radius-server $n secret $v", TacacsKey),
            ("auth tacacs $n secret $v", TacacsKey),
            ("auth ldap $n bind-pw $v", Password),
            ("sys snmp communities $c community-name $v", SnmpCommunity),
            ("sys snmp users $u auth-password $v", Password),
            ("sys snmp users $u privacy-password $v", Password),
            ("sys snmp users $u auth-password-encrypted $v", Password),
            ("sys snmp users $u privacy-password-encrypted $v", Password),
            ("sys snmp traps $t community $v", SnmpCommunity),
            ("sys snmp traps $t auth-password $v", Password),
            ("sys snmp traps $t privacy-password $v", Password),
            ("sys snmp v1-traps $t community $v", SnmpCommunity),
            ("sys snmp v2-traps $t community $v", SnmpCommunity),
            ("sys snmp trap-community $v", SnmpCommunity),
            ("sys smtp-server $n password $v", Password),
            ("sys file ssl-key $v", CertKey),
            (
                "ltm profile client-ssl $p cert-key-chain $c passphrase $v",
                CertKey,
            ),
            ("ltm profile client-ssl $p passphrase $v", CertKey),
            ("ltm profile client-ssl $p proxy-ca-passphrase $v", CertKey),
            ("ltm profile server-ssl $p passphrase $v", CertKey),
            ("ltm profile server-ssl $p c3d-ca-passphrase $v", CertKey),
            ("ltm monitor $t $n password $v", Password),
            ("ltm monitor $t $n secret $v", TacacsKey),
            ("net ipsec ike-peer $n preshared-key $v", Psk),
            ("net ipsec ike-peer $n preshared-key-encrypted $v", Psk),
            ("net ipsec ike-peer $n my-cert-key-passphrase $v", CertKey),
        ];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .to_path_buf();
        let dict = Dictionary::load_platform(&root, "bigip").unwrap();
        let shape = |path: &str| -> String {
            path.split(' ')
                .map(|w| if w.starts_with('$') { "$" } else { w })
                .collect::<Vec<_>>()
                .join(" ")
        };
        let shipped: std::collections::BTreeSet<String> = (0..dict.entry_count())
            .filter_map(|i| dict.entry(i))
            .filter(|e| e.secret.is_some())
            .map(|e| {
                e.path
                    .iter()
                    .map(|seg| match seg {
                        PathSeg::Literal(t) => t.as_str(),
                        PathSeg::Capture(_) => "$",
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        let listed: std::collections::BTreeSet<String> =
            want.iter().map(|(p, _)| shape(p)).collect();
        assert_eq!(
            shipped, listed,
            "secrets.yaml and this list name different secrets"
        );

        let hash = "$6$Rk3vQm1x$Y2l0aGlzaXNub3Rh.zJSGIy2z3SRqlAQDzojXYNoxz72gnbwWkEQ/sOvvap8SOq9bUPedUxvRqL4s0qWwlm63A";
        assert_eq!(hash.rsplit('$').next().unwrap().len(), 86);
        for (path, label) in want {
            let mut words: Vec<&str> = path
                .split(' ')
                .map(|w| if w.starts_with('$') { "x1" } else { w })
                .collect();
            words.pop();
            let key = words.pop().unwrap();
            let head = words;
            let value = match (label, key) {
                (_, "encrypted-password") => hash,
                (SnmpCommunity, _) => "Pub1ic",
                (_, "preshared-key") => "Sh4red-K3y",
                (_, "ssl-key") => "web.example.net.key",
                (_, "password") if matches!(head[0], "create" | "modify") => "Ops1Clear",
                _ => "$M$Ti$Jh/EsK9GLFOp02s5m8kgjg==",
            };
            // The object's words up to its name on its opening line, as tmsh prints it, then
            // one block per word; and every word a block of its own.
            let name = path
                .split(' ')
                .position(|w| w.starts_with('$'))
                .map_or(1, |at| at + 1)
                .min(head.len());
            let nest = |opener: &[&str], blocks: &[&str]| {
                let mut text = String::new();
                let mut depth = 0;
                if !opener.is_empty() {
                    text += &format!("{} {{\n", opener.join(" "));
                    depth += 1;
                }
                for w in blocks {
                    text += &format!("{}{w} {{\n", "    ".repeat(depth));
                    depth += 1;
                }
                text += &format!("{}{key} {value}\n", "    ".repeat(depth));
                for d in (0..depth).rev() {
                    text += &format!("{}}}\n", "    ".repeat(d));
                }
                text
            };
            for form in [nest(&head[..name], &head[name..]), nest(&[], &head)] {
                let line = form.lines().position(|l| l.contains(value)).unwrap() as u32;
                let out = read(form.as_bytes(), &dict, false).unwrap();
                assert!(
                    !out.capture.text().contains(value),
                    "{path}: kept\n{}",
                    out.capture.text()
                );
                assert!(
                    out.drops
                        .entries
                        .iter()
                        .any(|d| d.ordinal == LineOrdinal(line) && d.label == label),
                    "{path}: not destroyed as {label:?} on line {line}: {:?}\n{form}",
                    out.drops.entries
                );
            }
        }
    }

    #[test]
    fn the_prompts_are_cut() {
        let tmsh = "root@(bigip1)(cfg-sync Standalone)(Active)(/Common)(tmos)# list ltm pool";
        assert_eq!(
            tmsh.get(prompt_end(tmsh).unwrap()..),
            Some(" list ltm pool")
        );
        let bash = "[root@bigip1:Active:Standalone] config # tmsh list net self";
        assert_eq!(
            bash.get(prompt_end(bash).unwrap()..),
            Some(" tmsh list net self")
        );
        assert_eq!(prompt_end("    address 10.1.20.2/24"), None);
    }
}
