//! Engines installed by an operator, against a real PostgreSQL (ADR-0044 Phase 5, migration
//! `0170`, card `research-engines-pastes`).
//!
//! One deployment of its own, one test walking the whole life of an engine in order, because
//! `engines` is a site-wide table and every act is a site chain entry:
//!
//! 1. A new server installs the image's engines, unsigned, enabled, as `image`.
//! 2. A signed version 2 is an upgrade; its signer is unvouched until the operator lists the key.
//! 3. Version 1 again is refused; with the Downgrade tick it installs, and the chain says so.
//! 4. A disabled engine is not served; a removed one keeps its highest version.
//! 5. Export hands back the bytes exactly as installed.
//! 6. A row edited in PostgreSQL does not verify and is not served.
//! 7. The rule holds through Remove, Enable, serving and the image's own upgrades: the last
//!    signer and every version's bytes survive Remove, Enable and serving are held to what
//!    ships, and an image upgrade that names fewer secrets is kept out.
//! 8. A committed `signature` file that no longer verifies fails here, so the image never ships
//!    an engine whose signature was left off.

mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use deadpool_postgres::Pool;
use fathom_canon::Json;
use fathom_server::authority::SoftwareKey;
use fathom_server::chains;
use fathom_server::crypto::{self, Key32};
use fathom_server::engine_pack::{self, SchemaFacts, Ticks};
use fathom_server::engines::{self, EngineContext, EngineError, EngineState};
use fathom_server::keys::KeyRing;

const MASTER: [u8; 32] = [21; 32];
const TAG: &str = "engines_lifecycle";

fn ring() -> Arc<KeyRing> {
    Arc::new(KeyRing::from_keys(
        Key32::from_bytes(MASTER),
        Key32::from_bytes(support::SITE_CHAIN_MASTER),
    ))
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn context() -> EngineContext {
    let tree = fathom_schema::SchemaTree::load(&root().join("schema")).expect("schema");
    let (ctx, warnings) = EngineContext::load(&root(), &tree).expect("the image's engines build");
    assert!(warnings.is_empty(), "{warnings:?}");
    ctx
}

fn schema() -> SchemaFacts {
    let tree = fathom_schema::SchemaTree::load(&root().join("schema")).expect("schema");
    SchemaFacts::from_tree(&tree).expect("facts")
}

async fn deployment() -> (Pool, String) {
    deployment_tagged(TAG).await
}

async fn deployment_tagged(tag: &str) -> (Pool, String) {
    let pool = support::isolated_deployment(tag).await;
    let client = pool.get().await.expect("connection");
    let id = chains::register_deployment(&**client)
        .await
        .expect("stamp the deployment id, as main.rs does");
    (pool, id)
}

/// Run one act under operator custody, as the console does, and commit it.
macro_rules! custody {
    ($pool:expr, |$tx:ident| $body:expr) => {{
        let mut client = $pool.get().await.expect("connection");
        let $tx = client.transaction().await.expect("transaction");
        $tx.execute(
            "SELECT set_config('app.operator_custody', 'yes', true)",
            &[],
        )
        .await
        .expect("custody");
        let out = $body;
        $tx.commit().await.expect("commit");
        out
    }};
}

async fn served(pool: &Pool, ring: &KeyRing, ctx: &EngineContext) -> BTreeMap<String, Json> {
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    let Json::Obj(page) = engines::served(&tx, ring, ctx, None).await.expect("served") else {
        panic!("not an object")
    };
    tx.commit().await.unwrap();
    let Some(Json::Arr(list)) = page.get("engines") else {
        panic!("no engines")
    };
    list.iter()
        .map(|e| {
            let Json::Obj(m) = e else { panic!() };
            let Some(Json::Str(id)) = m.get("engine") else {
                panic!()
            };
            (id.clone(), e.clone())
        })
        .collect()
}

/// The platforms `GET /engines/dictionaries` serves from the shipped floor.
async fn floor_platforms(pool: &Pool, ring: &KeyRing, ctx: &EngineContext) -> Vec<String> {
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    let page = engines::served(&tx, ring, ctx, None).await.expect("served");
    tx.commit().await.unwrap();
    let Json::Arr(list) = field(&page, "dictionaries") else {
        panic!("no dictionaries")
    };
    list.iter()
        .filter(|d| field(d, "floor") == &Json::Bool(true))
        .map(|d| match field(d, "platform") {
            Json::Str(p) => p.clone(),
            _ => panic!(),
        })
        .collect()
}

/// An image like this one, with Juniper at `version` and, when `drop_tacacs` is set, the SRX
/// dictionary no longer naming the TACACS+ key as secret. Built in a copy of the corpus.
fn image(name: &str, version: i32, drop_tacacs: bool) -> EngineContext {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), &target).unwrap();
            }
        }
    }
    let at = std::env::temp_dir().join(format!("fathom-engines-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&at);
    copy(&root().join("corpus"), &at.join("corpus"));
    let manifest = at.join("corpus/engines/juniper/engine.yaml");
    let m = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        m.replace("version: 1", &format!("version: {version}")),
    )
    .unwrap();
    if drop_tacacs {
        let system = at.join("corpus/dict/junos-srx/system.yaml");
        let s = std::fs::read_to_string(&system).unwrap();
        // The entry goes altogether: the dictionary gates refuse a secret-looking path that is
        // neither secret nor exempt, and this image must still build.
        let cut = s.replace(
            "  - id: junos-srx/system.tacplus-server.secret\n    path: [system, tacplus-server, \"$ip\", secret, \"$v\"]\n    secret: { label: tacacs-key }\n    versions: \"*\"\n    reviewed_by: <named human>\n",
            "",
        );
        assert_ne!(cut, s, "the TACACS+ entry moved; update this test");
        std::fs::write(&system, cut).unwrap();
    }
    let tree = fathom_schema::SchemaTree::load(&root().join("schema")).expect("schema");
    let (ctx, _) = EngineContext::load(&at, &tree).expect("the altered image builds");
    let _ = std::fs::remove_dir_all(&at);
    ctx
}

