//! **The IP plan, as an AI key reads it** (MOD-3, sign-off r-model-gaps, approved 2026-12-09).
//!
//! The organisation's IP plan store (ADR-0083, `ipam.rs`) keeps prefixes, ranges, addresses,
//! reservations, VRFs, VLAN groups, VLANs, ASN ranges and ASNs beside the designs, never in
//! one. A key with the **addresses** level reads them here, as `read_ip_plan` on the connector
//! and `GET /ai/v1/ip-plan`. Built like `ai_reading`: an allowlist names each kind and field
//! that may leave, so a field a later schema adds leaves only when someone lists it here.
//!
//! What it may read, and only that:
//!
//! - a record the connection's owner may read (their Read on its folder, as the IP plan page
//!   asks), inside the key's own folders. A record with no folder belongs to the whole
//!   organisation and is read only by a key that reaches every folder;
//! - the kinds [`ai_reading::IP_PLAN_KINDS`] names. Aggregates and route targets are not on it;
//! - at `addresses`, every field but the ones below; at `notes` also a record's `note` and a
//!   reservation's `reason`. A reservation's `holder` (a person) never leaves. `dns_name` is
//!   text only: Fathom never resolves it.
//!
//! Every string that leaves passes the redaction gate's bare check, as a design's reading does;
//! a flagged one becomes `null` and is counted in `withheld`.
//!
//! An AI adds to the plan only as an idea a person accepts: `suggest_ip_plan_entry`, in
//! `ai_ipam_ideas`, where the store's own refusals apply when it is sent and again on accept.

use std::collections::{BTreeMap, BTreeSet};

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::ai::{covers, AiError, AiSession};
use crate::ai_reading::Tier;
use crate::grants::Authority;
use crate::ipam::{self, IpamError, IpamKeys, Kind, Record};

/// The plan kinds that leave, as the store spells them.
const KINDS: [Kind; 9] = [
    Kind::Vrf,
    Kind::Prefix,
    Kind::Range,
    Kind::Address,
    Kind::Reservation,
    Kind::VlanGroup,
    Kind::Vlan,
    Kind::AsnRange,
    Kind::Asn,
];

/// Fields that leave only at the notes level: words people wrote.
const NOTES_ONLY: [&str; 2] = ["note", "reason"];

/// Fields that never leave: who holds a reservation is a person.
const NEVER: [&str; 1] = ["holder"];

/// Whether `field` of a plan record may leave at `tiers`.
pub fn field_leaves(field: &str, tiers: &BTreeSet<Tier>) -> bool {
    if NEVER.contains(&field) {
        return false;
    }
    if NOTES_ONLY.contains(&field) {
        return tiers.contains(&Tier::Notes);
    }
    tiers.contains(&Tier::Addresses)
}

fn ipam_error(e: IpamError) -> AiError {
    match e {
        IpamError::Db(e) => AiError::Db(e),
        IpamError::Authority(e) => AiError::Authority(e),
        IpamError::NotFound => AiError::NotFound,
        _ => AiError::Unverifiable("an IP plan record that does not open"),
    }
}

/// Whether `field` of a `kind` record names another record or a folder by its id. Those ids
/// are ULIDs, which the redaction gate's bare check would read as a key; one in such a field is
/// an id when it is exactly a canonical ULID, and only then.
fn names_by_id(kind: Kind, field: &str) -> bool {
    match field {
        "vrf" | "folder" | "nat_outside" => true,
        "vlan" => kind == Kind::Prefix,
        "group" => kind == Kind::Vlan,
        "range" => kind == Kind::Asn,
        "parent" => kind == Kind::Reservation,
        "import_targets" | "export_targets" => kind == Kind::Vrf,
        _ => false,
    }
}

/// Whether a value that leaves, or that an AI sends, in `field` of a `kind` record reads as a
/// password or key. An id where an id belongs is not one.
pub fn field_looks_secret(kind: Kind, field: &str, value: &Json) -> bool {
    match value {
        Json::Str(s) if names_by_id(kind, field) && crate::ai::canonical_ulid(s).is_some() => false,
        Json::Str(s) => fathom_ingest::redact::looks_like_credential_bare(s),
        Json::Arr(items) => items.iter().any(|v| field_looks_secret(kind, field, v)),
        Json::Obj(m) => m.iter().any(|(k, v)| {
            fathom_ingest::redact::looks_like_credential_bare(k) || field_looks_secret(kind, "", v)
        }),
        _ => false,
    }
}

