//! `fathom-server engine …` — the author's tool for engine packs (ADR-0044 §3).
//!
//! This is the `command://` route the ADR describes: an operator's script runs `git pull &&
//! fathom-server engine bundle …` and hands the file to Admin › Engines, so the server never
//! dials out to a forge. It is also how Fathom's own key signs the image's engines.
//!
//! ```text
//! fathom-server engine bundle <engine-id> <out> [--root DIR]
//! fathom-server engine keygen <private-key-file>
//! fathom-server engine sign <private-key-file> <in> <out>
//! fathom-server engine sign-tree <private-key-file> <engine-id> [--root DIR]
//! fathom-server engine inspect <file> [--root DIR]
//! ```
//!
//! `--root` is the directory holding `corpus/` and `schema/`, the current one by default.
//!
//! **The private key never leaves the file it was written to.** `keygen` creates it new (it
//! refuses to overwrite), readable by its owner only, and prints only the public half and its
//! fingerprint. Nothing here prints, logs or sends the scalar.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::authority::SoftwareKey;
use crate::crypto;
use crate::engine_pack::{self, SchemaFacts};

const USAGE: &str = "usage: fathom-server engine bundle <engine-id> <out> [--root DIR]\n\
                     \x20      fathom-server engine keygen <private-key-file>\n\
                     \x20      fathom-server engine sign <private-key-file> <in> <out>\n\
                     \x20      fathom-server engine sign-tree <private-key-file> <engine-id> [--root DIR]\n\
                     \x20      fathom-server engine inspect <file> [--root DIR]";

/// Run `engine <args>`. Exit 0 on success, 2 on a usage error, 1 on anything refused.
pub fn run(args: &[String]) -> ExitCode {
    let (positional, root) = match split_root(args) {
        Some(split) => split,
        None => return usage(),
    };
    let result = match positional
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["bundle", id, out] => bundle(&root, id, Path::new(out)),
        ["keygen", key] => keygen(Path::new(key)),
        ["sign", key, input, out] => sign(Path::new(key), Path::new(input), Path::new(out)),
        ["sign-tree", key, id] => sign_tree(Path::new(key), &root, id),
        ["inspect", file] => inspect(Path::new(file), &root),
        _ => return usage(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fathom-server engine: {e}");
            ExitCode::from(1)
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn split_root(args: &[String]) -> Option<(Vec<String>, PathBuf)> {
    let mut positional = Vec::new();
    let mut root = PathBuf::from(".");
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--root" {
            root = PathBuf::from(it.next()?);
        } else {
            positional.push(a.clone());
        }
    }
    Some((positional, root))
}

fn schema(root: &Path) -> Result<SchemaFacts, String> {
    let tree = fathom_schema::SchemaTree::load(&root.join("schema"))
        .map_err(|e| format!("the schema under {} did not load: {e}", root.display()))?;
    SchemaFacts::from_tree(&tree)
}

fn write_new(path: &Path, bytes: &[u8], private: bool) -> Result<(), String> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut file = options
        .open(path)
        .map_err(|e| format!("{}: {e} (it is never overwritten)", path.display()))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn read_key(path: &Path) -> Result<SoftwareKey, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bytes: [u8; 32] = crypto::unhex(text.trim())
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| format!("{}: not a private key from `engine keygen`", path.display()))?;
    SoftwareKey::from_bytes(&bytes)
        .ok_or_else(|| format!("{}: not a valid P-256 private key", path.display()))
}

fn bundle(root: &Path, id: &str, out: &Path) -> Result<(), String> {
    let schema = schema(root)?;
    let (bytes, stale) = engine_pack::build_from_tree(root, id, &schema)?;
    if let Some(warning) = stale {
        eprintln!("warning: {warning}");
    }
    let checked = engine_pack::check(&bytes, &schema).map_err(|e| e.to_string())?;
    write_new(out, &bytes, false)?;
    println!(
        "{} version {} ({}), {} bytes, {}",
        checked.manifest.id,
        checked.manifest.version,
        checked.manifest.platforms.join(", "),
        bytes.len(),
        match &checked.signer {
            Some(s) => format!(
                "signed by {}",
                engine_pack::fingerprint_words(&s.fingerprint)
            ),
            None => "not signed".to_owned(),
        }
    );
    Ok(())
}