const TACACS: &str = "system tacplus-server $ secret $";

fn field<'a>(e: &'a Json, key: &str) -> &'a Json {
    let Json::Obj(m) = e else { panic!() };
    m.get(key).unwrap_or_else(|| panic!("no {key}"))
}

/// Juniper's tree pack with its version changed, signed by `key` when given.
fn juniper(version: i32, key: Option<&SoftwareKey>) -> Vec<u8> {
    let body = engine_pack::build_body_from_tree(&root(), "juniper", &schema()).unwrap();
    let opened = engine_pack::open(&body).unwrap();
    let mut files: BTreeMap<String, Vec<u8>> = opened
        .files
        .iter()
        .map(|(p, b)| ((*p).to_owned(), b.to_vec()))
        .collect();
    let m = String::from_utf8(files["engine.yaml"].clone()).unwrap();
    files.insert(
        "engine.yaml".into(),
        m.replace("version: 1", &format!("version: {version}"))
            .into_bytes(),
    );
    let body = engine_pack::encode_body(&files);
    let mut bundle = body.clone();
    if let Some(k) = key {
        bundle.extend_from_slice(&engine_pack::sign(&body, k));
    }
    bundle
}

#[tokio::test]
async fn an_engine_from_install_to_removal() {
    let (pool, dep) = deployment().await;
    let ring = ring();
    let ctx = context();

    // 1. The image's engines, on a new server.
    let did = engines::seed_on_start(&pool, &ring, &dep, &ctx)
        .await
        .expect("seed");
    assert!(
        did.iter().any(|l| l.contains("installed juniper")),
        "{did:?}"
    );
    let first = served(&pool, &ring, &ctx).await;
    assert!(first.contains_key("juniper") && first.contains_key("opnsense"));
    assert_eq!(
        field(&first["juniper"], "trust"),
        &Json::Str("unsigned".into())
    );
    // A second start does nothing.
    let again = engines::seed_on_start(&pool, &ring, &dep, &ctx)
        .await
        .unwrap();
    assert!(again.is_empty(), "{again:?}");

    // 2. A signed version 2 from an author nobody listed yet.
    let author = SoftwareKey::from_bytes(&[42u8; 32]).unwrap();
    let v2 = juniper(2, Some(&author));
    let out = custody!(pool, |tx| engines::install(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        &v2,
        Ticks::NONE
    )
    .await
    .expect("an upgrade"));
    assert_eq!(
        (out.kind, out.version, out.state),
        ("upgrade", 2, EngineState::Enabled)
    );
    let now = served(&pool, &ring, &ctx).await;
    assert_eq!(
        field(&now["juniper"], "trust"),
        &Json::Str("unvouched".into())
    );
    assert_eq!(
        field(&now["juniper"], "fingerprint"),
        &Json::Str(engine_pack::fingerprint_words(&author.fingerprint()))
    );
    // The operator lists the key: the same pack is now vouched, under the name given here.
    custody!(pool, |tx| engines::trust_key(
        &tx,
        &ring,
        &dep,
        "op_test",
        "A. Author",
        &crypto::hex(&author.public_key())
    )
    .await
    .expect("listed"));
    let now = served(&pool, &ring, &ctx).await;
    assert_eq!(
        field(&now["juniper"], "trust"),
        &Json::Str("vouched".into())
    );
    assert_eq!(
        field(&now["juniper"], "author"),
        &Json::Str("A. Author".into())
    );

    // 3. Version 1 again: refused, then installed with the tick, and sealed as a downgrade.
    let v1 = juniper(1, None);
    let refused = custody!(pool, |tx| engines::install(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        &v1,
        Ticks::NONE
    )
    .await);
    assert!(
        matches!(refused, Err(EngineError::Refused(_))),
        "{refused:?}"
    );
    // Version 1 is unsigned and version 2 is signed: the Downgrade tick alone is not enough.
    let downgrade_only = Ticks {
        downgrade: true,
        ..Ticks::NONE
    };
    let refused = custody!(pool, |tx| engines::install(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        &v1,
        downgrade_only
    )
    .await);
    assert!(
        matches!(&refused, Err(EngineError::Refused(r)) if r.to_string().contains("Different signer")),
        "{refused:?}"
    );
    let both = Ticks {
        downgrade: true,
        new_signer: true,
    };
    let out = custody!(pool, |tx| engines::install(
        &tx, &ring, &dep, &ctx, "op_test", &v1, both
    )
    .await
    .expect("a downgrade with both ticks"));
    assert_eq!(out.kind, "downgrade");
    // The same id and version with other bytes is refused, tick or not.
    let v1_signed = juniper(1, Some(&author));
    let same = custody!(pool, |tx| engines::install(
        &tx, &ring, &dep, &ctx, "op_test", &v1_signed, both
    )
    .await);
    assert!(
        matches!(&same, Err(EngineError::Refused(r)) if r.to_string().contains("other contents")),
        "{same:?}"
    );

    // 4. Disabled is not served; removed keeps its highest version.
    let overview = custody!(pool, |tx| engines::overview(&tx, &ring, &ctx)
        .await
        .unwrap());
    let juniper_row = |page: &Json| -> Json {
        let Json::Arr(list) = field(page, "engines") else {
            panic!()
        };
        list.iter()
            .find(|e| field(e, "engine") == &Json::Str("juniper".into()))
            .cloned()
            .unwrap()
    };
    let row = juniper_row(&overview);
    let Json::Int(rv) = field(&row, "row_version") else {
        panic!()
    };
    custody!(pool, |tx| engines::set_state(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        "juniper",
        EngineState::Disabled,
        *rv as i32
    )
    .await
    .expect("disabled"));
    assert!(!served(&pool, &ring, &ctx).await.contains_key("juniper"));
    // The redaction floor: Junos's shipped dictionaries still reach the gate.
    let floor = floor_platforms(&pool, &ring, &ctx).await;
    assert!(
        floor.contains(&"junos-srx".to_owned()) && floor.contains(&"junos-ex".to_owned()),
        "{floor:?}"
    );

    // 5. Export is byte-identical, disabled or not.
    let (bytes, version) = custody!(pool, |tx| engines::export(&tx, &ring, "juniper")
        .await
        .unwrap());
    assert_eq!((bytes, version), (v1.clone(), 1));

    custody!(pool, |tx| engines::set_state(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        "juniper",
        EngineState::Removed,
        *rv as i32 + 1
    )
    .await
    .expect("removed"));
    let row = juniper_row(&custody!(pool, |tx| engines::overview(&tx, &ring, &ctx)
        .await
        .unwrap()));
    assert_eq!(field(&row, "state"), &Json::Str("removed".into()));
    assert_eq!(field(&row, "highest_version"), &Json::Int(2));
    // The image does not bring back what an operator removed.
    let again = engines::seed_on_start(&pool, &ring, &dep, &ctx)
        .await
        .unwrap();
    assert!(again.is_empty(), "{again:?}");
    // Version 1 after removal is still older than what this server has had.
    let back = custody!(pool, |tx| engines::install(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        &v1,
        Ticks::NONE
    )
    .await);
    assert!(matches!(back, Err(EngineError::Refused(_))));
    assert!(floor_platforms(&pool, &ring, &ctx)
        .await
        .contains(&"junos-srx".to_owned()));
    let out = custody!(pool, |tx| engines::install(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        &v2,
        Ticks::NONE
    )
    .await
    .expect("version 2 back"));
    assert_eq!(out.kind, "reinstall");

    // 6. A row edited in PostgreSQL does not verify and is not served.
    let su = support::superuser_on_isolated(TAG).await;
    su.execute(
        "UPDATE engines SET signer_fpr = NULL WHERE engine_id = 'juniper'",
        &[],
    )
    .await
    .unwrap();
    assert!(!served(&pool, &ring, &ctx).await.contains_key("juniper"));
    let page = custody!(pool, |tx| engines::overview(&tx, &ring, &ctx)
        .await
        .unwrap());
    assert_ne!(field(&juniper_row(&page), "problem"), &Json::Null);
    // A key row edited the same way vouches for nothing.
    su.execute("UPDATE engine_author_keys SET name = 'Someone else'", &[])
        .await
        .unwrap();
    let page = custody!(pool, |tx| engines::overview(&tx, &ring, &ctx)
        .await
        .unwrap());
    assert_eq!(field(&page, "keys"), &Json::Arr(vec![]));

    // The history names every act, newest first.
    let Json::Arr(history) = field(&page, "history") else {
        panic!()
    };
    let kinds: Vec<&Json> = history.iter().map(|h| field(h, "type")).collect();
    assert!(kinds.contains(&&Json::Str("engine_installed".into())));
    assert!(kinds.contains(&&Json::Str("engine_set".into())));
    assert!(kinds.contains(&&Json::Str("engine_author_key_set".into())));
    assert!(history.iter().any(
        |h| field(h, "type") == &Json::Str("engine_installed".into())
            && h.get_str("kind") == Some("downgrade")
    ));
}

