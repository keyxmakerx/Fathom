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
//!   A port may be a service name (`http`); the dictionary's token map reads it. An address
//!   with a route domain (`10.1.20.11%2`) is not split, so no entry reads it (#445).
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
//! rule on to the next, as `blockcfg.rs` does. Every line, read or not, goes to the gate's
//! sweep before anything is stored.

use std::collections::BTreeMap;

use crate::blockcfg::{
    bare, destroy_line, joined_secret, logical_lines, node, secret_from, words, wrappable, Seg,
    Word,
};
use crate::dict::Dictionary;
use crate::frame::{self, ByteSpan, LineClass, LineOrdinal, LineOutcome, Outcome};
use crate::redact;
use crate::shape::{SegId, Stmt, StmtTree, UnshapedLine};
use crate::{IngestOutput, IngestRefusal};

/// Objects whose body is a script, not properties: an iRule's TCL, an iCall or CLI script, an
/// iApp template's implementation. Never read, always destroyed whole. Names from the tmsh
/// reference 17.0.0 module lists (docs.f5.com/cli/tmsh-reference/17.0.0, read 2026-12-19).
const SCRIPT_OBJECTS: [&[&str]; 5] = [
    &["ltm", "rule"],
    &["gtm", "rule"],
    &["sys", "icall", "script"],
    &["cli", "script"],
    &["sys", "application", "template"],
];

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
        return Some(at + "(tmos)#".len());
    }
    if text.starts_with('[') {
        let close = text.find(']')?;
        let hash = text.get(close..)?.find(['#', '$'])?;
        return Some(close + hash + 1);
    }
    None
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
}

impl Out {
    /// One statement: `path` read on `line`, its last segment forced when `secret`.
    fn push(&mut self, path: &[Seg], line: LineOrdinal, span: ByteSpan, secret: bool, pos: u32) {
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

/// A word's segments: `/Common/` left off, and `ADDR:PORT` as two.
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
    match port_split(text) {
        Some(at) => vec![
            (
                text.get(..at).unwrap_or_default().to_owned(),
                bare(at_span(0, at)),
            ),
            (
                text.get(at + 1..).unwrap_or_default().to_owned(),
                bare(at_span(at + 1, text.len())),
            ),
        ],
        None => vec![(text.to_owned(), bare(at_span(0, text.len())))],
    }
}

/// A run's segments, and whether its last is a credential to destroy: the words up to the
/// keyword, then the rest of the run from its first byte as one segment, quotes and all.
fn run_segs(capture: &str, run: &[Word]) -> (Vec<Seg>, bool) {
    let found = secret_at(run).and_then(|from| Some((from, run.get(from)?, run.last()?)));
    let Some((from, first, last)) = found else {
        return (run.iter().flat_map(segs_of).collect(), false);
    };
    // A quoted word's span is what is inside its quotes; take the closing quote too.
    let closes = last.quoted && capture.as_bytes().get(last.span.end as usize) == Some(&b'"');
    let tail = ByteSpan {
        start: first.raw,
        end: last.span.end + u32::from(closes),
    };
    let mut path: Vec<Seg> = run.iter().take(from).flat_map(segs_of).collect();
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

/// Whether a run opens a script object at the top level.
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
        forced: Vec::new(),
    };
    let mut outcomes: Vec<Outcome> = Vec::new();
    let unshaped: Vec<UnshapedLine> = Vec::new();
    let mut noise: Vec<UnshapedLine> = Vec::new();
    let mut blocks: Vec<Block> = Vec::new();
    // Inside a block read whole (a script, or a block whose opening line held a credential):
    // how many braces deep, its own included.
    let mut whole_depth: i64 = 0;
    // Inside a quoted value that runs on past its line (a `banner-text "…`), and whether it
    // followed a credential keyword.
    let mut in_quote: Option<bool> = None;
    // As `blockcfg.rs`: the last line held a credential and was long enough to have been wrapped.
    let mut may_continue = false;
    let mut long_line: Option<String> = None;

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
        let ws = words(&capture, span);
        // Every line goes to the sweep, read or not.
        noise.push(UnshapedLine {
            line: line.ordinal,
            span,
            tokens: if ws.is_empty() {
                vec![bare(span)]
            } else {
                ws.iter().map(|w| bare(w.span)).collect()
            },
        });
        let raw_text = frame::slice(&capture, span).trim_end().to_owned();
        let text = raw_text.trim_start().to_owned();
        let split = long_line
            .take()
            .is_some_and(|long| joined_secret(&long, &text));
        let continues = std::mem::take(&mut may_continue) || split;
        if wrappable(&capture, span) {
            long_line = Some(raw_text.clone());
        }
        let unmapped = || Outcome::new(LineOutcome::Unmapped { known_prefix: 0 });

        if whole_depth > 0 || continues {
            // A line of a block read whole, or possibly the wrapped rest of a credential:
            // destroyed whole. Its braces still count, so the blocks after it read right.
            out.destroy(&capture, span, line.ordinal);
            let delta = brace_delta(&text);
            if whole_depth > 0 {
                whole_depth += delta;
            } else if delta > 0 {
                whole_depth = delta;
            } else {
                for _ in delta..0 {
                    blocks.pop();
                }
            }
            may_continue = wrappable(&capture, span);
            outcomes.push(unmapped());
            continue;
        }

