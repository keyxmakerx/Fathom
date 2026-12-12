//! The organisation's drawn models (d62, ADR-0101; migration `0240`).
//!
//! A box drawn in the face editor can be saved as a model in the organisation's catalogue: its
//! name, kind (rack gear or free-standing), size, and every face's ports and marks in
//! millimetres. A model is versioned and never edited: saving again adds the next version, and a
//! version saved over one the caller had not seen is refused (`ModelConflict`). A box placed from
//! a model keeps the version it was placed with until a person updates it, in the browser.
//!
//! Anyone holding `draw` somewhere in the organisation may save. A Steward of the organisation
//! who did not save a version may sign it; until then it is unvouched. Every body is sealed under
//! the organisation content key ([`org_sealed`]); a signature is a sealed row of its own whose
//! associated data binds the version it signs.
//!
//! This module also holds [`bad_marks_in`], the server's check on the `FaceMark`s a design
//! write would leave (ADR-0101 §3): corners, text, place and size bounded and plain, and at most
//! 256 marks on a box.

use std::collections::BTreeMap;

use deadpool_postgres::Transaction;
use fathom_canon::Json;
use fathom_graph::{Graph, NodeId};
use fathom_ir::bag::{typed, FieldKey};
use fathom_ir::generated::ir_types::{EdgeKind, FaceMarkField, NodeKind};
use fathom_ir::scalar::Text;

use crate::designs::DesignError;
use crate::field_defs::{is_unsafe_char, require_draw};
use crate::grants::{self, Authority, AuthorityError};
use crate::org_sealed;

const AAD_MODEL: &[u8] = b"fathom/drawn-model/v1";
const AAD_SIGNATURE: &[u8] = b"fathom/drawn-model-signature/v1";
const LIST: &str = "drawn_models";

/// Models per organisation, so a loop of saves cannot grow the catalogue.
pub const MAX_MODELS: i64 = 500;
/// Versions per model; the migration's own check allows up to 1000.
pub const MAX_VERSIONS: i32 = 200;
/// Ports across every face; `client/src/document/plate.ts`'s batch limit.
pub const MAX_PORTS: usize = 256;
/// Marks across every face.
pub const MAX_MARKS: usize = 256;
/// Corners in one polyline after its first.
pub const MAX_POINTS: usize = 64;
/// No face is larger than this, in millimetres: a 5 m wall would be a surface, not a box.
pub const MAX_MM: i64 = 5000;
pub const MAX_NAME_CHARS: usize = 100;
pub const MAX_LABEL_CHARS: usize = 64;
pub const MAX_CITE_CHARS: usize = 500;
pub const MAX_NOTE_CHARS: usize = 200;
const MAX_WORD: usize = 32;
/// A rack unit count no rack reaches.
const MAX_U: i64 = 60;

/// `schema.yaml`'s `FaceMark.face` and `PhysicalPort.face` words.
const FACES: [&str; 5] = ["front", "rear", "left", "right", "top"];
/// `schema.yaml`'s `FaceMark.shape` words.
pub const SHAPES: [&str; 10] = [
    "rect",
    "rounded",
    "line",
    "polyline",
    "light",
    "fan",
    "label",
    "psu_bay",
    "card_bay",
    "drive_bay",
];

fn bad(why: &'static str) -> DesignError {
    DesignError::InvalidModel(why)
}

/// One saved version, opened.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelVersion {
    pub model_id: String,
    pub version: i32,
    pub created_by: String,
    pub created_at: i64,
    /// The checked drawing, as [`clean_drawing`] returns it.
    pub drawing: Json,
    pub signed_by: Option<String>,
}

impl ModelVersion {
    pub fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        m.insert("id".to_string(), Json::Str(self.model_id.clone()));
        m.insert("version".to_string(), Json::Int(i64::from(self.version)));
        m.insert("createdBy".to_string(), Json::Str(self.created_by.clone()));
        m.insert("createdAt".to_string(), Json::Int(self.created_at));
        m.insert("drawing".to_string(), self.drawing.clone());
        m.insert(
            "signedBy".to_string(),
            self.signed_by.clone().map(Json::Str).unwrap_or(Json::Null),
        );
        Json::Obj(m)
    }
}