trait GetStr {
    fn get_str(&self, key: &str) -> Option<&str>;
}

impl GetStr for Json {
    fn get_str(&self, key: &str) -> Option<&str> {
        match self {
            Json::Obj(m) => match m.get(key) {
                Some(Json::Str(s)) => Some(s),
                _ => None,
            },
            _ => None,
        }
    }
}

/// Outside the database: every `signature` file committed under `corpus/engines/` must verify
/// over the engine as the tree builds it now. A dictionary edited after signing fails here.
#[test]
fn every_committed_signature_still_verifies() {
    let schema = schema();
    for id in engine_pack::tree_engine_ids(&root()).unwrap() {
        let (_, stale) = engine_pack::build_from_tree(&root(), &id, &schema).unwrap();
        assert_eq!(
            stale, None,
            "re-run `fathom-server engine sign-tree` for {id}"
        );
    }
}

/// Each way round the rule an independent check found on 44480b1f, closed.
#[tokio::test]
async fn the_rule_holds_through_remove_enable_serving_and_the_image() {
    let ring = ring();
    let ctx = context();
    let row_version = |page: &Json, id: &str| -> i32 {
        let Json::Arr(list) = field(page, "engines") else {
            panic!()
        };
        let row = list
            .iter()
            .find(|e| field(e, "engine") == &Json::Str(id.into()))
            .unwrap();
        let Json::Int(v) = field(row, "row_version") else {
            panic!()
        };
        *v as i32
    };

    // (1) Remove does not reset whose engine it is, or which bytes its highest version had.
    let (pool, dep) = deployment_tagged("engines_rules_remove").await;
    engines::seed_on_start(&pool, &ring, &dep, &ctx)
        .await
        .unwrap();
    let author = SoftwareKey::from_bytes(&[43u8; 32]).unwrap();
    let signed_v2 = juniper(2, Some(&author));
    custody!(pool, |tx| engines::install(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        &signed_v2,
        Ticks::NONE
    )
    .await
    .expect("signed version 2"));
    let page = custody!(pool, |tx| engines::overview(&tx, &ring, &ctx)
        .await
        .unwrap());
    custody!(pool, |tx| engines::set_state(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        "juniper",
        EngineState::Removed,
        row_version(&page, "juniper")
    )
    .await
    .expect("removed"));
    let other = SoftwareKey::from_bytes(&[44u8; 32]).unwrap();
    for (pack, what) in [
        (juniper(2, None), "unsigned, same version"),
        (juniper(3, None), "unsigned, later version"),
        (juniper(3, Some(&other)), "another key"),
    ] {
        let refused = custody!(pool, |tx| engines::install(
            &tx,
            &ring,
            &dep,
            &ctx,
            "op_test",
            &pack,
            Ticks::NONE
        )
        .await);
        assert!(
            matches!(&refused, Err(EngineError::Refused(r)) if r.to_string().contains("Different signer")),
            "{what}: {refused:?}"
        );
    }
    // With the tick, version 2 with other bytes is still refused: it was here before.
    let ticked = Ticks {
        new_signer: true,
        ..Ticks::NONE
    };
    let refused = custody!(pool, |tx| engines::install(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        &juniper(2, None),
        ticked
    )
    .await);
    assert!(
        matches!(&refused, Err(EngineError::Refused(r)) if r.to_string().contains("other contents")),
        "{refused:?}"
    );
    // The same bytes come back as a re-install, no tick needed.
    let out = custody!(pool, |tx| engines::install(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        &signed_v2,
        Ticks::NONE
    )
    .await
    .expect("the same bytes back"));
    assert_eq!(out.kind, "reinstall");
    // Version 1 was the image's, unsigned. Signed, it is other bytes under a used version
    // number: refused, even with both ticks.
    let both = Ticks {
        downgrade: true,
        new_signer: true,
    };
    let refused = custody!(pool, |tx| engines::install(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        &juniper(1, Some(&author)),
        both
    )
    .await);
    assert!(
        matches!(&refused, Err(EngineError::Refused(r)) if r.to_string().contains("before with other contents")),
        "{refused:?}"
    );
    // The image's own bytes still come back with the tick.
    let out = custody!(pool, |tx| engines::install(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        &juniper(1, None),
        both
    )
    .await
    .expect("the image's version 1, byte for byte"));
    assert_eq!(out.kind, "downgrade");

    // (2) An enabled engine that names fewer secrets than the image now ships does not guard
    // its platform, and Enable is held to the rule.
    let short = image("short", 2, true);
    let (pool, dep) = deployment_tagged("engines_rules_floor").await;
    let did = engines::seed_on_start(&pool, &ring, &dep, &short)
        .await
        .unwrap();
    assert!(
        did.iter().any(|l| l.contains("installed juniper")),
        "{did:?}"
    );
    // The full image is what runs now (an upgrade that grew the shipped dictionary); the
    // installed version 2 is newer, so the image does not replace it.
    let did = engines::seed_on_start(&pool, &ring, &dep, &ctx)
        .await
        .unwrap();
    assert!(did.iter().any(|l| l.starts_with("kept juniper")), "{did:?}");
    let floor = floor_platforms(&pool, &ring, &ctx).await;
    assert!(floor.contains(&"junos-srx".to_owned()), "{floor:?}");
    assert!(!floor.contains(&"junos-ex".to_owned()), "{floor:?}");
    let page = custody!(pool, |tx| engines::overview(&tx, &ring, &ctx)
        .await
        .unwrap());
    assert!(
        matches!(field(&page, "floor"), Json::Arr(l) if l.contains(&Json::Str("junos-srx".into()))),
        "{page:?}"
    );
    let Json::Arr(list) = field(&page, "engines") else {
        panic!()
    };
    let row = list
        .iter()
        .find(|e| field(e, "engine") == &Json::Str("juniper".into()))
        .unwrap();
    assert!(
        matches!(field(row, "problem"), Json::Str(p) if p.contains("junos-srx")),
        "{row:?}"
    );
    let rv = row_version(&page, "juniper");
    custody!(pool, |tx| engines::set_state(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        "juniper",
        EngineState::Disabled,
        rv
    )
    .await
    .expect("disabled"));
    let refused = custody!(pool, |tx| engines::set_state(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        "juniper",
        EngineState::Enabled,
        rv + 1
    )
    .await);
    assert!(
        matches!(&refused, Err(EngineError::Refused(r)) if r.to_string().contains(TACACS)),
        "{refused:?}"
    );

    // (3) The image's own upgrade is held to the rule: a version that names fewer secrets
    // than this id has named is kept out.
    let (pool, dep) = deployment_tagged("engines_rules_image").await;
    engines::seed_on_start(&pool, &ring, &dep, &ctx)
        .await
        .unwrap();
    let did = engines::seed_on_start(&pool, &ring, &dep, &short)
        .await
        .unwrap();
    assert!(
        did.iter()
            .any(|l| l.starts_with("kept juniper") && l.contains(TACACS)),
        "{did:?}"
    );
    let page = custody!(pool, |tx| engines::overview(&tx, &ring, &short)
        .await
        .unwrap());
    let Json::Arr(list) = field(&page, "engines") else {
        panic!()
    };
    let row = list
        .iter()
        .find(|e| field(e, "engine") == &Json::Str("juniper".into()))
        .unwrap();
    assert_eq!(field(row, "version"), &Json::Int(1));
}

