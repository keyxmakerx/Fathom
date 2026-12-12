//! **An engine pack: one file, data only, signed by its author** (ADR-0044 Phase 5).
//!
//! This module holds no SQL and opens no socket. It is the format, the check every pack passes
//! before anything uses it, the bytes an author signs, and the two rules the research for card
//! `research-engines-pastes` added (`/briefs/research/engine-packs-and-manager.md`, approved
//! 2026-12-11): whose signature makes a pack *vouched*, and why an older version is refused.
//! `engines.rs` is the database side; `engine_cli.rs` is the author's tool.
//!
//! # The file
//!
//! ```text
//! bundle  = body ‖ [trailer]
//! body    = "fathom-engine/1\n" ‖ u32_le(file_count) ‖ ⟦ LP(path) ‖ LP(bytes) ⟧ * file_count
//! trailer = "sig1" ‖ public_key (65, SEC1 uncompressed P-256) ‖ signature (64, r ‖ s, low s)
//! signed  = LP("fathom/engine/v1") ‖ LP(body)
//! ```
//!
//! `LP` is `crypto::lp`, the length prefix every signed message in this server uses. The body is
//! self-delimiting, so whatever follows it is the trailer or nothing: any other tail is refused,
//! never ignored. Paths are strictly ascending, so one set of files has exactly one body.
//!
//! **The tag is inside the signed bytes**, so an engine signature can never be passed off as a
//! grant, a team act or an AI request (each has its own `fathom/…/v1` tag in `authority.rs`), and
//! none of those can be passed off as an engine. The signature is ES256 under `p256`, verified by
//! [`authority::verify_es256`], which refuses DER and high-`s` (`deps/decisions/ecdsa.md`).
//!
//! # Data only (ADR-0044 Rule 1)
//!
//! A pack holds `engine.yaml`, `LICENSE` and `dict/<platform>/<file>.yaml`, nothing else. Every
//! file is UTF-8 text; YAML is read by the schema's own subset parser under `Profile::Corpus`; a
//! dictionary is compiled by `fathom_ingest::hosted::dictionary_from_host`, the very loader the
//! browser's gate runs, with every gate it has. A path outside those three shapes is refused, so
//! no file rides along that nothing checked.
//!
//! # What a signature means (ADR-0044 Rule 3, card `research-engines-pastes` A)
//!
//! Authorship, not review. A pack is **vouched** when its signature verifies under a key on the
//! operator's list of trusted author keys; it then shows the name the operator gave that key.
//! Any other pack, signed or not, is **unvouched** and shows its signer's fingerprint, or "not
//! signed". A signature that does not verify is not unvouched: it is refused, at install and at
//! every load.

use std::collections::{BTreeMap, BTreeSet};

use fathom_schema::subset::{parse_profile, Profile};
use sha2::{Digest, Sha256};

use crate::authority::{self, SignatureRefused, SoftwareKey, PUBLIC_KEY_LEN, SIGNATURE_LEN};
use crate::crypto;

/// The first sixteen bytes of every pack.
pub const MAGIC: &[u8; 16] = b"fathom-engine/1\n";

/// What introduces the signature after the body.
const TRAILER_MAGIC: &[u8; 4] = b"sig1";
const TRAILER_LEN: usize = 4 + PUBLIC_KEY_LEN + SIGNATURE_LEN;

/// The in-signature tag: what an author's key signs is `LP(TAG) ‖ LP(body)`.
const TAG_ENGINE: &[u8] = b"fathom/engine/v1";

/// Every label this module introduces, for `PHASE-2-STORAGE-DESIGN.md` §12.2's table. Same
/// contract as [`crate::authority::LABELS`].
pub const LABELS: &[(&str, &str)] = &[(
    "fathom/engine/v1",
    "in-signature tag of an engine pack: an author signs LP(tag) ‖ LP(body) (ADR-0044 Rule 3, \
     card research-engines-pastes)",
)];

/// The most a pack may be. It travels in one signed request, whose body the server caps at
/// `api::MAX_SIGNED_BODY`; the margin is the install form's other field. The largest pack the
/// image builds (Juniper) is about a sixth of it.
pub const MAX_BUNDLE_BYTES: usize = crate::api::MAX_SIGNED_BODY - 1024;
/// The most files one pack may carry.
pub const MAX_FILES: usize = 512;
/// The longest path inside a pack.
const MAX_PATH: usize = 120;

pub const MANIFEST: &str = "engine.yaml";
pub const LICENSE: &str = "LICENSE";

/// Why a pack was refused. Every variant is a sentence the operator reads on Admin › Engines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackRefused {
    /// Not a pack at all, or a damaged one: the framing, a path, the trailer.
    Format(String),
    /// `engine.yaml` says something the format does not allow.
    Manifest(String),
    /// A dictionary failed one of the loader's gates.
    Dictionary(String),
    /// The signature is present and does not verify.
    Signature(SignatureRefused),
    /// The install rule refused it (an older version, the same version with other contents, a
    /// version that names fewer secrets, a platform another engine already serves).
    Rule(String),
}

impl core::fmt::Display for PackRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Format(why) => write!(f, "this is not an engine file Fathom can read: {why}"),
            Self::Manifest(why) => write!(f, "engine.yaml: {why}"),
            Self::Dictionary(why) => write!(f, "a dictionary in this engine was refused: {why}"),
            Self::Signature(why) => write!(
                f,
                "this engine carries a signature that does not verify, so it was refused \
                 rather than shown as unvouched: {why}"
            ),
            Self::Rule(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for PackRefused {}

fn format(why: impl Into<String>) -> PackRefused {
    PackRefused::Format(why.into())
}

fn manifest(why: impl Into<String>) -> PackRefused {
    PackRefused::Manifest(why.into())
}

// ---------------------------------------------------------------------------
// What the schema allows
// ---------------------------------------------------------------------------

/// What a pack is checked against: the vendors and platforms `schema/platforms.yaml` declares
/// (a field that is not in `schema/` does not exist, and neither does a platform), and the text
/// of `schema/field-keys.yaml`, which every dictionary compiles against.
#[derive(Clone, Debug)]
pub struct SchemaFacts {
    pub vendors: BTreeSet<String>,
    /// Platform id → its vendor.
    pub platforms: BTreeMap<String, String>,
    pub field_keys_text: String,
}

impl SchemaFacts {
    /// Read from a loaded schema tree and the field-keys file beside it.
    pub fn from_tree(tree: &fathom_schema::SchemaTree) -> Result<Self, String> {
        let platforms = tree
            .platforms
            .as_ref()
            .ok_or("schema/platforms.yaml did not load")?;
        let keys = tree
            .field_keys
            .as_ref()
            .ok_or("schema/field-keys.yaml did not load")?;
        let field_keys_text = std::fs::read_to_string(&keys.path)
            .map_err(|e| format!("{}: {e}", keys.path.display()))?;
        Ok(Self {
            vendors: platforms.vendors.iter().cloned().collect(),
            platforms: platforms
                .platforms
                .iter()
                .map(|(id, vendor, _)| (id.clone(), vendor.clone()))
                .collect(),
            field_keys_text,
        })
    }
}

// ---------------------------------------------------------------------------
// The format
// ---------------------------------------------------------------------------

/// A pack's signature, when it has one: who signed, and the bytes. Verified before this exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signer {
    pub public_key: [u8; PUBLIC_KEY_LEN],
    /// `authority::key_fingerprint`: the one name Fathom gives any public key.
    pub fingerprint: [u8; 32],
}