// ---------------------------------------------------------------------------
// The drawing's shape
// ---------------------------------------------------------------------------

fn take_obj(j: Json, why: &'static str) -> Result<BTreeMap<String, Json>, DesignError> {
    match j {
        Json::Obj(m) => Ok(m),
        _ => Err(bad(why)),
    }
}

fn only_keys(
    m: &BTreeMap<String, Json>,
    allowed: &[&str],
    why: &'static str,
) -> Result<(), DesignError> {
    if m.keys().all(|k| allowed.contains(&k.as_str())) {
        Ok(())
    } else {
        Err(bad(why))
    }
}

fn mm(
    m: &mut BTreeMap<String, Json>,
    key: &str,
    required: bool,
) -> Result<Option<i64>, DesignError> {
    match m.remove(key) {
        None | Some(Json::Null) if !required => Ok(None),
        Some(Json::Int(n)) if (0..=MAX_MM).contains(&n) => Ok(Some(n)),
        _ => Err(bad(
            "a position or size is a whole number of millimetres, 0 to 5000",
        )),
    }
}

fn line(
    m: &mut BTreeMap<String, Json>,
    key: &str,
    max: usize,
    why: &'static str,
) -> Result<Option<String>, DesignError> {
    match m.remove(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Str(s)) => org_sealed::clean_line(&s, max)
            .map(Some)
            .ok_or_else(|| bad(why)),
        Some(_) => Err(bad(why)),
    }
}

fn word(
    m: &mut BTreeMap<String, Json>,
    key: &str,
    why: &'static str,
) -> Result<Option<String>, DesignError> {
    match m.remove(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Str(s)) if org_sealed::is_word(&s, MAX_WORD) => Ok(Some(s)),
        Some(_) => Err(bad(why)),
    }
}

fn put(out: &mut BTreeMap<String, Json>, key: &str, v: Option<Json>) {
    if let Some(v) = v {
        out.insert(key.to_string(), v);
    }
}

/// A polyline's corners, `"x,y x,y"`, each a whole number of millimetres within a face. Shared
/// by the catalogue and by the check on a design change's `FaceMark.points`.
pub fn points_ok(s: &str) -> bool {
    let pairs: Vec<&str> = s.split(' ').collect();
    !s.is_empty()
        && pairs.len() <= MAX_POINTS
        && pairs.iter().all(|p| {
            let mut xy = p.split(',');
            let ok = |v: Option<&str>| {
                v.is_some_and(|v| {
                    !v.is_empty()
                        && v.len() <= 4
                        && v.bytes().all(|b| b.is_ascii_digit())
                        && v.parse::<i64>().is_ok_and(|n| n <= MAX_MM)
                })
            };
            ok(xy.next()) && ok(xy.next()) && xy.next().is_none()
        })
}

fn clean_port(j: Json) -> Result<Json, DesignError> {
    const WHY: &str = "a port is {label, connector, service?, x_mm, y_mm}";
    let mut m = take_obj(j, WHY)?;
    only_keys(&m, &["label", "connector", "service", "x_mm", "y_mm"], WHY)?;
    let mut out = BTreeMap::new();
    let label = line(
        &mut m,
        "label",
        MAX_LABEL_CHARS,
        "a port label is 1 to 64 characters, without control or invisible characters",
    )?
    .ok_or_else(|| bad(WHY))?;
    out.insert("label".to_string(), Json::Str(label));
    let connector = word(
        &mut m,
        "connector",
        "a connector is one of the engine's words",
    )?
    .ok_or_else(|| bad(WHY))?;
    out.insert("connector".to_string(), Json::Str(connector));
    put(
        &mut out,
        "service",
        word(&mut m, "service", "a service is one of the engine's words")?.map(Json::Str),
    );
    out.insert(
        "x_mm".to_string(),
        Json::Int(mm(&mut m, "x_mm", true)?.unwrap_or(0)),
    );
    out.insert(
        "y_mm".to_string(),
        Json::Int(mm(&mut m, "y_mm", true)?.unwrap_or(0)),
    );
    Ok(Json::Obj(out))
}