fn keygen(path: &Path) -> Result<(), String> {
    let key = SoftwareKey::random().map_err(|e| format!("the system's random source: {e:?}"))?;
    // The scalar is written and dropped here; it is not kept in a String anyone else sees.
    let scalar = key_scalar_hex(&key);
    write_new(path, format!("{scalar}\n").as_bytes(), true)?;
    println!(
        "private key written to {} (readable by you only; keep it off any server)",
        path.display()
    );
    println!("public key:  {}", crypto::hex(&key.public_key()));
    println!(
        "fingerprint: {}",
        engine_pack::fingerprint_words(&key.fingerprint())
    );
    Ok(())
}

/// The 32-byte scalar of a fresh key, as hex, for the one file it is written to.
fn key_scalar_hex(key: &SoftwareKey) -> String {
    crypto::hex(&key.scalar_bytes())
}

fn sign(key: &Path, input: &Path, out: &Path) -> Result<(), String> {
    let key = read_key(key)?;
    let bytes = std::fs::read(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let opened = engine_pack::open(&bytes).map_err(|e| e.to_string())?;
    if opened.signer.is_some() {
        return Err(format!(
            "{} is already signed; sign the unsigned bundle",
            input.display()
        ));
    }
    let mut signed = bytes.clone();
    signed.extend_from_slice(&engine_pack::sign(opened.body, &key));
    engine_pack::open(&signed).map_err(|e| e.to_string())?;
    write_new(out, &signed, false)?;
    println!(
        "signed by {}",
        engine_pack::fingerprint_words(&key.fingerprint())
    );
    Ok(())
}

fn sign_tree(key: &Path, root: &Path, id: &str) -> Result<(), String> {
    let key = read_key(key)?;
    let schema = schema(root)?;
    let body = engine_pack::build_body_from_tree(root, id, &schema)?;
    engine_pack::check(&body, &schema).map_err(|e| e.to_string())?;
    let trailer = engine_pack::sign(&body, &key);
    // The trailer is "sig1" ‖ public key ‖ signature; the file holds the last two as hex.
    let path = root
        .join("corpus")
        .join(engine_pack::TREE_DIR)
        .join(id)
        .join("signature");
    std::fs::write(&path, format!("{}\n", crypto::hex(&trailer[4..])))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    println!(
        "{} written, signed by {}",
        path.display(),
        engine_pack::fingerprint_words(&key.fingerprint())
    );
    Ok(())
}

fn inspect(file: &Path, root: &Path) -> Result<(), String> {
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let checked = engine_pack::check(&bytes, &schema(root)?).map_err(|e| e.to_string())?;
    let m = &checked.manifest;
    println!("engine:    {} ({})", m.id, m.name);
    println!("version:   {}", m.version);
    println!("vendor:    {}", m.vendor);
    println!(
        "author:    {} (what the file says; only a trusted key vouches)",
        m.author
    );
    println!("licence:   {}", m.licence);
    match &checked.signer {
        Some(s) => println!(
            "signature: verifies, key {}",
            engine_pack::fingerprint_words(&s.fingerprint)
        ),
        None => println!("signature: none"),
    }
    for d in &checked.dictionaries {
        println!(
            "{}: {} files, {} secret shapes{}",
            d.platform,
            d.files.len(),
            d.secret_shapes.len(),
            if d.secret_shapes.is_empty() {
                " (redaction-unproven)"
            } else {
                ""
            }
        );
    }
    println!("sha-256:   {}", crypto::hex(&checked.sha256));
    Ok(())
}