/// A pack split into its body, files and trailer, with the signature verified. Nothing about
/// the contents is checked yet: that is [`check`].
#[derive(Clone, Debug)]
pub struct Opened<'a> {
    pub body: &'a [u8],
    pub files: Vec<(&'a str, &'a [u8])>,
    pub signer: Option<Signer>,
}

/// The body for a set of files: sorted by path, which the format requires.
pub fn encode_body(files: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 + files.values().map(|v| v.len() + 64).sum::<usize>());
    out.extend_from_slice(MAGIC);
    crypto::u32_le(&mut out, files.len() as u32);
    for (path, bytes) in files {
        crypto::lp(&mut out, path.as_bytes());
        crypto::lp(&mut out, bytes);
    }
    out
}

/// What an author signs: `LP("fathom/engine/v1") ‖ LP(body)`.
pub fn signed_message(body: &[u8]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(body.len() + TAG_ENGINE.len() + 8);
    crypto::lp(&mut msg, TAG_ENGINE);
    crypto::lp(&mut msg, body);
    msg
}

/// The trailer for a body signed by `key`.
pub fn sign(body: &[u8], key: &SoftwareKey) -> Vec<u8> {
    trailer(&key.public_key(), &key.sign(&signed_message(body)))
}

/// A trailer from its two parts (a signature made elsewhere, such as the image's `signature`
/// file). Not verified here; [`open`] verifies whatever it reads.
pub fn trailer(public_key: &[u8; PUBLIC_KEY_LEN], signature: &[u8; SIGNATURE_LEN]) -> Vec<u8> {
    let mut out = Vec::with_capacity(TRAILER_LEN);
    out.extend_from_slice(TRAILER_MAGIC);
    out.extend_from_slice(public_key);
    out.extend_from_slice(signature);
    out
}

/// Whether a path has a shape a pack may carry. Lower-case letters, digits, `-`, `_` and `.`,
/// segments separated by `/`, no segment empty or starting with a dot.
fn path_shape_ok(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH
        && path.split('/').all(|seg| {
            !seg.is_empty()
                && !seg.starts_with('.')
                && seg.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
                })
        })
        || path == LICENSE
}

/// Split a pack and verify its signature. Refuses anything that is not exactly one body and at
/// most one trailer.
pub fn open(bundle: &[u8]) -> Result<Opened<'_>, PackRefused> {
    if bundle.len() > MAX_BUNDLE_BYTES {
        return Err(format(format!(
            "it is {} bytes and an engine may be at most {MAX_BUNDLE_BYTES}",
            bundle.len()
        )));
    }
    let rest = bundle
        .strip_prefix(MAGIC.as_slice())
        .ok_or_else(|| format("it does not start with fathom-engine/1"))?;
    let (count, mut rest) = rest
        .split_at_checked(4)
        .ok_or_else(|| format("it ends before saying how many files it holds"))?;
    let count = u32::from_le_bytes(count.try_into().expect("four bytes")) as usize;
    if count > MAX_FILES {
        return Err(format(format!(
            "it says it holds {count} files and an engine may hold at most {MAX_FILES}"
        )));
    }
    let mut files = Vec::with_capacity(count);
    let mut previous: Option<&str> = None;
    for _ in 0..count {
        let (path, after) =
            crypto::read_lp(rest).ok_or_else(|| format("a file's name is cut short"))?;
        let (bytes, after) =
            crypto::read_lp(after).ok_or_else(|| format("a file's contents are cut short"))?;
        let path = std::str::from_utf8(path).map_err(|_| format("a file name is not text"))?;
        if !path_shape_ok(path) {
            return Err(format(format!(
                "`{path}` is not a name an engine file may have"
            )));
        }
        if previous.is_some_and(|p| p >= path) {
            return Err(format(
                "its files are not in order by name, or one name appears twice",
            ));
        }
        previous = Some(path);
        files.push((path, bytes));
        rest = after;
    }
    let body = &bundle[..bundle.len() - rest.len()];
    let signer = match rest.len() {
        0 => None,
        TRAILER_LEN if rest.starts_with(TRAILER_MAGIC) => {
            let public_key: [u8; PUBLIC_KEY_LEN] = rest[4..4 + PUBLIC_KEY_LEN]
                .try_into()
                .expect("length checked");
            let signature = &rest[4 + PUBLIC_KEY_LEN..];
            authority::verify_es256(&public_key, &signed_message(body), signature)
                .map_err(PackRefused::Signature)?;
            Some(Signer {
                fingerprint: authority::key_fingerprint(&public_key),
                public_key,
            })
        }
        n => {
            return Err(format(format!(
                "{n} bytes follow the files, and only a signature of {TRAILER_LEN} may"
            )))
        }
    };
    Ok(Opened {
        body,
        files,
        signer,
    })
}

// ---------------------------------------------------------------------------
// The contents
// ---------------------------------------------------------------------------

/// `engine.yaml`, read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// `engine:` — lower-case letters, digits and `-`, starting with a letter, at most 40.
    pub id: String,
    /// `name:` — what the page calls it.
    pub name: String,
    /// `vendor:` — a vendor `schema/platforms.yaml` declares.
    pub vendor: String,
    /// `version:` — a whole number from 1 that only goes up.
    pub version: i32,
    /// `platforms:` — each declared in `schema/platforms.yaml`.
    pub platforms: Vec<String>,
    /// `author:` — who the pack says wrote it. A claim: only the signature and the operator's
    /// list make it more than that, which is why the page shows the list's name, not this.
    pub author: String,
    /// `licence:` — the pack's own licence, as an SPDX-shaped word.
    pub licence: String,
}

/// One platform's dictionary inside a pack: its files, in the order the loader wants them, and
/// what it names as secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformDict {
    pub platform: String,
    /// `(file name, text)`, sorted by name: `dictframe.rs` refuses any other order.
    pub files: Vec<(String, String)>,
    /// `Dictionary::secret_shapes`. Empty means the platform is redaction-unproven.
    pub secret_shapes: BTreeSet<String>,
}

/// A pack that passed every check: what the server stores, serves and shows.
#[derive(Clone, Debug)]
pub struct Checked {
    pub manifest: Manifest,
    pub dictionaries: Vec<PlatformDict>,
    pub signer: Option<Signer>,
    /// SHA-256 of the whole file, trailer included: what a row seal binds.
    pub sha256: [u8; 32],
}

fn text<'a>(path: &str, bytes: &'a [u8]) -> Result<&'a str, PackRefused> {
    std::str::from_utf8(bytes).map_err(|_| format(format!("`{path}` is not UTF-8 text")))
}