fn clean_mark(j: Json) -> Result<Json, DesignError> {
    const WHY: &str = "a mark is {shape, x_mm, y_mm, w_mm?, h_mm?, points?, text?}";
    let mut m = take_obj(j, WHY)?;
    only_keys(
        &m,
        &["shape", "x_mm", "y_mm", "w_mm", "h_mm", "points", "text"],
        WHY,
    )?;
    let shape = word(
        &mut m,
        "shape",
        "a mark's shape is one of the drawing's shapes",
    )?
    .ok_or_else(|| bad(WHY))?;
    if !SHAPES.contains(&shape.as_str()) {
        return Err(bad("a mark's shape is one of the drawing's shapes"));
    }
    let mut out = BTreeMap::new();
    for k in ["x_mm", "y_mm"] {
        out.insert(k.to_string(), Json::Int(mm(&mut m, k, true)?.unwrap_or(0)));
    }
    for k in ["w_mm", "h_mm"] {
        put(&mut out, k, mm(&mut m, k, false)?.map(Json::Int));
    }
    match m.remove("points") {
        None | Some(Json::Null) => {}
        Some(Json::Str(p)) if shape == "polyline" && points_ok(&p) => {
            out.insert("points".to_string(), Json::Str(p));
        }
        Some(_) => {
            return Err(bad(
                "a polyline's points are \"x,y x,y\" in millimetres, at most 64",
            ))
        }
    }
    put(
        &mut out,
        "text",
        line(
            &mut m,
            "text",
            MAX_LABEL_CHARS,
            "a mark's text is 1 to 64 characters, without control or invisible characters",
        )?
        .map(Json::Str),
    );
    out.insert("shape".to_string(), Json::Str(shape));
    Ok(Json::Obj(out))
}

