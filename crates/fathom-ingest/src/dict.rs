//! The statement dictionary — corpus data, not code (`14` §2.2, §6).
//!
//! One table drives binding and redaction: *"the dictionary entry that teaches
//! the parser about `pre-shared-key ascii-text` is the same entry that teaches
//! the gate to redact it"* (`14` §9.1). That is why the redaction catalogue
//! cannot drift from the parser — there are not two lists.
//!
//! Entries are parsed with `fathom_schema::subset::parse_profile` under
//! `Profile::Corpus`, the one YAML parser in the workspace. If a construct
//! this module needs cannot be expressed in that subset, the answer is to
//! change the construct: *"This is not a general YAML implementation and must
//! never become one."*

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use fathom_ir::generated::ir_types::{EdgeKind, NodeKind};
use fathom_ir::scalar::SecretLabel;
use fathom_schema::subset::{parse_profile, Profile};
use fathom_schema::value::{Node, Value};

use crate::redact::{RedactLabel, SECRET_WORD_LIST};
use crate::shape::{Stmt, StmtTree};

/// The trie walker's hard budget (`14` §6.3): a pathological input costs 64
/// node visits, never `2^v`.
pub(crate) const VISIT_BUDGET: usize = 64;

/// `14` §6.3's CI constant, read as a per-entry backtracking allowance
/// (WO-03 §12 item 11).
pub(crate) const BACKTRACK_ALLOWANCE: usize = 8;

/// The exemptions core grants — the ONLY authority `secret_exempt: true` can
/// ever draw on.
///
/// A dictionary file may **ask** for an exemption: it writes `secret_exempt:
/// { reason: "…" }` on an entry, and the reason is a real review record. But
/// the grant itself does not live in the dictionary — a corpus file is
/// content, reviewed by whoever wrote it, never an authority over the
/// redaction gate (ADR-0044: *"a dictionary can never lower the gate"*).
/// Whether the exemption is HONOURED is decided here, against the exact path
/// shape, by whoever can edit this crate's source and pass CI. Anything not
/// listed is refused at load with `DictGate::SecretCoupling`, unconditionally
/// — a dictionary cannot self-grant what only a core change can grant, no
/// matter how well-argued its `reason`.
///
/// Shapes are written exactly as `Entry::path` renders them: a literal
/// segment as its own text, a capture as `"*"` (position, not name — two
/// entries that capture the same shape under different names are the same
/// shape). Length must match exactly; there is no prefix or wildcard
/// matching beyond the per-segment `"*"`.
///
/// Today this holds exactly one shape: the shipped
/// `junos-srx/security.ipsec.policy.perfect-forward-secrecy` entry
/// (`corpus/dict/junos-srx/security-ipsec.yaml`). Its captured argument is a
/// Diffie-Hellman GROUP NUMBER (the field card's own `perfect-forward-secrecy
/// keys group14`), not a key — `keys` names the exchange, not the material,
/// on this one statement. Extending this list is a security decision, not a
/// corpus edit: it is reached only by adding a line here, in a reviewed
/// change to this crate.
const SECRET_EXEMPT_ALLOWLIST: &[&[&str]] = &[&[
    "security",
    "ipsec",
    "policy",
    "*",
    "perfect-forward-secrecy",
    "keys",
    "*",
]];

/// `path`, rendered the way [`SECRET_EXEMPT_ALLOWLIST`] spells a shape:
/// literals as their text, captures as `"*"`.
fn path_shape(path: &[PathSeg]) -> Vec<&str> {
    path.iter()
        .map(|s| match s {
            PathSeg::Literal(t) => t.as_str(),
            PathSeg::Capture(_) => "*",
        })
        .collect()
}

/// Is this exact path shape one core has granted a `secret_exempt` for?
fn secret_exempt_allowed(path: &[PathSeg]) -> bool {
    let shape = path_shape(path);
    SECRET_EXEMPT_ALLOWLIST.contains(&shape.as_slice())
}