fn word_ok(word: &str, max: usize) -> bool {
    !word.is_empty()
        && word.len() <= max
        && word.starts_with(|c: char| c.is_ascii_lowercase())
        && word
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A display line: 1 to `max` characters, no control characters, and nothing the redaction
/// gate's bare check calls a credential (an author's name is shown on every admin's page).
pub(crate) fn line_ok(line: &str, max: usize) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty()
        && trimmed == line
        && line.chars().count() <= max
        && !line.chars().any(char::is_control)
        && !fathom_ingest::redact::looks_like_credential_bare(line)
}

/// Read `engine.yaml`.
pub fn read_manifest(source: &str, schema: &SchemaFacts) -> Result<Manifest, PackRefused> {
    let root = parse_profile(source, Profile::Corpus)
        .map_err(|e| manifest(format!("line {}: {}", e.line, e.message)))?;
    let map = root
        .as_map()
        .ok_or_else(|| manifest("it is not a mapping"))?;
    const KEYS: [&str; 7] = [
        "engine",
        "name",
        "vendor",
        "version",
        "platforms",
        "author",
        "licence",
    ];
    for (key, node) in map {
        if !KEYS.contains(&key.as_str()) {
            return Err(manifest(format!(
                "line {}: `{key}` is not a key engine.yaml may have",
                node.line
            )));
        }
    }
    let string = |key: &str| -> Result<String, PackRefused> {
        root.get(key)
            .and_then(|n| n.as_str())
            .map(str::to_owned)
            .ok_or_else(|| manifest(format!("`{key}` is missing or is not text")))
    };
    let id = string("engine")?;
    if !word_ok(&id, 40) {
        return Err(manifest(format!(
            "`engine: {id}` must be lower-case letters, digits and hyphens, starting with a \
             letter, at most 40"
        )));
    }
    let name = string("name")?;
    if !line_ok(&name, 60) {
        return Err(manifest("`name` must be one line of 1 to 60 characters"));
    }
    let author = string("author")?;
    if !line_ok(&author, 80) {
        return Err(manifest("`author` must be one line of 1 to 80 characters"));
    }
    let licence = string("licence")?;
    if licence.is_empty()
        || licence.len() > 40
        || !licence
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'+'))
    {
        return Err(manifest(
            "`licence` must be an SPDX-style word such as CC-BY-SA-4.0",
        ));
    }
    let vendor = string("vendor")?;
    if !schema.vendors.contains(&vendor) {
        return Err(manifest(format!(
            "`vendor: {vendor}` is not a vendor schema/platforms.yaml declares"
        )));
    }
    let version = root
        .get("version")
        .and_then(|n| n.as_int())
        .and_then(|v| i32::try_from(v).ok())
        .filter(|v| *v >= 1)
        .ok_or_else(|| manifest("`version` must be a whole number from 1"))?;
    let platforms: Vec<String> = root
        .get("platforms")
        .and_then(|n| n.as_seq())
        .ok_or_else(|| manifest("`platforms` must be a list"))?
        .iter()
        .map(|n| {
            n.as_str()
                .map(str::to_owned)
                .ok_or_else(|| manifest("every entry of `platforms` must be a platform id"))
        })
        .collect::<Result<_, _>>()?;
    if platforms.is_empty() {
        return Err(manifest(
            "`platforms` is empty: an engine names at least one",
        ));
    }
    let mut seen = BTreeSet::new();
    for platform in &platforms {
        if !seen.insert(platform) {
            return Err(manifest(format!("`{platform}` is listed twice")));
        }
        if !schema.platforms.contains_key(platform) {
            return Err(manifest(format!(
                "`{platform}` is not a platform schema/platforms.yaml declares. A platform is \
                 declared only once a real config has been seen (ADR-0044 §4)"
            )));
        }
    }
    Ok(Manifest {
        id,
        name,
        vendor,
        version,
        platforms,
        author,
        licence,
    })
}

/// Everything a pack must be before the server stores, serves or shows it.
///
/// 1. The framing and the signature ([`open`]).
/// 2. `engine.yaml` reads ([`read_manifest`]) and a `LICENSE` is present.
/// 3. Every other file is `dict/<platform>/<name>.yaml` for a platform the manifest lists, and
///    every listed platform has at least one.
/// 4. Each platform's files compile through `dictionary_from_host`, every gate included, and
///    the dictionary's own `platform:` line agrees with its directory.
pub fn check(bundle: &[u8], schema: &SchemaFacts) -> Result<Checked, PackRefused> {
    let opened = open(bundle)?;
    let mut manifest_text = None;
    let mut licence_present = false;
    let mut by_platform: BTreeMap<&str, Vec<(String, String)>> = BTreeMap::new();
    for (path, bytes) in &opened.files {
        let body = text(path, bytes)?;
        match *path {
            MANIFEST => manifest_text = Some(body),
            LICENSE => licence_present = !body.trim().is_empty(),
            _ => {
                let parts: Vec<&str> = path.split('/').collect();
                match parts.as_slice() {
                    ["dict", platform, file] if file.ends_with(".yaml") => by_platform
                        .entry(platform)
                        .or_default()
                        .push(((*file).to_owned(), body.to_owned())),
                    _ => {
                        return Err(format(format!(
                            "`{path}` is not engine.yaml, LICENSE or dict/<platform>/<file>.yaml, \
                             and an engine carries nothing else"
                        )))
                    }
                }
            }
        }
    }
    let manifest = read_manifest(
        manifest_text.ok_or_else(|| format("it has no engine.yaml"))?,
        schema,
    )?;
    if !licence_present {
        return Err(format("it has no LICENSE, or the LICENSE is empty"));
    }
    for platform in by_platform.keys() {
        if !manifest.platforms.iter().any(|p| p == platform) {
            return Err(format(format!(
                "it carries dict/{platform}/ and engine.yaml does not list `{platform}`"
            )));
        }
    }
    let mut dictionaries = Vec::with_capacity(manifest.platforms.len());
    for platform in &manifest.platforms {
        let files = by_platform.remove(platform.as_str()).ok_or_else(|| {
            format(format!(
                "engine.yaml lists `{platform}` and there is no dict/{platform}/"
            ))
        })?;
        let dict = fathom_ingest::hosted::dictionary_from_host(
            &files,
            "schema/field-keys.yaml",
            &schema.field_keys_text,
        )
        .map_err(|e| {
            PackRefused::Dictionary(format!(
                "dict/{platform}/{} line {}: {}",
                e.file, e.line, e.message
            ))
        })?;
        if dict.platform() != platform {
            return Err(PackRefused::Dictionary(format!(
                "dict/{platform}/ says `platform: {}`",
                dict.platform()
            )));
        }
        dictionaries.push(PlatformDict {
            platform: platform.clone(),
            secret_shapes: dict.secret_shapes(),
            files,
        });
    }
    Ok(Checked {
        manifest,
        dictionaries,
        signer: opened.signer,
        sha256: Sha256::digest(bundle).into(),
    })
}