/// Juniper's tree pack at `version`, each file's text passed through `edit(path, text)`.
fn juniper_edited(version: i32, edit: impl Fn(&str, String) -> String) -> Vec<u8> {
    let body = engine_pack::build_body_from_tree(&root(), "juniper", &schema()).unwrap();
    let opened = engine_pack::open(&body).unwrap();
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (p, b) in &opened.files {
        let text = String::from_utf8(b.to_vec()).unwrap();
        let text = if *p == "engine.yaml" {
            text.replace("version: 1", &format!("version: {version}"))
        } else {
            edit(p, text)
        };
        files.insert((*p).to_owned(), text.into_bytes());
    }
    engine_pack::encode_body(&files)
}

const DOMAIN_NAME: &str = "system domain-name $";

/// Version 2 reads no `domain-name` on an SRX; nothing else changes, secrets included.
fn without_domain_name(path: &str, text: String) -> String {
    if !path.ends_with("junos-srx/system.yaml") {
        return text;
    }
    let start = text
        .find("  - id: junos-srx/system.domain-name\n")
        .expect("the SRX domain-name entry moved; update this test");
    let end = start
        + text[start..]
            .find("\n\n")
            .expect("an entry ends in a blank line")
        + 2;
    format!("{}{}", &text[..start], &text[end..])
}

