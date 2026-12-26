//! "A warranty is ending" (ADR-0110): once a UTC day per organisation, read from the estate
//! index as the system account, then asked of each member as themselves.
//!
//! An item triggers on the day it comes within 30 days of its end, and again within 7; days
//! the server did not run are caught up from `mail_organisations.warranty_checked_on`. The
//! notice says two counts and nothing about any item.
//!
//! One organisation is one transaction: its notices and its checked day commit together, so
//! a pass that fails part way writes nothing and is tried again, with nothing sent twice.

use std::collections::{BTreeMap, BTreeSet};

use deadpool_postgres::{Pool, Transaction};

use super::notices::{self, iso_date, Notice};
use super::outbox::MailError;
use super::sealed::custody;
use crate::authority::Capability;
use crate::estate::{self, Dated, IndexKeys};
use crate::grants::{Authority, EpochWatch};
use crate::keys::{DataKey, KeyRing};
use crate::repo::{self, AccountId, OrganisationId, RepoError, ScopeId};

/// The two points an item triggers at, in days before its end.
const MONTH: i64 = 30;
const WEEK: i64 = 7;
/// Organisations read at a time.
const BATCH: i64 = 50;

/// A day number (days since 1970-01-01, UTC) as `YYYY-MM-DD`.
pub fn date_of(day: i64) -> String {
    iso_date(day * 86_400)
}

/// Run the pass for `today` over every organisation not yet checked that day.
pub async fn pass(pool: &Pool, ring: &KeyRing, today: i64) -> Result<(), MailError> {
    let mut after = String::new();
    loop {
        let organisations: Vec<String> = {
            let mut client = pool.get().await?;
            let tx = client.transaction().await?;
            custody(&tx, true).await?;
            let rows = tx
                .query(
                    "SELECT organisation_id FROM mail_organisations \
                      WHERE organisation_id > $1 AND (warranty_checked_on IS NULL \
                            OR warranty_checked_on < DATE '1970-01-01' + $2::int4) \
                      ORDER BY organisation_id LIMIT $3",
                    &[&after, &(today as i32), &BATCH],
                )
                .await?;
            tx.commit().await?;
            rows.iter().map(|r| r.get(0)).collect()
        };
        let Some(last) = organisations.last() else {
            return Ok(());
        };
        after = last.clone();
        for organisation in organisations {
            if let Err(e) = organisation_pass(pool, ring, &organisation, today).await {
                tracing::warn!(
                    organisation,
                    error = %e,
                    "warranty notices could not be written; tried again on the next pass"
                );
            }
        }
    }
}

/// One dated item in the next 30 days, and whether it came within 30 or 7 since the last pass.
struct Ending {
    scope: ScopeId,
    end: String,
    news: bool,
}

/// The items that end from `today` to 30 days on. Ones already ended are left out.
fn ending(
    items: Vec<Dated>,
    scopes: &BTreeMap<String, ScopeId>,
    last: i64,
    today: i64,
) -> Vec<Ending> {
    let (first, horizon) = (date_of(today), date_of(today + MONTH));
    items
        .into_iter()
        .filter(|i| i.warranty.end >= first && i.warranty.end <= horizon)
        .filter_map(|i| {
            let scope = *scopes.get(&i.design)?;
            let end = i.warranty.end;
            // It came within `days` of its end after `last` and no later than `today`.
            let came = |days: i64| end > date_of(last + days) && end <= date_of(today + days);
            let news = came(MONTH) || came(WEEK);
            Some(Ending { scope, end, news })
        })
        .collect()
}

