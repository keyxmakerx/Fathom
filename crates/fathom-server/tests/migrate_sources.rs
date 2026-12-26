//! Migration 0312 on a database that already holds monitoring sources as an older build left them
//! (director's check, #586): every old source ends up removed, nothing fails, and the trigger then
//! refuses putting one back in use.

mod support;

use fathom_server::{ids::new_ulid, migrate};

/// (in use, all) sources of the organisation.
async fn live(su: &tokio_postgres::Client, org: &str) -> (i64, i64) {
    let r = su
        .query_one(
            "SELECT count(*) FILTER (WHERE removed_at IS NULL), count(*) \
               FROM device_read_sources WHERE organisation_id = $1",
            &[&org],
        )
        .await
        .unwrap();
    (r.get(0), r.get(1))
}

#[tokio::test]
async fn migration_0312_retires_the_sources_an_older_build_left_and_a_removed_one_stays_removed() {
    let (mut owner, su) = support::isolated_unmigrated("sources_retire").await;
    migrate::run_through(&mut owner, 310)
        .await
        .expect("the migrations up to 0310");
    assert!(su
        .query_opt("SELECT 1 FROM _fathom_migrations WHERE version = 312", &[])
        .await
        .unwrap()
        .is_none());

    // An organisation and an account, then two sources in the old shape (a 26-character login):
    // one in use and one already removed.
    let (org, acct) = (new_ulid().to_string(), new_ulid().to_string());
    su.execute(
        "INSERT INTO organisations (id, display_name) VALUES ($1, 'Old')",
        &[&org],
    )
    .await
    .expect("an organisation");
    su.execute(
        "INSERT INTO principals (id, kind) VALUES ($1, 'steward')",
        &[&acct],
    )
    .await
    .expect("a principal");
    su.execute(
        "INSERT INTO accounts (id, email, display_name) VALUES ($1, 'old@example.org', 'Old')",
        &[&acct],
    )
    .await
    .expect("an account");
    let login = new_ulid().to_string();
    for removed in [false, true] {
        su.execute(
            "INSERT INTO device_read_sources (organisation_id, id, system, name, address, port, \
                 path, login, added_by, removed_by, removed_at) \
             VALUES ($1, $2, 'zabbix', 'Zabbix', '10.20.1.5', 443, '/zabbix/api_jsonrpc.php', \
                 $3, $4, CASE WHEN $5 THEN $4 END, CASE WHEN $5 THEN now() END)",
            &[&org, &new_ulid().to_string(), &login, &acct, &removed],
        )
        .await
        .expect("an old-shape source");
    }
    assert_eq!(live(&su, &org).await, (1, 2));

    // 0312 runs on that database.
    let applied = migrate::run(&mut owner)
        .await
        .expect("0312 and every later one");
    assert!(applied >= 1);
    assert_eq!(
        live(&su, &org).await,
        (0, 2),
        "both end up removed, and none is lost"
    );

    // A removal stays: it cannot be cleared, by anyone.
    let back = su
        .execute(
            "UPDATE device_read_sources SET removed_at = NULL, removed_by = NULL \
              WHERE organisation_id = $1",
            &[&org],
        )
        .await;
    assert!(back.is_err(), "a removed source was put back in use");
    assert_eq!(live(&su, &org).await, (0, 2));

    // The new shape is there: a seal column, and a real vault login's id fits.
    su.execute(
        "INSERT INTO device_read_sources (organisation_id, id, system, name, address, port, path, \
             login, added_by, row_seal) \
         VALUES ($1, $2, 'zabbix', 'New', '10.20.1.6', 443, '/z', $3, $4, $5)",
        &[
            &org,
            &new_ulid().to_string(),
            &format!("cred_{}", new_ulid()),
            &acct,
            &vec![7u8; 32],
        ],
    )
    .await
    .expect("a source with a cred_ login and a seal");
    assert_eq!(live(&su, &org).await, (1, 3));
}