// ---------------------------------------------------------------------------
// Trust (card research-engines-pastes, A)
// ---------------------------------------------------------------------------

/// How the page shows a pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trust {
    /// Signed by a key on the operator's list: the name the operator gave that key.
    Vouched {
        author: String,
        fingerprint: [u8; 32],
    },
    /// Signed by a key nobody here listed.
    UnvouchedSigned { fingerprint: [u8; 32] },
    /// No signature.
    Unsigned,
}

impl Trust {
    /// `trusted` maps a fingerprint on the operator's list to the name it was given.
    pub fn of(signer: Option<&Signer>, trusted: &BTreeMap<[u8; 32], String>) -> Self {
        match signer {
            None => Self::Unsigned,
            Some(s) => match trusted.get(&s.fingerprint) {
                Some(name) => Self::Vouched {
                    author: name.clone(),
                    fingerprint: s.fingerprint,
                },
                None => Self::UnvouchedSigned {
                    fingerprint: s.fingerprint,
                },
            },
        }
    }

    pub fn word(&self) -> &'static str {
        match self {
            Self::Vouched { .. } => "vouched",
            Self::UnvouchedSigned { .. } => "unvouched",
            Self::Unsigned => "unsigned",
        }
    }
}

/// A trusted author key as an operator types it: 130 hex characters of the SEC1 uncompressed
/// point, spaces and colons allowed between them. Refused unless it is a point on the curve.
pub fn parse_public_key(typed: &str) -> Option<[u8; PUBLIC_KEY_LEN]> {
    let compact: String = typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ':')
        .collect();
    let bytes = crypto::unhex(&compact.to_ascii_lowercase())?;
    let key: [u8; PUBLIC_KEY_LEN] = bytes.try_into().ok()?;
    p256::PublicKey::from_sec1_bytes(&key).ok()?;
    Some(key)
}

/// A fingerprint as the page writes it: hex in groups of four, so two can be compared by eye.
pub fn fingerprint_words(fpr: &[u8; 32]) -> String {
    crypto::hex(fpr)
        .as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).expect("hex is ascii"))
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------------------
// The install rule
// ---------------------------------------------------------------------------

/// What is installed under an engine id now, as far as the rule cares.
#[derive(Clone, Debug)]
pub struct Installed {
    /// `None` when the engine was removed: its versions are still remembered.
    pub version: Option<i32>,
    /// The highest version this server ever installed under this id, removed or not. The
    /// rollback attack is installing something older than what was previously known
    /// (The Update Framework specification 1.0.37, "Goals to protect against specific attacks",
    /// read 2026-12-11), so the rule reads this, not only what is installed now.
    pub highest_version: i32,
    pub sha256: Option<[u8; 32]>,
    /// The SHA-256 of every version ever installed under this id, kept through Remove and
    /// downgrades: a version number used here only ever comes back byte for byte, ticked or not.
    pub digests: BTreeMap<i32, [u8; 32]>,
    /// Who signed the last version installed, kept through Remove; `None` when it was unsigned.
    /// Removing an engine must not reset whose engine it is.
    pub signer: Option<[u8; 32]>,
    /// Per platform, every shape any version installed under this id has named as secret,
    /// removed or not: what a new version must still name.
    pub secret_shapes: BTreeMap<String, BTreeSet<String>>,
}

/// The operator's ticks on an install.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ticks {
    /// Allow a version older than the highest this server has had.
    pub downgrade: bool,
    /// Allow a version signed by another key, or not signed, to replace a signed one.
    pub new_signer: bool,
}

impl Ticks {
    pub const NONE: Ticks = Ticks {
        downgrade: false,
        new_signer: false,
    };
}

/// What an install is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallKind {
    New,
    Upgrade {
        from: i32,
    },
    /// Older than the highest version known, with the operator's tick. Sealed as a downgrade.
    Downgrade {
        from: i32,
    },
    /// The same id, version and bytes as the removed copy, or a re-install after removal at the
    /// highest version: nothing older is being brought back.
    Reinstall,
}

/// What `dict` leaves out of what it must name as secret: everything the shipped (image)
/// dictionary for its platform names, and everything any version under this engine id has named
/// (`floor`). Shared by an install, Enable, the image keeping its engines in step, and serving.
pub fn secrets_missing<'a>(
    dict: &PlatformDict,
    shipped: &'a BTreeMap<String, BTreeSet<String>>,
    floor: Option<&'a BTreeMap<String, BTreeSet<String>>>,
) -> Vec<&'a str> {
    let mut must: BTreeSet<&'a String> = BTreeSet::new();
    if let Some(s) = shipped.get(&dict.platform) {
        must.extend(s.iter());
    }
    if let Some(s) = floor.and_then(|f| f.get(&dict.platform)) {
        must.extend(s.iter());
    }
    must.into_iter()
        .filter(|shape| {
            !dict
                .secret_shapes
                .iter()
                .any(|have| fathom_ingest::dict::shape_covers(have, shape))
        })
        .map(String::as_str)
        .collect()
}

/// The must-grow rule over every dictionary of a pack: refused, tick or not, when any names
/// fewer secrets than [`secrets_missing`] requires.
pub fn must_grow(
    dicts: &[PlatformDict],
    shipped: &BTreeMap<String, BTreeSet<String>>,
    floor: Option<&BTreeMap<String, BTreeSet<String>>>,
) -> Result<(), PackRefused> {
    for dict in dicts {
        let missing = secrets_missing(dict, shipped, floor);
        if !missing.is_empty() {
            return Err(PackRefused::Rule(format!(
                "this engine's {} dictionary names fewer secrets than the one Fathom already \
                 has, and the redaction gate may only grow. Missing: {}",
                dict.platform,
                missing.join("; ")
            )));
        }
    }
    Ok(())
}