        // The words this line is read from: all of them, or what follows a prompt or the
        // close of a quoted value begun on an earlier line.
        let mut from_byte = span.start;
        if let Some(secret) = in_quote {
            match text.find('"') {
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
                        let head = ByteSpan {
                            start: span.start + lead as u32,
                            end,
                        };
                        let path = vec![(frame::slice(&capture, head).to_owned(), bare(head))];
                        out.push(&path, line.ordinal, span, true, 0);
                    }
                    from_byte = end + 1;
                }
            }
        }
        if blocks.is_empty() && text.starts_with('#') {
            // `#TMSH-VERSION: 15.1.8`, the line `bigip.conf` opens with.
            outcomes.push(Outcome::new(LineOutcome::Header { columns: 0 }));
            continue;
        }
        let prompt = prompt_end(&text);
        if let Some(cut) = prompt {
            // Typed at a prompt: never config, but a credential typed there is destroyed.
            let lead = raw_text.len() - text.len();
            from_byte = span.start + (lead + cut) as u32;
            blocks.clear();
        }
        let ws: Vec<Word> = ws.into_iter().filter(|w| w.raw >= from_byte).collect();
        if prompt.is_some() {
            let (path, secret) = run_segs(&capture, &ws);
            if secret {
                out.push(&path, line.ordinal, span, true, 0);
                may_continue = wrappable(&capture, span);
            }
            outcomes.push(unmapped());
            continue;
        }

        let before = out.stmts.len();
        let mut run: Vec<Word> = Vec::new();
        let mut destroyed_block = false;
        for w in ws {
            let brace = !w.quoted && matches!(w.text.as_str(), "{" | "}" | "{}");
            if !brace {
                run.push(w);
                continue;
            }
            let ctx: Vec<Seg> = blocks.last().map(|b| b.ctx.clone()).unwrap_or_default();
            if w.text.starts_with('{') {
                let (segs, secret) = run_segs(&capture, &run);
                if secret || (blocks.is_empty() && is_script(&run)) {
                    // A block read whole: what is left of this line counts toward its depth.
                    let mut path = ctx.clone();
                    path.extend(segs);
                    out.push(&path, line.ordinal, span, secret, 0);
                    let rest = frame::slice(
                        &capture,
                        ByteSpan {
                            start: w.span.start,
                            end: span.end,
                        },
                    );
                    whole_depth = brace_delta(rest);
                    if whole_depth > 0 {
                        // The rest of this line is inside it.
                        let after = ByteSpan {
                            start: w.span.end,
                            end: span.start + raw_text.len() as u32,
                        };
                        if after.end > after.start
                            && !frame::slice(&capture, after).trim().is_empty()
                        {
                            out.destroy(&capture, after, line.ordinal);
                        }
                    }
                    destroyed_block = true;
                    run.clear();
                    break;
                }
                let mut opened = ctx.clone();
                opened.extend(segs);
                let nested = !blocks.is_empty();
                if !run.is_empty() && !nested {
                    out.push(&opened, line.ordinal, span, false, 0);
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
                    let (segs, secret) = run_segs(&capture, &run);
                    if inline && !secret {
                        // `vlans { external internal }`: one statement per word.
                        for (pos, item) in run.iter().enumerate() {
                            let mut path = ctx.clone();
                            path.extend(segs_of(item));
                            out.push(&path, line.ordinal, span, false, pos as u32);
                        }
                    } else {
                        let mut path = ctx.clone();
                        path.extend(segs);
                        out.push(&path, line.ordinal, span, secret, 0);
                        if secret {
                            may_continue = wrappable(&capture, span);
                        }
                    }
                    run.clear();
                }
                if let Some(b) = blocks.pop() {
                    if b.nested && out.stmts.len() == b.at {
                        out.push(&b.ctx, b.opened, b.span, false, 0);
                        if let Some(o) = outcomes.get_mut(b.opened.0 as usize) {
                            *o = unmapped();
                        }
                    }
                }
            }
        }
        if !run.is_empty() && !destroyed_block {
            // A property: `destination 203.0.113.10:443`, `encrypted-password $6$…`.
            let (segs, secret) = run_segs(&capture, &run);
            let mut path: Vec<Seg> = blocks.last().map(|b| b.ctx.clone()).unwrap_or_default();
            path.extend(segs);
            out.push(&path, line.ordinal, span, secret, 0);
            if secret {
                may_continue = wrappable(&capture, span);
            }
            // A quoted value with no closing quote runs on to a later line.
            if let Some(last) = run.last() {
                let closed = capture.as_bytes().get(last.span.end as usize) == Some(&b'"');
                if last.quoted && !closed {
                    in_quote = Some(secret);
                }
            }
        }
        outcomes.push(if out.stmts.len() > before {
            unmapped()
        } else {
            // A line that only closes a block.
            Outcome::new(LineOutcome::Header { columns: 0 })
        });
    }

    let matches = dict.match_statements(&out.tree, &out.stmts);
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
    let fragment = crate::bind::bind(&out.tree, &out.stmts, &matches, dict, &mut outcomes);
    Ok(crate::line_read(
        capture, &lines, gated, &outcomes, fragment,
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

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