/// Version 3 also names a second TACACS+ key as secret: it destroys more than versions 1 and 2.
fn with_a_second_tacacs_key(path: &str, text: String) -> String {
    let text = without_domain_name(path, text);
    if !path.ends_with("junos-srx/system.yaml") {
        return text;
    }
    let entry = "  - id: junos-srx/system.tacplus-server.secret\n";
    let at = text
        .find(entry)
        .expect("the TACACS+ entry moved; update this test");
    format!(
        "{}  - id: junos-srx/system.tacplus-backup.secret\n    path: [system, tacplus-backup, \"$ip\", secret, \"$v\"]\n    secret: {{ label: tacacs-key }}\n    versions: \"*\"\n    reviewed_by: <named human>\n\n{}",
        &text[..at],
        &text[at..]
    )
}

async fn resolved(
    pool: &Pool,
    ring: &KeyRing,
    ctx: &EngineContext,
    pinned: Option<i32>,
) -> (i32, engines::Hold) {
    let mut client = pool.get().await.unwrap();
    let tx = client.transaction().await.unwrap();
    let pins: BTreeMap<String, i32> = pinned
        .map(|v| ("juniper".to_owned(), v))
        .into_iter()
        .collect();
    let all = engines::resolve(&tx, ring, ctx, &pins)
        .await
        .expect("resolve");
    tx.commit().await.unwrap();
    let r = all
        .into_iter()
        .find(|r| r.engine() == "juniper")
        .expect("juniper is served");
    (r.served.manifest.version, r.hold)
}

