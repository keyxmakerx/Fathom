//! fathom-ingest: paste in, typed graph fragment out. Junos SRX (set form) was
//! the first platform; RouterOS, block configs, `ip route`, CSV and XML read
//! through the same stages (`routeros`, `blockcfg`, `iproute`, `csv`, `xml`).
//!
//! Section marks in this crate (`14 §N`, or a bare `14`) are the parsers and ingest spec,
//! docs/archive/10-core/14-parsers-and-ingest.md, which this crate was built from and which is
//! history now. `11` is the IR schema, docs/archive/10-core/11-ir-schema.md.
//!
//! The governing rule, quoted once from `14`'s preamble register and binding
//! on every stage below:
//!
//! ```text
//! NOTHING PARSED IS SILENTLY LOST, AND NOTHING SECRET IS EVER KEPT
//! ```
//!
//! Six stages, in this order and no other (`14` §2.1, §9.1):
//! frame → lex → shape → **redact** → bind → resolve. The gate sits at stage
//! four because that is where invariant 3 is either true or a slogan: nothing
//! that outlives the call has ever seen pre-redaction text.
//!
//! Deliberately outside this crate: device identification, reconciliation,
//! applying the fragment to a store, ULID minting, emitters, explainers,
//! findings, and every syntactic family WO-03 §4.1 defers.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

pub mod bigip;
pub mod bind;
pub mod blockcfg;
pub mod csv;
pub mod dict;
pub mod docker;
pub mod frame;
pub mod hosted;
pub mod iproute;
pub mod lex;
pub mod redact;
pub mod routeros;
pub mod shape;
pub mod xml;

/// 14 §11.4's refusal caps: refuse before processing, never OOM mid-way.
pub const MAX_PASTE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_PASTE_LINES: usize = 250_000;

/// Total for every input within the caps (14 §8.2). The only two refusals,
/// both decided before any stage runs (14 §11.4).
pub fn ingest(paste: &[u8], dict: &dict::Dictionary) -> Result<IngestOutput, IngestRefusal> {
    let framed = frame::frame(paste)?;
    let mut capture = framed.capture.clone();
    let truncated = framed.truncated;

    // Stages 2 and 3: lex and shape every Statement line into one shared tree.
    let shaped = shape::shape(&capture, &framed);
    let mut tree = shaped.tree;
    let mut outcomes = shaped.outcomes;

    // Stage 3.5: the dictionary lookup, done once. The gate and the binder
    // read the same match, so a path the gate treated as secret-bearing can
    // never be a path the binder treated as something else.
    let matches = dict.match_statements(&tree, &shaped.stmts);

    // Stage 4: THE GATE (14 §9.1). Rewrites the capture, every recorded span
    // and the tree's redacted positions in one pass.
    let gated = redact::gate(
        &mut capture,
        &framed.lines,
        &mut tree,
        &mut outcomes,
        &shaped.stmts,
        &shaped.unshaped,
        &shaped.noise,
        &matches,
        dict,
    );

    // Stage 5 and 6: bind, then resolve deferred edges within the fragment.
    let bound = bind::bind(&tree, &shaped.stmts, &matches, dict, &mut outcomes);

    let uses_groups = shape::uses_groups(&tree);
    Ok(IngestOutput {
        uses_groups,
        truncated,
        ..line_read(capture, &framed.lines, gated, &outcomes, bound)
    })
}