/// A drawing as the browser sends it, checked and rebuilt key by key: anything unexpected is
/// refused rather than kept. `{name, vendor?, kind, height_u?, size_mm?, faces, cite?, read_on?,
/// note?}`; `faces` maps a face word to `{ports, marks}`. Rack gear has a front and a rear only.
pub fn clean_drawing(j: Json) -> Result<Json, DesignError> {
    const WHY: &str =
        "a drawing is {name, vendor?, kind, height_u?, size_mm?, faces, cite?, read_on?, note?}";
    let mut m = take_obj(j, WHY)?;
    only_keys(
        &m,
        &[
            "name", "vendor", "kind", "height_u", "size_mm", "faces", "cite", "read_on", "note",
        ],
        WHY,
    )?;
    let mut out = BTreeMap::new();
    let name = line(
        &mut m,
        "name",
        MAX_NAME_CHARS,
        "a model's name is 1 to 100 characters, without control or invisible characters",
    )?
    .ok_or_else(|| bad(WHY))?;
    out.insert("name".to_string(), Json::Str(name));
    put(
        &mut out,
        "vendor",
        line(
            &mut m,
            "vendor",
            MAX_NAME_CHARS,
            "a vendor is at most 100 characters",
        )?
        .map(Json::Str),
    );
    let kind = match m.remove("kind") {
        Some(Json::Str(k)) if k == "rack" || k == "free" => k,
        _ => return Err(bad("a model's kind is rack or free")),
    };
    match m.remove("height_u") {
        Some(Json::Int(u)) if kind == "rack" && (1..=MAX_U).contains(&u) => {
            out.insert("height_u".to_string(), Json::Int(u));
        }
        None | Some(Json::Null) if kind == "free" => {}
        _ => {
            return Err(bad(
                "rack gear is 1 to 60 U high; a free-standing box has no U",
            ))
        }
    }
    match m.remove("size_mm") {
        None | Some(Json::Null) => {}
        Some(j) => {
            let mut s = take_obj(j, "a size is {w, h, d} in millimetres")?;
            only_keys(&s, &["w", "h", "d"], "a size is {w, h, d} in millimetres")?;
            let mut size = BTreeMap::new();
            for k in ["w", "h", "d"] {
                put(&mut size, k, mm(&mut s, k, false)?.map(Json::Int));
            }
            out.insert("size_mm".to_string(), Json::Obj(size));
        }
    }
    let faces = take_obj(
        m.remove("faces").unwrap_or(Json::Null),
        "faces maps a face to its ports and marks",
    )?;
    let (mut ports, mut marks) = (0usize, 0usize);
    let mut clean_faces = BTreeMap::new();
    for (face, j) in faces {
        if !FACES.contains(&face.as_str()) {
            return Err(bad("a face is front, rear, left, right or top"));
        }
        if kind == "rack" && face != "front" && face != "rear" {
            return Err(bad("rack gear has a front and a rear only"));
        }
        let mut f = take_obj(j, "a face is {ports, marks}")?;
        only_keys(&f, &["ports", "marks"], "a face is {ports, marks}")?;
        let list = |v: Option<Json>| match v {
            None | Some(Json::Null) => Ok(Vec::new()),
            Some(Json::Arr(items)) => Ok(items),
            Some(_) => Err(bad("a face is {ports, marks}")),
        };
        let p = list(f.remove("ports"))?;
        let k = list(f.remove("marks"))?;
        ports += p.len();
        marks += k.len();
        if ports > MAX_PORTS {
            return Err(bad("a model holds at most 256 ports"));
        }
        if marks > MAX_MARKS {
            return Err(bad("a model holds at most 256 marks"));
        }
        let mut face_out = BTreeMap::new();
        face_out.insert(
            "ports".to_string(),
            Json::Arr(p.into_iter().map(clean_port).collect::<Result<_, _>>()?),
        );
        face_out.insert(
            "marks".to_string(),
            Json::Arr(k.into_iter().map(clean_mark).collect::<Result<_, _>>()?),
        );
        clean_faces.insert(face, Json::Obj(face_out));
    }
    out.insert("faces".to_string(), Json::Obj(clean_faces));
    put(
        &mut out,
        "cite",
        line(
            &mut m,
            "cite",
            MAX_CITE_CHARS,
            "a citation is at most 500 characters",
        )?
        .map(Json::Str),
    );
    match m.remove("read_on") {
        None | Some(Json::Null) => {}
        Some(Json::Str(d)) if is_date(&d) => {
            out.insert("read_on".to_string(), Json::Str(d));
        }
        Some(_) => return Err(bad("read_on is a date, YYYY-MM-DD")),
    }
    put(
        &mut out,
        "note",
        line(
            &mut m,
            "note",
            MAX_NOTE_CHARS,
            "a change note is at most 200 characters",
        )?
        .map(Json::Str),
    );
    out.insert("kind".to_string(), Json::Str(kind));
    Ok(Json::Obj(out))
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

fn model_aad(tenant: &str, model: &str, version: i32, created_by: &str, epoch: i32) -> Vec<u8> {
    org_sealed::aad(
        AAD_MODEL,
        &[
            tenant.as_bytes(),
            model.as_bytes(),
            &version.to_le_bytes(),
            created_by.as_bytes(),
        ],
        epoch,
    )
}

fn signature_aad(tenant: &str, model: &str, version: i32, signer: &str, epoch: i32) -> Vec<u8> {
    org_sealed::aad(
        AAD_SIGNATURE,
        &[
            tenant.as_bytes(),
            model.as_bytes(),
            &version.to_le_bytes(),
            signer.as_bytes(),
        ],
        epoch,
    )
}

/// Every version of every model in the organisation, oldest first. Any member may read.
pub async fn list(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<Vec<ModelVersion>, DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    let rows = tx
        .query(
            "SELECT m.model_id, m.version, m.created_by, \
                    extract(epoch FROM m.created_at)::bigint, m.key_epoch, m.ciphertext, m.nonce, \
                    s.signed_by, s.key_epoch, s.ciphertext, s.nonce \
             FROM drawn_models m \
             LEFT JOIN drawn_model_signatures s \
               ON s.organisation_id = m.organisation_id AND s.model_id = m.model_id \
              AND s.version = m.version \
             WHERE m.organisation_id = $1 \
             ORDER BY m.created_at, m.model_id, m.version",
            &[&tenant],
        )
        .await?;
    let mut opener = org_sealed::Opener::new(auth);
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let model_id: String = row.get(0);
        let version: i32 = row.get(1);
        let created_by: String = row.get(2);
        let epoch: i32 = row.get(4);
        let body = opener
            .open(
                tx,
                epoch,
                &row.get::<_, Vec<u8>>(6),
                &row.get::<_, Vec<u8>>(5),
                &model_aad(&tenant, &model_id, version, &created_by, epoch),
                "drawn model",
            )
            .await?;
        // Checked again on the way out: a body that no longer passes is corrupt, not shown.
        let drawing = clean_drawing(body).map_err(|_| DesignError::Corrupt("drawn model"))?;
        let signed_by = match row.get::<_, Option<String>>(7) {
            None => None,
            Some(signer) => {
                let s_epoch: i32 = row.get(8);
                let sig = opener
                    .open(
                        tx,
                        s_epoch,
                        &row.get::<_, Vec<u8>>(10),
                        &row.get::<_, Vec<u8>>(9),
                        &signature_aad(&tenant, &model_id, version, &signer, s_epoch),
                        "drawn model signature",
                    )
                    .await?;
                if sig != signature_body(&signer) {
                    return Err(DesignError::Corrupt("drawn model signature"));
                }
                Some(signer)
            }
        };
        out.push(ModelVersion {
            model_id,
            version,
            created_by,
            created_at: row.get(3),
            drawing,
            signed_by,
        });
    }
    Ok(out)
}