async fn organisation_pass(
    pool: &Pool,
    ring: &KeyRing,
    organisation: &str,
    today: i64,
) -> Result<(), MailError> {
    let tenant: OrganisationId = organisation
        .parse()
        .map_err(|_| MailError::Corrupt("organisation id"))?;
    let mut client = pool.get().await?;
    let tx = client.transaction().await?;
    custody(&tx, true).await?;
    // Held to the commit, so two servers never both send.
    let claimed = tx
        .query_opt(
            "SELECT (warranty_checked_on - DATE '1970-01-01')::int4 FROM mail_organisations \
              WHERE organisation_id = $1 AND (warranty_checked_on IS NULL \
                    OR warranty_checked_on < DATE '1970-01-01' + $2::int4) \
              FOR UPDATE SKIP LOCKED",
            &[&organisation, &(today as i32)],
        )
        .await?;
    custody(&tx, false).await?;
    let Some(claimed) = claimed else {
        return Ok(());
    };
    // The first pass looks back one day.
    let last = claimed
        .get::<_, Option<i32>>(0)
        .map_or(today - 1, i64::from);

    let ctx = repo::open_clock_context(&tx, tenant)
        .await
        .map_err(|_| MailError::Corrupt("organisation context"))?;
    let tenant_key = crate::keys::tenant_key(&tx, ring, &ctx)
        .await
        .map_err(|_| MailError::Corrupt("organisation key"))?;
    let keys = IndexKeys::derive(&tenant_key, organisation);
    let mut scopes = BTreeMap::new();
    for row in tx
        .query(
            "SELECT id, scope_id FROM designs WHERE organisation_id = $1",
            &[&organisation],
        )
        .await?
    {
        let scope: ScopeId = row
            .get::<_, String>(1)
            .parse()
            .map_err(|_| MailError::Corrupt("design scope id"))?;
        scopes.insert(row.get::<_, String>(0), scope);
    }
    let designs: Vec<String> = scopes.keys().cloned().collect();
    let items = estate::dated_items(&tx, &keys, organisation, &designs)
        .await
        .map_err(|_| MailError::Corrupt("estate index"))?;
    let items = ending(items, &scopes, last, today);

    // Nobody is asked anything on a day nothing triggers.
    if items.iter().any(|i| i.news) {
        let members: Vec<String> = tx
            .query(
                "SELECT account_id FROM memberships WHERE organisation_id = $1 \
                  ORDER BY account_id",
                &[&organisation],
            )
            .await?
            .iter()
            .map(|r| r.get(0))
            .collect();
        let watch = EpochWatch::new();
        let folders: Vec<ScopeId> = items
            .iter()
            .map(|i| i.scope)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        for member in members {
            tx.batch_execute("SAVEPOINT warranty_person").await?;
            let person = Person {
                ring,
                tenant,
                tenant_key: &tenant_key,
                watch: &watch,
                account: &member,
            };
            match tell(&tx, &person, &folders, &items, today).await {
                Ok(()) => {
                    tx.batch_execute("RELEASE SAVEPOINT warranty_person")
                        .await?
                }
                // This person's own stored mail settings do not open: trying again would not
                // help, and the others are not held up for it.
                Err(MailError::Corrupt(what)) => {
                    tx.batch_execute("ROLLBACK TO SAVEPOINT warranty_person")
                        .await?;
                    tracing::warn!(
                        account = %member,
                        organisation,
                        what,
                        "a warranty notice could not be written for this person"
                    );
                }
                // Anything else undoes the whole organisation, which is tried again.
                Err(e) => return Err(e),
            }
        }
    }

    custody(&tx, true).await?;
    tx.execute(
        "UPDATE mail_organisations SET warranty_checked_on = DATE '1970-01-01' + $2::int4 \
          WHERE organisation_id = $1",
        &[&organisation, &(today as i32)],
    )
    .await?;
    custody(&tx, false).await?;
    tx.commit().await?;
    Ok(())
}

struct Person<'a> {
    ring: &'a KeyRing,
    tenant: OrganisationId,
    tenant_key: &'a DataKey,
    watch: &'a EpochWatch,
    account: &'a str,
}

/// Open the transaction as this person and, if they are not disabled, count the items in the
/// designs they can draw in. One notice, when one of those triggered.
async fn tell(
    tx: &Transaction<'_>,
    p: &Person<'_>,
    folders: &[ScopeId],
    items: &[Ending],
    today: i64,
) -> Result<(), MailError> {
    let Ok(actor) = p.account.parse::<AccountId>() else {
        return Ok(());
    };
    let ctx = match repo::open_tenant_context(tx, p.tenant, actor).await {
        Ok(ctx) => ctx,
        Err(RepoError::NotAMember) => return Ok(()),
        Err(RepoError::Db(e)) => return Err(e.into()),
        Err(_) => return Err(MailError::Corrupt("membership")),
    };
    if repo::account_disabled(tx, p.account).await? != Some(false) {
        return Ok(());
    }
    let auth = Authority {
        ring: p.ring,
        ctx: &ctx,
        tenant_key: p.tenant_key,
        watch: p.watch,
    };
    let week_end = date_of(today + WEEK);
    // All the folders in one walk: asked one at a time, every ask verified the whole of the
    // organisation's authority again.
    let may_draw = crate::grants::holding(tx, &auth, folders, Capability::Draw).await?;
    let (mut month, mut week, mut news) = (0, 0, false);
    for item in items {
        if !may_draw.contains(&item.scope) {
            continue;
        }
        month += 1;
        week += usize::from(item.end <= week_end);
        news |= item.news;
    }
    if news {
        let organisation = p.tenant.to_string();
        notices::send(
            tx,
            p.ring,
            &Notice::warranty(p.account, &organisation, month, week),
        )
        .await?;
    }
    Ok(())
}
