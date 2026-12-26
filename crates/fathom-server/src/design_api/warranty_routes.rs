//! Warranties ending, the Work tab's list (ADR-0110), from the estate index.
//!
//! `POST /organisations/{organisation}/work/warranties`, body `{"after": [end, design, element,
//! open]?}`: every item whose warranty ends within 90 days, or ended in the last 30 (both by the
//! UTC date, both inclusive), in the designs the caller may read. Written-off and missing items
//! are not listed.
//!
//! Answers `{"items": [...], "next": [end, design, element, open] | null, "designs": n,
//! "behind": n}`. Items are sorted by end date, then design, element and open, a page of
//! [`estate::PAGE`] at a time; send `next` back as `after`. `designs` and `behind` are as Search
//! gives them. Each item is `{"design", "designName": text | null, "element", "kind": "spare" |
//! "device" | "card" | "power_supply", "open", "name", "model", "place", "end": "YYYY-MM-DD"}`.
//! `element` and `open` are as an estate row's; a device with several dated chassis is one item
//! for each, told apart by `open`, the chassis. No prices and no serials.
//!
//! The end dates are sealed, so finding a page means opening every dated row. The sorted window
//! is kept in this process's memory for [`KEEP_FOR`], for "Show more" and repeat asks. Which
//! designs the caller may read is worked out on every request and is part of the key, with each
//! design's index version, the organisation and the UTC day.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::{Path as PathExtractor, State};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use fathom_canon::Json;

use super::estate_routes::{catch_up, readable};
use super::{begin_org_keep, json_response, object_body, DesignApiState, RouteError, Signed};
use crate::crypto::now_unix;
use crate::estate::{self, Dated, IndexKeys};
use crate::grants::Authority;
use crate::mail::warranty::date_of;
use crate::sessions::SessionError;

/// How far ahead the list looks, and how long an ended warranty stays on it, in days.
const AHEAD: i64 = 90;
const BEHIND: i64 = 30;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new().route(
        "/organisations/{organisation}/work/warranties",
        post(warranties_handler),
    )
}

/// How long a sorted list is kept, and the most lists and items kept at once.
const KEEP_FOR: Duration = Duration::from_secs(60);
const KEEP_LISTS: usize = 32;
const KEEP_ITEMS: usize = 50_000;

/// What a kept list was made from.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    organisation: String,
    day: i64,
    /// Each design the caller may read, and the version its index rows were built at.
    designs: Vec<(String, i64)>,
}

struct Kept {
    key: Key,
    since: Instant,
    items: Arc<Vec<Dated>>,
}

/// The kept lists, oldest first.
struct Cache(Vec<Kept>);

impl Cache {
    fn expire(&mut self, now: Instant) {
        self.0
            .retain(|k| now.saturating_duration_since(k.since) < KEEP_FOR);
    }

    fn get(&mut self, key: &Key, now: Instant) -> Option<Arc<Vec<Dated>>> {
        self.expire(now);
        self.0
            .iter()
            .find(|k| k.key == *key)
            .map(|k| Arc::clone(&k.items))
    }

    /// Keep `items`, dropping the oldest lists to stay inside both bounds. A list too long to
    /// fit on its own is not kept.
    fn put(&mut self, key: Key, items: Arc<Vec<Dated>>, now: Instant) {
        self.expire(now);
        self.0.retain(|k| k.key != key);
        if items.len() > KEEP_ITEMS {
            return;
        }
        let mut held: usize = self.0.iter().map(|k| k.items.len()).sum();
        while self.0.len() >= KEEP_LISTS || held + items.len() > KEEP_ITEMS {
            held -= self.0.remove(0).items.len();
        }
        self.0.push(Kept {
            key,
            since: now,
            items,
        });
    }
}

static CACHE: Mutex<Cache> = Mutex::new(Cache(Vec::new()));

/// Nothing is awaited while it is held.
fn cache() -> MutexGuard<'static, Cache> {
    CACHE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where a page stops: an item's place in the sort.
type Cursor = (String, String, String, String);

fn cursor(item: &Dated) -> Cursor {
    (
        item.warranty.end.clone(),
        item.design.clone(),
        item.element.clone(),
        item.warranty.open.clone(),
    )
}