/// The rule, as a pure function:
///
/// - **Same id, same version, other bytes: refused.** Two packs that say the same version and
///   mean different things is how a pin stops meaning anything; the author bumps the version.
///   Held for every version ever installed under the id, removed or not, Downgrade or not.
/// - **Older than the highest version ever installed: refused** unless `downgrade` is ticked.
/// - **Another signer: refused** unless `new_signer` is ticked, when the installed version is
///   signed and this one is signed by a different key or not at all: trust never drops silently.
///   The last signer is kept through Remove, so Remove then install is held to the same tick.
/// - **Fewer secrets: refused, tick or not.** For every platform, what the new version names as
///   secret must include what the installed version names and what the shipped (image) engine
///   names (`.context/conventions.md`: the ingest gate only ever grows; union, never replace).
pub fn install_kind(
    new: &Checked,
    installed: Option<&Installed>,
    shipped: &BTreeMap<String, BTreeSet<String>>,
    ticks: Ticks,
) -> Result<InstallKind, PackRefused> {
    must_grow(
        &new.dictionaries,
        shipped,
        installed.map(|i| &i.secret_shapes),
    )?;
    let version = new.manifest.version;
    let Some(installed) = installed else {
        return Ok(InstallKind::New);
    };
    let signer = new.signer.as_ref().map(|s| s.fingerprint);
    if installed.signer.is_some() && signer != installed.signer && !ticks.new_signer {
        return Err(PackRefused::Rule(format!(
            "{} is installed signed by one key, and this version is {}. A different signer can \
             mean a different author, so it is refused unless you tick Different signer",
            new.manifest.id,
            if signer.is_some() {
                "signed by another"
            } else {
                "not signed"
            }
        )));
    }
    let used = installed.digests.get(&version);
    if used.is_some_and(|d| *d != new.sha256)
        || (installed.version == Some(version) && installed.sha256 != Some(new.sha256))
    {
        return Err(PackRefused::Rule(format!(
            "{} version {version} was installed here before with other contents. The same \
             version must mean the same thing everywhere, whatever is ticked: ask the author for \
             a new version number",
            new.manifest.id
        )));
    }
    if installed.version == Some(version) {
        return Err(PackRefused::Rule(format!(
            "{} version {version} is already installed, byte for byte",
            new.manifest.id
        )));
    }
    let from = installed.version.unwrap_or(installed.highest_version);
    if version < installed.highest_version {
        return if ticks.downgrade {
            Ok(InstallKind::Downgrade { from })
        } else {
            Err(PackRefused::Rule(format!(
                "this is {} version {version}, older than version {} this server has had. An \
                 older version is refused unless you tick Downgrade, because bringing back an \
                 old version is a way to bring back an old mistake",
                new.manifest.id, installed.highest_version
            )))
        };
    }
    if installed.version.is_none() && version == installed.highest_version {
        return Ok(InstallKind::Reinstall);
    }
    Ok(InstallKind::Upgrade { from })
}

// ---------------------------------------------------------------------------
// The image's engines
// ---------------------------------------------------------------------------

/// Where the image keeps its engines' manifests: `corpus/engines/<id>/engine.yaml`, with an
/// optional `signature` beside it (130 hex of the public key, then 128 of the signature). The
/// dictionaries stay where every test reads them, `corpus/dict/<platform>/`, and the licence is
/// `corpus/LICENSE`; [`build_from_tree`] gathers them into one body.
pub const TREE_DIR: &str = "engines";

/// The body of an image engine, gathered from the tree under `corpus_root/corpus`, unsigned.
pub fn build_body_from_tree(
    corpus_root: &std::path::Path,
    id: &str,
    schema: &SchemaFacts,
) -> Result<Vec<u8>, String> {
    let corpus = corpus_root.join("corpus");
    let dir = corpus.join(TREE_DIR).join(id);
    let manifest_path = dir.join(MANIFEST);
    let manifest_text = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let manifest = read_manifest(&manifest_text, schema)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    if manifest.id != id {
        return Err(format!(
            "{}: `engine: {}` disagrees with its directory",
            manifest_path.display(),
            manifest.id
        ));
    }
    let mut files = BTreeMap::new();
    files.insert(MANIFEST.to_owned(), manifest_text.into_bytes());
    let licence = corpus.join("LICENSE");
    files.insert(
        LICENSE.to_owned(),
        std::fs::read(&licence).map_err(|e| format!("{}: {e}", licence.display()))?,
    );
    for platform in &manifest.platforms {
        let dict_dir = corpus.join("dict").join(platform);
        let entries =
            std::fs::read_dir(&dict_dir).map_err(|e| format!("{}: {e}", dict_dir.display()))?;
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().is_some_and(|x| x == "yaml") {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(|| format!("{}: not a text name", path.display()))?;
                files.insert(
                    format!("dict/{platform}/{name}"),
                    std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?,
                );
            }
        }
    }
    Ok(encode_body(&files))
}

/// A signer's public key and the signature it made.
pub type KeyAndSignature = ([u8; PUBLIC_KEY_LEN], [u8; SIGNATURE_LEN]);

/// An image engine's committed `signature` file, if there is one: `(public key, signature)`.
pub fn read_tree_signature(
    corpus_root: &std::path::Path,
    id: &str,
) -> Result<Option<KeyAndSignature>, String> {
    let path = corpus_root
        .join("corpus")
        .join(TREE_DIR)
        .join(id)
        .join("signature");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let bytes = crypto::unhex(text.trim())
        .filter(|b| b.len() == PUBLIC_KEY_LEN + SIGNATURE_LEN)
        .ok_or_else(|| {
            format!(
                "{}: not {} hex characters",
                path.display(),
                2 * (PUBLIC_KEY_LEN + SIGNATURE_LEN)
            )
        })?;
    Ok(Some((
        bytes[..PUBLIC_KEY_LEN].try_into().expect("length checked"),
        bytes[PUBLIC_KEY_LEN..].try_into().expect("length checked"),
    )))
}

/// The ids of the image's engines: the directories under `corpus/engines/` holding an
/// `engine.yaml`, sorted.
pub fn tree_engine_ids(corpus_root: &std::path::Path) -> Result<Vec<String>, String> {
    let dir = corpus_root.join("corpus").join(TREE_DIR);
    let mut ids = Vec::new();
    for entry in std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.join(MANIFEST).is_file() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                ids.push(name.to_owned());
            }
        }
    }
    ids.sort();
    Ok(ids)
}

/// A key the image lists as a trusted author on a new install
/// (`corpus/engines/trusted-authors.yaml`): card `research-engines-pastes` A puts Fathom's own
/// key there, and the operator can remove it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeedAuthor {
    pub name: String,
    pub public_key: [u8; PUBLIC_KEY_LEN],
}

/// Read `corpus/engines/trusted-authors.yaml`: `authors:` a list of `{ name, public_key }`.
pub fn read_seed_authors(corpus_root: &std::path::Path) -> Result<Vec<SeedAuthor>, String> {
    let path = corpus_root
        .join("corpus")
        .join(TREE_DIR)
        .join("trusted-authors.yaml");
    let source = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let root = parse_profile(&source, Profile::Corpus)
        .map_err(|e| format!("{} line {}: {}", path.display(), e.line, e.message))?;
    let list = root
        .get("authors")
        .and_then(|n| n.as_seq())
        .ok_or_else(|| format!("{}: `authors` must be a list", path.display()))?;
    list.iter()
        .map(|item| {
            let name = item
                .get("name")
                .and_then(|n| n.as_str())
                .filter(|n| line_ok(n, 80))
                .ok_or_else(|| {
                    format!("{} line {}: a `name` is needed", path.display(), item.line)
                })?;
            let public_key = item
                .get("public_key")
                .and_then(|n| n.as_str())
                .and_then(parse_public_key)
                .ok_or_else(|| {
                    format!(
                        "{} line {}: `public_key` is not a P-256 public key in hex",
                        path.display(),
                        item.line
                    )
                })?;
            Ok(SeedAuthor {
                name: name.to_owned(),
                public_key,
            })
        })
        .collect()
}