fn signature_body(signer: &str) -> Json {
    let mut m = BTreeMap::new();
    m.insert("signed_by".to_string(), Json::Str(signer.to_string()));
    Json::Obj(m)
}

/// Save a drawing: a new model when `model` is `None`, else the next version of `model`, which
/// must still be at `base` (the version the caller drew from). Needs `draw` somewhere in the
/// organisation.
pub async fn save(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    model: Option<&str>,
    base: Option<i32>,
    drawing: Json,
) -> Result<ModelVersion, DesignError> {
    require_draw(tx, auth).await?;
    let drawing = clean_drawing(drawing)?;
    let tenant = auth.ctx.tenant().to_string();
    org_sealed::lock_list(tx, LIST, &tenant).await?;
    let (model_id, version) = match model {
        None => {
            let count: i64 = tx
                .query_one(
                    "SELECT count(DISTINCT model_id) FROM drawn_models WHERE organisation_id = $1",
                    &[&tenant],
                )
                .await?
                .get(0);
            if count >= MAX_MODELS {
                return Err(bad(
                    "the organisation's catalogue holds at most 500 drawn models",
                ));
            }
            (crate::ids::new_ulid().to_string(), 1)
        }
        Some(id) => {
            let current: Option<i32> = tx
                .query_one(
                    "SELECT max(version) FROM drawn_models WHERE organisation_id = $1 AND model_id = $2",
                    &[&tenant, &id],
                )
                .await?
                .get(0);
            let current = current.ok_or(DesignError::NoSuchModel)?;
            if base != Some(current) {
                return Err(DesignError::ModelConflict { current });
            }
            if current >= MAX_VERSIONS {
                return Err(bad("a drawn model keeps at most 200 versions"));
            }
            (id.to_string(), current + 1)
        }
    };
    let actor = auth.ctx.actor().to_string();
    let sealed = org_sealed::seal(tx, auth, &drawing, |epoch| {
        model_aad(&tenant, &model_id, version, &actor, epoch)
    })
    .await?;
    let created_at: i64 = tx
        .query_one(
            "INSERT INTO drawn_models \
             (organisation_id, model_id, version, created_by, key_epoch, ciphertext, nonce) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             RETURNING extract(epoch FROM created_at)::bigint",
            &[
                &tenant,
                &model_id,
                &version,
                &actor,
                &sealed.epoch,
                &sealed.ciphertext,
                &sealed.nonce,
            ],
        )
        .await?
        .get(0);
    Ok(ModelVersion {
        model_id,
        version,
        created_by: actor,
        created_at,
        drawing,
        signed_by: None,
    })
}