// ---------------------------------------------------------------------------
// Public surface (WO-03 §4.7)
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct Dictionary {
    platform: String,
    entries: Vec<Entry>,
    trie: Vec<DictNode>,
    token_maps: BTreeMap<String, BTreeMap<String, String>>,
    field_keys: BTreeMap<String, u32>,
    known_segments: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictError {
    pub file: String,
    pub line: usize,
    pub gate: DictGate,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictGate {
    Parse,
    Shadowing,
    CaptureArity,
    KindUnknown,
    FieldUnknown,
    TypeUnknown,
    EdgeUnknown,
    SecretCoupling,
    ReviewedByMissing,
    TokenMapUnknown,
    /// The file-level `source: { cite, read_on }` provenance header is
    /// missing, or one of its two fields is malformed (§ below,
    /// `Dictionary::from_sources`).
    SourceMissing,
}

// The dictionary used to be compiled in here, as six `include_str!` lines plus
// `schema/field-keys.yaml`, for one caller: the WebAssembly build, which has no
// filesystem and cannot call `load`. That cost the module 29 670 bytes of data
// section against `44` §5.2's 900 000-byte ceiling, and every further platform
// would have cost its own dictionary again. The page hands it in instead —
// `crate::hosted::dictionary_from_host`, reached from the browser through
// `OP_DICT`. See that module for the reasoning and for where the anti-drift
// guard went.

impl Dictionary {
    /// Loads `corpus/dict/junos-srx/` and the schema tree beneath `root`, then
    /// runs every gate of WO-03 §4.7. A gate failure is a load failure: a
    /// dictionary that does not pass is never half-loaded.
    pub fn load(root: &Path) -> Result<Dictionary, DictError> {
        Dictionary::load_platform(root, "junos-srx")
    }

    /// [`load`](Dictionary::load), for any platform directory under
    /// `corpus/dict/`. Split out 2026-08-15: `load` had the one platform's
    /// directory name written into it, which was true when there was one
    /// platform and became a false generality the moment there were two.
    pub fn load_platform(root: &Path, platform: &str) -> Result<Dictionary, DictError> {
        let dict_dir = root.join("corpus").join("dict").join(platform);
        let schema_root = root.join("schema");
        let schema = fathom_schema::SchemaTree::load(&schema_root).map_err(|e| DictError {
            file: schema_root.display().to_string(),
            line: 0,
            gate: DictGate::Parse,
            message: format!("schema tree: {e:?}"),
        })?;
        let mut field_keys = BTreeMap::new();
        if let Some(keys) = &schema.field_keys {
            for (name, key, _) in &keys.entries {
                field_keys.insert(name.clone(), *key as u32);
            }
        }

        let mut files: Vec<std::path::PathBuf> = fs::read_dir(&dict_dir)
            .map_err(|e| DictError {
                file: dict_dir.display().to_string(),
                line: 0,
                gate: DictGate::Parse,
                message: format!("read_dir: {e}"),
            })?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().map(|x| x == "yaml").unwrap_or(false))
            .collect();
        files.sort();

        let mut sources: Vec<(String, String)> = Vec::new();
        for path in &files {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let text = fs::read_to_string(path).map_err(|e| DictError {
                file: name.clone(),
                line: 0,
                gate: DictGate::Parse,
                message: format!("read: {e}"),
            })?;
            sources.push((name, text));
        }
        Dictionary::from_sources(&sources, field_keys)
    }

    /// [`load_platform`](Dictionary::load_platform) with `extra` appended to one of the
    /// platform's files: for a test that needs an entry the shipped dictionary does not hold.
    #[cfg(test)]
    pub(crate) fn load_platform_with(
        root: &Path,
        platform: &str,
        file: &str,
        extra: &str,
    ) -> Result<Dictionary, DictError> {
        let dict_dir = root.join("corpus").join("dict").join(platform);
        let schema =
            fathom_schema::SchemaTree::load(&root.join("schema")).map_err(|e| DictError {
                file: "schema".to_owned(),
                line: 0,
                gate: DictGate::Parse,
                message: format!("schema tree: {e:?}"),
            })?;
        let mut field_keys = BTreeMap::new();
        if let Some(keys) = &schema.field_keys {
            for (name, key, _) in &keys.entries {
                field_keys.insert(name.clone(), *key as u32);
            }
        }
        let mut names: Vec<String> = fs::read_dir(&dict_dir)
            .map_err(|e| DictError {
                file: dict_dir.display().to_string(),
                line: 0,
                gate: DictGate::Parse,
                message: format!("read_dir: {e}"),
            })?
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .filter(|n| n.ends_with(".yaml"))
            .collect();
        names.sort();
        let mut sources = Vec::new();
        for name in names {
            let mut text = fs::read_to_string(dict_dir.join(&name)).unwrap_or_default();
            if name == file {
                text.push_str(extra);
            }
            sources.push((name, text));
        }
        Dictionary::from_sources(&sources, field_keys)
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn platform(&self) -> &str {
        &self.platform
    }

    /// The stable dictionary id of the entry a `BindProv.entry` index names —
    /// `<platform>/<dotted-path>` (conventions § *Identifiers*). `None` when
    /// the index is out of range.
    ///
    /// Added by WO-09 §4.2, by name and by nothing else: `BindProv.entry`'s
    /// doc comment already promised the id string was *"reachable through the
    /// Dictionary"* and it was not (WO-09 §12 item 1).
    pub fn entry_id(&self, index: u16) -> Option<&str> {
        self.entries.get(usize::from(index)).map(|e| e.id.as_str())
    }

    /// ADR-0044 Rule 2: a dictionary that names no secret is redaction-unproven, and a config
    /// read as its platform is refused, by the browser's paste ([`Self::secret_shapes`] empty)
    /// and by the server's write alike. The one rule both ask.
    pub fn redaction_unproven(&self) -> bool {
        self.secret_shapes().is_empty()
    }

    /// The secrets this dictionary destroys, one [`SecretShape`] per `secret:` entry, written
    /// with [`SecretShape::text`]. ADR-0044 Rule 2 reads two things off this:
    ///
    /// - **Empty means the platform is redaction-unproven**: its engine names no secret, so
    ///   only the core floor in `redact.rs` stands between a paste and storage.
    /// - **An engine upgrade may not drop a secret** (`.context/conventions.md`, "the ingest
    ///   gate only ever grows"): the server holds each new version to every shape the installed
    ///   and the shipped ones name, by [`Dictionary::keeps_secret`], which asks the matcher
    ///   itself rather than comparing these strings.
    ///
    /// Capture names are left out, so renaming `$pw` to `$secret` changes nothing. A
    /// `secret_exempt` entry is not in the set: it names no secret.
    pub fn secret_shapes(&self) -> BTreeSet<String> {
        self.entries
            .iter()
            .filter_map(|e| {
                let label = e.secret?;
                Some(
                    SecretShape {
                        path: e
                            .path
                            .iter()
                            .map(|seg| match seg {
                                PathSeg::Literal(text) => Some(text.clone()),
                                PathSeg::Capture(_) => None,
                            })
                            .collect(),
                        limits: e
                            .constraints
                            .iter()
                            .map(|(at, tokens)| (*at, tokens.iter().cloned().collect()))
                            .collect(),
                        label: label.token().to_owned(),
                    }
                    .text(),
                )
            })
            .collect()
    }

    /// The word that names each secret this dictionary destroys: the last literal of every
    /// `secret:` entry's path (`community-name`, `proxy-ca-passphrase`, `ssl-key`). The BIG-IP
    /// reader asks it whether a terminal's wrap split such a word across two lines.
    pub fn secret_keywords(&self) -> BTreeSet<String> {
        self.entries
            .iter()
            .filter(|e| e.secret.is_some())
            .filter_map(|e| {
                e.path.iter().rev().find_map(|seg| match seg {
                    PathSeg::Literal(text) => Some(text.clone()),
                    PathSeg::Capture(_) => None,
                })
            })
            .collect()
    }

    /// Every statement this dictionary reads, as words: each entry's path with `$` for a
    /// capture, one per entry, sorted. Two versions of a dictionary compare by this to say what
    /// a newer one reads that an older one does not (ADR-0044 Rule 4's upgrade offer).
    pub fn entry_paths(&self) -> BTreeSet<String> {
        self.entries
            .iter()
            .map(|e| {
                e.path
                    .iter()
                    .map(|seg| match seg {
                        PathSeg::Literal(text) => text.as_str(),
                        PathSeg::Capture(_) => "$",
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    }

    /// Whether every statement `shape` describes still has its secret destroyed here, decided
    /// by this dictionary's own matcher ([`Dictionary::lookup`], visit budget and all), not by
    /// comparing shapes. Every statement the shape describes is tried in each way this
    /// dictionary could tell two apart: at a capture, every literal this dictionary spells at
    /// that depth, every token any `where:` here names there, and one word it names nowhere; at
    /// a limited capture, each token the limit allows. Each must land on a `secret:` entry of
    /// the same length, with the same label, whose secret is the same position.
    ///
    /// That is what catches a pack that names the secret and never matches it: a narrowed
    /// `where:`, a token list that reads as two, a duplicate `where:` key, or a more specific
    /// entry with no `secret:` laid over the secret one (the literal edge is walked first and
    /// the deeper or first terminal wins). `Err` says which statement and what happened to it.
    pub fn keeps_secret(&self, shape: &SecretShape) -> Result<(), String> {
        const MOST: usize = 4096;
        // The stand-in for "a word this dictionary spells nowhere", made per dictionary so no
        // pack can spell it: not a literal on any trie edge, not a `where:` token anywhere.
        let unspelled = self.unspelled_word();
        let elsewhere = unspelled.as_str();
        let n = shape.path.len();
        let at = shape
            .path
            .iter()
            .rposition(Option::is_none)
            .ok_or_else(|| format!("`{}` has no value to destroy", shape.text()))?;
        // The words this dictionary can tell apart at each position, walking only the trie
        // nodes a statement of this shape can reach: the literals spelled there, and every
        // `where:` token of an entry ending on one of those nodes.
        let mut spelled: Vec<BTreeSet<&str>> = vec![BTreeSet::new(); n];
        let mut frontier = vec![0usize];
        let mut reached = vec![0usize];
        for (pos, seg) in shape.path.iter().enumerate() {
            let mut next = Vec::new();
            for node in frontier.iter().filter_map(|i| self.trie.get(*i)) {
                for (word, child) in &node.literal {
                    let fits = match (seg, shape.limits.get(&pos)) {
                        (Some(w), _) => w == word,
                        (None, Some(allowed)) => allowed.contains(word),
                        (None, None) => true,
                    };
                    if fits {
                        if let Some(words) = spelled.get_mut(pos) {
                            words.insert(word.as_str());
                        }
                        next.push(*child);
                    }
                }
                next.extend(node.capture);
            }
            next.sort_unstable();
            next.dedup();
            reached.extend(next.iter().copied());
            frontier = next;
        }
        for e in reached
            .iter()
            .filter_map(|i| self.trie.get(*i))
            .filter_map(|node| node.entry)
            .filter_map(|e| self.entries.get(e))
        {
            for (pos, tokens) in &e.constraints {
                if let Some(words) = spelled.get_mut(*pos) {
                    words.extend(tokens.iter().map(String::as_str));
                }
            }
        }
        let mut choices: Vec<Vec<&str>> = Vec::with_capacity(n);
        for (pos, seg) in shape.path.iter().enumerate() {
            let words: Vec<&str> = match (seg, shape.limits.get(&pos)) {
                (Some(word), _) => vec![word.as_str()],
                (None, Some(allowed)) => allowed.iter().map(String::as_str).collect(),
                (None, None) => {
                    let mut w: Vec<&str> =
                        spelled.get(pos).into_iter().flatten().copied().collect();
                    w.push(elsewhere);
                    w
                }
            };
            choices.push(words);
        }
        let total = choices
            .iter()
            .try_fold(1usize, |acc, c| acc.checked_mul(c.len()))
            .filter(|t| *t <= MOST)
            .ok_or_else(|| {
                format!(
                    "`{}` describes more statements than can be checked here ({MOST}); its \
                     dictionary spells too many words along it",
                    shape.text()
                )
            })?;
        let mut segs: Vec<&str> = Vec::with_capacity(n);
        for k in 0..total {
            segs.clear();
            let mut rest = k;
            for c in &choices {
                segs.push(c.get(rest % c.len()).copied().unwrap_or(elsewhere));
                rest /= c.len().max(1);
            }
            let (m, _) = self.lookup(&segs);
            let landed = m.entry.and_then(|e| self.entries.get(e));
            let ok = landed.is_some_and(|e| {
                m.consumed == n
                    && e.secret.is_some_and(|l| l.token() == shape.label)
                    && e.secret_pos() == Some(at)
            });
            if !ok {
                return Err(format!(
                    "`{}` is kept: `{}` lands on {}",
                    shape.text(),
                    segs.join(" "),
                    landed.map_or_else(
                        || "no entry".to_owned(),
                        |e| match e.secret {
                            Some(l) =>
                                format!("`{}`, which destroys a {} elsewhere", e.id, l.token()),
                            None => format!("`{}`, which destroys nothing", e.id),
                        }
                    )
                ));
            }
        }
        Ok(())
    }

    /// A word that is no literal on any edge of this dictionary's trie and no `where:` token of
    /// any entry, so a statement carrying it takes the capture edge wherever it can.
    fn unspelled_word(&self) -> String {
        let spelled: BTreeSet<&str> = self
            .trie
            .iter()
            .flat_map(|n| n.literal.iter().map(|(w, _)| w.as_str()))
            .chain(self.entries.iter().flat_map(|e| {
                e.constraints
                    .iter()
                    .flat_map(|(_, t)| t.iter().map(String::as_str))
            }))
            .collect();
        (0usize..)
            .map(|n| format!("fathom-sample-word-{n}"))
            .find(|w| !spelled.contains(w.as_str()))
            .unwrap_or_default()
    }

    /// Words in this dictionary that [`SecretShape::text`] could not write back unambiguously,
    /// and `where:` keys given twice: refused in a pack, so every shape the server records
    /// reads back as exactly what was installed. [`Dictionary::keeps_secret`] is what decides
    /// coverage; this keeps the record honest.
    pub fn shape_hazards(&self) -> Vec<String> {
        let mut out = Vec::new();
        for e in &self.entries {
            for seg in &e.path {
                if let PathSeg::Literal(word) = seg {
                    if !SecretShape::plain(word) {
                        out.push(format!(
                            "`{}`: the path word {word:?} is not one plain word",
                            e.id
                        ));
                    }
                }
            }
            let mut keys = BTreeSet::new();
            for (pos, tokens) in &e.constraints {
                if !keys.insert(*pos) {
                    out.push(format!("`{}`: `where:` names one capture twice", e.id));
                }
                for t in tokens.iter().filter(|t| !SecretShape::plain(t)) {
                    out.push(format!(
                        "`{}`: the `where:` token {t:?} is not one plain word",
                        e.id
                    ));
                }
            }
        }
        out
    }
}

/// One secret a dictionary destroys, as the server records it: the path (`None` at a capture),
/// the `where:` limits by path index, and the label it is destroyed under. Written as
/// `system tacplus-server $ secret $ |as tacacs-key`, or with limits
/// `protocols $ authentication-key $ |where 1=bgp |as password`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SecretShape {
    pub path: Vec<Option<String>>,
    pub limits: BTreeMap<usize, BTreeSet<String>>,
    pub label: String,
}

impl SecretShape {
    /// A word the text form carries unambiguously: not empty, not `$`, and no whitespace,
    /// comma, `=` or `|`.
    pub fn plain(word: &str) -> bool {
        !word.is_empty()
            && word != "$"
            && !word
                .chars()
                .any(|c| c.is_whitespace() || matches!(c, ',' | '=' | '|'))
    }

    pub fn text(&self) -> String {
        let mut out: Vec<String> = self
            .path
            .iter()
            .map(|s| s.clone().unwrap_or_else(|| "$".to_owned()))
            .collect();
        if !self.limits.is_empty() {
            out.push("|where".to_owned());
            for (at, tokens) in &self.limits {
                out.push(format!(
                    "{at}={}",
                    tokens.iter().cloned().collect::<Vec<_>>().join(",")
                ));
            }
        }
        out.push("|as".to_owned());
        out.push(self.label.clone());
        out.join(" ")
    }

    /// [`SecretShape::text`] read back; `None` for anything it would not have written.
    pub fn parse(text: &str) -> Option<Self> {
        let (head, label) = text.rsplit_once(" |as ")?;
        let (path, limits) = match head.split_once(" |where ") {
            Some((p, l)) => (p, Some(l)),
            None => (head, None),
        };
        let path: Vec<Option<String>> = path
            .split(' ')
            .map(|w| match w {
                "$" => Some(None),
                w if Self::plain(w) => Some(Some(w.to_owned())),
                _ => None,
            })
            .collect::<Option<_>>()?;
        let mut out = BTreeMap::new();
        for limit in limits.into_iter().flat_map(|l| l.split(' ')) {
            let (at, tokens) = limit.split_once('=')?;
            let at: usize = at.parse().ok()?;
            let tokens: BTreeSet<String> = tokens.split(',').map(str::to_owned).collect();
            if tokens.iter().any(|t| !Self::plain(t))
                || path.get(at).is_none_or(Option::is_some)
                || out.insert(at, tokens).is_some()
            {
                return None;
            }
        }
        let shape = Self {
            path,
            limits: out,
            label: label.to_owned(),
        };
        (Self::plain(label) && shape.text() == text).then_some(shape)
    }
}

// ---------------------------------------------------------------------------
// The compiled entry (crate-internal)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PathSeg {
    Literal(String),
    Capture(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KindSpec {
    Fixed(NodeKind),
    /// Resolved from the captured interface name at bind time (§4.7).
    InterfaceLike,
}

/// Every value type a `scalar:` may name in this slice — closed, and welded to
/// `BoundValue` by `bind::value_of`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ValueTy {
    Identifier,
    InterfaceName,
    AuthMethod,
    DhGroup,
    IntegrityAlgorithm,
    EncryptionAlgorithm,
    Seconds,
    Kilobytes,
    IkeVersion,
    IpPrefix,
    InterfaceAddress,
    PeerAddress,
    U32,
    IkePolicyMode,
    IpsecProposalProtocol,
    EstablishTunnels,
    IpsecVpnDfBit,
    AddressFamily,
    /// `11` §4.3's one free-string scalar. Its `parse` cannot fail, which
    /// makes it the only value type here that never produces a
    /// `Diag::ValueUnparsed` — a description binds or the statement did not
    /// match at all.
    Text,
    Fqdn,
    // ---- added 2026-08-15 by the branch-coverage widening. Each one exists
    // ---- because a *measured* section of a documented SRX branch config
    // ---- needed it, not because the catalogue looked incomplete.
    /// `vlans <name> vlan-id N` and `interfaces … unit N vlan-id V`.
    VlanId,
    /// `system time-zone` — `SystemSettings.time_zone`.
    TzName,
    /// `security flow tcp-mss … mss N` — the four `SecurityFlowSettings`
    /// clamp fields are `u16` in the schema, and a value over 65535 is a
    /// typo to diagnose rather than a number to truncate.
    U16,
    /// `cm traffic-group … unit-id N` — `RedundancyGroup.number` is `u8` (#444).
    U8,
    // --- the routing slice (2026-08-15) --------------------------------------
    // `RoutingProtocol` and `ProtocolAdjacency` had inventory rows and a place
    // in the diagram's layer model with nothing behind them, because no
    // dictionary entry could name their field types. These are exactly the slot
    // types `schema/schema.yaml` declares on those two kinds plus the
    // `RoutingInstance.router_id` that carries a Junos `routing-options
    // router-id`; nothing here is speculative surface.
    Ip4Addr,
    /// Either family, because Junos accepts both. Serves `NtpServer.address`
    /// from the branch-coverage widening and the routing slice alike -- the two
    /// slices arrived at the same schema scalar independently, and on merge
    /// (2026-08-15) the duplicate variant was collapsed onto this one rather
    /// than kept as a synonym, because two `ValueTy`s spelling one scalar is a
    /// silent fork waiting for the next `from_name` arm to pick the wrong one.
    IpAddr,
    Asn,
    OspfAreaId,
    Bandwidth,
    RoutingProtocolProtocol,
    ProtocolAdjacencyNetworkType,
    /// Added 2026-08-15 with the OPNsense rules CSV. The schema has carried
    /// `bool` fields since the beginning (`SecurityPolicy.enabled`,
    /// `Zone.tcp_rst`, …) and no dictionary could reach one, because a
    /// `set`-form statement spells a boolean by being present rather than by
    /// carrying a value. A CSV column spells it `0` or `1`, so the type has to
    /// exist for the first time here.
    ///
    /// The accepted spellings are deliberately narrow — `0`/`1` and
    /// `true`/`false`, nothing else. `yes`/`no`/`on`/`off` are NOT accepted:
    /// no OPNsense field was seen to emit them, and inventing an accepted
    /// spelling is inventing a vendor behaviour (ADR-0034). An unrecognised
    /// token is a `ValueUnparsed` diagnostic, which is visible, rather than a
    /// silent `false`, which would read as *"this rule is disabled"* — the
    /// most dangerous wrong answer a firewall tool can give.
    Bool,
    /// The `action` column of an OPNsense firewall rule, mapped onto
    /// `schema/enums/policy_action.yaml` through a token map. Vendor tokens
    /// established 2026-08-15 from two independent sources — the model's
    /// `OptionValues` (Pass/Block/Reject, default `pass`) in
    /// `models/OPNsense/Firewall/Filter.xml` on `opnsense/core` master, and
    /// the manual's prose at `docs.opnsense.org/manual/firewall.html`.
    PolicyAction,
    // --- NAT on firewalls (schema 0.39, 2026-11-02) ---------------------------
    /// A pool's `port 80`. One TCP or UDP port; 0 to 65535.
    L4Port,
    /// `security nat source|destination|static`, read off the path itself.
    NatRuleSetNatType,
    /// `security nat source|destination pool`.
    NatPoolNatType,
    // --- DNS servers (schema 0.47, MOD-12) ------------------------------------
    /// `DnsServer.software`, from a token the entry states (`DnsServerSoftware.unbound`).
    DnsServerSoftware,
    /// `DnsServer.role` (`DnsServerRole.resolver`).
    DnsServerRole,
    // --- load balancers (schema 0.43, F5-4) ------------------------------------
    /// `VirtualServer.protocol`: an IP protocol number. A vendor's word for it (`tcp`) goes
    /// through the dictionary's `IpProtocol` token map first.
    IpProtocol,
    /// `VirtualServer.source_translation`, through the dictionary's token map of the same
    /// name (BIG-IP's `snat` is the schema's `snat_pool`).
    VirtualServerSourceTranslation,
    /// `Address.family`, read off the address itself (`10.1.20.2/24` is inet, `2001:db8::2/64`
    /// inet6), for a platform that writes both with one keyword (BIG-IP's `net self … address`).
    FamilyOfAddress,
    /// A bare address read as the prefix of that one host (`192.168.1.10` is
    /// `192.168.1.10/32`, `2001:db8::1` is `2001:db8::1/128`). An address
    /// with a `/` in it is not one: it fails, and a network is read as one.
    HostPrefix,
}

impl ValueTy {
    fn from_name(name: &str) -> Option<ValueTy> {
        Some(match name {
            "Identifier" => ValueTy::Identifier,
            "InterfaceName" => ValueTy::InterfaceName,
            "Text" => ValueTy::Text,
            "Fqdn" => ValueTy::Fqdn,
            "AuthMethod" => ValueTy::AuthMethod,
            "DhGroup" => ValueTy::DhGroup,
            "IntegrityAlgorithm" => ValueTy::IntegrityAlgorithm,
            "EncryptionAlgorithm" => ValueTy::EncryptionAlgorithm,
            "Seconds" => ValueTy::Seconds,
            "Kilobytes" => ValueTy::Kilobytes,
            "IkeVersion" => ValueTy::IkeVersion,
            "IpPrefix" => ValueTy::IpPrefix,
            "InterfaceAddress" => ValueTy::InterfaceAddress,
            "PeerAddress" => ValueTy::PeerAddress,
            "u32" => ValueTy::U32,
            "IkePolicyMode" => ValueTy::IkePolicyMode,
            "IpsecProposalProtocol" => ValueTy::IpsecProposalProtocol,
            "EstablishTunnels" => ValueTy::EstablishTunnels,
            "IpsecVpnDfBit" => ValueTy::IpsecVpnDfBit,
            "AddressFamily" => ValueTy::AddressFamily,
            "VlanId" => ValueTy::VlanId,
            "TzName" => ValueTy::TzName,
            "u16" => ValueTy::U16,
            "u8" => ValueTy::U8,
            "Ip4Addr" => ValueTy::Ip4Addr,
            "IpAddr" => ValueTy::IpAddr,
            "Asn" => ValueTy::Asn,
            "OspfAreaId" => ValueTy::OspfAreaId,
            "Bandwidth" => ValueTy::Bandwidth,
            "RoutingProtocolProtocol" => ValueTy::RoutingProtocolProtocol,
            "ProtocolAdjacencyNetworkType" => ValueTy::ProtocolAdjacencyNetworkType,
            "bool" => ValueTy::Bool,
            "PolicyAction" => ValueTy::PolicyAction,
            "L4Port" => ValueTy::L4Port,
            "NatRuleSetNatType" => ValueTy::NatRuleSetNatType,
            "NatPoolNatType" => ValueTy::NatPoolNatType,
            "DnsServerSoftware" => ValueTy::DnsServerSoftware,
            "DnsServerRole" => ValueTy::DnsServerRole,
            "HostPrefix" => ValueTy::HostPrefix,
            "IpProtocol" => ValueTy::IpProtocol,
            "VirtualServerSourceTranslation" => ValueTy::VirtualServerSourceTranslation,
            "FamilyOfAddress" => ValueTy::FamilyOfAddress,
            _ => return None,
        })
    }

    /// The token-map name this type consults before parsing, if any.
    pub(crate) fn token_map(self) -> Option<&'static str> {
        match self {
            ValueTy::DhGroup => Some("DhGroup"),
            ValueTy::IntegrityAlgorithm => Some("IntegrityAlgorithm"),
            // Junos spells OSPFv3 `ospf3` and the schema spells it `ospf_v3`;
            // Junos spells the OSPF network type `p2p`/`nbma` and the schema
            // spells them `point_to_point`/`non_broadcast`. Both are vendor
            // spellings, which is what a token map is for — the alternative is
            // a second enum in the IR that means the same thing.
            ValueTy::RoutingProtocolProtocol => Some("RoutingProtocolProtocol"),
            ValueTy::ProtocolAdjacencyNetworkType => Some("ProtocolAdjacencyNetworkType"),
            ValueTy::PolicyAction => Some("PolicyAction"),
            // OPNsense names a NAT section, not its kind: `snatrules` is source
            // NAT, `onetoone` is static. Junos writes the type itself, so its
            // dictionary defines no such map and the word is read as it is.
            ValueTy::NatRuleSetNatType => Some("NatRuleSetNatType"),
            // BIG-IP writes a port and a protocol by name (`10.2.3.11:http`, `ip-protocol tcp`;
            // F5 tmsh reference 17.0.0, `ltm pool` and `ltm virtual`, read 2026-12-19). A
            // dictionary with no such map reads the word as it is, and a name fails the number.
            ValueTy::L4Port => Some("L4Port"),
            ValueTy::IpProtocol => Some("IpProtocol"),
            ValueTy::VirtualServerSourceTranslation => Some("VirtualServerSourceTranslation"),
            _ => None,
        }
    }

    /// **Closed**, for the one purpose `secret_exempt` needs it: the type's
    /// parser accepts a bounded, structurally-constrained vocabulary — a
    /// fixed Rust enum, a network-address or duration shape, or a plain
    /// number — and so cannot carry a printable credential of realistic
    /// shape. `Summer2026!` is not a legal `DhGroup`, `Seconds`, `IpAddr` or
    /// `Bool`, and a `secret_exempt` review cannot make it one.
    ///
    /// The cheapest honest predicate this catalogue supports is therefore
    /// the negative: name the handful of types this module gives raw or
    /// near-raw `String` storage, and closed is everything else. Five
    /// qualify, each by its own `fathom_ir::scalar` doc comment: `Text`
    /// ("the one free-string scalar"), `Identifier` ("validated, never
    /// normalised" — free text once past the charset check),
    /// `InterfaceName` ("carries the raw text only"), `Fqdn` (DNS-shaped but
    /// still string content, and a password missing only the handful of
    /// punctuation marks DNS forbids reads as one), and `TzName` ("stored as
    /// written"). An operator's password-shaped text passes through every
    /// one of them unmolested, so none is ever closed — allowlisted shape or
    /// not.
    ///
    /// `DhGroup` is explicitly NOT a closed set of numbers (its own doc:
    /// "any 1..=65535 IANA transform-type-4 number") — but the property this
    /// predicate needs is not "closed vocabulary", it is "cannot hold free
    /// text", and a `u16` cannot, regardless of how many values it admits.
    pub(crate) fn is_closed(self) -> bool {
        !matches!(
            self,
            ValueTy::Text
                | ValueTy::Identifier
                | ValueTy::InterfaceName
                | ValueTy::Fqdn
                | ValueTy::TzName
        )
    }
}

/// The `set{…}` enum fields this slice appends into (§4.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SetEnumTy {
    Family,
    HostService,
    /// `host-inbound-traffic protocols ospf|bgp|bfd|all`. The twin of
    /// `HostService` on both `Zone` and the `ZoneMember` edge; its absence
    /// was why `set security zones security-zone trust host-inbound-traffic
    /// protocols all` was residue while the `system-services` line beside it
    /// bound (measured 2026-08-15).
    HostProtocol,
}

impl SetEnumTy {
    fn from_name(name: &str) -> Option<SetEnumTy> {
        match name {
            "Family" => Some(SetEnumTy::Family),
            "HostService" => Some(SetEnumTy::HostService),
            "HostProtocol" => Some(SetEnumTy::HostProtocol),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum ValueSpec {
    From {
        from: String,
        ty: ValueTy,
    },
    ConstEnum {
        ty: ValueTy,
        token: String,
    },
    AppendFrom {
        ty: SetEnumTy,
        from: String,
    },
    AppendConst {
        ty: SetEnumTy,
        token: String,
    },
    /// A Junos *flag* statement — `passive;`, `disable;` — whose whole content
    /// is its own presence. There is no argument to capture, so the value
    /// cannot come `from:` anywhere: the entry states it, and the entry's path
    /// is what makes the statement true. Written as a full `bool` rather than
    /// a presence marker because the schema slot is `bool` and a future
    /// `passive false` (Junos `delete`, or a vendor that spells the negative)
    /// has somewhere to land without a second construct.
    ///
    /// The polarity lives in the corpus because it is a vendor fact: Junos
    /// spells the negative (`set interfaces ge-0/0/4 disable`) and the IR
    /// stores the positive (`Interface.admin_up`), so a hard-coded `true` here
    /// would make `disable` unmodellable.
    ConstBool {
        value: bool,
    },
    /// `14` §9.1: the binder constructs the placeholder from the entry's
    /// label and never reads the redacted argument's text.
    Secret {
        label: SecretLabel,
    },
    /// `PolicySet.scope` for a zone pair: the two captured zone names, each
    /// resolved to the `Zone` node of that name in the fragment (created if
    /// the paste says nothing else about it). A scope holds node ids, so it
    /// is the one value a dictionary cannot spell with `scalar:`.
    ZonePair {
        from: String,
        to: String,
    },
    /// `AddressObject.value` as a prefix, from one captured `a.b.c.d/n`.
    AddressPrefix {
        from: String,
    },
    /// `Address.value` from two captures of one statement: an address and its
    /// prefix length, as OPNsense writes them in two elements (`ipaddr`,
    /// `subnet`). Joined only here, in the binder, after each has been checked
    /// on its own; the file's own text is never rewritten.
    InterfaceAddressParts {
        addr: String,
        len: String,
    },
    /// One `StaticRoute.next_hop` from a captured token: an address, or
    /// `name.unit` of an interface unit in the same paste. Appends.
    NextHopFrom {
        from: String,
    },
    /// The next hops with no argument (`discard`, `reject`). Appends.
    NextHopConst {
        token: NextHopConst,
    },
    /// One element of a `0..n` list of plain scalars (`NatRule.match_source`,
    /// `match_destination`, `match_destination_port`), from one capture.
    /// Appends, in the order the statements said them; a repeat is coalesced.
    AppendScalar {
        ty: ListTy,
        from: String,
    },
    /// `NatRuleSet.from` / `.to`. A zone resolves at once (made by name, as a
    /// policy's zone pair is); an interface unit waits for the whole paste,
    /// as a next hop's does, because `security` prints before `interfaces`.
    NatScope {
        scope: NatScopeSpec,
        from: String,
    },
    /// `NatRule.then`.
    NatAction {
        action: NatActionSpec,
    },
}

/// The plain scalars a `0..n` list field can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListTy {
    IpPrefix,
    L4Port,
    /// `DnsServer.forwarders`: addresses outside the design, in the order the paste says them.
    IpAddr,
}

/// Which `NatScope` a capture names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NatScopeSpec {
    Zone,
    InterfaceUnit,
}

/// A NAT rule's `then`: the two argument-less actions, or one that carries a
/// captured pool name or prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NatActionSpec {
    Interface,
    Off,
    Pool { from: String },
    Static { from: String },
}

/// The argument-less next hops (`11` §6.5's `NextHop::Discard` / `Reject`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NextHopConst {
    Discard,
    Reject,
}

#[derive(Debug, Clone)]
pub(crate) struct FieldSpec {
    pub(crate) field: String,
    pub(crate) value: ValueSpec,
}

#[derive(Debug, Clone)]
pub(crate) struct NodeSpec {
    pub(crate) kind: KindSpec,
    pub(crate) owner: Option<usize>,
    /// Capture names (without the leading `$`) that together identify the
    /// node. One name is the common case; more than one is a composite key —
    /// the resolved capture texts are joined with `'\0'` at bind time, which
    /// is safe because `Identifier::parse` requires printable ASCII and can
    /// never contain a NUL byte. `None` means the node has no key at all
    /// (e.g. a fieldless singleton `PolicySet` in the OPNsense dictionary).
    pub(crate) key: Option<Vec<String>>,
    /// `key_const:` -- a word the entry itself states, as the node's key, for a node that is told
    /// apart from its siblings by what it is and not by anything the paste names (`unbound` and
    /// `dnsmasq`, two DnsServers on one device, MOD-12). Never both with `key`.
    pub(crate) key_const: Option<String>,
    /// `true` when this entry should assign `<kind>.ordinal` the moment the
    /// node is FIRST created under its owner — see `load_key`'s neighbour
    /// `ordinal_from_position` on `EdgeSpec` for the edge-side sibling
    /// mechanism, which this is not: that one numbers tokens within a single
    /// bracket list, this one numbers statements across separate lines.
    pub(crate) ordinal_on_create: bool,
    pub(crate) fields: Vec<FieldSpec>,
}

#[derive(Debug, Clone)]
pub(crate) enum EdgeTarget {
    ByName {
        kind: NodeKind,
        from: String,
        also: Option<NodeKind>,
        /// `prefix: Port-Channel`: the name is the capture with this stated
        /// before it (`channel-group 3` names `Port-Channel3` on Arista).
        prefix: Option<String>,
    },
    InterfaceUnit {
        from: String,
    },
    /// `to: { node: n1 }`: another node the same entry binds (an SVI's VLAN
    /// and the unit that routes it, read off one line).
    Node(usize),
}

#[derive(Debug, Clone)]
pub(crate) struct EdgeSpec {
    pub(crate) kind: EdgeKind,
    pub(crate) from: usize,
    pub(crate) to: EdgeTarget,
    pub(crate) ordinal_from_position: bool,
    pub(crate) fields: Vec<FieldSpec>,
}

#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub(crate) id: String,
    pub(crate) path: Vec<PathSeg>,
    pub(crate) partial: bool,
    pub(crate) secret: Option<RedactLabel>,
    pub(crate) secret_exempt: bool,
    /// `where:` — the tokens a named capture is allowed to take, as
    /// (path index, allowed tokens) with the tokens sorted. Empty on an
    /// unconstrained entry, which is nearly all of them.
    ///
    /// WHY THIS EXISTS. A free capture claims every token in its position, and
    /// Junos reuses statement SHAPES across protocols that share nothing else.
    /// `[protocols, $proto, group, $g, neighbor, $n]` was written for BGP and
    /// also claimed RIP's `neighbor neighbor-name` at
    /// `[edit protocols rip group group-name ]` -- documented, and its
    /// `neighbor-name` is an INTERFACE name, not a peer address
    /// (https://www.juniper.net/documentation/us/en/software/junos/cli-reference/topics/ref/statement/neighbor-edit-protocols-rip.html,
    /// read 2026-08-15). One legal RIP line therefore put a `rip`
    /// `RoutingProtocol` and a fieldless `ProtocolAdjacency` into the estate of
    /// record: a peer that does not exist, in the register the product asks to
    /// be trusted. Same mechanism, smaller blast radius: `set protocols ospf
    /// local-as 65001` and `set protocols bgp reference-bandwidth 100` are not
    /// legal Junos and both bound.
    ///
    /// REJECTED ALTERNATIVE: spell the protocol as a path LITERAL and drop the
    /// capture. It works, and it costs the two things the capture buys --
    /// `key: "$proto"`, which is what keeps `ospf` and `ospf3` from colliding
    /// onto one `RoutingProtocol` node, and `from: "$proto"`, which is what
    /// carries the protocol word through the `ospf3 -> ospf_v3` token map into
    /// the field. Recovering both means one entry per protocol word plus a
    /// `const_enum` per entry: ten OSPF entries where there are five, and a
    /// second place for the token map to be forgotten.
    pub(crate) constraints: Vec<(usize, Vec<String>)>,
    pub(crate) nodes: Vec<NodeSpec>,
    pub(crate) edges: Vec<EdgeSpec>,
}

impl Entry {
    /// The token index a capture name occupies in this entry's path.
    pub(crate) fn capture_pos(&self, name: &str) -> Option<usize> {
        self.path
            .iter()
            .position(|s| matches!(s, PathSeg::Capture(n) if n == name))
    }

    /// Does this entry's `where:` hold against a statement's segments?
    ///
    /// Unconstrained entries answer `true` without looking, which is every
    /// entry that does not spell a `where:`.
    ///
    /// A statement that FAILS this test matches no entry, so the ingest gate
    /// treats it as unknown: every token from the longest known prefix is an
    /// argument, the base64 detector is armed, and the raw secret-word walk
    /// runs over the physical line. That is strictly more destruction than a
    /// match, so narrowing a capture can never open a credential path.
    pub(crate) fn constraints_hold(&self, segs: &[&str]) -> bool {
        self.constraints.iter().all(|(at, allowed)| {
            segs.get(*at)
                .is_some_and(|t| allowed.iter().any(|a| a == t))
        })
    }

    /// The last capture position — the argument the path detector redacts on
    /// a `secret:` entry (§12 item 15).
    pub(crate) fn secret_pos(&self) -> Option<usize> {
        self.path
            .iter()
            .rposition(|s| matches!(s, PathSeg::Capture(_)))
    }
}

#[derive(Debug, Clone, Default)]
struct DictNode {
    /// Literal children, sorted by segment text for deterministic iteration.
    literal: Vec<(String, usize)>,
    /// At most one capture child. Literal always wins (`14` §6.3).
    capture: Option<usize>,
    entry: Option<usize>,
}

/// One statement's dictionary lookup, computed once and read by both the gate
/// and the binder so the two can never disagree about what a path means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Match {
    pub(crate) entry: Option<usize>,
    /// Segments the matched entry consumed; 0 when nothing matched.
    pub(crate) consumed: usize,
    /// Leading path segments the trie recognised (`14` §8.3's `Unmapped`).
    pub(crate) known_prefix: usize,
}