async fn warranties_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut body = object_body(&signed.body, &["after"])?;
    let after: Option<Cursor> = match body.remove("after") {
        None | Some(Json::Null) => None,
        Some(Json::Arr(parts)) => match parts.as_slice() {
            [Json::Str(end), Json::Str(design), Json::Str(element), Json::Str(open)] => {
                Some((end.clone(), design.clone(), element.clone(), open.clone()))
            }
            _ => return Err(SessionError::Malformed("after").into()),
        },
        Some(_) => return Err(SessionError::Malformed("after").into()),
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, ctx, tenant_key, session) =
        begin_org_keep(&state, &signed, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let readable = readable(&tx, &auth).await?;
    let tenant = ctx.tenant();
    let org = tenant.to_string();
    // Read before the rows: a rebuild in between leaves newer rows under an older version, which
    // the next request does not ask for.
    let built = estate::built_versions(&tx, &org, &readable.ids)
        .await
        .map_err(|_| SessionError::Corrupt("estate index"))?;
    let today = now_unix().div_euclid(86_400);
    let key = Key {
        organisation: org.clone(),
        day: today,
        designs: readable
            .ids
            .iter()
            .map(|id| (id.clone(), built.get(id).copied().unwrap_or(0)))
            .collect(),
    };
    let kept = cache().get(&key, Instant::now());
    let items = match kept {
        Some(items) => items,
        None => {
            let keys = IndexKeys::derive(&tenant_key, &org);
            let mut items = estate::dated_items(&tx, &keys, &org, &readable.ids)
                .await
                .map_err(|_| SessionError::Corrupt("estate index"))?;
            let (from, to) = (date_of(today - BEHIND), date_of(today + AHEAD));
            items.retain(|i| i.warranty.end >= from && i.warranty.end <= to);
            items.sort_by_cached_key(cursor);
            let items = Arc::new(items);
            cache().put(key, Arc::clone(&items), Instant::now());
            // So an unasked-for list does not stay in memory until the next request.
            tokio::spawn(async {
                tokio::time::sleep(KEEP_FOR).await;
                cache().expire(Instant::now());
            });
            items
        }
    };
    let behind = catch_up(&state, &tx, tenant, &session, &readable).await?;
    tx.commit().await.map_err(SessionError::Db)?;

    let start = after.as_ref().map_or(0, |after| {
        items.partition_point(|item| cursor(item) <= *after)
    });
    let rest = &items[start..];
    let page = estate::PAGE as usize;
    let next = (rest.len() > page).then(|| {
        let (end, design, element, open) = cursor(&rest[page - 1]);
        Json::Arr([end, design, element, open].map(Json::Str).to_vec())
    });

    let list = rest
        .iter()
        .take(page)
        .cloned()
        .map(|i| {
            let name = readable.names.get(&i.design).cloned().flatten();
            let mut m: BTreeMap<String, Json> = [
                ("design", i.design),
                ("element", i.element),
                ("kind", i.kind),
                ("open", i.warranty.open),
                ("name", i.warranty.name),
                ("model", i.warranty.model),
                ("place", i.warranty.place),
                ("end", i.warranty.end),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), Json::Str(v)))
            .collect();
            m.insert("designName".into(), name.map_or(Json::Null, Json::Str));
            Json::Obj(m)
        })
        .collect();
    let mut m = BTreeMap::new();
    m.insert("items".into(), Json::Arr(list));
    m.insert("next".into(), next.unwrap_or(Json::Null));
    m.insert("designs".into(), Json::Int(readable.ids.len() as i64));
    m.insert("behind".into(), Json::Int(behind as i64));
    Ok(json_response(Json::Obj(m)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::estate::Warranty;

    fn key(organisation: &str, version: i64) -> Key {
        Key {
            organisation: organisation.to_string(),
            day: 20_000,
            designs: vec![("design_a".to_string(), version)],
        }
    }

    fn items(n: usize) -> Arc<Vec<Dated>> {
        let item = Dated {
            design: "design_a".to_string(),
            element: "stock_item:1".to_string(),
            kind: "spare".to_string(),
            warranty: Warranty {
                open: String::new(),
                name: "lead".to_string(),
                model: String::new(),
                place: String::new(),
                end: "2027-01-01".to_string(),
            },
        };
        Arc::new(vec![item; n])
    }

    #[test]
    fn a_kept_list_answers_only_its_own_key_and_only_for_a_while() {
        let mut cache = Cache(Vec::new());
        let now = Instant::now();
        cache.put(key("org_a", 1), items(1), now);
        assert!(cache.get(&key("org_a", 1), now).is_some());
        assert!(cache.get(&key("org_b", 1), now).is_none());
        assert!(cache.get(&key("org_a", 2), now).is_none());
        let mut tomorrow = key("org_a", 1);
        tomorrow.day += 1;
        assert!(cache.get(&tomorrow, now).is_none());
        assert!(cache.get(&key("org_a", 1), now + KEEP_FOR).is_none());
        assert!(cache.0.is_empty());
    }

    #[test]
    fn the_lists_and_the_items_kept_are_both_bounded() {
        let mut cache = Cache(Vec::new());
        let now = Instant::now();
        for i in 0..=KEEP_LISTS {
            cache.put(key(&format!("org_{i}"), 1), items(1), now);
        }
        assert_eq!(cache.0.len(), KEEP_LISTS);
        assert!(
            cache.get(&key("org_0", 1), now).is_none(),
            "the oldest went"
        );

        let half = KEEP_ITEMS / 2;
        for name in ["x", "y", "z"] {
            cache.put(key(name, 1), items(half), now);
        }
        assert!(cache.0.iter().map(|k| k.items.len()).sum::<usize>() <= KEEP_ITEMS);
        assert!(cache.get(&key("x", 1), now).is_none());
        assert!(cache.get(&key("z", 1), now).is_some());

        cache.put(key("huge", 1), items(KEEP_ITEMS + 1), now);
        assert!(cache.get(&key("huge", 1), now).is_none());
        assert!(
            cache.get(&key("z", 1), now).is_some(),
            "nothing made way for it"
        );
    }
}