/// An image engine as a whole pack: the tree's body, with the committed signature attached
/// when it verifies over that body. A signature that does not (the dictionaries changed after
/// it was made) is left off and reported, so the engine installs as unsigned rather than not at
/// all; `tests/engines.rs` fails the build in that case, so it never ships that way.
pub fn build_from_tree(
    corpus_root: &std::path::Path,
    id: &str,
    schema: &SchemaFacts,
) -> Result<(Vec<u8>, Option<String>), String> {
    let mut bundle = build_body_from_tree(corpus_root, id, schema)?;
    let mut stale = None;
    if let Some((public_key, signature)) = read_tree_signature(corpus_root, id)? {
        match authority::verify_es256(&public_key, &signed_message(&bundle), &signature) {
            Ok(()) => bundle.extend_from_slice(&trailer(&public_key, &signature)),
            Err(e) => {
                stale = Some(format!(
                    "corpus/engines/{id}/signature does not verify over the engine as the tree \
                     builds it ({e}); it was left off"
                ))
            }
        }
    }
    Ok((bundle, stale))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> SchemaFacts {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let tree = fathom_schema::SchemaTree::load(&root.join("schema")).expect("schema loads");
        SchemaFacts::from_tree(&tree).expect("schema facts")
    }

    fn root() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn juniper() -> Vec<u8> {
        build_body_from_tree(&root(), "juniper", &schema()).expect("juniper builds")
    }

    fn juniper_files() -> BTreeMap<String, Vec<u8>> {
        let body = juniper();
        let opened = open(&body).unwrap();
        opened
            .files
            .iter()
            .map(|(p, b)| ((*p).to_owned(), b.to_vec()))
            .collect()
    }

    fn key() -> SoftwareKey {
        SoftwareKey::from_bytes(&[7u8; 32]).expect("a valid scalar")
    }

    #[test]
    fn every_image_engine_builds_and_passes_its_own_check() {
        let schema = schema();
        let ids = tree_engine_ids(&root()).expect("corpus/engines lists");
        assert!(ids.contains(&"juniper".to_owned()), "{ids:?}");
        let mut served: BTreeSet<String> = BTreeSet::new();
        for id in ids {
            let (bundle, stale) = build_from_tree(&root(), &id, &schema).expect("builds");
            assert_eq!(stale, None, "{id}");
            let checked = check(&bundle, &schema).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(checked.manifest.id, id);
            for d in &checked.dictionaries {
                assert!(
                    served.insert(d.platform.clone()),
                    "{} is served by two image engines",
                    d.platform
                );
            }
        }
        // Every dictionary directory belongs to exactly one image engine, so nothing the
        // client used to compile in is lost when it reads dictionaries from the server.
        let on_disk: BTreeSet<String> = std::fs::read_dir(root().join("corpus/dict"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(served, on_disk);
    }

    #[test]
    fn the_tree_builds_the_same_bytes_twice() {
        assert_eq!(juniper(), juniper());
    }

    #[test]
    fn a_signed_pack_opens_and_names_its_signer() {
        let body = juniper();
        let mut bundle = body.clone();
        bundle.extend_from_slice(&sign(&body, &key()));
        let opened = open(&bundle).expect("opens");
        assert_eq!(opened.body, body.as_slice());
        let signer = opened.signer.expect("signed");
        assert_eq!(signer.fingerprint, key().fingerprint());
    }

    #[test]
    fn one_changed_byte_in_a_signed_body_is_a_refusal_not_unvouched() {
        let body = juniper();
        let mut bundle = body.clone();
        bundle.extend_from_slice(&sign(&body, &key()));
        // A byte inside the last file's contents.
        let at = body.len() - 10;
        bundle[at] ^= 0x01;
        assert_eq!(
            open(&bundle).err(),
            Some(PackRefused::Signature(SignatureRefused::DoesNotVerify))
        );
    }

    #[test]
    fn an_engine_signature_is_not_a_signature_over_the_bare_body() {
        // The tag is what keeps an engine signature from meaning anything else: a key's
        // signature over the body alone (as a careless tool or another protocol might make)
        // does not verify as an engine signature.
        let body = juniper();
        let k = key();
        let mut bundle = body.clone();
        bundle.extend_from_slice(&trailer(&k.public_key(), &k.sign(&body)));
        assert!(matches!(open(&bundle), Err(PackRefused::Signature(_))));
    }

    #[test]
    fn a_der_or_high_s_signature_is_refused() {
        let body = juniper();
        let k = key();
        let sig = k.sign(&signed_message(&body));
        // High s: n - s, the other half of the malleable pair.
        use p256::elliptic_curve::PrimeField;
        let parsed = p256::ecdsa::Signature::from_slice(&sig).unwrap();
        let (r, s) = parsed.split_scalars();
        let negated = -*s;
        let twin =
            p256::ecdsa::Signature::from_scalars(r.to_repr(), negated.to_repr()).expect("valid");
        let mut high = [0u8; 64];
        high.copy_from_slice(twin.to_bytes().as_ref());
        let mut bundle = body.clone();
        bundle.extend_from_slice(&trailer(&k.public_key(), &high));
        assert_eq!(
            open(&bundle).err(),
            Some(PackRefused::Signature(SignatureRefused::HighS))
        );
    }

    #[test]
    fn bytes_after_the_body_that_are_not_a_signature_are_refused() {
        let mut bundle = juniper();
        bundle.extend_from_slice(b"extra");
        assert!(matches!(open(&bundle), Err(PackRefused::Format(_))));
    }

    #[test]
    fn files_out_of_order_or_twice_are_refused() {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        crypto::u32_le(&mut out, 2);
        for path in ["engine.yaml", "LICENSE"] {
            crypto::lp(&mut out, path.as_bytes());
            crypto::lp(&mut out, b"x");
        }
        // "LICENSE" sorts before "engine.yaml": written the other way round it is refused.
        assert!(matches!(open(&out), Err(PackRefused::Format(_))));
    }

    #[test]
    fn a_stray_file_is_refused() {
        let mut files = juniper_files();
        files.insert("scripts/run.sh".into(), b"echo hi".to_vec());
        let err = check(&encode_body(&files), &schema()).unwrap_err();
        assert!(matches!(err, PackRefused::Format(_)), "{err}");
    }

    #[test]
    fn a_path_that_climbs_out_is_refused() {
        for bad in ["../x", "dict/../x", ".hidden", "dict//x", "Dict/x", "a b"] {
            assert!(!path_shape_ok(bad), "{bad}");
        }
        assert!(path_shape_ok("dict/junos-srx/system.yaml"));
        assert!(path_shape_ok("LICENSE"));
    }

    fn with_manifest(edit: impl Fn(&str) -> String) -> Vec<u8> {
        let mut files = juniper_files();
        let m = String::from_utf8(files[MANIFEST].clone()).unwrap();
        files.insert(MANIFEST.into(), edit(&m).into_bytes());
        encode_body(&files)
    }

    #[test]
    fn a_platform_the_schema_does_not_declare_is_refused() {
        let bundle = with_manifest(|m| m.replace("junos-ex", "junos-qfx"));
        assert!(matches!(
            check(&bundle, &schema()),
            Err(PackRefused::Manifest(_))
        ));
    }

    #[test]
    fn a_dictionary_that_fails_a_loader_gate_is_refused() {
        let mut files = juniper_files();
        let (path, text) = files
            .iter()
            .find(|(p, _)| p.starts_with("dict/junos-srx/"))
            .map(|(p, t)| (p.clone(), String::from_utf8(t.clone()).unwrap()))
            .unwrap();
        // Remove the provenance header the loader requires (ADR-0044 §7).
        let stripped: String = text
            .lines()
            .filter(|l| !l.starts_with("source:"))
            .collect::<Vec<_>>()
            .join("\n");
        files.insert(path, stripped.into_bytes());
        assert!(matches!(
            check(&encode_body(&files), &schema()),
            Err(PackRefused::Dictionary(_))
        ));
    }

    fn checked(bundle: &[u8]) -> Checked {
        check(bundle, &schema()).expect("checks")
    }

    #[test]
    fn juniper_names_its_secrets() {
        let c = checked(&juniper());
        for d in &c.dictionaries {
            assert!(!d.secret_shapes.is_empty(), "{}", d.platform);
        }
    }

    fn installed_from(c: &Checked) -> (i32, [u8; 32], BTreeMap<String, BTreeSet<String>>) {
        (
            c.manifest.version,
            c.sha256,
            c.dictionaries
                .iter()
                .map(|d| (d.platform.clone(), d.secret_shapes.clone()))
                .collect(),
        )
    }

    #[test]
    fn the_install_rule() {
        let v1 = checked(&juniper());
        let v2 = checked(&with_manifest(|m| m.replace("version: 1", "version: 2")));
        assert_eq!(v2.manifest.version, 2);
        let none = BTreeMap::new();
        assert_eq!(
            install_kind(&v1, None, &none, Ticks::NONE),
            Ok(InstallKind::New)
        );

        let (version, sha, shapes) = installed_from(&v2);
        let at_v2 = Installed {
            version: Some(version),
            highest_version: 2,
            sha256: Some(sha),
            digests: [(version, sha)].into(),
            signer: None,
            secret_shapes: shapes.clone(),
        };
        // Older without the tick: refused. With it: a downgrade.
        assert!(matches!(
            install_kind(&v1, Some(&at_v2), &none, Ticks::NONE),
            Err(PackRefused::Rule(_))
        ));
        assert_eq!(
            install_kind(
                &v1,
                Some(&at_v2),
                &none,
                Ticks {
                    downgrade: true,
                    ..Ticks::NONE
                }
            ),
            Ok(InstallKind::Downgrade { from: 2 })
        );
        // The same version again.
        assert!(install_kind(&v2, Some(&at_v2), &none, Ticks::NONE)
            .unwrap_err()
            .to_string()
            .contains("byte for byte"));
        // Removed at v2: bringing v1 back is still a downgrade.
        let removed = Installed {
            version: None,
            sha256: None,
            ..at_v2.clone()
        };
        assert!(install_kind(&v1, Some(&removed), &none, Ticks::NONE).is_err());
        assert_eq!(
            install_kind(&v2, Some(&removed), &none, Ticks::NONE),
            Ok(InstallKind::Reinstall)
        );
        // Removed at v2: v2 with other contents is still refused, and so it is once v1 is back.
        let other_v2 = checked(&with_manifest(|m| {
            m.replace("version: 1", "version: 2")
                .replacen("name: ", "name: Other ", 1)
        }));
        assert_ne!(other_v2.sha256, v2.sha256);
        for at in [
            removed.clone(),
            Installed {
                version: Some(1),
                sha256: Some(v1.sha256),
                ..at_v2.clone()
            },
        ] {
            let err = install_kind(&other_v2, Some(&at), &none, Ticks::NONE).unwrap_err();
            assert!(
                err.to_string().contains("before with other contents"),
                "{err}"
            );
        }
        let (version, sha, shapes) = installed_from(&v1);
        let at_v1 = Installed {
            version: Some(version),
            highest_version: 1,
            sha256: Some(sha),
            digests: [(version, sha)].into(),
            signer: None,
            secret_shapes: shapes.clone(),
        };
        assert_eq!(
            install_kind(&v2, Some(&at_v1), &none, Ticks::NONE),
            Ok(InstallKind::Upgrade { from: 1 })
        );
    }

    #[test]
    fn a_used_version_with_other_bytes_is_refused_even_downgrading() {
        // Installed v1 (bytes A), then v2: v1 with bytes B must not come back under the
        // Downgrade tick. Every version's digest is remembered, not only the highest's.
        let v1 = checked(&juniper());
        let v2 = checked(&with_manifest(|m| m.replace("version: 1", "version: 2")));
        let other_v1 = checked(&with_manifest(|m| m.replacen("name: ", "name: Other ", 1)));
        assert_eq!(other_v1.manifest.version, 1);
        assert_ne!(other_v1.sha256, v1.sha256);
        let (_, _, shapes) = installed_from(&v2);
        let at_v2 = Installed {
            version: Some(2),
            highest_version: 2,
            sha256: Some(v2.sha256),
            digests: [(1, v1.sha256), (2, v2.sha256)].into(),
            signer: None,
            secret_shapes: shapes,
        };
        let none = BTreeMap::new();
        let both = Ticks {
            downgrade: true,
            new_signer: true,
        };
        let err = install_kind(&other_v1, Some(&at_v2), &none, both).unwrap_err();
        assert!(
            err.to_string().contains("before with other contents"),
            "{err}"
        );
        let removed = Installed {
            version: None,
            sha256: None,
            ..at_v2.clone()
        };
        assert!(install_kind(&other_v1, Some(&removed), &none, both).is_err());
        // The same bytes A still come back with the tick.
        assert_eq!(
            install_kind(&v1, Some(&at_v2), &none, both),
            Ok(InstallKind::Downgrade { from: 2 })
        );
    }

    #[test]
    fn a_secret_narrowed_by_where_counts_as_missing() {
        // A pack that keeps the BGP key's path but narrows its `where:` to a word no device
        // writes names the secret and never matches it.
        let mut shipped: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        shipped
            .entry("junos-srx".into())
            .or_default()
            .insert("protocols $ authentication-key $ where 1=bgp".into());
        let dict = |shape: &str| PlatformDict {
            platform: "junos-srx".into(),
            files: Vec::new(),
            secret_shapes: [shape.to_owned()].into(),
        };
        let missing = |shape: &str| secrets_missing(&dict(shape), &shipped, None).len();
        assert_eq!(missing("protocols $ authentication-key $ where 1=bgp"), 0);
        assert_eq!(
            missing("protocols $ authentication-key $ where 1=bgp,bmp"),
            0,
            "wider"
        );
        assert_eq!(
            missing("protocols $ authentication-key $"),
            0,
            "no limit is wider"
        );
        assert_eq!(
            missing("protocols $ authentication-key $ where 1=nobody"),
            1
        );
        assert_eq!(
            missing("protocols $ authentication-key $ where 1=bgp 3=x"),
            1,
            "added limit"
        );
        assert_eq!(
            missing("protocols $ authentication-key $ where 1="),
            1,
            "malformed"
        );

        // The same through a real pack: the shipped BGP key, narrowed to `[nobody]`.
        let real = checked(&juniper());
        let shipped: BTreeMap<String, BTreeSet<String>> = real
            .dictionaries
            .iter()
            .map(|d| (d.platform.clone(), d.secret_shapes.clone()))
            .collect();
        assert!(
            shipped["junos-srx"].contains("protocols $ authentication-key $ where 1=bgp"),
            "{:?}",
            shipped["junos-srx"]
        );
        let mut files = juniper_files();
        let bgp = files
            .keys()
            .find(|k| k.ends_with("junos-srx/protocols-bgp.yaml"))
            .cloned()
            .expect("the SRX BGP file");
        let text = String::from_utf8(files[&bgp].clone()).unwrap();
        let narrowed = text.replacen(
            "where: { proto: [bgp] }\n    secret:",
            "where: { proto: [nobody] }\n    secret:",
            1,
        );
        assert_ne!(narrowed, text);
        files.insert(bgp, narrowed.into_bytes());
        let narrowed = checked(&encode_body(&files));
        let err = install_kind(&narrowed, None, &shipped, Ticks::NONE).unwrap_err();
        assert!(err.to_string().contains("fewer secrets"), "{err}");
    }

    #[test]
    fn a_different_signer_needs_its_tick() {
        let body1 = juniper();
        let mut signed1 = body1.clone();
        signed1.extend_from_slice(&sign(&body1, &key()));
        let v1 = checked(&signed1);
        let fpr = v1.signer.as_ref().expect("signed").fingerprint;
        let (version, sha, shapes) = installed_from(&v1);
        let at_v1 = Installed {
            version: Some(version),
            highest_version: 1,
            sha256: Some(sha),
            digests: [(version, sha)].into(),
            signer: Some(fpr),
            secret_shapes: shapes,
        };
        let none = BTreeMap::new();
        let body2 = with_manifest(|m| m.replace("version: 1", "version: 2"));
        // Unsigned now: trust would drop, so refused without the tick.
        let unsigned = checked(&body2);
        let err = install_kind(&unsigned, Some(&at_v1), &none, Ticks::NONE).unwrap_err();
        assert!(err.to_string().contains("Different signer"), "{err}");
        // The Downgrade tick is not this tick.
        let downgrade_only = Ticks {
            downgrade: true,
            ..Ticks::NONE
        };
        assert!(install_kind(&unsigned, Some(&at_v1), &none, downgrade_only).is_err());
        let ticked = Ticks {
            new_signer: true,
            ..Ticks::NONE
        };
        assert_eq!(
            install_kind(&unsigned, Some(&at_v1), &none, ticked),
            Ok(InstallKind::Upgrade { from: 1 })
        );
        // The same key again needs nothing.
        let mut signed2 = body2.clone();
        signed2.extend_from_slice(&sign(&body2, &key()));
        assert_eq!(
            install_kind(&checked(&signed2), Some(&at_v1), &none, Ticks::NONE),
            Ok(InstallKind::Upgrade { from: 1 })
        );
        // Removed: the last signer is still the signer, so Remove then install is held to the
        // same tick, at the same version or a later one.
        let removed = Installed {
            version: None,
            sha256: None,
            ..at_v1.clone()
        };
        for pack in [&unsigned, &checked(&juniper())] {
            let err = install_kind(pack, Some(&removed), &none, Ticks::NONE).unwrap_err();
            assert!(err.to_string().contains("Different signer"), "{err}");
        }
        // An unsigned engine may become signed without a tick.
        let unsigned_at_v1 = Installed {
            signer: None,
            ..at_v1.clone()
        };
        assert_eq!(
            install_kind(
                &checked(&signed2),
                Some(&unsigned_at_v1),
                &none,
                Ticks::NONE
            ),
            Ok(InstallKind::Upgrade { from: 1 })
        );
    }

    #[test]
    fn a_version_that_names_fewer_secrets_is_refused_even_with_the_tick() {
        let v1 = checked(&juniper());
        let shapes = |c: &Checked| -> BTreeMap<String, BTreeSet<String>> {
            c.dictionaries
                .iter()
                .map(|d| (d.platform.clone(), d.secret_shapes.clone()))
                .collect()
        };
        // Against itself: nothing is missing.
        assert_eq!(
            install_kind(&v1, None, &shapes(&v1), Ticks::NONE),
            Ok(InstallKind::New)
        );
        // The shipped dictionary names one shape this pack does not: refused, whatever the tick
        // and whether or not anything is installed.
        let mut shipped = shapes(&v1);
        shipped
            .get_mut("junos-srx")
            .unwrap()
            .insert("system root-authentication plain-text-password-value $".to_owned());
        for tick in [false, true] {
            let err = install_kind(
                &v1,
                None,
                &shipped,
                Ticks {
                    downgrade: tick,
                    new_signer: tick,
                },
            )
            .unwrap_err();
            assert!(err.to_string().contains("fewer secrets"), "{err}");
            assert!(
                err.to_string().contains("plain-text-password-value"),
                "{err}"
            );
        }
        // The same through the installed version's shapes.
        let installed_shapes = shipped.clone();
        let installed = Installed {
            version: Some(1),
            highest_version: 1,
            sha256: Some([0; 32]),
            digests: [(1, [0; 32])].into(),
            signer: None,
            secret_shapes: installed_shapes,
        };
        let v2 = checked(&with_manifest(|m| m.replace("version: 1", "version: 2")));
        assert!(install_kind(&v2, Some(&installed), &BTreeMap::new(), Ticks::NONE).is_err());
    }

    #[test]
    fn trust_follows_the_operators_list_not_the_pack() {
        let body = juniper();
        let mut bundle = body.clone();
        bundle.extend_from_slice(&sign(&body, &key()));
        let c = checked(&bundle);
        let mut list = BTreeMap::new();
        assert_eq!(
            Trust::of(c.signer.as_ref(), &list),
            Trust::UnvouchedSigned {
                fingerprint: key().fingerprint()
            }
        );
        list.insert(key().fingerprint(), "Fathom".to_owned());
        assert!(matches!(
            Trust::of(c.signer.as_ref(), &list),
            Trust::Vouched { author, .. } if author == "Fathom"
        ));
        assert_eq!(Trust::of(None, &list), Trust::Unsigned);
    }

    #[test]
    fn a_typed_public_key_must_be_on_the_curve() {
        let k = key().public_key();
        let typed = crypto::hex(&k);
        assert_eq!(parse_public_key(&typed), Some(k));
        let spaced: String = typed
            .as_bytes()
            .chunks(4)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(parse_public_key(&spaced), Some(k));
        let mut off = k;
        off[64] ^= 1;
        assert_eq!(parse_public_key(&crypto::hex(&off)), None);
        assert_eq!(parse_public_key("04"), None);
    }

    #[test]
    fn every_label_used_is_listed() {
        assert!(LABELS.iter().any(|(l, _)| l.as_bytes() == TAG_ENGINE));
    }
}