impl Dictionary {
    pub(crate) fn entry(&self, idx: usize) -> Option<&Entry> {
        self.entries.get(idx)
    }

    pub(crate) fn token_map(&self, map: &str, token: &str) -> Option<&str> {
        self.token_maps.get(map)?.get(token).map(|s| s.as_str())
    }

    pub(crate) fn field_key(&self, owner: &str, field: &str) -> Option<u32> {
        self.field_keys.get(&format!("{owner}.{field}")).copied()
    }

    pub(crate) fn is_known_segment(&self, seg: &str) -> bool {
        self.known_segments.contains(seg)
    }

    pub(crate) fn match_statements(&self, tree: &StmtTree, stmts: &[Stmt]) -> Vec<Match> {
        stmts
            .iter()
            .map(|stmt| {
                let segs: Vec<&str> = stmt
                    .path
                    .iter()
                    .map(|idx| crate::shape::seg_text(tree, *idx))
                    .collect();
                self.lookup(&segs).0
            })
            .collect()
    }

    /// The trie walk (`14` §6.3): literal first, capture as fallback,
    /// backtracking when a branch dead-ends, deepest terminal wins, hard
    /// budget of [`VISIT_BUDGET`] node visits. Iterative with an explicit
    /// stack — never recursive on user-controlled depth (`14` §11.6).
    ///
    /// Returns the match and the visit count, which is what the load-time
    /// budget gate measures.
    pub(crate) fn lookup(&self, segs: &[&str]) -> (Match, usize) {
        struct Frame {
            node: usize,
            depth: usize,
            stage: u8,
            /// Edges already followed from this node. The second and later
            /// ones cost an extra visit: the node is re-inspected on
            /// backtrack (§4.7's visit definition).
            taken: u8,
        }
        let mut visits = 1usize; // the root counts one
        let mut best: Option<(usize, usize)> = None; // (entry, depth)
        let mut known_prefix = 0usize;
        // The shallowest position at which a `where:` turned this statement
        // away. See the clamp below `known_prefix`'s final value for what it
        // is for; `usize::MAX` means "no entry was rejected".
        let mut rejected_at = usize::MAX;
        let mut stack = vec![Frame {
            node: 0,
            depth: 0,
            stage: 0,
            taken: 0,
        }];
        while let Some(frame) = stack.last_mut() {
            let node = match self.trie.get(frame.node) {
                Some(n) => n,
                None => break,
            };
            if frame.stage == 0 {
                if frame.depth > known_prefix {
                    known_prefix = frame.depth;
                }
                // The `where:` test runs HERE, at the terminal, and not in the
                // trie walk: the trie folds every capture at a node onto one
                // child, so `protocols $proto` is a single edge shared by the
                // OSPF and BGP entries and there is nothing per-entry to gate
                // on until an entry is in hand. Rejecting at the terminal
                // leaves the walk itself untouched -- `known_prefix` and the
                // visit budget are unchanged -- and lets a shorter `partial`
                // entry still win, which is what should happen.
                if let Some(e) = node.entry {
                    let entry = self.entries.get(e);
                    let holds = entry.is_some_and(|entry| entry.constraints_hold(segs));
                    if holds {
                        if best.map(|(_, d)| frame.depth > d).unwrap_or(true) {
                            best = Some((e, frame.depth));
                        }
                    } else if let Some(entry) = entry {
                        // Where the statement stopped being the entry the trie
                        // walked to. The first constrained position is the
                        // divergence point by definition: everything before it
                        // agreed, everything from it on is a statement this
                        // dictionary has never described.
                        if let Some(at) = entry.constraints.iter().map(|(at, _)| *at).min() {
                            rejected_at = rejected_at.min(at);
                        }
                    }
                }
            }
            if visits >= VISIT_BUDGET {
                break;
            }
            let token = segs.get(frame.depth).copied();
            let next = match (frame.stage, token) {
                (0, Some(t)) => {
                    frame.stage = 1;
                    node.literal
                        .binary_search_by(|(seg, _)| seg.as_str().cmp(t))
                        .ok()
                        .and_then(|i| node.literal.get(i))
                        .map(|(_, child)| *child)
                }
                (1, Some(_)) => {
                    frame.stage = 2;
                    node.capture
                }
                _ => {
                    frame.stage = 3;
                    None
                }
            };
            match next {
                Some(child) => {
                    let depth = frame.depth + 1;
                    visits += if frame.taken == 0 { 1 } else { 2 };
                    frame.taken = frame.taken.saturating_add(1);
                    stack.push(Frame {
                        node: child,
                        depth,
                        stage: 0,
                        taken: 0,
                    });
                }
                None => {
                    if frame.stage >= 3 {
                        stack.pop();
                    }
                }
            }
        }
        let (entry, consumed) = match best {
            Some((e, d)) => (Some(e), d),
            None => (None, 0),
        };

        // TWO CLAMPS ON `known_prefix`, BOTH SECURITY GUARDS. The gate turns
        // `known_prefix` into the argument list for an unmatched statement
        // (`redact::gate_statement`: `args.extend(known_prefix..segs.len())`),
        // so a `known_prefix` that is too LARGE means tokens nobody looks at.
        //
        // (a) A statement rejected by a `where:` still walked the trie to full
        //     depth, because the trie is shared and knows nothing about
        //     constraints. Found by its own regression test, not by review:
        //     `set protocols rip group G neighbor ge-0/0/9.0
        //     authentication-key <key>` reached depth 8 of 8, `args` came out
        //     EMPTY, and the key was stored verbatim. Narrowing a capture had
        //     silently disarmed the gate on the statements it narrowed away —
        //     the precise mistake this whole reconciliation exists to fix,
        //     reintroduced one layer down. Clamping to the divergence point
        //     puts every token from the rejected capture onward back in front
        //     of the detectors.
        //
        // (b) The general case, which predates `where:`: if the trie happens
        //     to spell a statement's whole path without terminating on an
        //     entry, `known_prefix == segs.len()` and `args` is empty for that
        //     reason alone. A set-form statement's last token is its argument
        //     by construction, so when NOTHING matched it is always examined.
        //     This can only add detector work; a token still has to trip a
        //     detector to be destroyed, and a bare keyword trips none.
        if entry.is_none() {
            known_prefix = known_prefix.min(rejected_at);
            known_prefix = known_prefix.min(segs.len().saturating_sub(1));
        }

        (
            Match {
                entry,
                consumed,
                known_prefix,
            },
            visits,
        )
    }
}