fn screened_field(kind: Kind, field: &str, value: &Json, withheld: &mut usize) -> Json {
    match value {
        Json::Arr(items) => Json::Arr(
            items
                .iter()
                .map(|v| screened_field(kind, field, v, withheld))
                .collect(),
        ),
        Json::Str(_) if field_looks_secret(kind, field, value) => {
            *withheld += 1;
            Json::Null
        }
        Json::Str(_) => value.clone(),
        other => screened(other, withheld),
    }
}

fn screened(value: &Json, withheld: &mut usize) -> Json {
    match value {
        Json::Str(s) if fathom_ingest::redact::looks_like_credential_bare(s) => {
            *withheld += 1;
            Json::Null
        }
        Json::Arr(items) => Json::Arr(items.iter().map(|v| screened(v, withheld)).collect()),
        Json::Obj(map) => Json::Obj(
            map.iter()
                .map(|(k, v)| (k.clone(), screened(v, withheld)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// One record as it may leave at `tiers`: its id, kind (the schema's name, `IpamPrefix`),
/// the listed fields, and what the store works out (a block's counts, a reservation's lapse).
pub fn record_out(
    record: &Record,
    tiers: &BTreeSet<Tier>,
    today: &fathom_ir::scalar::Date,
    withheld: &mut usize,
) -> Json {
    let Json::Obj(mut m) = record.to_json(today) else {
        return Json::Null;
    };
    let fields: BTreeMap<String, Json> = record
        .fields
        .iter()
        .filter(|(name, _)| field_leaves(name, tiers))
        .map(|(name, value)| {
            (
                name.clone(),
                screened_field(record.kind, name, value, withheld),
            )
        })
        .collect();
    m.insert("fields".into(), Json::Obj(fields));
    m.insert(
        "kind".into(),
        Json::Str(record.kind.node_kind().name().to_string()),
    );
    Json::Obj(m)
}

/// `read_ip_plan`: the organisation's IP plan as this connection may read it, optionally of
/// one kind (`IpamPrefix`, or the store's `prefix`).
pub async fn ai_ip_plan(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    session: &AiSession,
    kind: Option<&str>,
) -> Result<Json, AiError> {
    let tiers = crate::ai::tiers(&session.key, &session.policy);
    if !tiers.contains(&Tier::Addresses) {
        return Err(AiError::NotAllowed(
            "the IP plan needs the addresses access level, which this connection was not \
             given; whoami lists what each level opens",
        ));
    }
    let kind = match kind {
        None => None,
        Some(k) => {
            let k = k.trim();
            Some(
                KINDS
                    .into_iter()
                    .find(|c| c.token() == k || c.node_kind().name() == k)
                    .ok_or(AiError::Malformed(
                        "kind is one of IpamVrf, IpamPrefix, IpamRange, IpamAddress, \
                         IpamReservation, IpamVlanGroup, IpamVlan, IpamAsnRange or IpamAsn",
                    ))?,
            )
        }
    };
    let organisation = auth.ctx.tenant().to_string();
    let keys = IpamKeys::derive(&session.tenant_key, &organisation);
    let records = ipam::list(tx, auth, &keys, kind, None)
        .await
        .map_err(ipam_error)?;

    // The key's own folders: a record's folder must sit inside one of them.
    let folders: Vec<String> = records
        .iter()
        .filter_map(|r| r.folder().map(str::to_string))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut paths: BTreeMap<String, String> = BTreeMap::new();
    if !folders.is_empty() {
        for row in tx
            .query(
                "SELECT id, path FROM scopes WHERE organisation_id = $1 AND id = ANY($2)",
                &[&organisation, &folders],
            )
            .await?
        {
            paths.insert(row.get(0), row.get(1));
        }
    }
    let reaches = |record: &Record| match record.folder() {
        None => session.key.scopes.is_empty(),
        Some(f) => paths.get(f).is_some_and(|p| covers(&session.key.scopes, p)),
    };

    let today = ipam::today();
    let mut withheld = 0usize;
    let out: Vec<Json> = records
        .iter()
        .filter(|r| KINDS.contains(&r.kind) && reaches(r))
        .map(|r| record_out(r, &tiers, &today, &mut withheld))
        .collect();
    let mut m = BTreeMap::new();
    m.insert("records".into(), Json::Arr(out));
    m.insert(
        "today".into(),
        Json::Str(fathom_ir::scalar::Scalar::canonical(&today)),
    );
    m.insert("withheld".into(), Json::Int(withheld as i64));
    m.insert(
        "about".into(),
        Json::Str(
            "The organisation's IP plan, kept beside the designs: a record names another by \
             its id here (a prefix its vrf and vlan, a VLAN its group), and meets a design \
             by value (an address in a design's Address.value). dns_name is text Fathom never \
             resolves. To add to the plan, suggest_ip_plan_entry (POST /ai/v1/ip-plan/ideas) sends \
             one record as an idea a person accepts or dismisses; it is refused now if the \
             plan would refuse it, as an overlap where duplicates are refused would be."
                .into(),
        ),
    );
    Ok(Json::Obj(m))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_reading::IP_PLAN_KINDS;

    #[test]
    fn the_kinds_match_the_reading_list() {
        let ours: Vec<_> = KINDS.iter().map(|k| k.node_kind()).collect();
        assert_eq!(ours, IP_PLAN_KINDS);
    }

    #[test]
    fn a_holder_never_leaves_and_notes_need_the_notes_level() {
        let addresses: BTreeSet<Tier> = [Tier::Layout, Tier::Addresses].into_iter().collect();
        let notes: BTreeSet<Tier> = [Tier::Layout, Tier::Addresses, Tier::Notes]
            .into_iter()
            .collect();
        let layout: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
        assert!(field_leaves("prefix", &addresses));
        assert!(field_leaves("dns_name", &addresses));
        assert!(!field_leaves("prefix", &layout));
        assert!(!field_leaves("note", &addresses));
        assert!(field_leaves("note", &notes));
        assert!(field_leaves("reason", &notes));
        assert!(!field_leaves("holder", &notes));
    }

    #[test]
    fn a_record_leaves_with_its_schema_kind_and_without_a_credential() {
        let mut fields = BTreeMap::new();
        fields.insert("prefix".to_string(), Json::Str("10.0.20.0/24".into()));
        fields.insert("status".to_string(), Json::Str("active".into()));
        fields.insert("is_pool".to_string(), Json::Bool(false));
        fields.insert("mark_utilised".to_string(), Json::Bool(false));
        fields.insert(
            "role".to_string(),
            Json::Str("snmp-server community s3cr3tR0 RO".into()),
        );
        fields.insert("note".to_string(), Json::Str("lab VLAN 20".into()));
        fields.insert(
            "vrf".to_string(),
            Json::Str("01JVRF000000000000000000AA".into()),
        );
        let record = Record {
            id: "01JPREFIX0000000000000000AA".into(),
            kind: Kind::Prefix,
            version: 1,
            fields,
        };
        let addresses: BTreeSet<Tier> = [Tier::Layout, Tier::Addresses].into_iter().collect();
        let mut withheld = 0;
        let out = record_out(&record, &addresses, &ipam::today(), &mut withheld);
        let text = String::from_utf8(out.to_canonical_bytes()).unwrap();
        assert!(text.contains("\"IpamPrefix\""), "{text}");
        assert!(text.contains("10.0.20.0/24"), "{text}");
        assert!(text.contains("\"usable\""), "{text}");
        assert!(!text.contains("s3cr3tR0"), "{text}");
        assert!(!text.contains("lab VLAN 20"), "{text}");
        // The VRF's id is an id, not a key; the same text in a free-text field is withheld.
        assert!(text.contains("01JVRF000000000000000000AA"), "{text}");
        assert_eq!(withheld, 1);
        assert!(!field_looks_secret(
            Kind::Prefix,
            "vrf",
            &Json::Str("01JVRF000000000000000000AA".into())
        ));
        assert!(field_looks_secret(
            Kind::Prefix,
            "role",
            &Json::Str("snmp-server community s3cr3tR0 RO".into())
        ));
        assert!(field_looks_secret(
            Kind::Prefix,
            "vrf",
            &Json::Str("snmp-server community s3cr3tR0 RO".into())
        ));
    }
}