/// Sign one version: a Steward of the organisation (granted at its root: models are
/// organisation-wide), never the person who saved that version. Signing twice is refused.
pub async fn sign(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    model: &str,
    version: i32,
) -> Result<(), DesignError> {
    if !grants::is_steward(tx, auth)
        .await
        .map_err(DesignError::Authority)?
    {
        return Err(DesignError::Authority(AuthorityError::NotAuthorised));
    }
    let tenant = auth.ctx.tenant().to_string();
    org_sealed::lock_list(tx, LIST, &tenant).await?;
    let row = tx
        .query_opt(
            "SELECT m.created_by, s.signed_by FROM drawn_models m \
             LEFT JOIN drawn_model_signatures s \
               ON s.organisation_id = m.organisation_id AND s.model_id = m.model_id \
              AND s.version = m.version \
             WHERE m.organisation_id = $1 AND m.model_id = $2 AND m.version = $3",
            &[&tenant, &model, &version],
        )
        .await?
        .ok_or(DesignError::NoSuchModel)?;
    let actor = auth.ctx.actor().to_string();
    if row.get::<_, String>(0) == actor {
        return Err(bad(
            "the person who drew a version cannot sign it; another Steward signs",
        ));
    }
    if row.get::<_, Option<String>>(1).is_some() {
        return Err(bad("this version is already signed"));
    }
    let sealed = org_sealed::seal(tx, auth, &signature_body(&actor), |epoch| {
        signature_aad(&tenant, model, version, &actor, epoch)
    })
    .await?;
    tx.execute(
        "INSERT INTO drawn_model_signatures \
         (organisation_id, model_id, version, signed_by, key_epoch, ciphertext, nonce) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        &[
            &tenant,
            &model,
            &version,
            &actor,
            &sealed.epoch,
            &sealed.ciphertext,
            &sealed.nonce,
        ],
    )
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// The check on every write of a design
// ---------------------------------------------------------------------------