// ---------------------------------------------------------------------------
// Loading and the gates
// ---------------------------------------------------------------------------

fn err(file: &str, line: usize, gate: DictGate, message: impl Into<String>) -> DictError {
    DictError {
        file: file.to_owned(),
        line,
        gate,
        message: message.into(),
    }
}

/// `YYYY-MM-DD` shape only — four digits, a hyphen, two digits, a hyphen, two
/// digits. `source.read_on` is a provenance record, not a `Date` scalar, so
/// this checks shape and stops there; a real calendar/range check is not
/// this gate's job.
fn is_date_shaped(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 10
        && bytes.get(4) == Some(&b'-')
        && bytes.get(7) == Some(&b'-')
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
}

fn label_from_token(token: &str) -> Option<RedactLabel> {
    [
        RedactLabel::Psk,
        RedactLabel::CertKey,
        RedactLabel::SnmpCommunity,
        RedactLabel::TacacsKey,
        RedactLabel::Password,
        RedactLabel::Unknown,
    ]
    .into_iter()
    .find(|l| l.token() == token)
}

impl Dictionary {
    /// The filesystem-free load path, so the gates can be exercised against
    /// synthetic sources in unit tests.
    pub(crate) fn from_sources(
        sources: &[(String, String)],
        field_keys: BTreeMap<String, u32>,
    ) -> Result<Dictionary, DictError> {
        let mut platform: Option<String> = None;
        let mut entries: Vec<Entry> = Vec::new();
        let mut token_maps: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();

        for (name, text) in sources {
            let root = parse_profile(text, Profile::Corpus)
                .map_err(|e| err(name, e.line, DictGate::Parse, e.message))?;
            let plat = root
                .get("platform")
                .and_then(|n| n.as_str())
                .ok_or_else(|| err(name, root.line, DictGate::Parse, "missing `platform`"))?;
            match &platform {
                None => platform = Some(plat.to_owned()),
                Some(p) if p == plat => {}
                Some(p) => {
                    return Err(err(
                        name,
                        root.line,
                        DictGate::Parse,
                        format!("platform `{plat}` disagrees with `{p}`"),
                    ))
                }
            }
            // Provenance is a file-level requirement, not just a
            // `token_maps` one — corpus content is corpus content whether it
            // is a token table or an ordinary entry. Citations used to live
            // as YAML comments, which is prose a gate cannot see; `source`
            // makes the citation and its read date part of the checked file
            // (`docs/90-decisions/adr-0044-…` §7, 2026-09-19).
            let source = root.get("source").ok_or_else(|| {
                err(
                    name,
                    root.line,
                    DictGate::SourceMissing,
                    "missing `source: { cite, read_on }` — every dictionary file must record \
                     what it was read from and when",
                )
            })?;
            let cite = source.get("cite").and_then(|n| n.as_str()).ok_or_else(|| {
                err(
                    name,
                    source.line,
                    DictGate::SourceMissing,
                    "`source.cite` is missing",
                )
            })?;
            if cite.trim().is_empty() {
                return Err(err(
                    name,
                    source.line,
                    DictGate::SourceMissing,
                    "`source.cite` is empty or whitespace-only",
                ));
            }
            let read_on = source
                .get("read_on")
                .and_then(|n| n.as_str())
                .ok_or_else(|| {
                    err(
                        name,
                        source.line,
                        DictGate::SourceMissing,
                        "`source.read_on` is missing",
                    )
                })?;
            if !is_date_shaped(read_on) {
                return Err(err(
                    name,
                    source.line,
                    DictGate::SourceMissing,
                    format!("`source.read_on`: `{read_on}` is not shaped `YYYY-MM-DD`"),
                ));
            }
            let reviewed_by_file = root
                .get("reviewed_by")
                .and_then(|n| n.as_str())
                .map(|s| s.trim())
                .unwrap_or("");
            if reviewed_by_file.is_empty() {
                return Err(err(
                    name,
                    root.line,
                    DictGate::ReviewedByMissing,
                    "every dictionary file needs a non-empty file-level `reviewed_by` \
                     (invariant 10) — not only files with `token_maps`",
                ));
            }
            if let Some(maps) = root.get("token_maps") {
                load_token_maps(name, maps, &mut token_maps)?;
            }
            if let Some(list) = root.get("entries") {
                let items = list.as_seq().ok_or_else(|| {
                    err(name, list.line, DictGate::Parse, "`entries` is not a list")
                })?;
                for item in items {
                    entries.push(load_entry(name, item, &field_keys)?);
                }
            }
        }

        let platform = platform.unwrap_or_default();
        gate_shadowing(&entries)?;
        gate_secret_coupling(&entries)?;

        let mut known_segments = BTreeSet::new();
        for entry in &entries {
            for seg in &entry.path {
                if let PathSeg::Literal(text) = seg {
                    known_segments.insert(text.clone());
                }
            }
        }

        let trie = build_trie(&entries)?;
        let dict = Dictionary {
            platform,
            entries,
            trie,
            token_maps,
            field_keys,
            known_segments,
        };
        gate_lookup_budget(&dict)?;
        Ok(dict)
    }
}

fn load_token_maps(
    file: &str,
    maps: &Node,
    out: &mut BTreeMap<String, BTreeMap<String, String>>,
) -> Result<(), DictError> {
    let entries = maps.as_map().ok_or_else(|| {
        err(
            file,
            maps.line,
            DictGate::Parse,
            "`token_maps` is not a map",
        )
    })?;
    for (name, node) in entries {
        if ValueTy::from_name(name)
            .and_then(|t| t.token_map())
            .is_none()
        {
            return Err(err(
                file,
                node.line,
                DictGate::TokenMapUnknown,
                format!("`{name}` is not a type this slice token-maps"),
            ));
        }
        let rows = node.as_map().ok_or_else(|| {
            err(
                file,
                node.line,
                DictGate::Parse,
                format!("token map `{name}` is not a map"),
            )
        })?;
        let mut table = BTreeMap::new();
        for (token, value) in rows {
            let text = match &value.value {
                Value::Str(s) => s.clone(),
                Value::Int(i) => i.to_string(),
                _ => {
                    return Err(err(
                        file,
                        value.line,
                        DictGate::Parse,
                        format!("token map `{name}` value for `{token}` is not text"),
                    ))
                }
            };
            table.insert(token.clone(), text);
        }
        out.insert(name.clone(), table);
    }
    Ok(())
}

fn load_entry(
    file: &str,
    node: &Node,
    field_keys: &BTreeMap<String, u32>,
) -> Result<Entry, DictError> {
    let line = node.line;
    let id = node
        .get("id")
        .and_then(|n| n.as_str())
        .ok_or_else(|| err(file, line, DictGate::Parse, "entry has no `id`"))?
        .to_owned();
    if node.get("versions").and_then(|n| n.as_str()).is_none() {
        return Err(err(
            file,
            line,
            DictGate::Parse,
            format!("`{id}` has no `versions`"),
        ));
    }
    if node.get("reviewed_by").and_then(|n| n.as_str()).is_none() {
        return Err(err(
            file,
            line,
            DictGate::ReviewedByMissing,
            format!("`{id}` has no `reviewed_by` (invariant 10)"),
        ));
    }
    let path_node = node
        .get("path")
        .ok_or_else(|| err(file, line, DictGate::Parse, format!("`{id}` has no `path`")))?;
    let mut path = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for seg in path_node.as_seq().ok_or_else(|| {
        err(
            file,
            path_node.line,
            DictGate::Parse,
            "`path` is not a list",
        )
    })? {
        let text = seg
            .as_str()
            .map(|s| s.to_owned())
            .unwrap_or_else(|| seg.scalar_display());
        if let Some(name) = text.strip_prefix('$') {
            if !seen.insert(name.to_owned()) {
                return Err(err(
                    file,
                    seg.line,
                    DictGate::CaptureArity,
                    format!("`{id}` repeats capture `${name}`"),
                ));
            }
            path.push(PathSeg::Capture(name.to_owned()));
        } else {
            path.push(PathSeg::Literal(text));
        }
    }
    if path.is_empty() {
        return Err(err(
            file,
            line,
            DictGate::Parse,
            format!("`{id}` has an empty path"),
        ));
    }

    let partial = node
        .get("partial")
        .and_then(|n| n.as_bool())
        .unwrap_or(false);
    let secret = match node.get("secret") {
        None => None,
        Some(s) => {
            let token = s.get("label").and_then(|n| n.as_str()).ok_or_else(|| {
                err(
                    file,
                    s.line,
                    DictGate::SecretCoupling,
                    format!("`{id}` has `secret` without a `label`"),
                )
            })?;
            Some(label_from_token(token).ok_or_else(|| {
                err(
                    file,
                    s.line,
                    DictGate::SecretCoupling,
                    format!("`{id}`: `{token}` is not a RedactLabel token"),
                )
            })?)
        }
    };
    let secret_exempt = match node.get("secret_exempt") {
        None => false,
        Some(s) => {
            if s.get("reason").and_then(|n| n.as_str()).is_none() {
                return Err(err(
                    file,
                    s.line,
                    DictGate::SecretCoupling,
                    format!("`{id}`: `secret_exempt` needs a written `reason`"),
                ));
            }
            // A written `reason` is a request, not a grant (`14` §9.1,
            // ADR-0044). Only a path shape `SECRET_EXEMPT_ALLOWLIST` names is
            // honoured; every other shape is refused here, however good the
            // reason reads, because the alternative is a dictionary file
            // vetoing the redaction gate on its own signature.
            if !secret_exempt_allowed(&path) {
                return Err(err(
                    file,
                    s.line,
                    DictGate::SecretCoupling,
                    format!(
                        "`{id}`: `secret_exempt` is not granted for this path shape. A \
                         dictionary may ask for an exemption with a written `reason`, but only \
                         a shape core's `SECRET_EXEMPT_ALLOWLIST` (crates/fathom-ingest/src/\
                         dict.rs) names is honoured — the grant is made in core, never in a \
                         dictionary file, because a dictionary can never lower the redaction \
                         gate (ADR-0044)"
                    ),
                ));
            }
            true
        }
    };

    // `where: { <capture>: [<token>, …] }`. Gated hard on both halves: a
    // constraint naming a capture the path does not hold is a typo that would
    // silently constrain nothing, and an empty token list is an entry that can
    // never match, which is a mistake rather than an intention.
    let mut constraints: Vec<(usize, Vec<String>)> = Vec::new();
    if let Some(w) = node.get("where") {
        let map = w.as_map().ok_or_else(|| {
            err(
                file,
                w.line,
                DictGate::Parse,
                format!("`{id}`: `where` is not a map of capture to token list"),
            )
        })?;
        for (name, list) in map {
            let at = path
                .iter()
                .position(|s| matches!(s, PathSeg::Capture(n) if n == name))
                .ok_or_else(|| {
                    err(
                        file,
                        list.line,
                        DictGate::CaptureArity,
                        format!("`{id}`: `where` names `${name}`, which is not in path"),
                    )
                })?;
            let seq = list.as_seq().ok_or_else(|| {
                err(
                    file,
                    list.line,
                    DictGate::Parse,
                    format!("`{id}`: `where.{name}` is not a list of tokens"),
                )
            })?;
            let mut allowed: Vec<String> = seq
                .iter()
                .map(|n| {
                    n.as_str()
                        .map(|t| t.to_owned())
                        .unwrap_or_else(|| n.scalar_display())
                })
                .collect();
            if allowed.is_empty() {
                return Err(err(
                    file,
                    list.line,
                    DictGate::Parse,
                    format!("`{id}`: `where.{name}` is empty, so the entry can never match"),
                ));
            }
            // Deduplicated by a quadratic scan, and NEITHER this list nor the
            // constraint list is sorted. Both were, for two lines, and the two
            // lines cost 5 963 BYTES OF MODULE -- measured, by diffing the byte
            // census function-for-function against a build without them.
            // `Vec<String>::sort` and `Vec<(usize, Vec<String>)>::sort_by_key`
            // each monomorphise the whole of `core::slice::sort` (drift,
            // quicksort, stable_partition, smallsort) for their element type,
            // and they were doing it for lists that hold one or two items.
            //
            // Nothing observable depends on either order: `constraints_hold`
            // is an `all()` over an `any()` and the divergence point is a
            // `min()`, all three order-independent. Invariant 9 asks for
            // determinism in what is emitted, and the YAML's own order is
            // already deterministic. Against 13 679 bytes of headroom, tidiness
            // at 6 KB is not tidiness.
            // `retain` with a seen-set, rather than indexing: the crate denies
            // `clippy::indexing_slicing`, and a dedup that can panic on a
            // corpus file is a worse trade than one extra small allocation on
            // a list of one or two tokens. Still no sort -- see above.
            let mut seen: Vec<String> = Vec::with_capacity(allowed.len());
            allowed.retain(|t| {
                if seen.iter().any(|s| s == t) {
                    false
                } else {
                    seen.push(t.clone());
                    true
                }
            });
            constraints.push((at, allowed));
        }
    }

    let mut nodes: Vec<NodeSpec> = Vec::new();
    let mut edges: Vec<EdgeSpec> = Vec::new();
    if let Some(binds) = node.get("binds") {
        let mut names: Vec<String> = Vec::new();
        if let Some(list) = binds.get("nodes") {
            for spec in list
                .as_seq()
                .ok_or_else(|| err(file, list.line, DictGate::Parse, "`nodes` is not a list"))?
            {
                let (name, node_spec) = load_node(file, &id, spec, &names, &path, field_keys)?;
                names.push(name);
                nodes.push(node_spec);
            }
        }
        if let Some(list) = binds.get("edges") {
            for spec in list
                .as_seq()
                .ok_or_else(|| err(file, list.line, DictGate::Parse, "`edges` is not a list"))?
            {
                edges.push(load_edge(file, &id, spec, &names, &path, field_keys)?);
            }
        }
    }

    // An allowlisted `secret_exempt` still has to be honest about what it
    // binds. It is granted on the strength of a claim about the ARGUMENT's
    // shape (the field card's `perfect-forward-secrecy keys group14`: "the
    // argument is a Diffie-Hellman group, not a key"), and the only way that
    // claim can be checked by the gate rather than merely asserted in a
    // comment is to require the field that carries the argument into the
    // graph to use a `ValueTy` that cannot hold a credential — never
    // `Text`/`Identifier`/`InterfaceName`/`Fqdn`/`TzName` (`ValueTy::is_closed`).
    // Unbound is refused too: a grant that binds nothing has nothing to check
    // it against, and "trust the comment" is exactly what this whole fix
    // exists to stop doing.
    if secret_exempt {
        if let Some(seg) = path.iter().rev().find(|s| matches!(s, PathSeg::Capture(_))) {
            let PathSeg::Capture(cap_name) = seg else {
                unreachable!("find matched only Capture segments");
            };
            let bound: Vec<ValueTy> = nodes
                .iter()
                .flat_map(|n| n.fields.iter())
                .chain(edges.iter().flat_map(|e| e.fields.iter()))
                .filter_map(|f| match &f.value {
                    ValueSpec::From { from, ty } if from == cap_name => Some(*ty),
                    _ => None,
                })
                .collect();
            if bound.is_empty() {
                return Err(err(
                    file,
                    line,
                    DictGate::SecretCoupling,
                    format!(
                        "`{id}`: `secret_exempt` grants an exemption for `${cap_name}`, but no \
                         field binds it — an allowlisted exemption must bind the exempted \
                         capture with a closed scalar, not leave it unbound"
                    ),
                ));
            }
            if let Some(ty) = bound.iter().find(|ty| !ty.is_closed()) {
                return Err(err(
                    file,
                    line,
                    DictGate::SecretCoupling,
                    format!(
                        "`{id}`: `secret_exempt` on `${cap_name}` binds it with `{ty:?}`, a \
                         free-text scalar — an allowlisted exemption may only bind the exempted \
                         capture with a closed scalar"
                    ),
                ));
            }
        }
    }

    Ok(Entry {
        id,
        path,
        partial,
        secret,
        secret_exempt,
        constraints,
        nodes,
        edges,
    })
}