/// The end every line-based front end shares once its gate and binder have run: the line
/// ledger and its invariant, the residue list, and the sealed capture. One copy, so no
/// reader can skip the ledger's check or count residue its own way (the table reader
/// counts by cell and keeps its own, `csv::residue`).
pub(crate) fn line_read(
    capture: String,
    lines: &[frame::LogicalLine],
    gated: redact::Gated,
    outcomes: &[frame::Outcome],
    fragment: bind::Fragment,
) -> IngestOutput {
    let mut ledger = frame::LineLedger {
        capture_len: 0,
        lines: Vec::new(),
    };
    frame::build_ledger(&mut ledger, &capture, lines, &gated.spans, outcomes);
    frame::assert_invariant_l(&ledger);

    let residue = ledger
        .lines
        .iter()
        .filter(|e| {
            matches!(
                e.outcome,
                frame::LineOutcome::Unmapped { .. }
                    | frame::LineOutcome::Unshaped { .. }
                    | frame::LineOutcome::Quarantined { .. }
            )
        })
        .map(|e| ResidueEntry {
            ordinal: e.ordinal,
            span: e.span,
            outcome: e.outcome.clone(),
        })
        .collect();

    IngestOutput {
        capture: redact::RedactedCapture::seal(capture),
        ledger,
        residue,
        drops: gated.drops,
        fragment,
        scope: CaptureScope::Fragment,
        uses_groups: false,
        truncated: false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IngestRefusal {
    /// Not UTF-8; offset of the first bad byte (14 §4.2 step 2, cp1252
    /// fallback deferred — §12 item 5).
    Undecodable {
        offset: usize,
    },
    TooLarge {
        bytes: usize,
        lines: usize,
    },
    /// A table with a header and no records (`csv::ingest_csv`).
    ///
    /// This refusal exists because of a live vendor defect, not for tidiness.
    /// `opnsense/core` issue #10595 — *"26.7.1: Migration Assistant exports
    /// 0-byte firewall rules CSV and omits legacy disabled rules"*, opened
    /// 22 July 2026, still open and unanswered when checked on 2026-08-15 —
    /// reports the assistant detecting 47 rules and writing a file with no
    /// header and no content. That report could not be independently
    /// corroborated (`64` §5 records it as reported-and-unresolved, not
    /// established) and it is load-bearing anyway, because the failure is
    /// silent in the direction that hurts: **an empty export and a firewall
    /// with no rules are the same file.**
    ///
    /// So Fathom refuses rather than welding a device with zero policies and
    /// letting the operator conclude their rules are gone or, worse, that they
    /// have none.
    EmptyTable {
        columns: usize,
    },
}

/// 14 §7.4's computation is deferred; this slice never asserts absence, so
/// the conservative value is pinned (§12 item 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureScope {
    Fragment,
}

#[derive(Debug)]
pub struct IngestOutput {
    pub capture: redact::RedactedCapture,
    pub ledger: frame::LineLedger,
    /// Every ledger entry whose outcome is Unmapped, Unshaped or Quarantined,
    /// in ordinal order (14 §8.5). First-class: callers persist this, they do
    /// not recompute it.
    pub residue: Vec<ResidueEntry>,
    pub drops: redact::DropManifest,
    pub fragment: bind::Fragment,
    pub scope: CaptureScope,
    /// 14 §5.1's group DECISION, detect half: any statement whose first path
    /// segment is `groups` or `apply-groups`.
    pub uses_groups: bool,
    /// A pagination marker was seen (14 §4.4's last row).
    pub truncated: bool,
}

#[derive(Debug, Clone)]
pub struct ResidueEntry {
    pub ordinal: frame::LineOrdinal,
    pub span: frame::ByteSpan,
    pub outcome: frame::LineOutcome,
}

/// [`redact_only`]'s result: the gated text and what the gate destroyed, and
/// nothing else — there is no fragment, no residue and no `uses_groups`
/// because binding never ran.
#[derive(Debug)]
pub struct RedactOnlyOutput {
    pub text: redact::RedactedCapture,
    pub drops: redact::DropManifest,
    /// A pagination marker was seen (`14` §4.4's last row) — the same flag
    /// [`IngestOutput::truncated`] carries, read off the same framer.
    pub truncated: bool,
}

/// Stages one through four, and no further (ADR-0053 §6): frame, lex, shape,
/// **the gate** — then stop, before bind. `OP_REDACT_TEXT`'s only way into
/// this crate: a pasted note goes through the same gate a pasted config
/// does, built from the same four stages `ingest` runs above rather than a
/// second pipeline that could drift from it.
///
/// Typed text is not this function's business — ADR-0053 §6's other half,
/// *"Fathom does not redact what you type, only what you paste"*, is the
/// caller's sentence to say, not a rule this crate enforces; a typed note is
/// simply never handed to this door.
pub fn redact_only(
    paste: &[u8],
    dict: &dict::Dictionary,
) -> Result<RedactOnlyOutput, IngestRefusal> {
    let framed = frame::frame(paste)?;
    let mut capture = framed.capture.clone();
    let truncated = framed.truncated;

    let shaped = shape::shape(&capture, &framed);
    let mut tree = shaped.tree;
    let mut outcomes = shaped.outcomes;

    let matches = dict.match_statements(&tree, &shaped.stmts);

    let gated = redact::gate(
        &mut capture,
        &framed.lines,
        &mut tree,
        &mut outcomes,
        &shaped.stmts,
        &shaped.unshaped,
        &shaped.noise,
        &matches,
        dict,
    );

    Ok(RedactOnlyOutput {
        text: redact::RedactedCapture::seal(capture),
        drops: gated.drops,
        truncated,
    })
}