fn moved_because(hold: &engines::Hold, words: &str) -> bool {
    matches!(hold, engines::Hold::Moved { why, .. } if why.contains(words))
}

/// ADR-0044 Rule 4's second half, at the serving end: a design pinned to an older version is
/// served it while it destroys everything the newest does, and the newest once it does not.
#[tokio::test]
async fn a_design_reads_with_its_version_until_a_newer_one_destroys_more() {
    let (pool, dep) = deployment_tagged("engines_pins").await;
    let ring = ring();
    let ctx = context();
    engines::seed_on_start(&pool, &ring, &dep, &ctx)
        .await
        .expect("seed");

    // Version 2 only reads less.
    let v2 = juniper_edited(2, without_domain_name);
    custody!(pool, |tx| engines::install(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        &v2,
        Ticks::NONE
    )
    .await
    .expect("version 2 installs"));

    assert_eq!(
        resolved(&pool, &ring, &ctx, None).await,
        (2, engines::Hold::Unpinned)
    );
    assert_eq!(
        resolved(&pool, &ring, &ctx, Some(2)).await,
        (2, engines::Hold::Current(2))
    );
    assert_eq!(
        resolved(&pool, &ring, &ctx, Some(1)).await,
        (1, engines::Hold::Held(1))
    );
    let (v, hold) = resolved(&pool, &ring, &ctx, Some(7)).await;
    assert!(
        v == 2 && moved_because(&hold, "set this engine back to version 2"),
        "{hold:?}"
    );

    // A design held to version 1 is told what version 2 would change, and served version 1's
    // dictionaries.
    {
        let mut client = pool.get().await.unwrap();
        let tx = client.transaction().await.unwrap();
        let pins = BTreeMap::from([("juniper".to_owned(), 1)]);
        let page = engines::served(&tx, &ring, &ctx, Some(&pins))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let Json::Arr(list) = field(&page, "engines") else {
            panic!()
        };
        let j = list
            .iter()
            .find(|e| field(e, "engine") == &Json::Str("juniper".into()))
            .unwrap();
        assert_eq!(field(j, "version"), &Json::Int(1));
        assert_eq!(field(j, "newest"), &Json::Int(2));
        assert_eq!(field(j, "held"), &Json::Bool(true));
        let fewer = field(field(j, "offer"), "reads_fewer");
        assert_eq!(field(fewer, "count"), &Json::Int(1), "{fewer:?}");
        assert_eq!(
            field(fewer, "named"),
            &Json::Arr(vec![Json::Str(format!("junos-srx: {DOMAIN_NAME}"))])
        );
        let Json::Arr(dicts) = field(&page, "dictionaries") else {
            panic!()
        };
        let srx = dicts
            .iter()
            .find(|d| field(d, "platform") == &Json::Str("junos-srx".into()))
            .unwrap();
        assert_eq!(field(srx, "version"), &Json::Int(1));
    }

    let stamp_held = {
        let mut client = pool.get().await.unwrap();
        let tx = client.transaction().await.unwrap();
        let pins = BTreeMap::from([("juniper".to_owned(), 1)]);
        let page = engines::served(&tx, &ring, &ctx, Some(&pins))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        field(&page, "stamp").clone()
    };

    // A kept copy that is not the bytes the sealed row names is never served.
    let su = support::superuser_on_isolated("engines_pins").await;
    su.execute(
        "UPDATE engine_versions SET bundle = $1 WHERE engine_id = 'juniper' AND version = 1",
        &[&v2],
    )
    .await
    .unwrap();
    let (v, hold) = resolved(&pool, &ring, &ctx, Some(1)).await;
    assert!(
        v == 2 && moved_because(&hold, "is not the one installed"),
        "{hold:?}"
    );
    su.execute(
        "UPDATE engine_versions SET bundle = $1 WHERE engine_id = 'juniper' AND version = 1",
        &[&juniper(1, None)],
    )
    .await
    .unwrap();
    assert_eq!(
        resolved(&pool, &ring, &ctx, Some(1)).await,
        (1, engines::Hold::Held(1))
    );

    // Version 3 destroys a secret 1 and 2 do not: neither is served any more.
    let v3 = juniper_edited(3, with_a_second_tacacs_key);
    custody!(pool, |tx| engines::install(
        &tx,
        &ring,
        &dep,
        &ctx,
        "op_test",
        &v3,
        Ticks::NONE
    )
    .await
    .expect("version 3 installs"));
    // A tab that booted with version 1 sees the stamp change, so it boots again before its next paste.
    {
        let mut client = pool.get().await.unwrap();
        let tx = client.transaction().await.unwrap();
        let pins = BTreeMap::from([("juniper".to_owned(), 1)]);
        let page = engines::served(&tx, &ring, &ctx, Some(&pins))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_ne!(field(&page, "stamp"), &stamp_held);
        let Json::Arr(dicts) = field(&page, "dictionaries") else {
            panic!()
        };
        let srx = dicts
            .iter()
            .find(|d| field(d, "platform") == &Json::Str("junos-srx".into()))
            .unwrap();
        assert_eq!(field(srx, "version"), &Json::Int(3));
    }
    for pinned in [1, 2] {
        let (v, hold) = resolved(&pool, &ring, &ctx, Some(pinned)).await;
        assert!(
            v == 3
                && moved_because(
                    &hold,
                    &format!("destroys secrets version {pinned} does not")
                ),
            "{hold:?}"
        );
    }

    // Admin › Engines lists every version kept.
    let page = custody!(pool, |tx| engines::overview(&tx, &ring, &ctx)
        .await
        .unwrap());
    let Json::Arr(list) = field(&page, "engines") else {
        panic!()
    };
    let j = list
        .iter()
        .find(|e| field(e, "engine") == &Json::Str("juniper".into()))
        .unwrap();
    let Json::Arr(kept) = field(j, "kept") else {
        panic!()
    };
    let versions: Vec<&Json> = kept.iter().map(|k| field(k, "version")).collect();
    assert_eq!(versions, [&Json::Int(1), &Json::Int(2), &Json::Int(3)]);
    assert!(kept.iter().all(|k| field(k, "designs") == &Json::Int(0)));
}