fn capture_exists(path: &[PathSeg], name: &str) -> bool {
    path.iter()
        .any(|s| matches!(s, PathSeg::Capture(n) if n == name))
}

fn capture_ref(
    file: &str,
    id: &str,
    line: usize,
    node: &Node,
    key: &str,
    path: &[PathSeg],
) -> Result<Option<String>, DictError> {
    let text = match node.get(key).and_then(|n| n.as_str()) {
        None => return Ok(None),
        Some(t) => t,
    };
    let name = text.strip_prefix('$').ok_or_else(|| {
        err(
            file,
            line,
            DictGate::CaptureArity,
            format!("`{id}`: `{key}: {text}` is not a capture reference"),
        )
    })?;
    if !capture_exists(path, name) {
        return Err(err(
            file,
            line,
            DictGate::CaptureArity,
            format!("`{id}`: `${name}` is used in binds but is not in path"),
        ));
    }
    Ok(Some(name.to_owned()))
}

/// The four kinds `@interface_like` can resolve to, so the loader can prove a
/// field name has a wire key for every one of them.
pub(crate) const INTERFACE_LIKE: [NodeKind; 4] = [
    NodeKind::Interface,
    NodeKind::AggregateInterface,
    NodeKind::RethInterface,
    NodeKind::TunnelInterface,
];

fn load_node(
    file: &str,
    id: &str,
    spec: &Node,
    names: &[String],
    path: &[PathSeg],
    field_keys: &BTreeMap<String, u32>,
) -> Result<(String, NodeSpec), DictError> {
    let line = spec.line;
    let as_name = spec
        .get("as")
        .and_then(|n| n.as_str())
        .ok_or_else(|| {
            err(
                file,
                line,
                DictGate::Parse,
                format!("`{id}`: node has no `as`"),
            )
        })?
        .to_owned();
    let kind_name = spec.get("kind").and_then(|n| n.as_str()).ok_or_else(|| {
        err(
            file,
            line,
            DictGate::KindUnknown,
            format!("`{id}`: node has no `kind`"),
        )
    })?;
    let kind = if kind_name == "@interface_like" {
        KindSpec::InterfaceLike
    } else {
        KindSpec::Fixed(NodeKind::from_name(kind_name).ok_or_else(|| {
            err(
                file,
                line,
                DictGate::KindUnknown,
                format!("`{id}`: `{kind_name}` is not a NodeKind"),
            )
        })?)
    };
    let owner = match spec.get("owner").and_then(|n| n.as_str()) {
        None => None,
        Some(owner) => Some(names.iter().position(|n| n == owner).ok_or_else(|| {
            err(
                file,
                line,
                DictGate::Parse,
                format!("`{id}`: owner `{owner}` is not an earlier node"),
            )
        })?),
    };
    let key = load_key(file, id, line, spec, path)?;
    let key_const = match spec.get("key_const") {
        None => None,
        Some(node) => {
            let word = node.as_str().filter(|w| !w.is_empty()).ok_or_else(|| {
                err(
                    file,
                    line,
                    DictGate::CaptureArity,
                    format!("`{id}`: `key_const` is not a word"),
                )
            })?;
            if key.is_some() {
                return Err(err(
                    file,
                    line,
                    DictGate::CaptureArity,
                    format!("`{id}`: a node has `key` or `key_const`, not both"),
                ));
            }
            Some(word.to_owned())
        }
    };

    let owners: Vec<String> = match kind {
        KindSpec::Fixed(k) => vec![k.name().to_owned()],
        KindSpec::InterfaceLike => INTERFACE_LIKE.iter().map(|k| k.name().to_owned()).collect(),
    };
    let ordinal_on_create = spec
        .get("ordinal_on_create")
        .and_then(|n| n.as_bool())
        .unwrap_or(false);
    if ordinal_on_create {
        for owner in &owners {
            if field_keys.get(&format!("{owner}.ordinal")).is_none() {
                return Err(err(
                    file,
                    line,
                    DictGate::FieldUnknown,
                    format!("`{id}`: `{owner}.ordinal` has no wire key"),
                ));
            }
        }
    }
    let mut fields = Vec::new();
    if let Some(list) = spec.get("fields") {
        for f in list
            .as_seq()
            .ok_or_else(|| err(file, list.line, DictGate::Parse, "`fields` is not a list"))?
        {
            fields.push(load_field(file, id, f, path, &owners, field_keys)?);
        }
    }
    Ok((
        as_name,
        NodeSpec {
            kind,
            owner,
            key,
            key_const,
            ordinal_on_create,
            fields,
        },
    ))
}

/// A node's `key:` — one capture (`key: "$if"`, the historic scalar form) or
/// several joined into a composite (`key: ["$fz", "$tz"]`), so that e.g. a
/// Junos `PolicySet` can be keyed on the zone PAIR rather than either zone
/// alone, which would silently collapse distinct evaluation orders whenever
/// two pairs share one zone. Each named capture is validated exactly as the
/// single-capture form always was: it must strip a `$` and name a capture the
/// entry's own path actually declares.
fn load_key(
    file: &str,
    id: &str,
    line: usize,
    spec: &Node,
    path: &[PathSeg],
) -> Result<Option<Vec<String>>, DictError> {
    let key_node = match spec.get("key") {
        None => return Ok(None),
        Some(k) => k,
    };
    let Some(items) = key_node.as_seq() else {
        // The scalar form — delegate to `capture_ref` so the single-capture
        // path keeps its original error messages verbatim.
        return Ok(capture_ref(file, id, line, spec, "key", path)?.map(|n| vec![n]));
    };
    if items.is_empty() {
        return Err(err(
            file,
            key_node.line,
            DictGate::CaptureArity,
            format!("`{id}`: `key` list is empty"),
        ));
    }
    let mut names = Vec::with_capacity(items.len());
    for item in items {
        let text = item.as_str().ok_or_else(|| {
            err(
                file,
                item.line,
                DictGate::CaptureArity,
                format!("`{id}`: a `key` list item is not a string"),
            )
        })?;
        let name = text.strip_prefix('$').ok_or_else(|| {
            err(
                file,
                item.line,
                DictGate::CaptureArity,
                format!("`{id}`: `key` item `{text}` is not a capture reference"),
            )
        })?;
        if !capture_exists(path, name) {
            return Err(err(
                file,
                item.line,
                DictGate::CaptureArity,
                format!("`{id}`: `${name}` is used in binds but is not in path"),
            ));
        }
        names.push(name.to_owned());
    }
    Ok(Some(names))
}

fn load_edge(
    file: &str,
    id: &str,
    spec: &Node,
    names: &[String],
    path: &[PathSeg],
    field_keys: &BTreeMap<String, u32>,
) -> Result<EdgeSpec, DictError> {
    let line = spec.line;
    let kind_name = spec.get("kind").and_then(|n| n.as_str()).ok_or_else(|| {
        err(
            file,
            line,
            DictGate::EdgeUnknown,
            format!("`{id}`: edge has no `kind`"),
        )
    })?;
    let kind = EdgeKind::from_name(kind_name).ok_or_else(|| {
        err(
            file,
            line,
            DictGate::EdgeUnknown,
            format!("`{id}`: `{kind_name}` is not an EdgeKind"),
        )
    })?;
    let from_name = spec.get("from").and_then(|n| n.as_str()).ok_or_else(|| {
        err(
            file,
            line,
            DictGate::Parse,
            format!("`{id}`: edge has no `from`"),
        )
    })?;
    let from = names.iter().position(|n| n == from_name).ok_or_else(|| {
        err(
            file,
            line,
            DictGate::Parse,
            format!("`{id}`: edge `from: {from_name}` names no bound node"),
        )
    })?;
    let to_node = spec.get("to").ok_or_else(|| {
        err(
            file,
            line,
            DictGate::Parse,
            format!("`{id}`: edge has no `to`"),
        )
    })?;
    let to = if let Some(by_name) = to_node.get("by_name") {
        let kind_name = by_name
            .get("kind")
            .and_then(|n| n.as_str())
            .ok_or_else(|| {
                err(
                    file,
                    by_name.line,
                    DictGate::KindUnknown,
                    format!("`{id}`: `by_name` has no `kind`"),
                )
            })?;
        let kind = NodeKind::from_name(kind_name).ok_or_else(|| {
            err(
                file,
                by_name.line,
                DictGate::KindUnknown,
                format!("`{id}`: `{kind_name}` is not a NodeKind"),
            )
        })?;
        let from =
            capture_ref(file, id, by_name.line, by_name, "from", path)?.ok_or_else(|| {
                err(
                    file,
                    by_name.line,
                    DictGate::CaptureArity,
                    format!("`{id}`: `by_name` has no `from`"),
                )
            })?;
        // `also:` — a second kind the name may belong to (`match source-address
        // NAME` names an address object or an address set; the namespace is
        // shared, so one of the two resolves).
        let also = match by_name.get("also").and_then(|n| n.as_str()) {
            None => None,
            Some(name) => Some(NodeKind::from_name(name).ok_or_else(|| {
                err(
                    file,
                    by_name.line,
                    DictGate::KindUnknown,
                    format!("`{id}`: `{name}` is not a NodeKind"),
                )
            })?),
        };
        let prefix = by_name
            .get("prefix")
            .and_then(|n| n.as_str())
            .map(str::to_owned);
        EdgeTarget::ByName {
            kind,
            from,
            also,
            prefix,
        }
    } else if let Some(unit) = to_node.get("interface_unit") {
        let text = unit.as_str().unwrap_or("");
        let name = text.strip_prefix('$').ok_or_else(|| {
            err(
                file,
                unit.line,
                DictGate::CaptureArity,
                format!("`{id}`: `interface_unit: {text}` is not a capture reference"),
            )
        })?;
        if !capture_exists(path, name) {
            return Err(err(
                file,
                unit.line,
                DictGate::CaptureArity,
                format!("`{id}`: `${name}` is used in binds but is not in path"),
            ));
        }
        EdgeTarget::InterfaceUnit {
            from: name.to_owned(),
        }
    } else if let Some(local) = to_node.get("node").and_then(|n| n.as_str()) {
        let at = names.iter().position(|n| n == local).ok_or_else(|| {
            err(
                file,
                to_node.line,
                DictGate::Parse,
                format!("`{id}`: edge `to: {{ node: {local} }}` names no bound node"),
            )
        })?;
        if at == from {
            return Err(err(
                file,
                to_node.line,
                DictGate::Parse,
                format!("`{id}`: an edge from `{local}` to itself"),
            ));
        }
        EdgeTarget::Node(at)
    } else {
        return Err(err(
            file,
            to_node.line,
            DictGate::Parse,
            format!("`{id}`: edge `to` is none of `by_name`, `interface_unit` or `node`"),
        ));
    };
    let ordinal_from_position = spec
        .get("ordinal_from_position")
        .and_then(|n| n.as_bool())
        .unwrap_or(false);
    if ordinal_from_position && field_keys.get(&format!("{kind_name}.ordinal")).is_none() {
        return Err(err(
            file,
            line,
            DictGate::FieldUnknown,
            format!("`{id}`: `{kind_name}.ordinal` has no wire key"),
        ));
    }
    let owners = vec![kind_name.to_owned()];
    let mut fields = Vec::new();
    if let Some(list) = spec.get("fields") {
        for f in list
            .as_seq()
            .ok_or_else(|| err(file, list.line, DictGate::Parse, "`fields` is not a list"))?
        {
            fields.push(load_field(file, id, f, path, &owners, field_keys)?);
        }
    }
    Ok(EdgeSpec {
        kind,
        from,
        to,
        ordinal_from_position,
        fields,
    })
}