/// What is wrong with the face marks in a design, if anything (ADR-0101 §3): a mark's corners
/// (at most 64, `"x,y x,y"`, each at most 5000 mm), its text (at most 64 characters, no control or
/// invisible characters), its place and size (at most 5000 mm), or more than 256 marks on one box.
/// Read on the graph a write would leave, so a change and a whole version meet the one check:
/// `heads.rs` runs it on every change as it applies, `design_api.rs`'s `validate_payload` on every
/// whole version and every new design. A value a mark once held is checked too, as the redaction
/// gate's history walk is, so a bad value cannot ride in a version's history.
pub fn bad_marks_in(graph: &Graph) -> Option<&'static str> {
    let points = FaceMarkField::Points.key();
    let text = FaceMarkField::Text.key();
    let sizes = [
        FaceMarkField::XMm.key(),
        FaceMarkField::YMm.key(),
        FaceMarkField::WMm.key(),
        FaceMarkField::HMm.key(),
    ];
    let text_ok = |s: &str| !s.chars().any(is_unsafe_char) && s.chars().count() <= MAX_LABEL_CHARS;
    let texts = |node: &fathom_graph::Node, key: FieldKey| -> Vec<String> {
        let mut out: Vec<String> = typed::<Text, _>(node, key)
            .ok()
            .map(|t| t.0.clone())
            .into_iter()
            .collect();
        if let Some(history) = graph.history(node.id.into(), key) {
            for entry in history.entries() {
                if let Some(t) = entry.value.as_ref().and_then(|v| v.downcast_ref::<Text>()) {
                    out.push(t.0.clone());
                }
            }
        }
        out
    };
    for node in graph.nodes_of_kind(NodeKind::FaceMark) {
        if texts(node, points).iter().any(|p| !points_ok(p)) {
            return Some(
                "a polyline's points are \"x,y x,y\" in millimetres, at most 64, each at most 5000",
            );
        }
        if texts(node, text).iter().any(|t| !text_ok(t)) {
            return Some(
                "a mark's text is at most 64 characters, without control or invisible characters",
            );
        }
        for key in sizes {
            if typed::<u32, _>(node, key).is_ok_and(|v| i64::from(*v) > MAX_MM) {
                return Some("a mark's place and size are at most 5000 mm");
            }
        }
    }
    let mut per_box: BTreeMap<NodeId, usize> = BTreeMap::new();
    for edge in graph.edges_of_kind(EdgeKind::HasMark) {
        if edge.absent_since.is_some() {
            continue;
        }
        let n = per_box.entry(edge.from).or_default();
        *n += 1;
        if *n > MAX_MARKS {
            return Some("a box has at most 256 marks");
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box with `n` marks; the first one's text and points as given.
    fn a_box_with_marks(n: usize, text: Option<&str>, points: Option<&str>, x_mm: u32) -> Graph {
        use fathom_graph::{
            Actor, BatchId, Confidence, Origin, ProvenanceId, ProvenanceRecord, Timestamp, UserId,
        };
        use fathom_id::Ulid;
        let prov = |k: u128| ProvenanceRecord {
            id: ProvenanceId(Ulid(k)),
            origin: Origin::Hand,
            asserted_at: Timestamp(0),
            asserted_by: Actor::User(UserId(Ulid(9))),
            confidence: Confidence::Asserted,
            supersedes: None,
        };
        let mut g = Graph::new();
        g.begin_batch(BatchId(Ulid(1)), "marks").unwrap();
        let chassis = g.insert_node(NodeKind::Chassis, Ulid(2), prov(3)).unwrap();
        for i in 0..n as u128 {
            let mark = g
                .insert_node(NodeKind::FaceMark, Ulid(100 + i), prov(10_000 + i))
                .unwrap();
            g.insert_edge(
                EdgeKind::HasMark,
                Ulid(20_000 + i),
                chassis,
                mark,
                prov(30_000 + i),
            )
            .unwrap();
            g.set_field(
                mark.into(),
                FaceMarkField::XMm.key(),
                x_mm,
                prov(40_000 + i),
            )
            .unwrap();
            if i == 0 {
                if let Some(t) = text {
                    g.set_field(
                        mark.into(),
                        FaceMarkField::Text.key(),
                        Text(t.into()),
                        prov(50_000),
                    )
                    .unwrap();
                }
                if let Some(p) = points {
                    g.set_field(
                        mark.into(),
                        FaceMarkField::Points.key(),
                        Text(p.into()),
                        prov(50_001),
                    )
                    .unwrap();
                }
            }
        }
        g.end_batch().unwrap();
        g
    }

    #[test]
    fn marks_are_bounded_and_plain_on_every_write() {
        assert_eq!(
            bad_marks_in(&a_box_with_marks(3, Some("PSU 1"), Some("0,0 10,10"), 40)),
            None
        );
        assert!(bad_marks_in(&a_box_with_marks(1, Some("PSU\u{202e}1"), None, 0)).is_some());
        assert!(bad_marks_in(&a_box_with_marks(1, Some(&"x".repeat(65)), None, 0)).is_some());
        let many = vec!["1,1"; 65].join(" ");
        assert!(bad_marks_in(&a_box_with_marks(1, None, Some(&many), 0)).is_some());
        assert!(bad_marks_in(&a_box_with_marks(1, None, Some("9999,9999"), 0)).is_some());
        assert!(bad_marks_in(&a_box_with_marks(1, None, None, 5001)).is_some());
        assert_eq!(
            bad_marks_in(&a_box_with_marks(MAX_MARKS, None, None, 0)),
            None
        );
        assert!(bad_marks_in(&a_box_with_marks(MAX_MARKS + 1, None, None, 0)).is_some());
    }

    fn obj(pairs: &[(&str, Json)]) -> Json {
        Json::Obj(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }

    fn port(label: &str) -> Json {
        obj(&[
            ("label", Json::Str(label.into())),
            ("connector", Json::Str("rj45".into())),
            ("x_mm", Json::Int(40)),
            ("y_mm", Json::Int(20)),
        ])
    }

    fn drawing(kind: &str, faces: Json) -> Json {
        let mut pairs = vec![
            ("name", Json::Str("OPNsense DEC740 (ours)".into())),
            ("kind", Json::Str(kind.into())),
            ("faces", faces),
        ];
        if kind == "rack" {
            pairs.push(("height_u", Json::Int(1)));
        }
        obj(&pairs)
    }

    #[test]
    fn a_rack_drawing_round_trips_and_keeps_only_what_it_knows() {
        let mark = obj(&[
            ("shape", Json::Str("polyline".into())),
            ("x_mm", Json::Int(0)),
            ("y_mm", Json::Int(0)),
            ("points", Json::Str("10,0 10,40 0,40".into())),
        ]);
        let faces = obj(&[(
            "front",
            obj(&[
                ("ports", Json::Arr(vec![port("igc0")])),
                ("marks", Json::Arr(vec![mark])),
            ]),
        )]);
        let d = clean_drawing(drawing("rack", faces)).unwrap();
        assert_eq!(
            clean_drawing(d.clone()).unwrap(),
            d,
            "a clean drawing is a fixed point"
        );
    }

    #[test]
    fn rack_gear_has_no_sides_and_a_free_box_has_no_u() {
        let side = obj(&[("left", obj(&[("ports", Json::Arr(vec![port("a")]))]))]);
        assert!(clean_drawing(drawing("rack", side.clone())).is_err());
        assert!(clean_drawing(drawing("free", side)).is_ok());
        let mut d = drawing("free", obj(&[]));
        if let Json::Obj(m) = &mut d {
            m.insert("height_u".into(), Json::Int(2));
        }
        assert!(clean_drawing(d).is_err());
    }

    #[test]
    fn an_unknown_key_a_bad_shape_or_an_unsafe_label_is_refused() {
        let mut extra = drawing("free", obj(&[]));
        if let Json::Obj(m) = &mut extra {
            m.insert("script".into(), Json::Str("x".into()));
        }
        assert!(clean_drawing(extra).is_err());
        let bad_shape = obj(&[(
            "front",
            obj(&[(
                "marks",
                Json::Arr(vec![obj(&[
                    ("shape", Json::Str("circle".into())),
                    ("x_mm", Json::Int(0)),
                    ("y_mm", Json::Int(0)),
                ])]),
            )]),
        )]);
        assert!(clean_drawing(drawing("free", bad_shape)).is_err());
        let rtl = obj(&[(
            "front",
            obj(&[("ports", Json::Arr(vec![port("igc\u{202e}0")]))]),
        )]);
        assert!(clean_drawing(drawing("free", rtl)).is_err());
    }

    #[test]
    fn at_most_256_ports_across_every_face_and_positions_stay_on_a_face() {
        let many: Vec<Json> = (0..129).map(|i| port(&format!("p{i}"))).collect();
        let faces = obj(&[
            ("front", obj(&[("ports", Json::Arr(many.clone()))])),
            ("rear", obj(&[("ports", Json::Arr(many))])),
        ]);
        assert!(clean_drawing(drawing("rack", faces)).is_err());
        let far = obj(&[(
            "front",
            obj(&[(
                "ports",
                Json::Arr(vec![obj(&[
                    ("label", Json::Str("x".into())),
                    ("connector", Json::Str("rj45".into())),
                    ("x_mm", Json::Int(5001)),
                    ("y_mm", Json::Int(0)),
                ])]),
            )]),
        )]);
        assert!(clean_drawing(drawing("rack", far)).is_err());
    }

    #[test]
    fn points_are_bounded_and_well_formed() {
        assert!(points_ok("0,0 10,10"));
        assert!(!points_ok(""));
        assert!(!points_ok("0,0  10,10"));
        assert!(!points_ok("0,0,0"));
        assert!(!points_ok("-1,0"));
        assert!(!points_ok("5001,0"));
        assert!(!points_ok("1e3,0"));
        let sixty_five = vec!["1,1"; 65].join(" ");
        assert!(!points_ok(&sixty_five));
        assert!(points_ok(&vec!["1,1"; 64].join(" ")));
    }
}