fn load_field(
    file: &str,
    id: &str,
    spec: &Node,
    path: &[PathSeg],
    owners: &[String],
    field_keys: &BTreeMap<String, u32>,
) -> Result<FieldSpec, DictError> {
    let line = spec.line;
    let field = spec
        .get("field")
        .and_then(|n| n.as_str())
        .ok_or_else(|| {
            err(
                file,
                line,
                DictGate::Parse,
                format!("`{id}`: field has no name"),
            )
        })?
        .to_owned();
    for owner in owners {
        if field_keys.get(&format!("{owner}.{field}")).is_none() {
            return Err(err(
                file,
                line,
                DictGate::FieldUnknown,
                format!("`{id}`: `{owner}.{field}` has no wire key"),
            ));
        }
    }

    if let Some(label) = spec.get("secret_placeholder").and_then(|n| n.as_str()) {
        let label = label_from_token(label)
            .and_then(|l| l.to_secret_label())
            .ok_or_else(|| {
                err(
                    file,
                    line,
                    DictGate::TypeUnknown,
                    format!("`{id}`: `{label}` is not a graph-side SecretLabel"),
                )
            })?;
        return Ok(FieldSpec {
            field,
            value: ValueSpec::Secret { label },
        });
    }
    // `const_bool` is read with `as_bool`, never with a string compare: a
    // `const_bool: "false"` typo must fail the load rather than bind `true`
    // because a non-empty string looked truthy.
    if let Some(node) = spec.get("const_bool") {
        let value = node.as_bool().ok_or_else(|| {
            err(
                file,
                line,
                DictGate::TypeUnknown,
                format!("`{id}`: `const_bool` is not `true` or `false`"),
            )
        })?;
        return Ok(FieldSpec {
            field,
            value: ValueSpec::ConstBool { value },
        });
    }
    if let Some(pair) = spec.get("zone_pair") {
        let from = capture_ref(file, id, line, pair, "from", path)?;
        let to = capture_ref(file, id, line, pair, "to", path)?;
        return match (from, to) {
            (Some(from), Some(to)) => Ok(FieldSpec {
                field,
                value: ValueSpec::ZonePair { from, to },
            }),
            _ => Err(err(
                file,
                line,
                DictGate::CaptureArity,
                format!("`{id}`: `zone_pair` needs `from` and `to`"),
            )),
        };
    }
    if let Some(text) = spec.get("append_scalar").and_then(|n| n.as_str()) {
        let ty = match text {
            "IpPrefix" => ListTy::IpPrefix,
            "L4Port" => ListTy::L4Port,
            "IpAddr" => ListTy::IpAddr,
            other => {
                return Err(err(
                    file,
                    line,
                    DictGate::TypeUnknown,
                    format!("`{id}`: `append_scalar: {other}` is not IpPrefix, L4Port or IpAddr"),
                ))
            }
        };
        let from = capture_ref(file, id, line, spec, "from", path)?.ok_or_else(|| {
            err(
                file,
                line,
                DictGate::CaptureArity,
                format!("`{id}`: `append_scalar` has no `from`"),
            )
        })?;
        return Ok(FieldSpec {
            field,
            value: ValueSpec::AppendScalar { ty, from },
        });
    }
    if let Some(scope) = spec.get("nat_scope") {
        let zone = capture_ref(file, id, line, scope, "zone", path)?;
        let unit = capture_ref(file, id, line, scope, "interface_unit", path)?;
        let (scope, from) = match (zone, unit) {
            (Some(z), None) => (NatScopeSpec::Zone, z),
            (None, Some(u)) => (NatScopeSpec::InterfaceUnit, u),
            _ => {
                return Err(err(
                    file,
                    line,
                    DictGate::CaptureArity,
                    format!("`{id}`: `nat_scope` needs exactly one of `zone`, `interface_unit`"),
                ))
            }
        };
        return Ok(FieldSpec {
            field,
            value: ValueSpec::NatScope { scope, from },
        });
    }
    if let Some(action) = spec.get("nat_action") {
        let action = match action.as_str() {
            Some("interface") => NatActionSpec::Interface,
            Some("off") => NatActionSpec::Off,
            Some(other) => {
                return Err(err(
                    file,
                    line,
                    DictGate::TypeUnknown,
                    format!("`{id}`: `nat_action: {other}` is not interface or off"),
                ))
            }
            None => {
                let pool = capture_ref(file, id, line, action, "pool", path)?;
                let fixed = capture_ref(file, id, line, action, "static", path)?;
                match (pool, fixed) {
                    (Some(from), None) => NatActionSpec::Pool { from },
                    (None, Some(from)) => NatActionSpec::Static { from },
                    _ => {
                        return Err(err(
                            file,
                            line,
                            DictGate::CaptureArity,
                            format!("`{id}`: `nat_action` needs exactly one of `pool`, `static`"),
                        ))
                    }
                }
            }
        };
        return Ok(FieldSpec {
            field,
            value: ValueSpec::NatAction { action },
        });
    }
    if let Some(parts) = spec.get("interface_address") {
        let addr = capture_ref(file, id, line, parts, "addr", path)?;
        let len = capture_ref(file, id, line, parts, "len", path)?;
        return match (addr, len) {
            (Some(addr), Some(len)) => Ok(FieldSpec {
                field,
                value: ValueSpec::InterfaceAddressParts { addr, len },
            }),
            _ => Err(err(
                file,
                line,
                DictGate::CaptureArity,
                format!("`{id}`: `interface_address` needs `addr` and `len`"),
            )),
        };
    }
    if let Some(from) = capture_ref(file, id, line, spec, "address_prefix", path)? {
        return Ok(FieldSpec {
            field,
            value: ValueSpec::AddressPrefix { from },
        });
    }
    if let Some(from) = capture_ref(file, id, line, spec, "next_hop", path)? {
        return Ok(FieldSpec {
            field,
            value: ValueSpec::NextHopFrom { from },
        });
    }
    if let Some(token) = spec.get("next_hop_const").and_then(|n| n.as_str()) {
        let token = match token {
            "discard" => NextHopConst::Discard,
            "reject" => NextHopConst::Reject,
            other => {
                return Err(err(
                    file,
                    line,
                    DictGate::TypeUnknown,
                    format!("`{id}`: `next_hop_const: {other}` is not discard or reject"),
                ))
            }
        };
        return Ok(FieldSpec {
            field,
            value: ValueSpec::NextHopConst { token },
        });
    }
    if let Some(text) = spec.get("const_enum").and_then(|n| n.as_str()) {
        let (ty, token) = split_enum_token(file, id, line, text)?;
        let ty = ValueTy::from_name(&ty).ok_or_else(|| {
            err(
                file,
                line,
                DictGate::TypeUnknown,
                format!("`{id}`: `{ty}` is not a value type"),
            )
        })?;
        return Ok(FieldSpec {
            field,
            value: ValueSpec::ConstEnum { ty, token },
        });
    }
    if let Some(text) = spec.get("append_enum").and_then(|n| n.as_str()) {
        return match capture_ref(file, id, line, spec, "from", path)? {
            Some(from) => {
                let ty = SetEnumTy::from_name(text).ok_or_else(|| {
                    err(
                        file,
                        line,
                        DictGate::TypeUnknown,
                        format!("`{id}`: `{text}` is not a set-valued enum"),
                    )
                })?;
                Ok(FieldSpec {
                    field,
                    value: ValueSpec::AppendFrom { ty, from },
                })
            }
            None => {
                let (name, token) = split_enum_token(file, id, line, text)?;
                let ty = SetEnumTy::from_name(&name).ok_or_else(|| {
                    err(
                        file,
                        line,
                        DictGate::TypeUnknown,
                        format!("`{id}`: `{name}` is not a set-valued enum"),
                    )
                })?;
                Ok(FieldSpec {
                    field,
                    value: ValueSpec::AppendConst { ty, token },
                })
            }
        };
    }
    let ty_name = spec.get("scalar").and_then(|n| n.as_str()).ok_or_else(|| {
        err(
            file,
            line,
            DictGate::TypeUnknown,
            format!("`{id}`: field `{field}` names no value source"),
        )
    })?;
    let ty = ValueTy::from_name(ty_name).ok_or_else(|| {
        err(
            file,
            line,
            DictGate::TypeUnknown,
            format!("`{id}`: `{ty_name}` is not a value type this slice binds"),
        )
    })?;
    let from = capture_ref(file, id, line, spec, "from", path)?.ok_or_else(|| {
        err(
            file,
            line,
            DictGate::CaptureArity,
            format!("`{id}`: field `{field}` has no `from`"),
        )
    })?;
    Ok(FieldSpec {
        field,
        value: ValueSpec::From { from, ty },
    })
}

fn split_enum_token(
    file: &str,
    id: &str,
    line: usize,
    text: &str,
) -> Result<(String, String), DictError> {
    match text.split_once('.') {
        Some((ty, token)) => Ok((ty.to_owned(), token.to_owned())),
        None => Err(err(
            file,
            line,
            DictGate::TypeUnknown,
            format!("`{id}`: `{text}` is not spelled `Enum.token`"),
        )),
    }
}

/// `14` §6.5's shadowing gate: no entry's path is a strict prefix of another's
/// unless the shorter one declares `partial: true`. Two entries with the same
/// path are a duplicate, which the same gate refuses.
fn gate_shadowing(entries: &[Entry]) -> Result<(), DictError> {
    for (i, a) in entries.iter().enumerate() {
        for b in entries.iter().skip(i + 1) {
            let shorter = if a.path.len() <= b.path.len() { a } else { b };
            let longer = if a.path.len() <= b.path.len() { b } else { a };
            let prefix = longer.path.iter().take(shorter.path.len());
            if !shorter.path.iter().eq(prefix) {
                continue;
            }
            if shorter.path.len() == longer.path.len() {
                return Err(err(
                    "corpus/dict/junos-srx",
                    0,
                    DictGate::Shadowing,
                    format!("`{}` and `{}` have the same path", a.id, b.id),
                ));
            }
            if !shorter.partial {
                return Err(err(
                    "corpus/dict/junos-srx",
                    0,
                    DictGate::Shadowing,
                    format!(
                        "`{}` is a strict prefix of `{}` without `partial: true`",
                        shorter.id, longer.id
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// `14` §9.11 gate 2, widened to the detector's own rule (§12 item 9): for
/// every capture position, walk back over the two nearest preceding literal
/// segments; a hit in [`SECRET_WORD_LIST`] requires the entry to declare
/// itself one way or the other. One rule for gate and detector, so they
/// cannot drift.
fn gate_secret_coupling(entries: &[Entry]) -> Result<(), DictError> {
    for entry in entries {
        for (idx, seg) in entry.path.iter().enumerate() {
            if !matches!(seg, PathSeg::Capture(_)) {
                continue;
            }
            let hit = leaf_name_walk(&entry.path, idx);
            if hit && entry.secret.is_none() && !entry.secret_exempt {
                return Err(err(
                    "corpus/dict/junos-srx",
                    0,
                    DictGate::SecretCoupling,
                    format!(
                        "`{}` has a secret-word path segment before a capture and declares \
                         neither `secret:` nor `secret_exempt:`",
                        entry.id
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// §4.6's two-position leaf-name walk over a dictionary path: from `at`
/// towards the root, over the two nearest preceding **literal** segments;
/// captures are skipped and do not consume a position.
pub(crate) fn leaf_name_walk(path: &[PathSeg], at: usize) -> bool {
    let mut visited = 0usize;
    for seg in path.iter().take(at).rev() {
        let text = match seg {
            PathSeg::Literal(t) => t,
            PathSeg::Capture(_) => continue,
        };
        if is_secret_word(text) {
            return true;
        }
        visited += 1;
        if visited == 2 {
            break;
        }
    }
    false
}

fn fold_word(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c == '_' {
                '-'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect()
}

/// The exempt and secret word lists, folded once. A gate scan calls `is_secret_word` per token, so
/// folding thirty words each time made a large file cost minutes.
fn folded_words() -> &'static (Vec<String>, Vec<String>) {
    static FOLDED: std::sync::OnceLock<(Vec<String>, Vec<String>)> = std::sync::OnceLock::new();
    FOLDED.get_or_init(|| {
        (
            SECRET_WORD_EXEMPT.iter().map(|w| fold_word(w)).collect(),
            SECRET_WORD_LIST.iter().map(|w| fold_word(w)).collect(),
        )
    })
}

/// Leaf names that CONTAIN a secret word and do not name a secret.
///
/// A keychain statement carries the NAME of a key chain, which is an ordinary
/// identifier an operator needs to keep — destroying it loses the link between
/// the protocol and its keys while protecting nothing, because the key material
/// lives under `[edit security authentication-key-chains]` where its own `key`
/// segment catches it. This list is the price of component matching and it is
/// deliberately short: every member is a statement whose argument was checked
/// against Juniper's documentation and found to be a name.
///
/// Checked 2026-08-15:
/// - `authentication-key-chain` / `key-chain` — the chain's name.
///   <https://www.juniper.net/documentation/us/en/software/junos/cli-reference/topics/ref/statement/authentication-key-chain-edit-protocols-bgp.html>
const SECRET_WORD_EXEMPT: [&str; 3] = ["key-chain", "authentication-key-chain", "keychain"];

/// The secret-word test: case-folded, hyphens and underscores equal
/// (`14` §9.4), **and matched by COMPONENT as well as whole string**.
///
/// THE COMPONENT HALF IS A DEFECT FIX, 2026-08-15, AND IT IS THE SECOND ATTEMPT
/// AT THIS BUG. Junos leaf names are compound, and whole-string equality misses
/// every one of them:
///
/// | statement | leaf | in the list? |
/// |---|---|---|
/// | `protocols isis interface … hello-authentication-key` | `hello-authentication-key` | no — `authentication-key` is |
/// | `snmp v3 … authentication-password` | `authentication-password` | no — `password` is |
/// | `snmp v3 … privacy-password` | `privacy-password` | no |
/// | `access profile … chap-secret` | `chap-secret` | no — `secret` is |
/// | `access profile … pap-password` | `pap-password` | no |
/// | `ppp-options chap default-chap-secret` | `default-chap-secret` | no |
///
/// All six were driven through the shipped artifact at lengths the device
/// documents as legal, and all six came back **verbatim in the exported
/// journal** — the file an operator keeps — on the same screen as the product's
/// own sentence saying secrets are destroyed before anything is stored.
///
/// The first attempt, three days earlier, added the single word
/// `simple-password` to the list. That closed one instance and left the class
/// open, which is the more useful lesson: a hand-maintained list of whole words
/// cannot describe a vendor's compound naming, and every new statement form the
/// dictionary learns is another chance for the list to be one word short.
///
/// The correct rule was already in this tree, in `redact.rs`'s
/// `key_names_a_secret`, reachable only from the `key=value` sweep for
/// non-Junos text. It is the same test; it was wired to one path and not the
/// other.
pub(crate) fn is_secret_word(text: &str) -> bool {
    let (exempt, list) = folded_words();
    // Every way to answer true below needs a listed word inside the text, so a text shorter than
    // the shortest listed word stops before anything is folded: a line of `a::` asks this at
    // every separator (#524's third round, where 160 KB of it took 1.1 s on CI).
    static SHORTEST: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    if text.len() < *SHORTEST.get_or_init(|| list.iter().map(String::len).min().unwrap_or(0)) {
        return false;
    }
    let needle = fold_word(text);
    // Every way to answer true below needs a listed word inside the text, so most words stop here.
    if !list.iter().any(|w| needle.contains(w.as_str())) {
        return false;
    }
    if exempt.contains(&needle) {
        return false;
    }
    if list.contains(&needle) {
        return true;
    }
    // Component match. `14` §9.7 fixes the direction of error as destruction,
    // so a compound whose ANY part names a secret is treated as naming one.
    if needle
        .split(['-', '.'])
        .filter(|p| !p.is_empty())
        .any(|part| list.iter().any(|w| w == part))
    {
        return true;
    }

    // **CASE BOUNDARIES TOO, added 2026-08-16.** A separator match cannot see a
    // camelCase name, and camelCase is what OPNsense's model tree is written in:
    // driven through the shipped artifact at values a real box holds,
    // `httpdPassword`, `TlsDnsApiKey` and `preSharedKey` all reached the exported
    // journal with no name coupling at all. Each is named in `64` §7 as a real
    // credential — Monit's HTTP password, caddy's DNS API key, an IPsec
    // pre-shared key on the current (non-legacy) path.
    //
    // Splitting `text` rather than `needle`, because `fold_word` has already
    // lowercased and the case information is exactly what this needs.
    //
    // THIS STILL DOES NOT CLOSE THE CLASS, and the two it cannot reach are named
    // rather than implied: `privkey` and `basicauthpass` are run together with no
    // case boundary and no separator, so they are members of the list itself
    // below. `mmonitUrl` carries its credential in the VALUE and no name rule of
    // any kind reaches it — `redact.rs`'s list comment carries that correction in
    // full.
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if c.is_ascii_uppercase() && !cur.is_empty() {
            parts.push(std::mem::take(&mut cur));
        }
        if c == '-' || c == '_' || c == '.' {
            if !cur.is_empty() {
                parts.push(std::mem::take(&mut cur));
            }
            continue;
        }
        cur.push(c.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts.iter().any(|part| list.iter().any(|w| w == part))
}

fn build_trie(entries: &[Entry]) -> Result<Vec<DictNode>, DictError> {
    let mut trie: Vec<DictNode> = vec![DictNode::default()];
    for (idx, entry) in entries.iter().enumerate() {
        let mut node = 0usize;
        for seg in &entry.path {
            let next = match seg {
                PathSeg::Literal(text) => {
                    let found = trie
                        .get(node)
                        .and_then(|n| n.literal.iter().find(|(s, _)| s == text).map(|(_, c)| *c));
                    match found {
                        Some(c) => c,
                        None => {
                            let c = trie.len();
                            trie.push(DictNode::default());
                            if let Some(n) = trie.get_mut(node) {
                                n.literal.push((text.clone(), c));
                                n.literal.sort_by(|a, b| a.0.cmp(&b.0));
                            }
                            c
                        }
                    }
                }
                PathSeg::Capture(_) => {
                    let found = trie.get(node).and_then(|n| n.capture);
                    match found {
                        Some(c) => c,
                        None => {
                            let c = trie.len();
                            trie.push(DictNode::default());
                            if let Some(n) = trie.get_mut(node) {
                                n.capture = Some(c);
                            }
                            c
                        }
                    }
                }
            };
            node = next;
        }
        match trie.get_mut(node) {
            Some(n) if n.entry.is_none() => n.entry = Some(idx),
            _ => {
                return Err(err(
                    "corpus/dict/junos-srx",
                    0,
                    DictGate::Shadowing,
                    format!("`{}` compiles onto an occupied trie terminal", entry.id),
                ))
            }
        }
    }
    Ok(trie)
}

/// `14` §6.3's CI assertion, read per §12 item 11: an entry's own-path lookup
/// costs its straight-line walk plus at most [`BACKTRACK_ALLOWANCE`] extra
/// visits.
///
/// `DictGate` has no budget variant and adding one would be a WO-03 §7
/// trigger 3, so an over-budget entry is reported as `Shadowing` — which is
/// also its cause: backtracking happens exactly where one entry's literal
/// branch shadows another's capture branch (§12 item 16).
fn gate_lookup_budget(dict: &Dictionary) -> Result<(), DictError> {
    for entry in &dict.entries {
        let segs: Vec<String> = entry
            .path
            .iter()
            .map(|s| match s {
                PathSeg::Literal(t) => t.clone(),
                PathSeg::Capture(n) => format!("${n}"),
            })
            .collect();
        let refs: Vec<&str> = segs.iter().map(|s| s.as_str()).collect();
        let (_, visits) = dict.lookup(&refs);
        let allowed = entry.path.len() + 1 + BACKTRACK_ALLOWANCE;
        if visits > allowed {
            return Err(err(
                "corpus/dict/junos-srx",
                0,
                DictGate::Shadowing,
                format!(
                    "`{}` costs {visits} trie visits, over the {allowed} its path allows",
                    entry.id
                ),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    pub(crate) fn repo_root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("the crate lives two levels under the repo root")
            .to_path_buf()
    }

    fn dict() -> Dictionary {
        Dictionary::load(&repo_root()).expect("the shipped dictionary loads")
    }

    #[test]
    fn shipped_dictionary_compiles() {
        let d = dict();
        assert_eq!(d.platform(), "junos-srx");
        // 39 through WO-03; +3 on 2026-08-10 — `system domain-name` and
        // `description` at both the interface and the unit level, the three
        // statements a 26-line branch config produced as residue.
        //
        // +27 on 2026-08-15, chosen by measurement rather than by taste:
        // `tests/branch_coverage.rs` binds a documented SRX branch
        // configuration and reports the miss rate by section, and these are
        // the sections that miss the most and are reachable without shaping a
        // stub value type. See docs/60-content/66-junos-coverage-measurement.md.
        //
        // +12 on 2026-08-15 — the routing slice: five OSPF, six BGP (three
        // that bind and three `secret:`-only catalogue entries for the BGP
        // TCP-MD5 key, one per documented hierarchy level) and
        // `routing-options router-id`.
        //
        // +4 on 2026-08-28 — `security policies`: the bare stanza, `match
        // source-address any`, `match destination-address any`, `then
        // permit`. See `corpus/dict/junos-srx/security-policies.yaml`.
        //
        // +14 on 2026-10-03 — path trace (schema 0.17): `security policies` grows to
        // ten (scope on every entry, `match … address`/`application`, `then deny`
        // and `reject`), the global address book five, static routes three.
        //
        // +15 on 2026-11-02 — NAT (schema 0.39, sign-off r104): three rule-set
        // scopes, three matches, six `then` forms and three pool shapes. See
        // `corpus/dict/junos-srx/security-nat.yaml`.
        //
        // +2 on 2026-11-14 — plaintext management (schema 0.41, sign-off r137):
        // `system services telnet` and `system services web-management http`.
        assert_eq!(d.entry_count(), 121);
    }

    /// The precise half of `lookup_budget_within_8`: the gate runs inside
    /// `load`, and this measures the visit counts it checks.
    #[test]
    fn lookup_budget_within_8() {
        let d = dict();
        for entry in &d.entries {
            // The synthetic probe must be a statement the entry could legally
            // match, so a capture carrying a `where:` is filled with one of the
            // tokens it allows rather than with `$name`. Substituting a legal
            // token STRENGTHENS the round trip -- it is the only spelling that
            // can still reach the terminal -- where leaving `$name` in place
            // would have turned every constrained entry into a silent
            // no-match and the round-trip assertion below into a tautology.
            let segs: Vec<String> = entry
                .path
                .iter()
                .enumerate()
                .map(|(at, s)| match s {
                    PathSeg::Literal(t) => t.clone(),
                    PathSeg::Capture(n) => entry
                        .constraints
                        .iter()
                        .find(|(i, _)| *i == at)
                        .and_then(|(_, allowed)| allowed.first().cloned())
                        .unwrap_or_else(|| format!("${n}")),
                })
                .collect();
            let refs: Vec<&str> = segs.iter().map(|s| s.as_str()).collect();
            let (m, visits) = d.lookup(&refs);
            assert!(
                visits <= entry.path.len() + 1 + BACKTRACK_ALLOWANCE,
                "{} costs {visits} visits",
                entry.id
            );
            assert!(visits <= VISIT_BUDGET);
            assert_eq!(
                m.consumed,
                entry.path.len(),
                "{} did not match itself",
                entry.id
            );
        }
    }

    #[test]
    fn longest_match_wins_over_the_partial_entry() {
        let d = dict();
        let short = d.lookup(&[
            "security",
            "zones",
            "security-zone",
            "VPN",
            "interfaces",
            "st0.0",
        ]);
        let long = d.lookup(&[
            "security",
            "zones",
            "security-zone",
            "WAN",
            "interfaces",
            "reth0.0",
            "host-inbound-traffic",
            "system-services",
            "ike",
        ]);
        assert_eq!(short.0.consumed, 6);
        assert_eq!(long.0.consumed, 9);
        assert_ne!(short.0.entry, long.0.entry);
    }

    #[test]
    fn unmapped_paths_report_their_known_prefix() {
        let d = dict();
        assert_eq!(
            d.lookup(&["security", "idp", "idp-policy", "Recommended"])
                .0,
            Match {
                entry: None,
                consumed: 0,
                known_prefix: 1
            }
        );
        // `routing-options` became a known segment on 2026-08-15, when
        // `routing-options router-id` landed. `autonomous-system` is still
        // unmapped, but the reported prefix is 1 rather than 0, which is the
        // point of the number: it tells the reader how far Fathom followed before
        // it lost the path. (This used to be a static route; schema 0.17 binds those.)
        assert_eq!(
            d.lookup(&["routing-options", "autonomous-system", "65001"])
                .0,
            Match {
                entry: None,
                consumed: 0,
                known_prefix: 1
            }
        );
    }

    #[test]
    fn shadowing_gate_refuses_an_undeclared_prefix() {
        let sources = vec![(
            "t.yaml".to_owned(),
            "platform: junos-srx\nsource: { cite: \"test fixture\", read_on: \"2026-09-19\" }\n\
             reviewed_by: x\nentries:\n  \
             - { id: a, path: [security, ike], versions: \"*\", reviewed_by: x }\n  \
             - { id: b, path: [security, ike, mode], versions: \"*\", reviewed_by: x }\n"
                .to_owned(),
        )];
        let e = Dictionary::from_sources(&sources, BTreeMap::new()).unwrap_err();
        assert_eq!(e.gate, DictGate::Shadowing);
    }

    #[test]
    fn secret_coupling_gate_refuses_an_undeclared_secret_word() {
        let sources = vec![(
            "t.yaml".to_owned(),
            "platform: junos-srx\nsource: { cite: \"test fixture\", read_on: \"2026-09-19\" }\n\
             reviewed_by: x\nentries:\n  \
             - { id: a, path: [system, radius-server, secret, \"$v\"], versions: \"*\", reviewed_by: x }\n"
                .to_owned(),
        )];
        let e = Dictionary::from_sources(&sources, BTreeMap::new()).unwrap_err();
        assert_eq!(e.gate, DictGate::SecretCoupling);
    }

    #[test]
    fn reviewed_by_is_mandatory() {
        let sources = vec![(
            "t.yaml".to_owned(),
            "platform: junos-srx\nsource: { cite: \"test fixture\", read_on: \"2026-09-19\" }\n\
             reviewed_by: x\nentries:\n  - { id: a, path: [system, x], versions: \"*\" }\n"
                .to_owned(),
        )];
        let e = Dictionary::from_sources(&sources, BTreeMap::new()).unwrap_err();
        assert_eq!(e.gate, DictGate::ReviewedByMissing);
    }

    /// The FILE-level half of the same gate: a file with entries but no
    /// file-level `reviewed_by` is refused even before any entry is looked
    /// at, and no longer only when the file also carries `token_maps`.
    #[test]
    fn reviewed_by_is_mandatory_at_file_level_too() {
        let sources = vec![(
            "t.yaml".to_owned(),
            "platform: junos-srx\nsource: { cite: \"test fixture\", read_on: \"2026-09-19\" }\n\
             entries:\n  - { id: a, path: [system, x], versions: \"*\", reviewed_by: x }\n"
                .to_owned(),
        )];
        let e = Dictionary::from_sources(&sources, BTreeMap::new()).unwrap_err();
        assert_eq!(e.gate, DictGate::ReviewedByMissing);
    }

    /// `source: { cite, read_on }` is required on every file; missing,
    /// empty and malformed each refuse with `DictGate::SourceMissing`.
    #[test]
    fn source_header_is_mandatory() {
        let missing = vec![(
            "t.yaml".to_owned(),
            "platform: junos-srx\nreviewed_by: x\nentries:\n  \
             - { id: a, path: [system, x], versions: \"*\", reviewed_by: x }\n"
                .to_owned(),
        )];
        let e = Dictionary::from_sources(&missing, BTreeMap::new()).unwrap_err();
        assert_eq!(e.gate, DictGate::SourceMissing);

        let empty_cite = vec![(
            "t.yaml".to_owned(),
            "platform: junos-srx\nsource: { cite: \"   \", read_on: \"2026-09-19\" }\n\
             reviewed_by: x\nentries:\n  \
             - { id: a, path: [system, x], versions: \"*\", reviewed_by: x }\n"
                .to_owned(),
        )];
        let e = Dictionary::from_sources(&empty_cite, BTreeMap::new()).unwrap_err();
        assert_eq!(e.gate, DictGate::SourceMissing);

        let bad_date = vec![(
            "t.yaml".to_owned(),
            "platform: junos-srx\nsource: { cite: \"test fixture\", read_on: \"09/19/2026\" }\n\
             reviewed_by: x\nentries:\n  \
             - { id: a, path: [system, x], versions: \"*\", reviewed_by: x }\n"
                .to_owned(),
        )];
        let e = Dictionary::from_sources(&bad_date, BTreeMap::new()).unwrap_err();
        assert_eq!(e.gate, DictGate::SourceMissing);
    }

    #[test]
    fn capture_arity_gate_refuses_a_dangling_reference() {
        let sources = vec![(
            "t.yaml".to_owned(),
            "platform: junos-srx\nsource: { cite: \"test fixture\", read_on: \"2026-09-19\" }\n\
             reviewed_by: x\nentries:\n  \
             - { id: a, path: [system, x, \"$v\"], binds: { nodes: [ { as: n0, kind: Device, key: \"$nope\" } ] }, versions: \"*\", reviewed_by: x }\n"
                .to_owned(),
        )];
        let e = Dictionary::from_sources(&sources, BTreeMap::new()).unwrap_err();
        assert_eq!(e.gate, DictGate::CaptureArity);
    }

    /// WO-09 §5 step 2: every index inside `entry_count()` names an entry,
    /// every index outside it names none.
    #[test]
    fn entry_id_is_reachable_inside_the_entry_count() {
        let d = dict();
        let count = u16::try_from(d.entry_count()).expect("39 entries fit u16");
        for index in 0..count {
            let id = d.entry_id(index).expect("an index inside the count");
            assert!(!id.is_empty(), "entry {index} has no id");
            assert_eq!(Some(id), d.entries[usize::from(index)].id.as_str().into());
        }
        assert_eq!(d.entry_id(count), None);
        assert_eq!(d.entry_id(u16::MAX), None);
    }

    #[test]
    fn token_maps_resolve_the_vendor_spellings() {
        let d = dict();
        assert_eq!(d.token_map("DhGroup", "group14"), Some("14"));
        assert_eq!(
            d.token_map("IntegrityAlgorithm", "sha-256"),
            Some("hmac-sha-256-128")
        );
        assert_eq!(d.token_map("DhGroup", "group999"), None);
    }

    /// ADR-0044 Rule 2: a platform whose dictionary names no secret is redaction-unproven, and a
    /// paste read as it is refused. Every dictionary the image ships names at least one, so the
    /// refusal falls only on an engine an operator installed without them.
    #[test]
    fn every_shipped_platform_names_a_secret() {
        let dir = repo_root().join("corpus").join("dict");
        let mut platforms: Vec<String> = fs::read_dir(&dir)
            .expect("corpus/dict")
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        platforms.sort();
        assert!(platforms.len() >= 10, "{platforms:?}");
        for p in &platforms {
            let d = Dictionary::load_platform(&repo_root(), p).expect("ships");
            assert!(!d.secret_shapes().is_empty(), "{p} names no secret");
        }
    }

    /// #104 item 4: a paste is gated by ONE dictionary, the one it sniffed as. A secret
    /// another platform's dictionary names must still be destroyed by the generic
    /// backstop (the secret-word walk), or a paste misread as the wrong platform keeps
    /// it. This drives every `secret:` entry of every set-form dictionary, as a line,
    /// through every other set-form dictionary's gate. A representative passphrase,
    /// not a detector-shaped one (CLAUDE.md rule 2): it trips no shape detector, so
    /// only the word walk can catch it.
    #[test]
    fn every_declared_secret_is_caught_by_every_other_platforms_gate() {
        const SECRET: &str = "Horse-Battery-77";
        let platforms = ["junos-srx", "junos-ex", "edgeos", "linux-host"];
        let dicts: Vec<Dictionary> = platforms
            .iter()
            .map(|p| Dictionary::load_platform(&repo_root(), p).expect("ships"))
            .collect();
        let mut checked = 0;
        for (owner, d) in platforms.iter().zip(&dicts) {
            for e in d.entries.iter().filter(|e| e.secret.is_some()) {
                let Some(pos) = e.secret_pos() else { continue };
                // An SA key as `ip xfrm state` prints it, at the shortest a host takes: one
                // byte, an HMAC key (`redact::sa_key` cites the sources).
                let secret = if e.id.starts_with("linux-host/xfrm.") {
                    "0x5e"
                } else {
                    SECRET
                };
                let words: Vec<String> = e
                    .path
                    .iter()
                    .enumerate()
                    .map(|(at, seg)| match seg {
                        PathSeg::Literal(t) => t.clone(),
                        PathSeg::Capture(_) if at == pos => secret.to_owned(),
                        PathSeg::Capture(_) => "x1".to_owned(),
                    })
                    .collect();
                let line = format!("set {}\n", words.join(" "));
                for (other, g) in platforms.iter().zip(&dicts) {
                    let out = crate::redact_only(line.as_bytes(), g).expect("within caps");
                    assert!(
                        !out.text.text().contains(secret),
                        "`{}` ({owner}) survives {other}'s gate: {line}",
                        e.id
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 0, "no secret entries were driven");
    }

    /// The block-config and `ip` packs (ADR-0044 Rule 2's four, engine version 2), written as
    /// their own devices write them, inside a junos-srx paste: every `secret:` entry of each,
    /// driven through every set-form gate and every block reader. Where the reader takes the rest
    /// of the line as the value, the value is two words (`auth sha X priv aes Y` is one), and
    /// both must go. The statements named one by one are the forms a single-word test missed.
    /// Values are short passwords a device takes, which trip no shape detector.
    #[test]
    fn every_block_pack_secret_is_caught_by_every_gate() {
        use crate::bigip::ingest_bigip;
        use crate::blockcfg::{ingest_blockcfg, ingest_eos, ingest_unifi};
        use crate::iproute::ingest_iproute;
        let load = |p: &str| Dictionary::load_platform(&repo_root(), p).expect("ships");
        let set_form: Vec<Dictionary> = ["junos-srx", "junos-ex", "edgeos"]
            .iter()
            .map(|p| load(p))
            .collect();
        let (eos, omada, unifi, host, bigip) = (
            load("eos"),
            load("omada-sw"),
            load("unifi-sw"),
            load("linux-host"),
            load("bigip"),
        );
        type Read = fn(&[u8], &Dictionary) -> Result<crate::IngestOutput, crate::IngestRefusal>;
        let readers: [(&str, &Dictionary, Read); 5] = [
            ("eos", &eos, ingest_eos),
            ("omada-sw", &omada, ingest_blockcfg),
            ("unifi-sw", &unifi, ingest_unifi),
            ("linux-host", &host, ingest_iproute),
            ("bigip", &bigip, ingest_bigip),
        ];
        let gated = |line: &str, secrets: &[&str]| {
            let paste = format!(
                "set system host-name r1\nset interfaces ge-0/0/0 unit 0 family inet address 192.0.2.1/24\n{line}\n"
            );
            let mut outs: Vec<(String, String)> = set_form
                .iter()
                .map(|d| {
                    let out = crate::redact_only(paste.as_bytes(), d).expect("within caps");
                    (d.platform().to_owned(), out.text.text().to_owned())
                })
                .collect();
            for (name, d, read) in &readers {
                let out = read(paste.as_bytes(), d).expect("within caps");
                outs.push((format!("{name} reader"), out.capture.text().to_owned()));
            }
            for (gate, text) in outs {
                for s in secrets {
                    assert!(!text.contains(s), "`{s}` survives {gate}: {line}\n{text}");
                }
            }
        };
        let mut checked = 0;
        for (_, d, _) in &readers {
            for e in d.entries.iter().filter(|e| e.secret.is_some()) {
                let Some(pos) = e.secret_pos() else { continue };
                let before = match e.path.get(pos.wrapping_sub(1)) {
                    Some(PathSeg::Literal(t)) => t.as_str(),
                    _ => "",
                };
                // The value as the device writes it after its keyword: the whole rest of the
                // line where the reader takes it so (the templates and references each
                // `secrets.yaml` cites).
                let value = match before {
                    _ if e.id.starts_with("linux-host/xfrm.") => "0x5e",
                    "auth" => "sha Ab12cd35 priv aes Pr12cd34",
                    "auth-md5" | "auth-sha" => "Ab12cd35 priv-des Pr12cd34",
                    "authentication" => "ietf-md5 key-string 7 Ab12cd35",
                    "message-digest-key" | "authentication-key" if e.id.contains("ntp") => {
                        "1 sha1 7 Ab12cd35"
                    }
                    "message-digest-key" => "1 md5 7 Ab12cd35",
                    "authentication-key" => "7 Ab12cd35",
                    "key" if e.id.contains("isis") => "0 Ab12cd35 level-1",
                    "key" | "secret" => "7 Ab12cd35",
                    "auth-port" => "1812 acct-port 1813 key Ab12cd35",
                    _ => "Ab12cd35",
                };
                let words: Vec<String> = e
                    .path
                    .iter()
                    .enumerate()
                    .map(|(at, seg)| match seg {
                        PathSeg::Literal(t) => t.clone(),
                        PathSeg::Capture(_) if at == pos => value.to_owned(),
                        PathSeg::Capture(_) => "x1".to_owned(),
                    })
                    .collect();
                let secrets: Vec<&str> = value
                    .split(' ')
                    .filter(|w| w.starts_with("Ab") || w.starts_with("Pr") || w.starts_with("0x"))
                    .collect();
                gated(&words.join(" "), &secrets);
                checked += 1;
            }
        }
        assert!(checked > 0, "no secret entries were driven");
        for (line, secrets) in [
            (
                "snmp-server user u1 g1 v3 auth sha Au7hpw01 priv aes Pr1vpw01",
                &["Au7hpw01", "Pr1vpw01"][..],
            ),
            (
                "interface Ethernet1\n   vrrp 1 peer authentication text Vr1t",
                &["Vr1t"][..],
            ),
            (
                "snmp-server user u1 smode v3 sec-mode authPriv umode read cpwd Ab12cd35",
                &["Ab12cd35"][..],
            ),
            (
                "snmp-server user u1 auth-sha Au12cd34 priv-des Pr12cd34",
                &["Au12cd34", "Pr12cd34"][..],
            ),
        ] {
            gated(line, secrets);
        }
    }

    /// #104 item 4, for the dictionaries that came after it. RouterOS and pfSense have
    /// front ends of their own, so the note box (which chains the set-form dictionaries
    /// only) and a fragment the paste box cannot sniff are gated by the sweep alone.
    /// This writes every `secret:` entry of every shipped front-end dictionary in its
    /// own platform's syntax and drives it through every shipped dictionary's gate.
    ///
    /// Values a real device takes (CLAUDE.md rule 2): a SIM PIN has at least 4 digits and
    /// is coded on 8 bytes (3GPP TS 31.101 §9.6, read 2026-10-25 at
    /// itecspec.com/3gpp/31.101/s/9.6), so the shortest, `8841`; everything else gets a
    /// short passphrase that trips no shape detector, so only the name can catch it.
    #[test]
    fn every_front_end_secret_is_caught_by_every_gate() {
        let dir = repo_root().join("corpus").join("dict");
        let mut all: Vec<String> = fs::read_dir(&dir)
            .expect("corpus/dict")
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        all.sort();
        let dicts: Vec<(String, Dictionary)> = all
            .iter()
            .map(|p| {
                (
                    p.clone(),
                    Dictionary::load_platform(&repo_root(), p).expect("ships"),
                )
            })
            .collect();
        let mut checked = 0;
        for (owner, d) in dicts
            .iter()
            .filter(|(p, _)| p == "routeros" || p == "pfsense")
        {
            for e in d.entries.iter().filter(|e| e.secret.is_some()) {
                let Some(pos) = e.secret_pos() else { continue };
                let lits: Vec<&str> = e.path[..pos]
                    .iter()
                    .filter_map(|s| match s {
                        PathSeg::Literal(t) => Some(t.as_str()),
                        PathSeg::Capture(_) => None,
                    })
                    .collect();
                let leaf = *lits.last().expect("a leaf before the value");
                let secret = if leaf.ends_with("pin") {
                    "8841"
                } else {
                    "Horse-Battery-77"
                };
                let line = if owner == "pfsense" {
                    format!("<{leaf}>{secret}</{leaf}>\n")
                } else {
                    // `/menu words add leaf=value`, or `/menu set leaf=value` for a
                    // singleton menu; the row's identity pair is left out.
                    let menu: Vec<&str> = e.path[..pos]
                        .iter()
                        .take_while(|s| !matches!(s, PathSeg::Capture(_)))
                        .filter_map(|s| match s {
                            PathSeg::Literal(t) => Some(t.as_str()),
                            PathSeg::Capture(_) => None,
                        })
                        .filter(|t| *t != leaf && *t != "set")
                        .collect();
                    let verb = if lits.contains(&"set") { "set" } else { "add" };
                    format!("/{} {verb} {leaf}={secret}\n", menu.join(" "))
                };
                for (other, g) in &dicts {
                    let out = crate::redact_only(line.as_bytes(), g).expect("within caps");
                    assert!(
                        !out.text.text().contains(secret),
                        "`{}` ({owner}) survives {other}'s gate: {line}",
                        e.id
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 0, "no secret entries were driven");
    }

    /// Every shipped dictionary, with one extra file of `extra` entries laid over it.
    fn shipped_with(platform: &str, extra: &str) -> Result<Dictionary, DictError> {
        let dir = repo_root().join("corpus").join("dict").join(platform);
        let mut files: Vec<_> = fs::read_dir(&dir)
            .expect("ships")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "yaml"))
            .collect();
        files.sort();
        let mut sources: Vec<(String, String)> = files
            .iter()
            .map(|p| {
                (
                    p.file_name().unwrap().to_string_lossy().into_owned(),
                    fs::read_to_string(p).unwrap(),
                )
            })
            .collect();
        if !extra.is_empty() {
            sources.push((
                "zz-extra.yaml".to_owned(),
                format!(
                    "platform: {platform}\nsource: {{ cite: \"test fixture\", read_on: \"2026-12-12\" }}\n\
                     reviewed_by: x\nentries:\n{extra}"
                ),
            ));
        }
        let schema = fathom_schema::SchemaTree::load(&repo_root().join("schema")).unwrap();
        let field_keys = schema
            .field_keys
            .iter()
            .flat_map(|k| k.entries.iter())
            .map(|(name, key, _)| (name.clone(), *key as u32))
            .collect();
        Dictionary::from_sources(&sources, field_keys)
    }

    fn shapes_of(platform: &str) -> Vec<SecretShape> {
        Dictionary::load_platform(&repo_root(), platform)
            .unwrap()
            .secret_shapes()
            .iter()
            .map(|t| SecretShape::parse(t).unwrap_or_else(|| panic!("{t} reads back")))
            .collect()
    }

    /// ADR-0044 Rule 2, as the server checks it: every shipped dictionary destroys every
    /// secret it names, by its own matcher, and writes every one so it reads back.
    #[test]
    fn every_shipped_dictionary_keeps_its_own_secrets() {
        let dir = repo_root().join("corpus").join("dict");
        let mut checked = 0;
        for entry in fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()) {
            if !entry.path().is_dir() {
                continue;
            }
            let platform = entry.file_name().to_string_lossy().into_owned();
            let d = Dictionary::load_platform(&repo_root(), &platform).unwrap();
            assert_eq!(d.shape_hazards(), Vec::<String>::new(), "{platform}");
            for shape in shapes_of(&platform) {
                assert_eq!(d.keeps_secret(&shape), Ok(()), "{platform}");
                checked += 1;
            }
        }
        assert!(checked > 0);
    }

    /// The four ways round a comparison of shape strings, found by the fourth independent
    /// check of the engines work (12 Dec 2026). Each must be caught by the matcher.
    #[test]
    fn a_pack_that_names_a_secret_and_never_matches_it_is_caught() {
        // 1. Shadowing: a more specific entry with no `secret:` over the shipped LTE PIN.
        let shadowed = shipped_with(
            "routeros",
            "  - { id: routeros/x.lte, path: [interface, lte, default-name, \"$i\", pin, \"$v\"], versions: \"*\", reviewed_by: x }\n",
        )
        .expect("compiles");
        let pin = shapes_of("routeros")
            .into_iter()
            .find(|s| {
                s.path.iter().flatten().any(|w| w == "pin")
                    && s.path.iter().flatten().any(|w| w == "lte")
            })
            .expect("the shipped LTE PIN");
        let err = shadowed.keeps_secret(&pin).unwrap_err();
        assert!(
            err.contains("default-name") && err.contains("destroys nothing"),
            "{err}"
        );
        assert_eq!(
            shipped_with("routeros", "").unwrap().keeps_secret(&pin),
            Ok(())
        );

        // 2. Encoding: one token that reads as two, on the shipped BGP key.
        let bgp = shapes_of("junos-srx")
            .into_iter()
            .find(|s| s.limits.values().any(|t| t.contains("bgp")) && s.path.len() == 4)
            .expect("the shipped BGP key");
        let comma = replace_in(
            "junos-srx",
            "protocols-bgp.yaml",
            "where: { proto: [bgp] }\n    secret:",
            "where: { proto: [\"bgp,ospf\"] }\n    secret:",
        );
        assert!(comma.keeps_secret(&bgp).is_err());
        assert!(
            !comma.shape_hazards().is_empty(),
            "a token with a comma is a hazard"
        );

        // 3. A duplicate `where:` key: the entry can never match.
        let twice = replace_in(
            "junos-srx",
            "protocols-bgp.yaml",
            "where: { proto: [bgp] }\n    secret:",
            "where: { proto: [nobody], proto: [bgp] }\n    secret:",
        );
        assert!(twice.keeps_secret(&bgp).is_err());
        assert!(
            twice.shape_hazards().iter().any(|h| h.contains("twice")),
            "{:?}",
            twice.shape_hazards()
        );

        // 4. A path word with a space in it reads back as two words.
        let spaced = shipped_with(
            "junos-srx",
            "  - { id: junos-srx/x.spaced, path: [system, \"tacplus-server x\", \"$v\"], secret: { label: password }, versions: \"*\", reviewed_by: x }\n",
        )
        .expect("compiles");
        assert!(spaced
            .shape_hazards()
            .iter()
            .any(|h| h.contains("plain word")));
    }

    /// The fifth independent check (12 Dec 2026): a pack that spells the stand-in word itself, as
    /// a path literal (a) or a `where:` token (b), must not take the stand-in's edge away from
    /// real words. The stand-in is made per dictionary, so it never can.
    #[test]
    fn a_pack_cannot_spell_the_stand_in_word() {
        let pin = shapes_of("routeros")
            .into_iter()
            .find(|s| {
                s.path.iter().flatten().any(|w| w == "pin")
                    && s.path.iter().flatten().any(|w| w == "lte")
            })
            .expect("the shipped LTE PIN");
        let shipped = shipped_with("routeros", "").unwrap();
        let words = [
            "fathom-sample-word",
            "fathom-sample-word-0",
            "fathom-sample-word-1",
        ];
        for word in words {
            let lit = replace_in(
                "routeros",
                "secrets.yaml",
                "path: [interface, lte, \"$k\", \"$i\", pin, \"$v\"]",
                &format!("path: [interface, lte, \"$k\", {word}, pin, \"$v\"]"),
            );
            assert!(lit.keeps_secret(&pin).is_err(), "(a) with {word}");
            let limited = replace_in(
                "routeros",
                "secrets.yaml",
                "path: [interface, lte, \"$k\", \"$i\", pin, \"$v\"]",
                &format!("path: [interface, lte, \"$k\", \"$i\", pin, \"$v\"]\n    where: {{ i: [{word}] }}"),
            );
            assert!(limited.keeps_secret(&pin).is_err(), "(b) with {word}");
        }
        assert_eq!(shipped.keeps_secret(&pin), Ok(()));
    }

    /// `versions:` is read for presence only, and the matcher never reads it, so it cannot
    /// narrow a secret: an entry saying it applies to no version still destroys its secret.
    #[test]
    fn versions_is_inert_and_cannot_narrow_a_secret() {
        let bgp = shapes_of("junos-srx")
            .into_iter()
            .find(|s| s.limits.values().any(|t| t.contains("bgp")) && s.path.len() == 4)
            .unwrap();
        let none = replace_in(
            "junos-srx",
            "protocols-bgp.yaml",
            "where: { proto: [bgp] }\n    secret: { label: password }\n    versions: \"*\"",
            "where: { proto: [bgp] }\n    secret: { label: password }\n    versions: \"<0\"",
        );
        assert_eq!(none.keeps_secret(&bgp), Ok(()));
    }

    /// The shipped dictionary for `platform` with the first `from` in `file` replaced.
    fn replace_in(platform: &str, file: &str, from: &str, to: &str) -> Dictionary {
        let dir = repo_root().join("corpus").join("dict").join(platform);
        let mut files: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "yaml"))
            .collect();
        files.sort();
        let sources: Vec<(String, String)> = files
            .iter()
            .map(|p| {
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                let text = fs::read_to_string(p).unwrap();
                let text = if name == file {
                    assert!(text.contains(from), "{from} in {file}");
                    text.replacen(from, to, 1)
                } else {
                    text
                };
                (name, text)
            })
            .collect();
        let schema = fathom_schema::SchemaTree::load(&repo_root().join("schema")).unwrap();
        let field_keys = schema
            .field_keys
            .iter()
            .flat_map(|k| k.entries.iter())
            .map(|(name, key, _)| (name.clone(), *key as u32))
            .collect();
        Dictionary::from_sources(&sources, field_keys).expect("compiles")
    }
}
