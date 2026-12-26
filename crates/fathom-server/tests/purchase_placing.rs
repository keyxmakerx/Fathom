//! Where received units go (ADR-0111 decision 7; migration 0321) against a real PostgreSQL:
//! claims, the check every design write runs, placing, offers to Unsorted and putting back.
//! Each name is the claim. Everything here is made up.
//!
//! The generated test runs many random sequences through the real write functions and holds
//! every write and every act to the rules. A failure prints its seed; set
//! `FATHOM_PLACING_SEED` to that number to run the one sequence again.

mod support;
#[macro_use]
mod purchase_support;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use deadpool_postgres::{Pool, Transaction};

use fathom_canon::Json;
use fathom_graph::{
    Actor, BatchId, Confidence, ElementId, Graph, NodeId, Op, Origin, ProvenanceId,
    ProvenanceRecord, Timestamp, UserId,
};
use fathom_server::audit::SpoolBounds;
use fathom_server::authority::{self, Capability};
use fathom_server::crypto::now_unix;
use fathom_server::designs::{self, AppliedChange, DesignError};
use fathom_server::grants::{self, Authority, EpochWatch, GrantRequest as FolderGrant};
use fathom_server::heads::HeadStore;
use fathom_server::ids::new_ulid;
use fathom_server::keys::KeyRing;
use fathom_server::purchase_grants::{self, Level};
use fathom_server::purchase_placing::Refused;
use fathom_server::purchase_slips::{self, Backorder, NewUnit, Receive, UnitEdit};
use fathom_server::purchase_units::{self, ClaimFrom, ClaimItem, NodeChoice, Where};
use fathom_server::purchases::{self, Header, LineText, Price, PurchaseError, Turn};
use fathom_server::repo::{self, AccountId, DesignId, ScopeId, ScopeKind};
use fathom_server::system_account::system_account;
use fathom_server::teams;
use fathom_server::unsorted::{self, Decision};

use purchase_support::*;

// ---------------------------------------------------------------------------
// The site
// ---------------------------------------------------------------------------

fn schema() -> i32 {
    fathom_ir::generated::ir_types::SCHEMA_VERSION
        .strip_prefix("0.")
        .and_then(|minor| minor.parse().ok())
        .expect("a schema number")
}

fn bounds() -> SpoolBounds {
    SpoolBounds {
        max_age: Duration::from_secs(10 * 365 * 24 * 3600),
        max_bytes: i64::MAX,
    }
}

/// An organisation with a Steward (who holds Edit), a receiver (Receive, and Draw on the
/// folder) and someone who only draws (Draw on the folder, nothing in Purchases).
struct Site {
    pool: Pool,
    ring: Arc<KeyRing>,
    org: Org,
    receiver: Person,
    drawer: Person,
    folder: ScopeId,
    supplier: String,
    heads: HeadStore,
    numbers: AtomicU64,
    /// The Draw grants of the receiver and the drawer in force, by account. Both also hold Read.
    draws: Mutex<BTreeMap<AccountId, (String, Vec<u8>)>>,
    /// One superuser connection, for reading the plain columns and for lapsing claims.
    su: tokio_postgres::Client,
}

/// A purchase with one line and the units received on it.
struct Stock {
    purchase: String,
    line: String,
    slip: String,
    units: Vec<String>,
}

/// What one write does to a design's graph.
#[derive(Clone, Debug, Default)]
struct Edit {
    add: Vec<String>,
    add_ended: Vec<String>,
    end: Vec<String>,
    revive: Vec<String>,
    reverses: Option<BatchId>,
}

impl Edit {
    fn add(node: &str) -> Self {
        Edit {
            add: vec![node.to_string()],
            ..Edit::default()
        }
    }

    fn end(node: &str) -> Self {
        Edit {
            end: vec![node.to_string()],
            ..Edit::default()
        }
    }

    fn revive(node: &str) -> Self {
        Edit {
            revive: vec![node.to_string()],
            ..Edit::default()
        }
    }

    fn is_empty(&self) -> bool {
        self.add.is_empty()
            && self.add_ended.is_empty()
            && self.end.is_empty()
            && self.revive.is_empty()
    }

    fn apply(&self, graph: &mut Graph, by: AccountId) {
        let actor = Actor::User(UserId(by.0));
        let at = Timestamp(now_unix() as u64 * 1000);
        graph
            .begin_batch(BatchId(new_ulid()), "purchase placing test")
            .unwrap();
        if let Some(reverses) = self.reverses {
            graph.set_batch_reverses(reverses).unwrap();
        }
        for raw in self.add.iter().chain(&self.add_ended) {
            let id = NodeId::parse(raw).unwrap();
            graph
                .insert_node(
                    id.kind,
                    id.ulid,
                    ProvenanceRecord {
                        id: ProvenanceId(new_ulid()),
                        origin: Origin::Hand,
                        asserted_at: at,
                        asserted_by: actor,
                        confidence: Confidence::Asserted,
                        supersedes: None,
                    },
                )
                .unwrap();
        }
        for raw in self.add_ended.iter().chain(&self.end) {
            let id = NodeId::parse(raw).unwrap();
            graph
                .tombstone(ElementId::Node(id), at, actor)
                .unwrap_or_else(|e| panic!("end {raw}: {e}"));
        }
        for raw in &self.revive {
            let id = NodeId::parse(raw).unwrap();
            graph
                .revive(ElementId::Node(id), at, actor)
                .unwrap_or_else(|e| panic!("revive {raw}: {e}"));
        }
        graph.end_batch().unwrap();
    }
}

/// The batch a graph last recorded, as the change document a client sends.
fn change_of(graph: &Graph) -> fathom_workspace::Change {
    let batch = graph.log().last().expect("a batch").clone();
    let mut ids: Vec<ProvenanceId> = batch
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::AddNode { prov, .. } => Some(*prov),
            _ => None,
        })
        .collect();
    ids.sort();
    ids.dedup();
    fathom_workspace::Change {
        provenance: ids
            .iter()
            .map(|id| graph.provenance(*id).expect("recorded").clone())
            .collect(),
        batch,
        values: Vec::new(),
    }
}

/// How a design is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// A change (`write_change_in_tx`): editing, undo, redo, a sort.
    Change,
    /// A change the server builds itself, stored as the system account.
    System,
    /// The whole design (`write_version_in_tx`): save, restore.
    Whole,
    /// `write_version`, the library's own.
    Library,
}

fn live(graph: &Graph, node: &str) -> bool {
    NodeId::parse(node)
        .ok()
        .and_then(|id| graph.node(id))
        .is_some_and(|n| n.absent_since.is_none())
}

fn holds_node(graph: &Graph, node: &str) -> bool {
    NodeId::parse(node)
        .ok()
        .and_then(|id| graph.node(id))
        .is_some()
}

/// A unit's plain columns.
#[derive(Clone, Debug, Default)]
struct Row {
    home: Option<String>,
    claim: Option<String>,
    claim_by: Option<String>,
    running: bool,
    offer: Option<String>,
    gone: bool,
}

/// A node id given out.
#[derive(Clone, Debug)]
struct Given {
    design: String,
    unit: String,
    claimed_by: String,
}

async fn superuser(sql: &str, params: &[&(dyn tokio_postgres::types::ToSql + Sync)]) -> u64 {
    support::superuser_client_on_test_database()
        .await
        .execute(sql, params)
        .await
        .expect("superuser statement")
}

impl Site {
    async fn new() -> Site {
        Site::with_stewards(1).await
    }

    async fn with_stewards(stewards: usize) -> Site {
        let pool = support::migrated_pool().await;
        let ring = ring();
        let org = an_org(&pool, &ring, stewards).await;
        let steward = org.stewards[0].account;
        let folder = repo::create_scope(
            &pool,
            org.id,
            steward,
            None,
            ScopeKind::Network,
            &unique("folder"),
        )
        .await
        .expect("a folder")
        .id;
        let receiver = a_member(&pool, &ring, &org, "receiver").await;
        let drawer = a_member(&pool, &ring, &org, "drawer").await;
        let supplier = run!(&pool, &ring, org.id, steward, |tx, auth| {
            purchases::create_supplier(&tx, &auth, "Made Up Drawer Supplies")
        })
        .expect("a supplier")
        .body
        .id;
        let site = Site {
            pool,
            ring,
            org,
            receiver,
            drawer,
            folder,
            supplier,
            heads: HeadStore::new(1, 64 * 1024 * 1024),
            numbers: AtomicU64::new(0),
            draws: Mutex::default(),
            su: support::superuser_client_on_test_database().await,
        };
        site.purchases_level(&site.receiver, &[Level::Receive])
            .await;
        for who in [&site.receiver, &site.drawer] {
            site.folder_grant(who, site.folder, Capability::Read, 30 * 24 * 3600)
                .await;
            site.allow_draw(who).await;
        }
        site
    }

    async fn allow_draw(&self, who: &Person) {
        let grant = self
            .folder_grant(who, self.folder, Capability::Draw, 30 * 24 * 3600)
            .await;
        self.draws.lock().unwrap().insert(who.account, grant);
    }

    /// The Steward's signed revocation of `who`'s Draw. They can still read.
    async fn end_draw(&self, who: &Person) {
        let grant = self.draws.lock().unwrap().remove(&who.account);
        self.revoke(&grant.expect("a Draw grant")).await;
    }

    fn may_draw(&self, who: AccountId) -> bool {
        who == self.steward() || self.draws.lock().unwrap().contains_key(&who)
    }

    fn steward(&self) -> AccountId {
        self.org.stewards[0].account
    }

    async fn purchases_level(&self, who: &Person, level: &[Level]) {
        give(
            &self.pool,
            &self.ring,
            &self.org,
            &self.org.stewards[0],
            &Give::person(who, level),
        )
        .await
        .expect("a purchase grant");
    }

    /// Answers the grant's id and the bytes signed, which a revocation names.
    async fn folder_grant(
        &self,
        who: &Person,
        scope: ScopeId,
        capability: Capability,
        secs: i64,
    ) -> (String, Vec<u8>) {
        let mut client = self.pool.get().await.unwrap();
        let (tx, ctx, tenant_key) =
            acting(&mut client, &self.ring, self.org.id, self.steward()).await;
        let watch = EpochWatch::new();
        let auth = Authority {
            ring: &self.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &watch,
        };
        let proposal = grants::propose_grant(
            &tx,
            &auth,
            &FolderGrant {
                scope: Some(scope),
                subject: who.account,
                capability,
                expires_at_unix: now_unix() + secs,
            },
        )
        .await
        .expect("proposed");
        let signature = self.org.stewards[0].key.sign(&proposal.bytes);
        let id = grants::sign_grant(&tx, &auth, &proposal, &signature)
            .await
            .expect("signed");
        tx.commit().await.unwrap();
        (id, proposal.bytes)
    }

    /// Steward of the site's folder alone. With two root Stewards it takes both: one signs and
    /// the other seconds, and until then it gives nothing.
    async fn folder_steward(&self, who: &Person) {
        let (grant, bytes) = self
            .folder_grant(who, self.folder, Capability::Steward, 30 * 24 * 3600)
            .await;
        let second = &self.org.stewards[1];
        let mut client = self.pool.get().await.unwrap();
        let (tx, ctx, tenant_key) =
            acting(&mut client, &self.ring, self.org.id, second.account).await;
        let watch = EpochWatch::new();
        let auth = Authority {
            ring: &self.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &watch,
        };
        let granter = authority::key_fingerprint(&self.org.stewards[0].key.public_key());
        let signature = second.key.sign(&authority::second_bytes(&bytes, &granter));
        grants::second_grant(&tx, &auth, &grant, &signature)
            .await
            .expect("seconded");
        tx.commit().await.unwrap();
        // It counts now, or a refusal below would prove nothing.
        run!(
            &self.pool,
            &self.ring,
            self.org.id,
            who.account,
            |tx, auth| {
                grants::authorise_account(&tx, &auth, Some(self.folder), Capability::Steward)
            }
        )
        .expect("a Steward of the folder");
    }

    /// The Steward's signed revocation of a folder grant: in force at once.
    async fn revoke(&self, (grant, bytes): &(String, Vec<u8>)) {
        let mut client = self.pool.get().await.unwrap();
        let (tx, ctx, tenant_key) =
            acting(&mut client, &self.ring, self.org.id, self.steward()).await;
        let watch = EpochWatch::new();
        let auth = Authority {
            ring: &self.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &watch,
        };
        let at = now_unix();
        let signature = self.org.stewards[0].key.sign(&authority::revoke_bytes(
            &self.org.id.to_string(),
            grant,
            bytes,
            at,
        ));
        let from = grants::revoke_grant(&tx, &auth, grant, &signature, at)
            .await
            .expect("revoked");
        assert_eq!(from, at, "at once");
        tx.commit().await.unwrap();
    }

    /// A design with an empty first version.
    async fn design_in(&self, folder: ScopeId, payload: &[u8]) -> DesignId {
        let id = run!(
            &self.pool,
            &self.ring,
            self.org.id,
            self.steward(),
            |tx, auth| {
                designs::create_design_with_first_version_in_tx(
                    &tx,
                    &auth,
                    folder,
                    payload,
                    schema(),
                    None,
                    &bounds(),
                )
            }
        )
        .expect("a design");
        id.0
    }

    async fn design(&self) -> DesignId {
        let empty = fathom_workspace::write_plain(&Graph::new()).unwrap();
        self.design_in(self.folder, &empty).await
    }

    async fn head_in(&self, folder: ScopeId, design: DesignId) -> (i64, Vec<u8>) {
        let out = run!(
            &self.pool,
            &self.ring,
            self.org.id,
            self.steward(),
            |tx, auth| {
                designs::read_version_in_tx(
                    &tx,
                    &auth,
                    Some(&self.heads),
                    design,
                    Some(folder),
                    None,
                )
            }
        )
        .expect("the head");
        (out.version, out.payload)
    }

    async fn head(&self, design: DesignId) -> (i64, Graph) {
        let (version, payload) = self.head_in(self.folder, design).await;
        (version, fathom_workspace::read_plain(&payload).unwrap())
    }

    /// Store `graph` (the head at `version` with one batch on it) in `tx`.
    #[allow(clippy::too_many_arguments)]
    async fn send(
        &self,
        tx: &Transaction<'_>,
        auth: &Authority<'_>,
        way: Way,
        folder: ScopeId,
        design: DesignId,
        version: i64,
        graph: &Graph,
    ) -> Result<(i64, Option<AppliedChange>), DesignError> {
        match way {
            Way::Change => designs::write_change_in_tx(
                tx,
                auth,
                &self.heads,
                design,
                Some(folder),
                &fathom_workspace::write_change(&change_of(graph)),
                schema(),
                version,
                true,
                &bounds(),
            )
            .await
            .map(|w| (w.version, w.applied)),
            Way::System => designs::write_system_change_in_tx(
                tx,
                auth,
                &self.heads,
                design,
                Some(folder),
                &change_of(graph),
                version,
                &bounds(),
            )
            .await
            .map(|w| (w.version, w.applied)),
            Way::Whole => designs::write_version_in_tx(
                tx,
                auth,
                design,
                Some(folder),
                &fathom_workspace::write_plain(graph).unwrap(),
                schema(),
                None,
                version,
                &bounds(),
            )
            .await
            .map(|v| (v, None)),
            Way::Library => unreachable!("write_version takes its own transaction"),
        }
    }

    /// Commit or roll back a write, and tell the head store.
    async fn settle(
        &self,
        tx: Transaction<'_>,
        design: DesignId,
        out: Result<(i64, Option<AppliedChange>), DesignError>,
    ) -> Result<(), DesignError> {
        match out {
            Ok((version, applied)) => {
                tx.commit().await.unwrap();
                if let Some(a) = applied {
                    self.heads
                        .commit(&design.to_string(), a.ticket, version, a.tip);
                }
                Ok(())
            }
            Err(e) => {
                tx.rollback().await.unwrap();
                Err(e)
            }
        }
    }

    /// A write already prepared, as `who`.
    async fn put(
        &self,
        who: AccountId,
        way: Way,
        folder: ScopeId,
        design: DesignId,
        version: i64,
        graph: &Graph,
    ) -> Result<(), DesignError> {
        if way == Way::Library {
            let payload = fathom_workspace::write_plain(graph).unwrap();
            return designs::write_version(
                &self.pool,
                &self.ring,
                self.org.id,
                who,
                design,
                &payload,
                schema(),
            )
            .await
            .map(|_| ());
        }
        let mut client = self.pool.get().await.unwrap();
        let (tx, ctx, tenant_key) = acting(&mut client, &self.ring, self.org.id, who).await;
        let watch = EpochWatch::new();
        let auth = Authority {
            ring: &self.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &watch,
        };
        let out = self
            .send(&tx, &auth, way, folder, design, version, graph)
            .await;
        self.settle(tx, design, out).await
    }

    /// The head with `edit` on it, ready to send.
    async fn prepare(
        &self,
        who: AccountId,
        way: Way,
        design: DesignId,
        edit: &Edit,
    ) -> (i64, Graph) {
        let (version, mut graph) = self.head(design).await;
        let writer = if way == Way::System {
            system_account()
        } else {
            who
        };
        edit.apply(&mut graph, writer);
        (version, graph)
    }

    async fn write(
        &self,
        who: AccountId,
        way: Way,
        design: DesignId,
        edit: &Edit,
    ) -> Result<(), DesignError> {
        let (version, graph) = self.prepare(who, way, design, edit).await;
        self.put(who, way, self.folder, design, version, &graph)
            .await
    }

    async fn stock(&self, units: usize) -> Stock {
        let steward = self.steward();
        let purchase = run!(&self.pool, &self.ring, self.org.id, steward, |tx, auth| {
            purchases::create(&tx, &auth, &self.supplier, &Header::default())
        })
        .expect("a purchase")
        .body
        .seen()
        .id
        .clone();
        let line = LineText {
            part: "MU-48P-4X".to_string(),
            quantity: 400,
            ..LineText::default()
        };
        let line = run!(&self.pool, &self.ring, self.org.id, steward, |tx, auth| {
            purchases::add_line(&tx, &auth, &purchase, 1, &line)
        })
        .expect("a line")
        .body
        .seen()
        .lines[0]
            .id
            .clone();
        let mut stock = Stock {
            purchase,
            line,
            slip: String::new(),
            units: Vec::new(),
        };
        self.receive(&mut stock, units).await;
        stock
    }

    async fn version_of(&self, purchase: &str) -> i64 {
        run!(
            &self.pool,
            &self.ring,
            self.org.id,
            self.steward(),
            |tx, auth| { purchases::read(&tx, &auth, purchase) }
        )
        .expect("the purchase")
        .body
        .seen()
        .version
    }

    /// Another slip with `units` units; `stock.slip` becomes it.
    async fn receive(&self, stock: &mut Stock, units: usize) {
        let n = self.numbers.fetch_add(1, Ordering::Relaxed);
        let receive = Receive {
            receive_id: new_ulid().to_string(),
            if_version: self.version_of(&stock.purchase).await,
            number: format!("PL{n:06}Q"),
            units: (0..units)
                .map(|i| NewUnit {
                    line: stock.line.clone(),
                    new_line: None,
                    serial: format!("ZZQ{n:06}X{i:02}"),
                })
                .collect(),
            ..Receive::default()
        };
        stock.slip = run!(
            &self.pool,
            &self.ring,
            self.org.id,
            self.steward(),
            |tx, auth| { purchase_slips::record(&tx, &auth, &stock.purchase, &receive) }
        )
        .expect("a slip")
        .body
        .slip;
        let detail = self
            .slip(self.steward(), &stock.purchase, &stock.slip)
            .await;
        stock
            .units
            .extend(detail.units.iter().map(|u| u.id.clone()));
    }

    async fn slip(&self, who: AccountId, purchase: &str, slip: &str) -> purchase_slips::SlipDetail {
        run!(&self.pool, &self.ring, self.org.id, who, |tx, auth| {
            purchase_slips::read(&tx, &auth, Some(&self.heads), purchase, slip)
        })
        .expect("the slip")
        .body
    }

    async fn claim(
        &self,
        who: AccountId,
        design: DesignId,
        from: ClaimFrom,
        kind: NodeChoice,
    ) -> Result<String, PurchaseError> {
        let items = [ClaimItem { from, kind }];
        run!(&self.pool, &self.ring, self.org.id, who, |tx, auth| {
            purchase_units::claim(&tx, &auth, design, &items)
        })
        .map(|mut claims| claims.remove(0).node)
    }

    async fn claim_unit(&self, who: AccountId, design: DesignId, unit: &str) -> String {
        self.claim(
            who,
            design,
            ClaimFrom::Unit(unit.to_string()),
            NodeChoice::StockItem,
        )
        .await
        .expect("claimed")
    }

    /// Claim `unit` and add its node to `design`, as the Steward.
    async fn placed(&self, design: DesignId, unit: &str) -> String {
        let node = self.claim_unit(self.steward(), design, unit).await;
        self.write(self.steward(), Way::Change, design, &Edit::add(&node))
            .await
            .expect("placed");
        node
    }

    async fn offer(
        &self,
        who: AccountId,
        design: DesignId,
        unit: &str,
    ) -> Result<String, PurchaseError> {
        let units = [unit.to_string()];
        run!(&self.pool, &self.ring, self.org.id, who, |tx, auth| {
            purchase_units::offer(&tx, &auth, design, &units)
        })
        .map(|mut a| a.body.remove(0).1)
    }

    async fn discard(
        &self,
        who: AccountId,
        design: DesignId,
        entry: &str,
    ) -> Result<(), PurchaseError> {
        run!(&self.pool, &self.ring, self.org.id, who, |tx, auth| {
            purchase_units::discard(&tx, &auth, design, entry)
        })
    }

    async fn take_back(
        &self,
        who: AccountId,
        stock: &Stock,
        unit: &str,
    ) -> Result<(), PurchaseError> {
        run!(&self.pool, &self.ring, self.org.id, who, |tx, auth| {
            purchase_units::take_back(&tx, &auth, &stock.purchase, unit)
        })
        .map(|_| ())
    }

    async fn put_back(
        &self,
        who: AccountId,
        purchase: &str,
        unit: &str,
    ) -> Result<(), PurchaseError> {
        run!(&self.pool, &self.ring, self.org.id, who, |tx, auth| {
            purchase_units::put_back(
                &tx,
                &auth,
                Some(&self.heads),
                purchase,
                unit,
                "Made up: taken out again",
            )
        })
        .map(|_| ())
    }

    async fn release(&self, who: AccountId, design: DesignId, node: &str) -> usize {
        let nodes = [node.to_string()];
        run!(&self.pool, &self.ring, self.org.id, who, |tx, auth| {
            purchase_units::release(&tx, &auth, design, &nodes)
        })
        .expect("release")
        .len()
    }

    async fn void_slip(&self, stock: &Stock, slip: &str) -> Result<(), PurchaseError> {
        let version = self.version_of(&stock.purchase).await;
        run!(
            &self.pool,
            &self.ring,
            self.org.id,
            self.steward(),
            |tx, auth| { purchase_slips::void(&tx, &auth, &stock.purchase, slip, version) }
        )
        .map(|_| ())
    }

    async fn void_purchase(&self, stock: &Stock) -> Result<(), PurchaseError> {
        let version = self.version_of(&stock.purchase).await;
        run!(
            &self.pool,
            &self.ring,
            self.org.id,
            self.steward(),
            |tx, auth| { purchases::turn(&tx, &auth, &stock.purchase, version, Turn::Void) }
        )
        .map(|_| ())
    }

    /// Correct `slip`: the unit `drop` away, and one more in its place.
    async fn correct(&self, stock: &Stock, slip: &str, drop: &str) -> Result<(), PurchaseError> {
        let version = self.version_of(&stock.purchase).await;
        let n = self.numbers.fetch_add(1, Ordering::Relaxed);
        let mut units: Vec<UnitEdit> = self
            .slip(self.steward(), &stock.purchase, slip)
            .await
            .units
            .into_iter()
            .filter(|u| u.id != drop)
            .map(|u| UnitEdit {
                id: Some(u.id),
                line: u.line,
                serial: u.serial,
            })
            .collect();
        units.push(UnitEdit {
            id: None,
            line: stock.line.clone(),
            serial: format!("ZZQ{n:06}C00"),
        });
        run!(
            &self.pool,
            &self.ring,
            self.org.id,
            self.steward(),
            |tx, auth| {
                purchase_slips::correct_units(
                    &tx,
                    &auth,
                    &stock.purchase,
                    slip,
                    version,
                    &units,
                    &[],
                )
            }
        )
        .map(|_| ())
    }

    async fn rows(&self, units: &[String]) -> BTreeMap<String, Row> {
        self.su
            .query(
                "SELECT u.id, u.home_node, u.claim_node, u.claim_by, \
                        coalesce(u.claim_until > clock_timestamp(), false), u.offer_entry_id, \
                        u.removed_at IS NOT NULL OR s.voided_at IS NOT NULL \
                            OR p.voided_at IS NOT NULL \
                   FROM purchase_units u \
                   JOIN purchase_slips s \
                     ON s.organisation_id = u.organisation_id AND s.id = u.slip_id \
                   JOIN purchases p \
                     ON p.organisation_id = u.organisation_id AND p.id = u.purchase_id \
                  WHERE u.id = ANY($1)",
                &[&units],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r.get(0),
                    Row {
                        home: r.get(1),
                        claim: r.get(2),
                        claim_by: r.get(3),
                        running: r.get(4),
                        offer: r.get(5),
                        gone: r.get(6),
                    },
                )
            })
            .collect()
    }

    async fn row(&self, unit: &str) -> Row {
        self.rows(&[unit.to_string()]).await.remove(unit).unwrap()
    }

    async fn given(&self, units: &[String]) -> BTreeMap<String, Given> {
        self.su
            .query(
                "SELECT node_id, design_id, unit_id, claimed_by FROM purchase_node_ids \
                  WHERE unit_id = ANY($1)",
                &[&units],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r.get(0),
                    Given {
                        design: r.get(1),
                        unit: r.get(2),
                        claimed_by: r.get(3),
                    },
                )
            })
            .collect()
    }

    /// The claim on `unit` ran out a minute ago.
    async fn lapse(&self, unit: &str) {
        self.su
            .execute(
                "UPDATE purchase_units SET claim_until = clock_timestamp() - interval '1 minute' \
                  WHERE id = $1 AND claim_node IS NOT NULL",
                &[&unit],
            )
            .await
            .expect("lapsed");
    }

    async fn entry_state(&self, entry: &str) -> String {
        self.su
            .query_one(
                "SELECT state FROM unsorted_entries WHERE id = $1",
                &[&entry],
            )
            .await
            .unwrap()
            .get(0)
    }
}

/// The items a write was refused for.
fn refused(out: Result<(), DesignError>) -> Vec<Refused> {
    match out {
        Err(DesignError::PlacingRefused(items)) => items,
        other => panic!("expected the write to be refused, got {other:?}"),
    }
}

fn refused_nodes(out: Result<(), DesignError>) -> BTreeSet<String> {
    refused(out).into_iter().map(|r| r.node).collect()
}

fn not_there<T: std::fmt::Debug>(answer: Result<T, PurchaseError>) {
    match answer {
        Err(PurchaseError::Authority(grants::AuthorityError::NotAuthorised)) => {}
        other => panic!("expected not authorised, got {other:?}"),
    }
}

/// Why each was refused a claim or an offer.
fn why<T: std::fmt::Debug>(answer: Result<T, PurchaseError>) -> Vec<&'static str> {
    match answer {
        Err(PurchaseError::Units(items)) => items.into_iter().map(|r| r.why).collect(),
        other => panic!("expected units refused, got {other:?}"),
    }
}

fn state<T: std::fmt::Debug>(answer: Result<T, PurchaseError>, words: &str) {
    match answer {
        Err(PurchaseError::State(why)) => assert!(why.contains(words), "{why}"),
        other => panic!("expected a refusal ({words}), got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// The generated test
// ---------------------------------------------------------------------------

/// splitmix64.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn pick<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len())]
    }
}

/// Prints the seed and the steps when the sequence panics.
struct Trace {
    seed: u64,
    steps: Vec<String>,
}

impl Drop for Trace {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("FATHOM_PLACING_SEED={}", self.seed);
            for (i, step) in self.steps.iter().enumerate() {
                eprintln!("{i:3} {step}");
            }
        }
    }
}

#[derive(Default)]
struct Tally {
    sequences: u64,
    steps: u64,
    writes: u64,
    writes_refused: u64,
    placings: u64,
    sorts: u64,
    copies: u64,
    offers: u64,
    put_backs: u64,
    voids: u64,
    purchase_voids: u64,
    corrections: u64,
    draws_ended: u64,
    writes_without_draw: u64,
    claims: u64,
    discards: u64,
    take_backs: u64,
    restores: u64,
}

struct Seq<'a> {
    site: &'a Site,
    rng: Rng,
    stock: Stock,
    /// A, B, and once made, a copy of A.
    designs: Vec<DesignId>,
    /// Each design's head as last stored: only the writes here change them.
    heads: Vec<(i64, Vec<u8>)>,
    /// The given ids the copy held when it was made.
    copied: BTreeSet<String>,
    /// Each design's stored versions, and the edits an undo and a redo would take.
    history: Vec<Vec<Vec<u8>>>,
    undo: Vec<Vec<Edit>>,
    redo: Vec<Vec<Edit>>,
    /// Every entry an offer made, with its design.
    entries: Vec<(DesignId, String)>,
    slips: Vec<String>,
    receiver_holds: bool,
}

impl Seq<'_> {
    fn who(&mut self) -> AccountId {
        match self.rng.below(10) {
            0..=4 => self.site.steward(),
            5..=7 => self.site.receiver.account,
            _ => self.site.drawer.account,
        }
    }

    fn may_receive(&self, who: AccountId) -> bool {
        who == self.site.steward() || (who == self.site.receiver.account && self.receiver_holds)
    }

    fn may_edit(&self, who: AccountId) -> bool {
        who == self.site.steward()
    }

    fn graph(&self, design: usize) -> Graph {
        fathom_workspace::read_plain(&self.heads[design].1).unwrap()
    }

    /// The head with `edit` on it, ready to send.
    fn prepare(&self, who: AccountId, way: Way, design: usize, edit: &Edit) -> (i64, Graph) {
        let mut graph = self.graph(design);
        let writer = if way == Way::System {
            system_account()
        } else {
            who
        };
        edit.apply(&mut graph, writer);
        (self.heads[design].0, graph)
    }

    async fn reread(&mut self, design: usize) {
        self.heads[design] = self
            .site
            .head_in(self.site.folder, self.designs[design])
            .await;
    }

    /// The rules of 7.3, said again here: which of the given ids this write may not add.
    async fn must_refuse(
        &self,
        writer: AccountId,
        design: DesignId,
        before: &Graph,
        after: &Graph,
    ) -> BTreeSet<String> {
        let given = self.site.given(&self.stock.units).await;
        let rows = self.site.rows(&self.stock.units).await;
        let mut out = BTreeSet::new();
        for node in after.nodes() {
            let was = before.node(node.id);
            let arrives = match was {
                None => true,
                Some(w) => w.absent_since.is_some() && node.absent_since.is_none(),
            };
            if !arrives {
                continue;
            }
            let id = node.id.to_string();
            let Some(info) = given.get(&id) else { continue };
            let allowed = if info.design != design.to_string() {
                was.is_some()
            } else {
                let unit = &rows[&info.unit];
                unit.home.as_ref() == Some(&id)
                    || (unit.claim.as_ref() == Some(&id)
                        && unit.running
                        && unit.claim_by == Some(writer.to_string())
                        && unit.home.is_none()
                        && !unit.gone
                        && (unit.offer.is_some() || self.may_receive(writer)))
            };
            if !allowed {
                out.insert(id);
            }
        }
        out
    }

    /// Send a prepared write and hold the answer to the rules.
    async fn checked_write(
        &mut self,
        tally: &mut Tally,
        writer: AccountId,
        way: Way,
        design: usize,
        version: i64,
        graph: Graph,
    ) -> bool {
        let id = self.designs[design];
        if !self.site.may_draw(writer) {
            let homes = self.homes().await;
            let out = self
                .site
                .put(writer, way, self.site.folder, id, version, &graph)
                .await;
            assert!(
                matches!(out, Err(DesignError::Authority(_))),
                "a write without Draw: {out:?}"
            );
            assert_eq!(homes, self.homes().await, "it placed something");
            tally.writes_without_draw += 1;
            return false;
        }
        let before = self.graph(design);
        let expected = self.must_refuse(writer, id, &before, &graph).await;
        let homes = self.homes().await;
        let offered = self.offered().await;
        let out = self
            .site
            .put(writer, way, self.site.folder, id, version, &graph)
            .await;
        if expected.is_empty() {
            out.unwrap_or_else(|e| panic!("the write should be stored: {e:?}"));
            tally.writes += 1;
            for (unit, _) in self.homes().await.difference(&homes) {
                tally.placings += 1;
                tally.sorts += u64::from(offered.contains(unit));
            }
            self.reread(design).await;
            self.history[design].push(self.heads[design].1.clone());
            true
        } else {
            assert_eq!(refused_nodes(out), expected, "the items refused");
            tally.writes_refused += 1;
            assert_eq!(
                homes,
                self.homes().await,
                "a refused write placed something"
            );
            false
        }
    }

    /// What `of` takes from each unit, in the slips' order, so a seed picks the same again.
    async fn picked(&self, of: impl Fn(&str, &Row) -> Option<String>) -> Vec<String> {
        let rows = self.site.rows(&self.stock.units).await;
        self.stock
            .units
            .iter()
            .filter_map(|u| of(u, &rows[u]))
            .collect()
    }

    async fn offered(&self) -> BTreeSet<String> {
        self.picked(|u, r| r.offer.as_ref().map(|_| u.to_string()))
            .await
            .into_iter()
            .collect()
    }

    async fn homes(&self) -> BTreeSet<(String, String)> {
        self.site
            .rows(&self.stock.units)
            .await
            .into_iter()
            .filter_map(|(u, r)| r.home.map(|h| (u, h)))
            .collect()
    }

    /// Write `edit` if anything is in it; remember it for undo.
    async fn edit(
        &mut self,
        tally: &mut Tally,
        writer: AccountId,
        design: usize,
        edit: Edit,
    ) -> bool {
        if edit.is_empty() {
            return false;
        }
        let way = if self.rng.one_in(3) {
            Way::Whole
        } else {
            Way::Change
        };
        let (version, graph) = self.prepare(writer, way, design, &edit);
        let stored = self
            .checked_write(tally, writer, way, design, version, graph)
            .await;
        if stored {
            self.undo[design].push(edit);
            self.redo[design].clear();
        }
        stored
    }

    /// The parts of `edit` that can be done to the design now, or of its reverse.
    fn applicable(&self, design: usize, edit: &Edit, reverse: bool) -> Edit {
        let graph = self.graph(design);
        let ended = |n: &&String| holds_node(&graph, n) && !live(&graph, n);
        let alive = |n: &&String| live(&graph, n);
        let pick = |of: &[String], f: &dyn Fn(&&String) -> bool| {
            of.iter().filter(f).cloned().collect::<Vec<_>>()
        };
        if reverse {
            let mut end = pick(&edit.add, &alive);
            end.extend(pick(&edit.revive, &alive));
            Edit {
                end,
                revive: pick(&edit.end, &ended),
                ..Edit::default()
            }
        } else {
            let mut revive = pick(&edit.add, &ended);
            revive.extend(pick(&edit.revive, &ended));
            // A restore may have left the design without it: a redo adds it again.
            let add = edit
                .add
                .iter()
                .filter(|n| !holds_node(&graph, n))
                .cloned()
                .collect();
            Edit {
                add,
                revive,
                end: pick(&edit.end, &alive),
                ..Edit::default()
            }
        }
    }

    async fn step(&mut self, tally: &mut Tally, trace: &mut Trace) {
        let at = self.rng.below(self.stock.units.len());
        let unit = self.stock.units[at].clone();
        let row = self.site.row(&unit).await;
        let design = self.rng.below(self.designs.len());
        let who = self.who();
        let roll = self.rng.below(107);
        match roll {
            // Claim, for a unit or through an entry.
            0..=19 => {
                let entry = (!self.entries.is_empty() && self.rng.one_in(2))
                    .then(|| self.rng.pick(&self.entries).clone());
                let kind = *self.rng.pick(&[NodeChoice::StockItem, NodeChoice::Chassis]);
                let (design, from, expected) = match &entry {
                    Some((design, entry)) => {
                        let named = self
                            .site
                            .rows(&self.stock.units)
                            .await
                            .into_values()
                            .find(|r| r.offer.as_ref() == Some(entry));
                        let ok = named.is_some_and(|r| !r.gone && r.home.is_none() && !r.running);
                        (*design, ClaimFrom::Entry(entry.clone()), ok)
                    }
                    None => {
                        let ok = !row.gone
                            && row.home.is_none()
                            && !row.running
                            && row.offer.is_none()
                            && self.may_receive(who);
                        (self.designs[design], ClaimFrom::Unit(unit.clone()), ok)
                    }
                };
                let out = self.site.claim(who, design, from.clone(), kind).await;
                trace
                    .steps
                    .push(format!("claim {from:?} in {design} as {who}: {out:?}"));
                let expected = expected && self.site.may_draw(who);
                assert_eq!(out.is_ok(), expected, "claim");
                if let Err(e) = &out {
                    expected_kind(e);
                }
                tally.claims += u64::from(out.is_ok());
            }
            // Place (or a late write) with any id given out.
            20..=44 => {
                let given = self.site.given(&self.stock.units).await;
                if given.is_empty() {
                    return;
                }
                let claimed = self.picked(|_, r| r.claim.clone()).await;
                let node = if !claimed.is_empty() && !self.rng.one_in(4) {
                    self.rng.pick(&claimed).clone()
                } else if self.rng.one_in(8) {
                    format!("stock-item:{}", new_ulid())
                } else {
                    let all: Vec<&String> = given.keys().collect();
                    (*self.rng.pick(&all)).clone()
                };
                let info = given.get(&node);
                let target = match info {
                    Some(g) if !self.rng.one_in(8) => self
                        .designs
                        .iter()
                        .position(|d| d.to_string() == g.design)
                        .expect("claimed for one of them"),
                    _ => design,
                };
                let writer = match info {
                    Some(g) if !self.rng.one_in(6) => g.claimed_by.parse().expect("an account"),
                    _ => who,
                };
                let graph = self.graph(target);
                let edit = if !holds_node(&graph, &node) {
                    if self.rng.one_in(10) {
                        Edit {
                            add_ended: vec![node.clone()],
                            ..Edit::default()
                        }
                    } else {
                        Edit::add(&node)
                    }
                } else if !live(&graph, &node) {
                    Edit::revive(&node)
                } else {
                    Edit::end(&node)
                };
                trace
                    .steps
                    .push(format!("write {edit:?} to design {target} as {writer}"));
                self.edit(tally, writer, target, edit).await;
            }
            45..=53 => {
                let Some(last) = self.undo[design].pop() else {
                    return;
                };
                let edit = self.applicable(design, &last, true);
                trace.steps.push(format!("undo in {design}: {edit:?}"));
                if edit.is_empty() {
                    return;
                }
                let (version, graph) = self.prepare(who, Way::Change, design, &edit);
                if self
                    .checked_write(tally, who, Way::Change, design, version, graph)
                    .await
                {
                    self.redo[design].push(last);
                }
            }
            54..=60 => {
                let Some(last) = self.redo[design].pop() else {
                    return;
                };
                let edit = self.applicable(design, &last, false);
                trace.steps.push(format!("redo in {design}: {edit:?}"));
                if edit.is_empty() {
                    return;
                }
                let (version, graph) = self.prepare(who, Way::Change, design, &edit);
                if self
                    .checked_write(tally, who, Way::Change, design, version, graph)
                    .await
                {
                    self.undo[design].push(last);
                }
            }
            // Fit: the node ends and another, never given out, takes its place.
            61..=65 => {
                let graph = self.graph(design);
                let fitted: Vec<String> = self
                    .site
                    .given(&self.stock.units)
                    .await
                    .into_keys()
                    .filter(|n| live(&graph, n))
                    .collect();
                if fitted.is_empty() {
                    return;
                }
                let node = self.rng.pick(&fitted).clone();
                let edit = Edit {
                    add: vec![format!("chassis:{}", new_ulid())],
                    end: vec![node],
                    ..Edit::default()
                };
                trace.steps.push(format!("fit in {design}: {edit:?}"));
                self.edit(tally, who, design, edit).await;
            }
            // Restore a version: a whole save of an older one.
            66..=71 => {
                if self.history[design].is_empty() {
                    return;
                }
                let payload = self.rng.pick(&self.history[design]).clone();
                let graph = fathom_workspace::read_plain(&payload).unwrap();
                let version = self.heads[design].0;
                trace
                    .steps
                    .push(format!("restore an old version of {design} as {who}"));
                if self
                    .checked_write(tally, who, Way::Whole, design, version, graph)
                    .await
                {
                    tally.restores += 1;
                    self.undo[design].clear();
                    self.redo[design].clear();
                }
            }
            72..=78 => {
                trace.steps.push(format!("lapse {unit}"));
                self.site.lapse(&unit).await;
            }
            79..=84 => {
                let expected = self.may_receive(who)
                    && !row.gone
                    && row.home.is_none()
                    && !row.running
                    && row.offer.is_none();
                let out = self.site.offer(who, self.designs[design], &unit).await;
                trace
                    .steps
                    .push(format!("offer {unit} to {design} as {who}: {out:?}"));
                assert_eq!(out.is_ok(), expected, "offer");
                match out {
                    Ok(entry) => {
                        tally.offers += 1;
                        self.entries.push((self.designs[design], entry));
                    }
                    Err(e) => expected_kind(&e),
                }
            }
            // Discard an entry, or try the older sorting route on it.
            85..=87 => {
                if self.entries.is_empty() {
                    return;
                }
                let (design, entry) = self.rng.pick(&self.entries).clone();
                let waiting = self.site.entry_state(&entry).await == "waiting";
                if self.rng.one_in(4) {
                    let items = [(entry.clone(), 1, format!("stock-item:{}", new_ulid()))];
                    let out = run!(
                        &self.site.pool,
                        &self.site.ring,
                        self.site.org.id,
                        who,
                        |tx, auth| { unsorted::decide(&tx, &auth, design, Decision::Sort(&items)) }
                    );
                    trace
                        .steps
                        .push(format!("old sort of {entry}: {}", out.is_ok()));
                    assert!(
                        matches!(out, Err(DesignError::NoSuchUnsorted))
                            || (!self.site.may_draw(who)
                                && matches!(out, Err(DesignError::Authority(_)))),
                        "the older route took an entry made from a unit: {out:?}"
                    );
                    return;
                }
                let held = self
                    .site
                    .rows(&self.stock.units)
                    .await
                    .into_values()
                    .find(|r| r.offer.as_ref() == Some(&entry));
                let expected = waiting
                    && self.site.may_draw(who)
                    && held.is_none_or(|r| !r.running || r.claim_by == Some(who.to_string()));
                let out = self.site.discard(who, design, &entry).await;
                trace
                    .steps
                    .push(format!("discard {entry} as {who}: {out:?}"));
                assert_eq!(out.is_ok(), expected, "discard");
                if let Err(e) = &out {
                    expected_kind(e);
                }
                tally.discards += u64::from(out.is_ok());
            }
            88..=89 => {
                // Go for an offered unit, when there is one.
                let offered = self
                    .picked(|u, r| r.offer.as_ref().map(|_| u.to_string()))
                    .await;
                let unit = if !offered.is_empty() && !self.rng.one_in(3) {
                    self.rng.pick(&offered).clone()
                } else {
                    unit
                };
                let row = self.site.row(&unit).await;
                let expected = self.may_edit(who) && row.offer.is_some();
                let out = self.site.take_back(who, &self.stock, &unit).await;
                trace
                    .steps
                    .push(format!("take back {unit} as {who}: {out:?}"));
                assert_eq!(out.is_ok(), expected, "take back");
                if let Err(e) = &out {
                    expected_kind(e);
                }
                tally.take_backs += u64::from(out.is_ok());
            }
            90..=95 => {
                // Go for a unit whose node is out, when there is one.
                let rows = self.site.rows(&self.stock.units).await;
                let mut out_of_design = Vec::new();
                for u in &self.stock.units {
                    let Some(home) = &rows[u].home else { continue };
                    let given = self.site.given(std::slice::from_ref(u)).await;
                    let d = self
                        .designs
                        .iter()
                        .position(|d| d.to_string() == given[home].design)
                        .unwrap();
                    if !live(&self.graph(d), home) {
                        out_of_design.push(u.clone());
                    }
                }
                let unit = if !out_of_design.is_empty() && !self.rng.one_in(3) {
                    self.rng.pick(&out_of_design).clone()
                } else {
                    unit
                };
                let row = &rows[&unit];
                let expected = match &row.home {
                    None => false,
                    Some(home) => {
                        let given = self.site.given(std::slice::from_ref(&unit)).await;
                        let placer = given[home].claimed_by == who.to_string();
                        out_of_design.contains(&unit)
                            && (self.may_edit(who) || (self.may_receive(who) && placer))
                    }
                };
                let out = self.site.put_back(who, &self.stock.purchase, &unit).await;
                trace
                    .steps
                    .push(format!("put back {unit} as {who}: {out:?}"));
                assert_eq!(out.is_ok(), expected, "put back");
                if let Err(e) = &out {
                    expected_kind(e);
                }
                tally.put_backs += u64::from(out.is_ok());
            }
            96 => {
                let Some(node) = row.claim.clone() else {
                    return;
                };
                let info = self.site.given(std::slice::from_ref(&unit)).await;
                let design = info[&node].design.parse().unwrap();
                let mine = row.claim_by == Some(who.to_string());
                let released = self.site.release(who, design, &node).await;
                trace
                    .steps
                    .push(format!("release {node} as {who}: {released}"));
                assert_eq!(released, usize::from(mine), "release");
            }
            97 => {
                let slip = self.rng.pick(&self.slips).clone();
                if self.rng.one_in(4) {
                    return;
                }
                let detail = self
                    .site
                    .slip(self.site.steward(), &self.stock.purchase, &slip)
                    .await;
                let held = detail
                    .units
                    .iter()
                    .any(|u| matches!(u.place.state, Where::Placed | Where::Gone));
                let voided = self.site.row(&detail.units[0].id).await.gone;
                let out = self.site.void_slip(&self.stock, &slip).await;
                trace.steps.push(format!("void {slip}: {out:?}"));
                assert_eq!(out.is_ok(), !held && !voided, "void");
                if out.is_ok() {
                    tally.voids += 1;
                    self.site.receive(&mut self.stock, 2).await;
                    self.slips.push(self.stock.slip.clone());
                }
            }
            98 => {
                self.receiver_holds = !self.receiver_holds;
                let level: &[Level] = if self.receiver_holds {
                    &[Level::Receive]
                } else {
                    &[]
                };
                trace
                    .steps
                    .push(format!("receiver holds Receive: {}", self.receiver_holds));
                self.site.purchases_level(&self.site.receiver, level).await;
            }
            // Correct a slip: one unit away, another in its place.
            99..=101 => {
                let slip = self.rng.pick(&self.slips).clone();
                let detail = self
                    .site
                    .slip(self.site.steward(), &self.stock.purchase, &slip)
                    .await;
                let ids: Vec<String> = detail.units.iter().map(|u| u.id.clone()).collect();
                let away = self.rng.pick(&ids).clone();
                let rows = self.site.rows(&ids).await;
                // A slip whose unit is placed, offered or being claimed stays as it is.
                let expected = rows
                    .values()
                    .all(|r| !r.gone && r.home.is_none() && r.offer.is_none() && !r.running);
                let out = self.site.correct(&self.stock, &slip, &away).await;
                trace
                    .steps
                    .push(format!("correct {away} off {slip}: {out:?}"));
                assert_eq!(out.is_ok(), expected, "correct");
                match out {
                    Ok(()) => {
                        tally.corrections += 1;
                        let now = self
                            .site
                            .slip(self.site.steward(), &self.stock.purchase, &slip)
                            .await;
                        let new = now.units.into_iter().map(|u| u.id);
                        self.stock.units.extend(new.filter(|id| !ids.contains(id)));
                        assert!(self.site.row(&away).await.gone);
                    }
                    Err(e) => expected_kind(&e),
                }
            }
            // End or give back someone's Draw.
            102..=104 => {
                let who = if self.rng.one_in(2) {
                    &self.site.receiver
                } else {
                    &self.site.drawer
                };
                let had = self.site.may_draw(who.account);
                trace
                    .steps
                    .push(format!("Draw of {}: {}", who.account, !had));
                if had {
                    self.site.end_draw(who).await;
                    tally.draws_ended += 1;
                } else {
                    self.site.allow_draw(who).await;
                }
            }
            // Void the whole purchase; another takes its place.
            105 => {
                let rows = self.site.rows(&self.stock.units).await;
                let expected = rows.values().all(|r| r.home.is_none());
                let out = self.site.void_purchase(&self.stock).await;
                trace.steps.push(format!("void the purchase: {out:?}"));
                assert_eq!(out.is_ok(), expected, "void the purchase");
                match out {
                    Ok(()) => {
                        tally.purchase_voids += 1;
                        let rows = self.site.rows(&self.stock.units).await;
                        assert!(rows.values().all(|r| r.gone), "a unit outlived it");
                        let mut next = self.site.stock(3).await;
                        self.slips = vec![next.slip.clone()];
                        next.units.splice(0..0, self.stock.units.drain(..));
                        self.stock = next;
                    }
                    Err(e) => expected_kind(&e),
                }
            }
            // Copy design A.
            _ => {
                if self.designs.len() > 2 {
                    return;
                }
                let payload = self.heads[0].1.clone();
                let graph = self.graph(0);
                self.copied = self
                    .site
                    .given(&self.stock.units)
                    .await
                    .into_keys()
                    .filter(|n| holds_node(&graph, n))
                    .collect();
                let copy = self.site.design_in(self.site.folder, &payload).await;
                tally.copies += 1;
                trace.steps.push(format!("copy A as {copy}"));
                self.designs.push(copy);
                self.heads
                    .push(self.site.head_in(self.site.folder, copy).await);
                self.history.push(vec![payload]);
                self.undo.push(Vec::new());
                self.redo.push(Vec::new());
            }
        }
    }

    /// What must be true after every step.
    async fn invariants(&self) {
        let rows = self.site.rows(&self.stock.units).await;
        assert_eq!(rows.len(), self.stock.units.len(), "a unit was lost");
        let given = self.site.given(&self.stock.units).await;
        let graphs: Vec<Graph> = (0..self.designs.len()).map(|i| self.graph(i)).collect();
        // A live given node in the design it was claimed for is its unit's home, so at most one
        // per unit. A or B holds no other design's; the copy only those it was made with.
        for (i, graph) in graphs.iter().enumerate() {
            let here = self.designs[i].to_string();
            for (node, info) in &given {
                if info.design == here {
                    if live(graph, node) {
                        assert_eq!(
                            rows[&info.unit].home.as_ref(),
                            Some(node),
                            "{node} not home"
                        );
                    }
                } else if i < 2 {
                    assert!(
                        !holds_node(graph, node),
                        "{node} is in a design it never was in"
                    );
                } else if holds_node(graph, node) {
                    assert!(self.copied.contains(node), "{node} got into the copy");
                }
            }
        }
        let designs: Vec<String> = self.designs.iter().map(|d| d.to_string()).collect();
        let entries: BTreeMap<String, (String, String)> = self
            .site
            .su
            .query(
                "SELECT id, state, purchase_unit FROM unsorted_entries \
                  WHERE design_id = ANY($1) AND purchase_unit IS NOT NULL",
                &[&designs],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| (r.get(0), (r.get(1), r.get(2))))
            .collect();
        for (unit, row) in &rows {
            assert!(
                row.home.is_none() || (row.offer.is_none() && row.claim.is_none()),
                "{unit} has a home and an offer or a claim: {row:?}"
            );
            if row.gone {
                assert!(
                    row.home.is_none() && row.offer.is_none() && row.claim.is_none(),
                    "a voided slip's unit holds something: {row:?}"
                );
            }
            if let Some(entry) = &row.offer {
                assert_eq!(
                    entries.get(entry),
                    Some(&("waiting".to_string(), unit.clone())),
                    "{unit} is offered to an entry that is not there"
                );
            }
        }
        for (entry, (state, unit)) in &entries {
            if state == "waiting" {
                assert_eq!(
                    rows[unit].offer.as_ref(),
                    Some(entry),
                    "a waiting entry no unit names"
                );
            }
        }
    }

    /// No unit is lost: each one not voided can be brought back and claimed.
    async fn bring_every_unit_back(&mut self, tally: &mut Tally) {
        let steward = self.site.steward();
        for unit in self.stock.units.clone() {
            let row = self.site.row(&unit).await;
            if row.gone {
                continue;
            }
            if let Some(home) = &row.home {
                let info = self.site.given(std::slice::from_ref(&unit)).await;
                let at = self
                    .designs
                    .iter()
                    .position(|d| d.to_string() == info[home].design)
                    .unwrap();
                if live(&self.graph(at), home) {
                    self.site
                        .write(steward, Way::Change, self.designs[at], &Edit::end(home))
                        .await
                        .expect("taken out");
                    self.reread(at).await;
                }
                self.site
                    .put_back(steward, &self.stock.purchase, &unit)
                    .await
                    .expect("put back");
                tally.put_backs += 1;
            }
            if row.offer.is_some() {
                self.site
                    .take_back(steward, &self.stock, &unit)
                    .await
                    .expect("taken back");
            }
            self.site.lapse(&unit).await;
            self.site.claim_unit(steward, self.designs[0], &unit).await;
        }
    }
}

/// A refusal of an act is one of these, never a fault.
fn expected_kind(e: &PurchaseError) {
    assert!(
        matches!(
            e,
            PurchaseError::State(_)
                | PurchaseError::Units(_)
                | PurchaseError::Authority(grants::AuthorityError::NotAuthorised)
                | PurchaseError::Store(
                    DesignError::UnsortedConflict { .. } | DesignError::NoSuchUnsorted
                )
        ),
        "{e:?}"
    );
}

/// How many sequences run; `FATHOM_PLACING_SEQUENCES` asks for another number.
const SEQUENCES: u64 = 60;
const STEPS: usize = 40;

fn number_from(name: &str) -> Option<u64> {
    std::env::var(name).ok().map(|s| {
        s.parse()
            .unwrap_or_else(|_| panic!("{name} must be a number, not {s:?}"))
    })
}

/// One sequence from `seed`, on a purchase and designs of its own. Answers its steps.
async fn sequence(site: &Site, seed: u64, tally: &mut Tally) -> Vec<String> {
    let mut trace = Trace {
        seed,
        steps: Vec::new(),
    };
    let stock = site.stock(3).await;
    let designs = vec![site.design().await, site.design().await];
    let mut heads = Vec::new();
    for design in &designs {
        heads.push(site.head_in(site.folder, *design).await);
    }
    let mut seq = Seq {
        heads,
        site,
        rng: Rng(seed),
        slips: vec![stock.slip.clone()],
        stock,
        designs,
        copied: BTreeSet::new(),
        history: vec![Vec::new(), Vec::new()],
        undo: vec![Vec::new(), Vec::new()],
        redo: vec![Vec::new(), Vec::new()],
        entries: Vec::new(),
        receiver_holds: true,
    };
    for _ in 0..STEPS {
        seq.step(tally, &mut trace).await;
        seq.invariants().await;
        tally.steps += 1;
    }
    if !seq.receiver_holds {
        site.purchases_level(&site.receiver, &[Level::Receive])
            .await;
    }
    for who in [&site.receiver, &site.drawer] {
        if !site.may_draw(who.account) {
            site.allow_draw(who).await;
        }
    }
    seq.bring_every_unit_back(tally).await;
    // Once more against what is stored.
    for design in 0..seq.designs.len() {
        seq.reread(design).await;
    }
    seq.invariants().await;
    tally.sequences += 1;
    std::mem::take(&mut trace.steps)
}

#[tokio::test]
async fn random_orders_of_every_act_never_leave_a_unit_in_two_places_or_lose_one() {
    let only = number_from("FATHOM_PLACING_SEED");
    let sequences = number_from("FATHOM_PLACING_SEQUENCES").unwrap_or(SEQUENCES);
    let seeds: Vec<u64> = match only {
        Some(seed) => vec![seed],
        None => (1..=sequences).collect(),
    };
    let mut tally = Tally::default();
    let mut site = Site::new().await;
    for (n, seed) in seeds.iter().enumerate() {
        // A new organisation now and then, so grants and chains stay short.
        if n > 0 && n % 40 == 0 {
            site = Site::new().await;
        }
        sequence(&site, *seed, &mut tally).await;
        if tally.sequences % 20 == 0 {
            println!("{} sequences done", tally.sequences);
        }
    }
    println!(
        "sequences {} steps {} writes stored {} writes refused {} placings {} (from Unsorted {}) \
         claims {} offers {} discards {} take-backs {} put-backs {} restores {} voids {} copies {} \
         corrections {} purchase voids {} Draw ended {} writes without Draw {}",
        tally.sequences,
        tally.steps,
        tally.writes,
        tally.writes_refused,
        tally.placings,
        tally.sorts,
        tally.claims,
        tally.offers,
        tally.discards,
        tally.take_backs,
        tally.put_backs,
        tally.restores,
        tally.voids,
        tally.copies,
        tally.corrections,
        tally.purchase_voids,
        tally.draws_ended,
        tally.writes_without_draw,
    );
    if only.is_none() && sequences >= SEQUENCES {
        // The run is worth nothing if the sequences never get anywhere.
        for (what, count) in [
            ("placings", tally.placings),
            ("refused writes", tally.writes_refused),
            ("offers", tally.offers),
            ("discards", tally.discards),
            ("take-backs", tally.take_backs),
            ("put-backs", tally.put_backs),
            ("restores", tally.restores),
            ("voids", tally.voids),
            ("placings from Unsorted", tally.sorts),
            ("copies", tally.copies),
            ("corrections", tally.corrections),
            ("purchase voids", tally.purchase_voids),
            ("ends of Draw", tally.draws_ended),
            ("writes without Draw", tally.writes_without_draw),
        ] {
            assert!(count >= sequences / 30, "only {count} {what}");
        }
    }
}

/// `steps` with each id written as the place it first appears, since ids are made afresh.
fn without_ids(steps: &[String]) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    steps
        .iter()
        .map(|step| {
            let mut out = String::new();
            let mut word = String::new();
            for c in step.chars().chain(std::iter::once('\n')) {
                if c.is_ascii_alphanumeric() {
                    word.push(c);
                    continue;
                }
                if word.len() == 26 && fathom_id::Ulid::decode(&word).is_ok() {
                    let at = seen.iter().position(|s| *s == word).unwrap_or_else(|| {
                        seen.push(word.clone());
                        seen.len() - 1
                    });
                    out.push_str(&format!("#{at}"));
                } else {
                    out.push_str(&word);
                }
                word.clear();
                out.push(c);
            }
            out
        })
        .collect()
}

#[tokio::test]
async fn a_seed_run_alone_replays_the_steps_it_took_among_others() {
    let among = Site::new().await;
    let mut tally = Tally::default();
    let mut firsts = Vec::new();
    for seed in [5, 11, 7] {
        firsts.push(without_ids(&sequence(&among, seed, &mut tally).await));
    }
    // As `FATHOM_PLACING_SEED` runs one: a new organisation and nothing before it.
    let alone = Site::new().await;
    let again = without_ids(&sequence(&alone, 7, &mut tally).await);
    assert!(again.len() > STEPS / 2, "{again:#?}");
    assert_eq!(firsts[2], again);
}

// ---------------------------------------------------------------------------
// The named sequences
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_late_write_of_a_claim_that_lapsed_and_was_claimed_again_is_refused() {
    let site = Site::new().await;
    let stock = site.stock(1).await;
    let (a, steward, unit) = (site.design().await, site.steward(), stock.units[0].clone());
    let first = site.claim_unit(steward, a, &unit).await;
    site.lapse(&unit).await;
    let late = refused(
        site.write(steward, Way::Change, a, &Edit::add(&first))
            .await,
    );
    assert!(late[0].why.contains("run out"), "{late:?}");
    let second = site.claim_unit(steward, a, &unit).await;
    site.write(steward, Way::Change, a, &Edit::add(&second))
        .await
        .expect("placed");
    let late = refused(
        site.write(steward, Way::Change, a, &Edit::add(&first))
            .await,
    );
    assert_eq!(late[0].node, first);
    assert!(late[0].why.contains("once already"), "{late:?}");
    assert_eq!(site.row(&unit).await.home, Some(second.clone()));
    assert!(!holds_node(&site.head(a).await.1, &first));
}

#[tokio::test]
async fn offered_taken_back_placed_then_the_old_entry_discarded_changes_no_unit() {
    let site = Site::new().await;
    let stock = site.stock(2).await;
    let (a, steward, unit) = (site.design().await, site.steward(), stock.units[0].clone());
    let entry = site.offer(steward, a, &unit).await.expect("offered");
    site.take_back(steward, &stock, &unit)
        .await
        .expect("taken back");
    let node = site.placed(a, &unit).await;
    // Taking it back closed the entry, so there is nothing left to discard.
    assert!(matches!(
        site.discard(steward, a, &entry).await,
        Err(PurchaseError::Store(DesignError::UnsortedConflict { .. }))
    ));
    assert_eq!(site.row(&unit).await.home, Some(node));

    // An entry left waiting that its unit no longer names acts on no unit.
    let other = stock.units[1].clone();
    let stale = site.offer(steward, a, &other).await.expect("offered");
    superuser(
        "UPDATE purchase_units SET offer_entry_id = NULL WHERE id = $1",
        &[&other],
    )
    .await;
    not_there(
        site.claim(
            steward,
            a,
            ClaimFrom::Entry(stale.clone()),
            NodeChoice::StockItem,
        )
        .await,
    );
    let claimed = site.claim_unit(steward, a, &other).await;
    let listed = run!(&site.pool, &site.ring, site.org.id, steward, |tx, auth| {
        purchase_units::offers(&tx, &auth, a)
    })
    .unwrap();
    assert!(listed.iter().any(|o| o.entry == stale && o.stale));
    site.discard(steward, a, &stale).await.expect("discarded");
    assert_eq!(site.entry_state(&stale).await, "discarded");
    assert_eq!(site.row(&other).await.claim, Some(claimed));
}

#[tokio::test]
async fn a_node_put_back_is_never_added_again_by_redo_or_restore() {
    let site = Site::new().await;
    let stock = site.stock(1).await;
    let (a, steward, unit) = (site.design().await, site.steward(), stock.units[0].clone());
    let first = site.placed(a, &unit).await;
    let with_first = site.head_in(site.folder, a).await.1;
    state(
        site.put_back(steward, &stock.purchase, &unit).await,
        "still in the design",
    );
    site.write(steward, Way::Change, a, &Edit::end(&first))
        .await
        .expect("undone");
    // Undone is not waiting: it cannot be claimed again, and a redo is allowed.
    assert_eq!(
        why(site
            .claim(
                steward,
                a,
                ClaimFrom::Unit(unit.clone()),
                NodeChoice::StockItem
            )
            .await),
        ["it is placed already"]
    );
    site.write(steward, Way::Change, a, &Edit::revive(&first))
        .await
        .expect("redone");
    site.write(steward, Way::Change, a, &Edit::end(&first))
        .await
        .expect("undone again");
    site.put_back(steward, &stock.purchase, &unit)
        .await
        .expect("put back");
    let second = site.placed(a, &unit).await;

    let redo = refused_nodes(
        site.write(steward, Way::Change, a, &Edit::revive(&first))
            .await,
    );
    assert_eq!(redo, BTreeSet::from([first.clone()]));
    // A restore of the version that held the first node.
    let (version, _) = site.head(a).await;
    let old = fathom_workspace::read_plain(&with_first).unwrap();
    let restore = refused_nodes(
        site.put(steward, Way::Whole, site.folder, a, version, &old)
            .await,
    );
    assert_eq!(restore, BTreeSet::from([first.clone()]));
    let graph = site.head(a).await.1;
    assert!(live(&graph, &second) && !live(&graph, &first));
}

#[tokio::test]
async fn a_change_that_names_the_placing_batch_and_keeps_the_node_changes_nothing() {
    let site = Site::new().await;
    let stock = site.stock(1).await;
    let (a, steward, unit) = (site.design().await, site.steward(), stock.units[0].clone());
    let node = site.placed(a, &unit).await;
    let placing = site.head(a).await.1.log().last().expect("the batch").id;
    let other = format!("chassis:{}", new_ulid());
    let claims_to_undo = Edit {
        add: vec![other],
        reverses: Some(placing),
        ..Edit::default()
    };
    site.write(steward, Way::Change, a, &claims_to_undo)
        .await
        .expect("stored");
    assert_eq!(site.row(&unit).await.home, Some(node.clone()));
    assert!(live(&site.head(a).await.1, &node));
    state(
        site.put_back(steward, &stock.purchase, &unit).await,
        "still in the design",
    );
}

#[tokio::test]
async fn an_id_given_for_another_design_cannot_be_added_ended_and_revived_there() {
    let site = Site::new().await;
    let stock = site.stock(1).await;
    let (a, b, steward) = (site.design().await, site.design().await, site.steward());
    let node = site.claim_unit(steward, a, &stock.units[0]).await;
    let ended = Edit {
        add_ended: vec![node.clone()],
        ..Edit::default()
    };
    for way in [Way::Change, Way::Whole] {
        let out = refused(site.write(steward, way, b, &ended).await);
        assert!(out[0].why.contains("another design"), "{out:?}");
        let out = refused(site.write(steward, way, b, &Edit::add(&node)).await);
        assert_eq!(out[0].node, node);
    }
    assert!(!holds_node(&site.head(b).await.1, &node));
    assert_eq!(site.row(&stock.units[0]).await.home, None);
}

#[tokio::test]
async fn edits_in_a_copy_change_no_unit_and_came_from_answers_only_for_the_home() {
    let site = Site::new().await;
    let stock = site.stock(1).await;
    let (a, steward, unit) = (site.design().await, site.steward(), stock.units[0].clone());
    let node = site.placed(a, &unit).await;
    let payload = site.head_in(site.folder, a).await.1;
    let copy = site.design_in(site.folder, &payload).await;
    let before = site.row(&unit).await;
    // Delete and undo inside the copy.
    site.write(steward, Way::Change, copy, &Edit::end(&node))
        .await
        .expect("deleted in the copy");
    site.write(steward, Way::Change, copy, &Edit::revive(&node))
        .await
        .expect("undone in the copy");
    assert_eq!(site.row(&unit).await.home, before.home);

    let from = |design: DesignId, node: String| {
        let site = &site;
        async move {
            run!(&site.pool, &site.ring, site.org.id, steward, |tx, auth| {
                purchase_units::came_from(&tx, &auth, design, &node)
            })
            .unwrap()
            .body
        }
    };
    let home = from(a, node.clone()).await.expect("the home");
    assert_eq!(
        (home.unit.as_str(), home.supplier.as_str()),
        (unit.as_str(), "Made Up Drawer Supplies")
    );
    assert_eq!(from(copy, node.clone()).await, None);

    // The original's node ends; the copy's copy of it is no home.
    site.write(steward, Way::Change, a, &Edit::end(&node))
        .await
        .expect("ended");
    let detail = site.slip(steward, &stock.purchase, &stock.slip).await;
    assert_eq!(detail.units[0].place.state, Where::Gone);

    // A made-up id marks nothing.
    let made_up = format!("stock-item:{}", new_ulid());
    site.write(steward, Way::Change, a, &Edit::add(&made_up))
        .await
        .expect("an ordinary node");
    assert_eq!(site.row(&unit).await.home, Some(node));
    assert_eq!(from(a, made_up).await, None);
}

#[tokio::test]
async fn a_voided_or_corrected_away_unit_is_neither_claimed_nor_offered_and_a_fitted_one_holds_its_slip(
) {
    let site = Site::new().await;
    let mut stock = site.stock(2).await;
    let (a, steward) = (site.design().await, site.steward());
    let first_slip = stock.slip.clone();
    let (placed, corrected) = (stock.units[0].clone(), stock.units[1].clone());

    // Correct the second unit away.
    let version = site.version_of(&stock.purchase).await;
    let kept = [UnitEdit {
        id: Some(placed.clone()),
        line: stock.line.clone(),
        serial: String::new(),
    }];
    run!(&site.pool, &site.ring, site.org.id, steward, |tx, auth| {
        purchase_slips::correct_units(
            &tx,
            &auth,
            &stock.purchase,
            &first_slip,
            version,
            &kept,
            &[] as &[Backorder],
        )
    })
    .expect("corrected");

    // Fitted: the node has ended, the unit still has its home.
    let node = site.placed(a, &placed).await;
    let fit = Edit {
        add: vec![format!("chassis:{}", new_ulid())],
        end: vec![node],
        ..Edit::default()
    };
    site.write(steward, Way::Change, a, &fit)
        .await
        .expect("fitted");
    state(site.void_slip(&stock, &first_slip).await, "placed");

    site.receive(&mut stock, 1).await;
    let voided = stock.units[2].clone();
    let claim = site.claim_unit(steward, a, &voided).await;
    let slip = stock.slip.clone();
    site.void_slip(&stock, &slip).await.expect("voided");
    let late = refused(
        site.write(steward, Way::Change, a, &Edit::add(&claim))
            .await,
    );
    assert_eq!(late[0].node, claim);
    for unit in [&corrected, &voided] {
        assert_eq!(
            why(site
                .claim(
                    steward,
                    a,
                    ClaimFrom::Unit(unit.clone()),
                    NodeChoice::StockItem
                )
                .await),
            ["it is not there to place"]
        );
        assert_eq!(
            why(site.offer(steward, a, unit).await),
            ["it is not there to place"]
        );
    }

    // A voided purchase.
    let gone = site.stock(1).await;
    let version = site.version_of(&gone.purchase).await;
    run!(&site.pool, &site.ring, site.org.id, steward, |tx, auth| {
        purchases::turn(&tx, &auth, &gone.purchase, version, Turn::Void)
    })
    .expect("voided");
    assert_eq!(
        why(site
            .claim(
                steward,
                a,
                ClaimFrom::Unit(gone.units[0].clone()),
                NodeChoice::Chassis
            )
            .await),
        ["it is not there to place"]
    );
    assert_eq!(
        why(site.offer(steward, a, &gone.units[0]).await),
        ["it is not there to place"]
    );
}

#[tokio::test]
async fn a_refusal_names_every_item_it_refuses_and_the_rest_can_be_sent_without_them() {
    let site = Site::new().await;
    let stock = site.stock(3).await;
    let (a, steward) = (site.design().await, site.steward());
    let mut spent = Vec::new();
    for unit in &stock.units[..2] {
        let node = site.placed(a, unit).await;
        site.write(steward, Way::Change, a, &Edit::end(&node))
            .await
            .expect("ended");
        site.put_back(steward, &stock.purchase, unit)
            .await
            .expect("put back");
        spent.push(node);
    }
    let good = site.placed(a, &stock.units[2]).await;
    site.write(steward, Way::Change, a, &Edit::end(&good))
        .await
        .expect("ended");
    // One undo holding one good id and two spent ones.
    let mut undo = Edit {
        revive: spent.clone(),
        ..Edit::default()
    };
    undo.revive.push(good.clone());
    let out = refused_nodes(site.write(steward, Way::Change, a, &undo).await);
    assert_eq!(out, spent.iter().cloned().collect());
    assert!(!live(&site.head(a).await.1, &good), "all or nothing");
    site.write(steward, Way::Change, a, &Edit::revive(&good))
        .await
        .expect("the good one");
    assert!(live(&site.head(a).await.1, &good));
}

#[tokio::test]
async fn a_drawn_item_ends_and_the_unit_is_placed_in_one_change_and_one_undo_reverses_both() {
    let site = Site::new().await;
    let stock = site.stock(1).await;
    let (a, steward, unit) = (site.design().await, site.steward(), stock.units[0].clone());
    let drawn = format!("chassis:{}", new_ulid());
    site.write(steward, Way::Change, a, &Edit::add(&drawn))
        .await
        .expect("drawn as on order");
    let node = site
        .claim(
            steward,
            a,
            ClaimFrom::Unit(unit.clone()),
            NodeChoice::Chassis,
        )
        .await
        .expect("claimed");
    let arrive = Edit {
        add: vec![node.clone()],
        end: vec![drawn.clone()],
        ..Edit::default()
    };
    site.write(steward, Way::Change, a, &arrive)
        .await
        .expect("it arrived");
    assert_eq!(site.row(&unit).await.home, Some(node.clone()));
    let undo = Edit {
        revive: vec![drawn.clone()],
        end: vec![node.clone()],
        ..Edit::default()
    };
    site.write(steward, Way::Change, a, &undo)
        .await
        .expect("one undo");
    let graph = site.head(a).await.1;
    assert!(live(&graph, &drawn) && !live(&graph, &node));
    // And it can be redone.
    let redo = Edit {
        revive: vec![node.clone()],
        end: vec![drawn.clone()],
        ..Edit::default()
    };
    site.write(steward, Way::Change, a, &redo)
        .await
        .expect("redone");
    // Once the unit is put back, a redo cannot bring it, and so does not take the drawn item
    // away either: the refusal is of the whole write.
    site.write(steward, Way::Change, a, &undo)
        .await
        .expect("undone");
    site.put_back(steward, &stock.purchase, &unit)
        .await
        .expect("put back");
    let out = refused_nodes(site.write(steward, Way::Change, a, &redo).await);
    assert_eq!(out, BTreeSet::from([node.clone()]));
    let graph = site.head(a).await.1;
    assert!(live(&graph, &drawn) && !live(&graph, &node));
}

// ---------------------------------------------------------------------------
// Every write path
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_way_of_writing_an_existing_design_refuses_a_spent_id() {
    let site = Site::new().await;
    let stock = site.stock(1).await;
    let (a, steward, unit) = (site.design().await, site.steward(), stock.units[0].clone());
    let spent = site.placed(a, &unit).await;
    site.write(steward, Way::Change, a, &Edit::end(&spent))
        .await
        .expect("ended");
    site.put_back(steward, &stock.purchase, &unit)
        .await
        .expect("put back");

    for way in [Way::Change, Way::System, Way::Whole, Way::Library] {
        let (version, before) = site.head(a).await;
        let out = refused_nodes(site.write(steward, way, a, &Edit::revive(&spent)).await);
        assert_eq!(out, BTreeSet::from([spent.clone()]), "{way:?}");
        let (after, graph) = site.head(a).await;
        assert_eq!(after, version, "{way:?} stored a version");
        assert!(!live(&graph, &spent) && !live(&before, &spent));
    }

    // Over the wire: a change and a whole save.
    let addr = serve(&site.pool, Arc::clone(&site.ring)).await;
    let browser = sign_in(addr, &site.org.stewards[0]).await;
    let (version, graph) = site
        .prepare(steward, Way::Change, a, &Edit::revive(&spent))
        .await;
    let base = format!("/organisations/{}/designs/{a}", site.org.id);
    let mut change = (schema() as u32).to_le_bytes().to_vec();
    change.extend(fathom_workspace::write_change(&change_of(&graph)));
    let mut whole = (schema() as u32).to_le_bytes().to_vec();
    whole.extend(fathom_workspace::write_plain(&graph).unwrap());
    for (path, body) in [
        (format!("{base}/changes?after={version}"), change),
        (format!("{base}/versions?base={version}"), whole),
    ] {
        let (status, answer) = browser.call("POST", &path, &body).await;
        assert_eq!(
            status,
            "422",
            "{path}: {}",
            String::from_utf8_lossy(&answer)
        );
        let json = Json::parse_canonical(&answer).expect("json");
        assert_eq!(text_at(&json, &["refused", "0", "node"]), spent);
        assert!(!text_at(&json, &["refused", "0", "why"]).is_empty());
    }
    assert!(!live(&site.head(a).await.1, &spent));
}

// ---------------------------------------------------------------------------
// Races
// ---------------------------------------------------------------------------

/// A transaction as one person, held open beside a write.
macro_rules! begin {
    ($site:expr, $who:expr, $client:ident, $watch:ident, $ctx:ident, $key:ident, $tx:ident,
     $auth:ident) => {
        let mut $client = $site.pool.get().await.unwrap();
        let ($tx, $ctx, $key) = acting(&mut $client, &$site.ring, $site.org.id, $who).await;
        let $watch = EpochWatch::new();
        let $auth = Authority {
            ring: &$site.ring,
            ctx: &$ctx,
            tenant_key: &$key,
            watch: &$watch,
        };
    };
}

/// `held` has done its work and not committed. The write waits for it, then answers.
async fn write_behind(
    site: &Site,
    held: Transaction<'_>,
    who: AccountId,
    way: Way,
    design: DesignId,
    edit: &Edit,
) -> Result<(), DesignError> {
    let (version, graph) = site.prepare(who, way, design, edit).await;
    let watcher = support::superuser_client_on_test_database().await;
    let holder = support::backend_pid(&held).await;
    begin!(site, who, client, watch, ctx, key, tx, auth);
    let pid = support::backend_pid(&tx).await;
    let (out, ()) = tokio::join!(
        site.send(&tx, &auth, way, site.folder, design, version, &graph),
        async {
            support::waits_on_a_lock(&watcher, pid, holder).await;
            held.commit().await.expect("the first commits");
        }
    );
    site.settle(tx, design, out).await
}

/// A write done and not committed; `second` waits for it.
macro_rules! behind_write {
    ($site:expr, $who:expr, $design:expr, $edit:expr, $second_who:expr,
     |$tx:ident, $auth:ident| $second:expr) => {{
        let (version, graph) = $site.prepare($who, Way::Change, $design, $edit).await;
        let watcher = support::superuser_client_on_test_database().await;
        begin!($site, $who, c1, w1, x1, k1, first_tx, first_auth);
        let written = $site
            .send(
                &first_tx,
                &first_auth,
                Way::Change,
                $site.folder,
                $design,
                version,
                &graph,
            )
            .await;
        assert!(written.is_ok(), "the write: {:?}", written.err());
        let holder = support::backend_pid(&first_tx).await;
        begin!($site, $second_who, c2, w2, x2, k2, second_tx, second_auth);
        let pid = support::backend_pid(&second_tx).await;
        let (second, ()) = tokio::join!(
            async {
                let $tx = &second_tx;
                let $auth = second_auth;
                $second.await
            },
            async {
                support::waits_on_a_lock(&watcher, pid, holder).await;
                $site
                    .settle(first_tx, $design, written)
                    .await
                    .expect("the write commits");
            }
        );
        if second.is_ok() {
            second_tx.commit().await.unwrap();
        } else {
            second_tx.rollback().await.unwrap();
        }
        second
    }};
}

#[tokio::test]
async fn voiding_and_placing_at_the_same_moment_never_leave_a_voided_slip_with_a_home() {
    let site = Site::new().await;
    let (a, steward) = (site.design().await, site.steward());

    // The void first.
    let stock = site.stock(1).await;
    let unit = stock.units[0].clone();
    let node = site.claim_unit(steward, a, &unit).await;
    let version = site.version_of(&stock.purchase).await;
    begin!(site, steward, client, watch, ctx, key, tx, auth);
    purchase_slips::void(&tx, &auth, &stock.purchase, &stock.slip, version)
        .await
        .expect("voided");
    let out = write_behind(&site, tx, steward, Way::Change, a, &Edit::add(&node)).await;
    assert_eq!(refused_nodes(out), BTreeSet::from([node.clone()]));
    let row = site.row(&unit).await;
    assert!(row.gone && row.home.is_none());

    // The placing first.
    let stock = site.stock(1).await;
    let unit = stock.units[0].clone();
    let node = site.claim_unit(steward, a, &unit).await;
    let version = site.version_of(&stock.purchase).await;
    let out = behind_write!(&site, steward, a, &Edit::add(&node), steward, |tx, auth| {
        purchase_slips::void(tx, &auth, &stock.purchase, &stock.slip, version)
    });
    state(out, "placed");
    let row = site.row(&unit).await;
    assert!(!row.gone && row.home == Some(node));
}

#[tokio::test]
async fn voiding_the_purchase_and_placing_at_the_same_moment_never_leave_it_void_with_a_home() {
    let site = Site::new().await;
    let (a, steward) = (site.design().await, site.steward());

    // The void first, for a unit claimed itself and for one claimed through its entry.
    for offered in [false, true] {
        let stock = site.stock(1).await;
        let unit = stock.units[0].clone();
        let from = if offered {
            ClaimFrom::Entry(site.offer(steward, a, &unit).await.expect("offered"))
        } else {
            ClaimFrom::Unit(unit.clone())
        };
        let node = site
            .claim(steward, a, from, NodeChoice::StockItem)
            .await
            .expect("claimed");
        let version = site.version_of(&stock.purchase).await;
        begin!(site, steward, client, watch, ctx, key, tx, auth);
        purchases::turn(&tx, &auth, &stock.purchase, version, Turn::Void)
            .await
            .expect("voided");
        let out = write_behind(&site, tx, steward, Way::Change, a, &Edit::add(&node)).await;
        assert_eq!(refused_nodes(out), BTreeSet::from([node.clone()]));
        let row = site.row(&unit).await;
        assert!(row.gone && row.home.is_none() && row.offer.is_none());
        assert!(!holds_node(&site.head(a).await.1, &node));
    }

    // The placing first.
    let stock = site.stock(1).await;
    let unit = stock.units[0].clone();
    let node = site.claim_unit(steward, a, &unit).await;
    let version = site.version_of(&stock.purchase).await;
    let out = behind_write!(&site, steward, a, &Edit::add(&node), steward, |tx, auth| {
        purchases::turn(tx, &auth, &stock.purchase, version, Turn::Void)
    });
    state(out, "placed");
    let row = site.row(&unit).await;
    assert!(!row.gone && row.home == Some(node));
}

/// A design may hold units of hundreds of purchases. A save that adds none waits for none.
#[tokio::test]
async fn a_whole_save_that_adds_no_unit_waits_for_no_purchase_whose_units_it_holds() {
    let site = Site::new().await;
    let (a, steward) = (site.design().await, site.steward());
    let (old, new) = (site.stock(1).await, site.stock(1).await);
    site.placed(a, &old.units[0]).await;
    let node = site.claim_unit(steward, a, &new.units[0]).await;
    let mut other = support::superuser_client_on_test_database().await;
    let (_, holder) = hold_purchase(&mut other, &old.purchase).await;
    // One adds nothing of Purchases', one places a unit of another purchase.
    let plain = format!("chassis:{}", new_ulid());
    for added in [&plain, &node] {
        tokio::time::timeout(
            Duration::from_secs(20),
            site.write(steward, Way::Whole, a, &Edit::add(added)),
        )
        .await
        .expect("it waited for a purchase it does not touch")
        .expect("saved");
    }
    holder.rollback().await.unwrap();
    assert_eq!(site.row(&new.units[0]).await.home, Some(node));
}

#[tokio::test]
async fn one_person_claims_10000_times_in_24_hours_and_no_more_however_many_they_release() {
    let site = Site::new().await;
    let stock = site.stock(2).await;
    let (a, b, steward) = (site.design().await, site.design().await, site.steward());
    let node = site.claim_unit(steward, a, &stock.units[0]).await;
    site.release(steward, a, &node).await;
    // 9,998 more ids of theirs from today, and one from yesterday.
    for (tag, count, hours) in [("A", 9_998i32, 1i32), ("B", 1, 25)] {
        superuser(
            "INSERT INTO purchase_node_ids \
                 (organisation_id, node_id, design_id, unit_id, claimed_by, claimed_at) \
             SELECT organisation_id, 'stock-item:01JQ' || $2::text || lpad(i::text, 21, '0'), \
                    design_id, unit_id, claimed_by, clock_timestamp() - make_interval(hours => $4) \
               FROM (SELECT * FROM purchase_node_ids WHERE node_id = $1) one, \
                    generate_series(1, $3::int) i",
            &[&node, &tag, &count, &hours],
        )
        .await;
    }
    // Two at once in two designs: the last place goes to one of them.
    let (one, two) = tokio::join!(
        site.claim(
            steward,
            a,
            ClaimFrom::Unit(stock.units[0].clone()),
            NodeChoice::StockItem
        ),
        site.claim(
            steward,
            b,
            ClaimFrom::Unit(stock.units[1].clone()),
            NodeChoice::StockItem
        ),
    );
    let refused = match (one, two) {
        (Ok(_), Err(e)) | (Err(e), Ok(_)) => e,
        other => panic!("expected one of the two, got {other:?}"),
    };
    assert!(
        matches!(&refused, PurchaseError::Full(why) if why.contains("10,000")),
        "{refused:?}"
    );
    // Another person has their own.
    let free = if site.row(&stock.units[0]).await.running {
        &stock.units[1]
    } else {
        &stock.units[0]
    };
    site.claim_unit(site.receiver.account, b, free).await;
}

/// Hold the purchase's row, as any act on the purchase does.
async fn hold_purchase<'a>(
    client: &'a mut tokio_postgres::Client,
    purchase: &str,
) -> (i32, tokio_postgres::Transaction<'a>) {
    let holder = client.transaction().await.unwrap();
    holder
        .query_one(
            "SELECT 1 FROM purchases WHERE id = $1 FOR UPDATE",
            &[&purchase],
        )
        .await
        .unwrap();
    let pid = holder
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0);
    (pid, holder)
}

#[tokio::test]
async fn a_claim_that_lapses_while_its_write_waits_for_the_lock_is_refused() {
    let site = Site::new().await;
    let stock = site.stock(1).await;
    let (a, steward, unit) = (site.design().await, site.steward(), stock.units[0].clone());
    let node = site.claim_unit(steward, a, &unit).await;
    let (version, graph) = site
        .prepare(steward, Way::Change, a, &Edit::add(&node))
        .await;

    let watcher = support::superuser_client_on_test_database().await;
    let mut other = support::superuser_client_on_test_database().await;
    let (holder_pid, holder) = hold_purchase(&mut other, &stock.purchase).await;
    begin!(site, steward, client, watch, ctx, key, tx, auth);
    let pid = support::backend_pid(&tx).await;
    // It is running when the write's transaction begins, and over before it gets the lock.
    superuser(
        "UPDATE purchase_units SET claim_until = clock_timestamp() + interval '2 seconds' \
          WHERE id = $1",
        &[&unit],
    )
    .await;
    let (out, ()) = tokio::join!(
        site.send(&tx, &auth, Way::Change, site.folder, a, version, &graph),
        async {
            support::waits_on_a_lock(&watcher, pid, holder_pid).await;
            tokio::time::sleep(Duration::from_millis(2500)).await;
            holder.commit().await.unwrap();
        }
    );
    let out = refused(site.settle(tx, a, out).await);
    assert!(out[0].why.contains("run out"), "{out:?}");
    assert_eq!(site.row(&unit).await.home, None);
}

#[tokio::test]
async fn a_claim_given_to_someone_else_while_a_write_waits_refuses_that_write() {
    let site = Site::new().await;
    let stock = site.stock(1).await;
    let (a, b) = (site.design().await, site.design().await);
    let (steward, receiver, unit) = (
        site.steward(),
        site.receiver.account,
        stock.units[0].clone(),
    );
    let node = site.claim_unit(steward, a, &unit).await;
    site.lapse(&unit).await;
    // The receiver's claim holds the purchase; the write read the old claim before waiting.
    begin!(site, receiver, client, watch, ctx, key, tx, auth);
    let theirs = purchase_units::claim(
        &tx,
        &auth,
        b,
        &[ClaimItem {
            from: ClaimFrom::Unit(unit.clone()),
            kind: NodeChoice::StockItem,
        }],
    )
    .await
    .expect("claimed again");
    let out = write_behind(&site, tx, steward, Way::Change, a, &Edit::add(&node)).await;
    assert_eq!(refused_nodes(out), BTreeSet::from([node]));
    let row = site.row(&unit).await;
    assert_eq!(row.home, None);
    assert_eq!(row.claim, Some(theirs[0].node.clone()));
}

#[tokio::test]
async fn two_people_placing_one_unit_place_it_once() {
    let site = Site::new().await;
    let stock = site.stock(1).await;
    let (a, b) = (site.design().await, site.design().await);
    let (steward, receiver, unit) = (
        site.steward(),
        site.receiver.account,
        stock.units[0].clone(),
    );
    let item = [ClaimItem {
        from: ClaimFrom::Unit(unit.clone()),
        kind: NodeChoice::StockItem,
    }];
    let watcher = support::superuser_client_on_test_database().await;
    begin!(site, steward, c1, w1, x1, k1, first_tx, first_auth);
    let first = purchase_units::claim(&first_tx, &first_auth, a, &item)
        .await
        .expect("claimed");
    let holder = support::backend_pid(&first_tx).await;
    begin!(site, receiver, c2, w2, x2, k2, second_tx, second_auth);
    let pid = support::backend_pid(&second_tx).await;
    let (second, ()) = tokio::join!(
        purchase_units::claim(&second_tx, &second_auth, b, &item),
        async {
            support::waits_on_a_lock(&watcher, pid, holder).await;
            first_tx.commit().await.unwrap();
        }
    );
    assert_eq!(why(second), ["someone else is placing it"]);
    second_tx.rollback().await.unwrap();
    // The one who has the claim places it, once; nobody else can with that id.
    let node = first[0].node.clone();
    let out = refused(
        site.write(receiver, Way::Change, a, &Edit::add(&node))
            .await,
    );
    assert!(out[0].why.contains("someone else"), "{out:?}");
    site.write(steward, Way::Change, a, &Edit::add(&node))
        .await
        .expect("placed");
    refused(
        site.write(receiver, Way::Change, b, &Edit::add(&node))
            .await,
    );
}

#[tokio::test]
async fn signing_a_purchase_grant_and_placing_at_the_same_moment_both_finish() {
    let site = Site::new().await;
    let stock = site.stock(2).await;
    let (a, steward, receiver) = (site.design().await, site.steward(), site.receiver.account);
    let other = a_member(&site.pool, &site.ring, &site.org, "reader").await;
    let request = Give::person(&other, &[Level::Read]).request();
    let fpr = authority::key_fingerprint(&site.org.stewards[0].key.public_key());

    // The placing held, the signature behind it.
    let node = site.claim_unit(receiver, a, &stock.units[0]).await;
    let signed = behind_write!(
        &site,
        receiver,
        a,
        &Edit::add(&node),
        steward,
        |tx, auth| {
            async {
                let proposal = purchase_grants::propose(tx, &auth, &request, &fpr).await?;
                let signature = site.org.stewards[0].key.sign(&proposal.bytes);
                purchase_grants::commit(tx, &auth, &proposal, &signature).await
            }
        }
    );
    signed.expect("signed");

    // The signature held (it takes the receiver's access away), the placing behind it.
    let node = site.claim_unit(receiver, a, &stock.units[1]).await;
    let ends = Give::person(&site.receiver, &[]).request();
    begin!(site, steward, client, watch, ctx, key, tx, auth);
    let proposal = purchase_grants::propose(&tx, &auth, &ends, &fpr)
        .await
        .expect("proposed");
    let signature = site.org.stewards[0].key.sign(&proposal.bytes);
    purchase_grants::commit(&tx, &auth, &proposal, &signature)
        .await
        .expect("signed");
    let out = write_behind(&site, tx, receiver, Way::Change, a, &Edit::add(&node)).await;
    // The write had read the grants before the signature was committed, or reads it now;
    // either way it finishes, and no deadlock is raised.
    match out {
        Ok(()) => assert_eq!(site.row(&stock.units[1]).await.home, Some(node)),
        out => assert_eq!(refused_nodes(out), BTreeSet::from([node])),
    }
}

#[tokio::test]
async fn discarding_and_sorting_at_the_same_moment_one_of_them_wins() {
    let site = Site::new().await;
    let stock = site.stock(2).await;
    let (a, steward, drawer) = (site.design().await, site.steward(), site.drawer.account);
    let claim_entry = |entry: String| {
        let site = &site;
        async move {
            site.claim(drawer, a, ClaimFrom::Entry(entry), NodeChoice::StockItem)
                .await
                .expect("claimed through the entry")
        }
    };

    // The sort held, the discard behind it.
    let unit = stock.units[0].clone();
    let entry = site.offer(steward, a, &unit).await.expect("offered");
    let node = claim_entry(entry.clone()).await;
    let out = behind_write!(&site, drawer, a, &Edit::add(&node), drawer, |tx, auth| {
        purchase_units::discard(tx, &auth, a, &entry)
    });
    assert!(
        matches!(
            out,
            Err(PurchaseError::Store(DesignError::UnsortedConflict { .. }))
        ),
        "{out:?}"
    );
    assert_eq!(site.entry_state(&entry).await, "sorted");
    assert_eq!(site.row(&unit).await.home, Some(node));

    // The discard held (by the one claiming it), the sort behind it.
    let unit = stock.units[1].clone();
    let entry = site.offer(steward, a, &unit).await.expect("offered");
    let node = claim_entry(entry.clone()).await;
    // Someone else's claim holds it against a discard.
    state(
        site.discard(steward, a, &entry).await,
        "someone else is placing it",
    );
    begin!(site, drawer, client, watch, ctx, key, tx, auth);
    purchase_units::discard(&tx, &auth, a, &entry)
        .await
        .expect("discarded");
    let out = write_behind(&site, tx, drawer, Way::Change, a, &Edit::add(&node)).await;
    assert_eq!(refused_nodes(out), BTreeSet::from([node]));
    assert_eq!(site.entry_state(&entry).await, "discarded");
    let row = site.row(&unit).await;
    assert!(row.home.is_none() && row.offer.is_none() && row.claim.is_none());
}

#[tokio::test]
async fn putting_back_and_redoing_at_the_same_moment_never_both_happen() {
    let site = Site::new().await;
    let stock = site.stock(2).await;
    let (a, steward) = (site.design().await, site.steward());

    // Put back held, the redo behind it.
    let unit = stock.units[0].clone();
    let node = site.placed(a, &unit).await;
    site.write(steward, Way::Change, a, &Edit::end(&node))
        .await
        .expect("undone");
    begin!(site, steward, client, watch, ctx, key, tx, auth);
    purchase_units::put_back(
        &tx,
        &auth,
        Some(&site.heads),
        &stock.purchase,
        &unit,
        "Made up: not wanted there",
    )
    .await
    .expect("put back");
    let out = write_behind(&site, tx, steward, Way::Change, a, &Edit::revive(&node)).await;
    assert_eq!(refused_nodes(out), BTreeSet::from([node.clone()]));
    assert!(!live(&site.head(a).await.1, &node));
    assert_eq!(site.row(&unit).await.home, None);

    // The redo held, put back behind it.
    let unit = stock.units[1].clone();
    let node = site.placed(a, &unit).await;
    site.write(steward, Way::Change, a, &Edit::end(&node))
        .await
        .expect("undone");
    let out = behind_write!(
        &site,
        steward,
        a,
        &Edit::revive(&node),
        steward,
        |tx, auth| {
            purchase_units::put_back(
                tx,
                &auth,
                None,
                &stock.purchase,
                &unit,
                "Made up: not wanted there",
            )
        }
    );
    state(out, "still in the design");
    assert_eq!(site.row(&unit).await.home, Some(node));
}

// ---------------------------------------------------------------------------
// Rights
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OnDesign {
    Nothing,
    Read,
    Draw,
}

#[tokio::test]
async fn who_may_claim_offer_and_put_back_follows_the_level_and_the_design_access() {
    let site = Site::new().await;
    let stock = site.stock(3).await;
    let (a, steward) = (site.design().await, site.steward());
    let (claimed, offered, out_of_design) = (
        stock.units[0].clone(),
        stock.units[1].clone(),
        stock.units[2].clone(),
    );
    let entry = site.offer(steward, a, &offered).await.expect("offered");
    let node = site.placed(a, &out_of_design).await;
    site.write(steward, Way::Change, a, &Edit::end(&node))
        .await
        .expect("ended");

    for level in [
        None,
        Some(Level::Read),
        Some(Level::Receive),
        Some(Level::Edit),
    ] {
        for design in [OnDesign::Nothing, OnDesign::Read, OnDesign::Draw] {
            let who = a_member(&site.pool, &site.ring, &site.org, "matrix").await;
            if let Some(level) = level {
                site.purchases_level(&who, &[level]).await;
            }
            match design {
                OnDesign::Nothing => {}
                OnDesign::Read => {
                    site.folder_grant(&who, site.folder, Capability::Read, 3600)
                        .await;
                }
                OnDesign::Draw => {
                    site.folder_grant(&who, site.folder, Capability::Draw, 3600)
                        .await;
                }
            }
            let cell = format!("{level:?} {design:?}");
            let receives = matches!(level, Some(Level::Receive | Level::Edit));
            let draws = design == OnDesign::Draw;
            let reads = design != OnDesign::Nothing;

            // Claim a unit: Draw, and Receive or Edit.
            let out = site
                .claim(
                    who.account,
                    a,
                    ClaimFrom::Unit(claimed.clone()),
                    NodeChoice::StockItem,
                )
                .await;
            assert_eq!(out.is_ok(), draws && receives, "claim {cell}: {out:?}");
            match out {
                Ok(node) => assert_eq!(site.release(who.account, a, &node).await, 1),
                Err(e) => not_there::<()>(Err(e)),
            }
            // Claim through an entry: Draw alone.
            let out = site
                .claim(
                    who.account,
                    a,
                    ClaimFrom::Entry(entry.clone()),
                    NodeChoice::StockItem,
                )
                .await;
            assert_eq!(out.is_ok(), draws, "claim by entry {cell}: {out:?}");
            match out {
                Ok(node) => assert_eq!(site.release(who.account, a, &node).await, 1),
                Err(e) => not_there::<()>(Err(e)),
            }
            // Offer: Receive or Edit, and Read on the design.
            let spare = site.stock(1).await;
            let out = site.offer(who.account, a, &spare.units[0]).await;
            assert_eq!(out.is_ok(), receives && reads, "offer {cell}: {out:?}");
            if let Err(e) = out {
                not_there::<()>(Err(e));
            }
            // Take back: Edit.
            if level == Some(Level::Edit) && reads {
                site.take_back(who.account, &spare, &spare.units[0])
                    .await
                    .expect("Edit takes back");
            } else if level != Some(Level::Edit) {
                not_there(site.take_back(who.account, &spare, &spare.units[0]).await);
            }
            // Put back what someone else placed: Edit, and Read on the design.
            if !(level == Some(Level::Edit) && reads) {
                not_there(
                    site.put_back(who.account, &stock.purchase, &out_of_design)
                        .await,
                );
            }
        }
    }

    // What one placed with Receive, they may put back while they hold it and can read it.
    let receiver = site.receiver.account;
    let spare = site.stock(1).await;
    let unit = spare.units[0].clone();
    let node = site.claim_unit(receiver, a, &unit).await;
    site.write(receiver, Way::Change, a, &Edit::add(&node))
        .await
        .expect("placed");
    site.write(receiver, Way::Change, a, &Edit::end(&node))
        .await
        .expect("ended");
    site.purchases_level(&site.receiver, &[]).await;
    not_there(site.put_back(receiver, &spare.purchase, &unit).await);
    site.purchases_level(&site.receiver, &[Level::Receive])
        .await;
    site.put_back(receiver, &spare.purchase, &unit)
        .await
        .expect("their own placing");
    // And a root Steward has Edit without a purchase grant.
    site.put_back(steward, &stock.purchase, &out_of_design)
        .await
        .expect("the Steward");
}

#[tokio::test]
async fn access_or_draw_ended_between_the_claim_and_the_write_refuses_it() {
    let site = Site::new().await;
    let stock = site.stock(2).await;
    let a = site.design().await;
    let receiver = site.receiver.account;

    let node = site.claim_unit(receiver, a, &stock.units[0]).await;
    site.purchases_level(&site.receiver, &[]).await;
    let out = refused(
        site.write(receiver, Way::Change, a, &Edit::add(&node))
            .await,
    );
    assert!(out[0].why.contains("may no longer"), "{out:?}");
    assert_eq!(site.row(&stock.units[0]).await.home, None);

    // Draw that runs out.
    let short = a_member(&site.pool, &site.ring, &site.org, "short").await;
    site.purchases_level(&short, &[Level::Receive]).await;
    site.folder_grant(&short, site.folder, Capability::Draw, 8)
        .await;
    let node = site.claim_unit(short.account, a, &stock.units[1]).await;
    let (version, graph) = site
        .prepare(short.account, Way::Change, a, &Edit::add(&node))
        .await;
    tokio::time::sleep(Duration::from_secs(9)).await;
    let out = site
        .put(short.account, Way::Change, site.folder, a, version, &graph)
        .await;
    assert!(matches!(out, Err(DesignError::Authority(_))), "{out:?}");
    assert_eq!(site.row(&stock.units[1]).await.home, None);
}

#[tokio::test]
async fn draw_ended_by_a_signed_revocation_between_claim_and_write_refuses_it() {
    let site = Site::new().await;
    let stock = site.stock(4).await;
    let (a, steward) = (site.design().await, site.steward());
    let mut units = stock.units.iter();
    for way in [Way::Change, Way::Whole] {
        // One claims a unit with Receive and Draw, one a unit offered to the design with
        // Draw alone.
        let (by_unit, offered) = (units.next().unwrap(), units.next().unwrap());
        let entry = site.offer(steward, a, offered).await.expect("offered");
        let receiving = a_member(&site.pool, &site.ring, &site.org, "receiving").await;
        site.purchases_level(&receiving, &[Level::Receive]).await;
        let drawing = a_member(&site.pool, &site.ring, &site.org, "drawing").await;
        for (who, from, unit) in [
            (&receiving, ClaimFrom::Unit(by_unit.clone()), by_unit),
            (&drawing, ClaimFrom::Entry(entry.clone()), offered),
        ] {
            let grant = site
                .folder_grant(who, site.folder, Capability::Draw, 3600)
                .await;
            let node = site
                .claim(who.account, a, from, NodeChoice::StockItem)
                .await
                .expect("claimed");
            let (version, graph) = site.prepare(who.account, way, a, &Edit::add(&node)).await;
            site.revoke(&grant).await;
            let out = site
                .put(who.account, way, site.folder, a, version, &graph)
                .await;
            assert!(
                matches!(out, Err(DesignError::Authority(_))),
                "{way:?} {out:?}"
            );
            assert_eq!(site.row(unit).await.home, None, "{way:?}");
            assert!(!live(&site.head(a).await.1, &node), "{way:?}");
        }
        assert_eq!(site.entry_state(&entry).await, "waiting", "{way:?}");
    }
}

/// The routes of part three, as one signed-in person.
struct Routes<'a> {
    who: &'a Browser,
    org: String,
    design: DesignId,
}

impl Routes<'_> {
    fn design_path(&self) -> String {
        format!("{}/designs/{}", self.org, self.design)
    }

    fn unit_path(&self, purchase: &str, unit: &str) -> String {
        format!("{}/purchases/{purchase}/units/{unit}", self.org)
    }

    async fn claim(&self, what: &str, id: &str) -> (String, Vec<u8>) {
        let item = obj(&[(what, s(id)), ("kind", s("stock-item"))]);
        let body = obj(&[("items", Json::Arr(vec![item]))]);
        self.who
            .post(&format!("{}/purchase-claims", self.design_path()), body)
            .await
    }

    async fn release(&self, node: &str) -> (String, Vec<u8>) {
        let body = obj(&[("nodes", Json::Arr(vec![s(node)]))]);
        let path = format!("{}/purchase-claims/release", self.design_path());
        self.who.post(&path, body).await
    }

    async fn offer(&self, unit: &str) -> (String, Vec<u8>) {
        let body = obj(&[("units", Json::Arr(vec![s(unit)]))]);
        self.who
            .post(&format!("{}/purchase-offers", self.design_path()), body)
            .await
    }

    async fn offers(&self) -> (String, Vec<u8>) {
        self.who
            .get(&format!("{}/purchase-offers", self.design_path()))
            .await
    }

    async fn discard(&self, entry: &str) -> (String, Vec<u8>) {
        let path = format!("{}/purchase-offers/{entry}/discard", self.design_path());
        self.who.post(&path, obj(&[])).await
    }

    async fn take_back(&self, purchase: &str, unit: &str) -> (String, Vec<u8>) {
        let path = format!("{}/take-back", self.unit_path(purchase, unit));
        self.who.post(&path, obj(&[])).await
    }

    async fn put_back(&self, purchase: &str, unit: &str) -> (String, Vec<u8>) {
        let path = format!("{}/put-back", self.unit_path(purchase, unit));
        let body = obj(&[("reason", s("Made up: not fitted"))]);
        self.who.post(&path, body).await
    }

    async fn came_from(&self, node: &str) -> (String, Vec<u8>) {
        self.who
            .get(&format!("{}/came-from/{node}", self.design_path()))
            .await
    }

    async fn unit(&self, purchase: &str, unit: &str) -> (String, Vec<u8>) {
        self.who.get(&self.unit_path(purchase, unit)).await
    }
}

/// One person's own things to try the routes on.
struct Set {
    purchase: String,
    /// Waiting.
    free: String,
    to_offer: String,
    /// Offered, and their entries.
    entry: String,
    to_discard: String,
    taken: String,
    /// Placed by the Steward and ended, and its node.
    others: String,
    others_node: String,
    /// Waiting, for the person to place or claim first.
    own: String,
}

async fn a_set(site: &Site, design: DesignId) -> Set {
    let stock = site.stock(7).await;
    let steward = site.steward();
    let unit = |i: usize| stock.units[i].clone();
    let entry = site
        .offer(steward, design, &unit(2))
        .await
        .expect("offered");
    let to_discard = site
        .offer(steward, design, &unit(3))
        .await
        .expect("offered");
    site.offer(steward, design, &unit(4))
        .await
        .expect("offered");
    let others_node = site.placed(design, &unit(5)).await;
    site.write(steward, Way::Change, design, &Edit::end(&others_node))
        .await
        .expect("ended");
    Set {
        purchase: stock.purchase.clone(),
        free: unit(0),
        to_offer: unit(1),
        entry,
        to_discard,
        taken: unit(4),
        others: unit(5),
        others_node,
        own: unit(6),
    }
}

/// The node a claim that was answered gave.
#[track_caller]
fn claimed_node(answer: (String, Vec<u8>)) -> String {
    assert_eq!(answer.0, "200", "{}", String::from_utf8_lossy(&answer.1));
    let json = Json::parse_canonical(&answer.1).unwrap();
    text_at(&json, &["claims", "0", "node"])
}

/// `who` claims `unit`, places it and takes it out of the design again.
async fn placed_and_ended(site: &Site, who: AccountId, design: DesignId, unit: &str) {
    let node = site.claim_unit(who, design, unit).await;
    site.write(who, Way::Change, design, &Edit::add(&node))
        .await
        .expect("placed");
    site.write(who, Way::Change, design, &Edit::end(&node))
        .await
        .expect("ended");
}

#[tokio::test]
async fn the_placing_routes_give_each_kind_of_person_only_what_they_hold() {
    let _site_chain = support::lock_the_site_chain().await;
    let site = Site::with_stewards(2).await;
    let (pool, ring, org) = (&site.pool, &site.ring, &site.org);
    let steward = &org.stewards[0];
    let a = site.design().await;
    let addr = serve(pool, Arc::clone(ring)).await;

    // A team that holds Receive; one is in it, one was.
    let in_team = a_member(pool, ring, org, "in-team").await;
    let former = a_member(pool, ring, org, "former").await;
    let team = a_team(pool, ring, org).await;
    let by = (steward, teams::BY_STEWARD);
    let add = teams::ACT_MEMBER_ADD;
    let first = staff(pool, ring, org, &team, by, add, &in_team).await;
    let second = staff(pool, ring, org, &team, by, add, &former).await;
    give(
        pool,
        ring,
        org,
        steward,
        &Give::team(&team, &[Level::Receive], vec![first, second.clone()]),
    )
    .await
    .expect("team granted");
    let disabled = a_member(pool, ring, org, "disabled").await;
    site.purchases_level(&disabled, &[Level::Edit]).await;
    let folder = a_member(pool, ring, org, "folder-steward").await;
    for who in [&in_team, &former, &disabled] {
        site.folder_grant(who, site.folder, Capability::Draw, 3600)
            .await;
    }
    site.folder_steward(&folder).await;
    let elsewhere = an_org(pool, ring, 1).await;

    let org_path = format!("/organisations/{}", org.id);
    let ok = "200";
    let no = "403";

    // While both are in the team, each places a unit and takes it out; the former one also
    // holds a claim when they are taken out of the team.
    let member_set = a_set(&site, a).await;
    let former_set = a_set(&site, a).await;
    placed_and_ended(&site, in_team.account, a, &member_set.own).await;
    placed_and_ended(&site, former.account, a, &former_set.own).await;
    let held = site
        .claim_unit(former.account, a, &former_set.to_offer)
        .await;
    let kept = site.claim_unit(former.account, a, &former_set.free).await;
    let (version, late) = site
        .prepare(former.account, Way::Change, a, &Edit::add(&kept))
        .await;
    unstaff(pool, ring, org, &team, by, &former, &second).await;

    // A claim made while in the team places nothing once out of it, and can be let go.
    let out = refused(
        site.put(former.account, Way::Change, site.folder, a, version, &late)
            .await,
    );
    assert!(out[0].why.contains("may no longer"), "{out:?}");

    // The team member: Receive, and Draw on the folder.
    let browser = sign_in(addr, &in_team).await;
    let r = Routes {
        who: &browser,
        org: org_path.clone(),
        design: a,
    };
    let set = member_set;
    let node = claimed_node(r.claim("unit", &set.free).await);
    assert_eq!(r.release(&node).await.0, ok);
    let node = claimed_node(r.claim("entry", &set.entry).await);
    assert_eq!(r.release(&node).await.0, ok);
    assert_eq!(r.offer(&set.to_offer).await.0, ok);
    assert_eq!(r.offers().await.0, ok);
    assert_eq!(r.discard(&set.to_discard).await.0, ok);
    assert_eq!(r.take_back(&set.purchase, &set.taken).await.0, no);
    assert_eq!(r.put_back(&set.purchase, &set.others).await.0, no);
    assert_eq!(r.put_back(&set.purchase, &set.own).await.0, ok);
    assert_eq!(r.came_from(&set.others_node).await.0, ok);
    assert_eq!(r.unit(&set.purchase, &set.free).await.0, ok);

    // The former member and the folder Steward: nothing in Purchases, so only what Draw
    // gives, which is the units already offered to the design.
    let folder_set = a_set(&site, a).await;
    for (who, set, label) in [
        (&former, &former_set, "former team member"),
        (&folder, &folder_set, "folder Steward"),
    ] {
        let browser = sign_in(addr, who).await;
        let r = Routes {
            who: &browser,
            org: org_path.clone(),
            design: a,
        };
        assert_eq!(r.claim("unit", &set.free).await.0, no, "{label}");
        assert_eq!(r.offer(&set.to_offer).await.0, no, "{label}");
        assert_eq!(
            r.take_back(&set.purchase, &set.taken).await.0,
            no,
            "{label}"
        );
        assert_eq!(
            r.put_back(&set.purchase, &set.others).await.0,
            no,
            "{label}"
        );
        assert_eq!(r.put_back(&set.purchase, &set.own).await.0, no, "{label}");
        assert_eq!(r.came_from(&set.others_node).await.0, no, "{label}");
        assert_eq!(r.unit(&set.purchase, &set.free).await.0, no, "{label}");
        let node = claimed_node(r.claim("entry", &set.entry).await);
        assert_eq!(r.release(&node).await.0, ok, "{label}");
        assert_eq!(r.offers().await.0, ok, "{label}");
        assert_eq!(r.discard(&set.to_discard).await.0, ok, "{label}");
    }
    let browser = sign_in(addr, &former).await;
    let r = Routes {
        who: &browser,
        org: org_path.clone(),
        design: a,
    };
    let (status, answer) = r.release(&held).await;
    assert_eq!(status, ok);
    assert!(
        String::from_utf8_lossy(&answer).contains(&held),
        "their own claim"
    );
    assert_eq!(site.row(&former_set.to_offer).await.claim, None);

    // A disabled account, with a session and a claim from before.
    let set = a_set(&site, a).await;
    let browser = sign_in(addr, &disabled).await;
    let r = Routes {
        who: &browser,
        org: org_path.clone(),
        design: a,
    };
    let node = claimed_node(r.claim("unit", &set.own).await);
    superuser(
        "UPDATE accounts SET disabled_at = now() WHERE id = $1",
        &[&disabled.account.to_string()],
    )
    .await;
    for (what, (status, _)) in [
        ("claim", r.claim("unit", &set.free).await),
        ("claim by entry", r.claim("entry", &set.entry).await),
        ("release", r.release(&node).await),
        ("offer", r.offer(&set.to_offer).await),
        ("offers", r.offers().await),
        ("discard", r.discard(&set.to_discard).await),
        ("take back", r.take_back(&set.purchase, &set.taken).await),
        ("put back", r.put_back(&set.purchase, &set.others).await),
        ("came from", r.came_from(&set.others_node).await),
        ("unit", r.unit(&set.purchase, &set.free).await),
    ] {
        assert!(status == "401" || status == "403", "{what}: {status}");
    }
    let row = site.row(&set.own).await;
    assert_eq!(
        row.claim.as_ref(),
        Some(&node),
        "their claim is left to lapse"
    );
    assert_eq!(site.row(&set.taken).await.home, None);

    // Another organisation's Steward: the same answers as for one that does not exist.
    let browser = sign_in(addr, &elsewhere.stewards[0]).await;
    let real = Routes {
        who: &browser,
        org: org_path.clone(),
        design: a,
    };
    let unreal = Routes {
        who: &browser,
        org: format!("/organisations/{}", new_ulid()),
        design: a,
    };
    macro_rules! both {
        ($what:literal, $($call:tt)*) => {{
            let (one, two) = (real.$($call)*.await, unreal.$($call)*.await);
            assert_ne!(one.0, ok, "{}", $what);
            assert_eq!(one, two, "{}", $what);
        }};
    }
    both!("claim", claim("unit", &set.free));
    both!("claim by entry", claim("entry", &set.entry));
    both!("release", release(&node));
    both!("offer", offer(&set.to_offer));
    both!("offers", offers());
    both!("discard", discard(&set.to_discard));
    both!("take back", take_back(&set.purchase, &set.taken));
    both!("put back", put_back(&set.purchase, &set.others));
    both!("came from", came_from(&set.others_node));
    both!("unit", unit(&set.purchase, &set.free));
}

#[tokio::test]
async fn every_placing_body_a_receiver_sends_refuses_a_field_it_does_not_know() {
    let site = Site::new().await;
    let stock = site.stock(3).await;
    let (a, steward) = (site.design().await, site.steward());
    let addr = serve(&site.pool, Arc::clone(&site.ring)).await;
    let receiver = sign_in(addr, &site.receiver).await;
    let org = format!("/organisations/{}", site.org.id);
    let design = format!("{org}/designs/{a}");
    let unit = |i: usize| {
        format!(
            "{org}/purchases/{}/units/{}",
            stock.purchase, stock.units[i]
        )
    };
    let offered = site
        .offer(steward, a, &stock.units[1])
        .await
        .expect("offered");
    // One they placed themselves and took out, so that it can be put back.
    placed_and_ended(&site, site.receiver.account, a, &stock.units[2]).await;

    let price = |mut body: Json| {
        match &mut body {
            Json::Obj(m) => m.insert("price".to_string(), s("7531")),
            _ => panic!("not an object"),
        };
        body
    };
    let item = obj(&[("unit", s(&stock.units[0])), ("kind", s("chassis"))]);
    let claims = format!("{design}/purchase-claims");
    let claim = obj(&[("items", Json::Arr(vec![item.clone()]))]);
    for sent in [
        price(claim.clone()),
        obj(&[("items", Json::Arr(vec![price(item)]))]),
    ] {
        assert_eq!(receiver.post(&claims, sent).await.0, "400");
    }
    assert_eq!(site.row(&stock.units[0]).await.claim, None);
    let made = receiver.made(&claims, claim).await;
    let node = text_at(&made, &["claims", "0", "node"]);

    let release = obj(&[("nodes", Json::Arr(vec![s(&node)]))]);
    let offer = obj(&[("units", Json::Arr(vec![s(&stock.units[0])]))]);
    let put_back = obj(&[("reason", s("Made up: not fitted"))]);
    for (path, body) in [
        (format!("{claims}/release"), release),
        (format!("{design}/purchase-offers"), offer),
        (
            format!("{design}/purchase-offers/{offered}/discard"),
            obj(&[]),
        ),
        (format!("{}/put-back", unit(2)), put_back),
    ] {
        let before = site.rows(&stock.units).await;
        assert_eq!(
            receiver.post(&path, price(body.clone())).await.0,
            "400",
            "{path}"
        );
        let after = site.rows(&stock.units).await;
        assert_eq!(format!("{before:?}"), format!("{after:?}"), "{path}");
        // The same body without it is taken, so it was the field that refused it.
        receiver.made(&path, body).await;
    }
    // Take back is Edit's, and is read as strictly.
    let editor = sign_in(addr, &site.org.stewards[0]).await;
    let path = format!("{}/take-back", unit(0));
    assert_eq!(editor.post(&path, price(obj(&[]))).await.0, "400");
    editor.made(&path, obj(&[])).await;
}

#[tokio::test]
async fn someone_who_only_draws_is_told_no_supplier_po_slip_number_or_price() {
    let site = Site::new().await;
    let stock = site.stock(2).await;
    let (a, steward) = (site.design().await, site.steward());
    let addr = serve(&site.pool, Arc::clone(&site.ring)).await;
    let editor = sign_in(addr, &site.org.stewards[0]).await;
    let drawer = sign_in(addr, &site.drawer).await;
    let org = format!("/organisations/{}", site.org.id);
    let purchase = format!("{org}/purchases/{}", stock.purchase);
    let design = format!("{org}/designs/{a}");
    // The words that must not be heard.
    let version = site.version_of(&stock.purchase).await;
    editor
        .made(
            &purchase,
            obj(&[
                ("ifVersion", n(version)),
                ("supplier", s(&site.supplier)),
                ("poNumber", s("PO-WIRE-7731")),
                ("deliverTo", s("Made Up Depot")),
                ("contact", s("")),
                ("orderedOn", s("2031-07-19")),
                ("dueOn", s("2031-07-23")),
                ("supplierOrder", s("SO-WIRE-7732")),
                ("reference", s("REF-WIRE-7733")),
            ]),
        )
        .await;
    let price = Price {
        amount: "7531".to_string(),
        currency: "XTS".to_string(),
    };
    run!(&site.pool, &site.ring, site.org.id, steward, |tx, auth| {
        purchases::set_price(&tx, &auth, &stock.purchase, &stock.line, 0, &price)
    })
    .expect("priced");
    let number = "SLIPWIRE4471";
    let version = site.version_of(&stock.purchase).await;
    editor
        .made(
            &format!("{purchase}/slips/{}/number", stock.slip),
            obj(&[
                ("ifVersion", n(version)),
                ("number", s(number)),
                ("shippedOn", s("2031-07-20")),
                ("receivedOn", s("2031-07-21")),
                ("carrier", s("Wire Freight")),
            ]),
        )
        .await;
    editor
        .made(
            &format!("{design}/purchase-offers"),
            obj(&[(
                "units",
                Json::Arr(vec![s(&stock.units[0]), s(&stock.units[1])]),
            )]),
        )
        .await;

    let mut heard: Vec<(String, String, Vec<u8>)> = Vec::new();
    let mut hear = |what: &str, (status, body): (String, Vec<u8>)| {
        heard.push((what.to_string(), status, body));
        heard.last().unwrap().clone()
    };
    let (_, status, listed) = hear(
        "offers",
        drawer.get(&format!("{design}/purchase-offers")).await,
    );
    assert_eq!(status, "200");
    let listed = Json::parse_canonical(&listed).unwrap();
    let entry = text_at(&listed, &["offers", "0", "entry"]);
    let claim = obj(&[(
        "items",
        Json::Arr(vec![obj(&[
            ("entry", s(&entry)),
            ("kind", s("stock-item")),
        ])]),
    )]);
    let (_, status, made) = hear(
        "claim",
        drawer
            .post(&format!("{design}/purchase-claims"), claim.clone())
            .await,
    );
    assert_eq!(status, "200");
    let node = text_at(
        &Json::parse_canonical(&made).unwrap(),
        &["claims", "0", "node"],
    );
    let (_, status, _) = hear(
        "claimed twice",
        drawer
            .post(&format!("{design}/purchase-claims"), claim)
            .await,
    );
    assert_eq!(status, "409");
    let by_unit = obj(&[(
        "items",
        Json::Arr(vec![obj(&[
            ("unit", s(&stock.units[1])),
            ("kind", s("chassis")),
        ])]),
    )]);
    let (_, status, _) = hear(
        "claim by unit",
        drawer
            .post(&format!("{design}/purchase-claims"), by_unit)
            .await,
    );
    assert_ne!(status, "200");
    for (what, path) in [
        ("slip", format!("{purchase}/slips/{}", stock.slip)),
        ("unit", format!("{purchase}/units/{}", stock.units[0])),
        ("came from", format!("{design}/came-from/{node}")),
        ("purchase", purchase.clone()),
    ] {
        let (_, status, _) = hear(what, drawer.get(&path).await);
        assert_ne!(status, "200", "{what}");
    }
    // A refused write of theirs.
    let claimed = site.given(&stock.units).await[&node].unit.clone();
    site.lapse(&claimed).await;
    let (version, graph) = site
        .prepare(site.drawer.account, Way::Change, a, &Edit::add(&node))
        .await;
    let mut change = (schema() as u32).to_le_bytes().to_vec();
    change.extend(fathom_workspace::write_change(&change_of(&graph)));
    let (_, status, _) = hear(
        "late write",
        drawer
            .call(
                "POST",
                &format!("{design}/changes?after={version}"),
                &change,
            )
            .await,
    );
    assert_eq!(status, "422");
    hear(
        "release",
        drawer
            .post(
                &format!("{design}/purchase-claims/release"),
                obj(&[("nodes", Json::Arr(vec![s(&node)]))]),
            )
            .await,
    );
    let (_, status, _) = hear(
        "discard",
        drawer
            .post(
                &format!("{design}/purchase-offers/{entry}/discard"),
                obj(&[]),
            )
            .await,
    );
    assert_eq!(status, "200");
    for (what, _, body) in &heard {
        let text = String::from_utf8_lossy(body);
        for sign in [
            "Drawer Supplies",
            "PO-WIRE",
            "SO-WIRE",
            "REF-WIRE",
            "Wire Freight",
            "2031-07",
            number,
            "\"7531",
            "\"XTS",
            &stock.purchase,
            &stock.slip,
        ] {
            assert!(!text.contains(sign), "{what} told {sign}: {text}");
        }
    }
}

#[tokio::test]
async fn an_offer_is_left_out_of_the_older_unsorted_route() {
    let site = Site::new().await;
    let stock = site.stock(1).await;
    let (a, steward) = (site.design().await, site.steward());
    let entry = site
        .offer(steward, a, &stock.units[0])
        .await
        .expect("offered");
    let listed = run!(&site.pool, &site.ring, site.org.id, steward, |tx, auth| {
        unsorted::list(&tx, &auth, a)
    })
    .expect("listed");
    assert!(listed.iter().all(|e| e.id != entry));
    let items = [(entry.clone(), 1, format!("stock-item:{}", new_ulid()))];
    let discards = [(entry.clone(), 1)];
    for decision in [Decision::Sort(&items), Decision::Discard(&discards)] {
        let out = run!(&site.pool, &site.ring, site.org.id, steward, |tx, auth| {
            unsorted::decide(&tx, &auth, a, decision)
        });
        assert!(matches!(out, Err(DesignError::NoSuchUnsorted)), "{out:?}");
    }
    assert_eq!(site.entry_state(&entry).await, "waiting");
}

#[tokio::test]
async fn a_slip_says_placed_to_all_names_the_design_to_its_readers_and_opens_ten() {
    let site = Site::new().await;
    let stock = site.stock(12).await;
    let steward = site.steward();
    let mut placed = Vec::new();
    for unit in &stock.units[..11] {
        let design = site.design().await;
        placed.push((design, site.placed(design, unit).await));
    }
    let offered_to = site.design().await;
    site.offer(steward, offered_to, &stock.units[11])
        .await
        .expect("offered");
    let (design, node) = &placed[0];
    site.write(steward, Way::Change, *design, &Edit::end(node))
        .await
        .expect("ended");

    let detail = site.slip(steward, &stock.purchase, &stock.slip).await;
    let units = &detail.units;
    assert_eq!(units[0].place.state, Where::Gone);
    assert_eq!(units.iter().filter(|u| u.place.checked).count(), 10);
    assert_eq!(units[10].place.state, Where::Placed);
    assert!(!units[10].place.checked && units[10].place.design.is_some());
    assert_eq!(units[11].place.state, Where::Unsorted);
    assert_eq!((detail.summary.placed, detail.summary.offered), (11, 1));
    // One press reads the eleventh.
    let one = run!(&site.pool, &site.ring, site.org.id, steward, |tx, auth| {
        purchase_units::where_is(
            &tx,
            &auth,
            Some(&site.heads),
            &stock.purchase,
            &stock.units[10],
        )
    })
    .unwrap()
    .body;
    assert!(one.place.checked && one.place.state == Where::Placed);
    // The list opens no design.
    let list = run!(&site.pool, &site.ring, site.org.id, steward, |tx, auth| {
        purchases::read(&tx, &auth, &stock.purchase)
    })
    .unwrap()
    .body;
    let summary = &list.seen().slips[0];
    assert_eq!((summary.placed, summary.offered), (11, 1));

    // Someone who cannot read the designs is told "placed" and no more, even when it is gone.
    let outsider = a_member(&site.pool, &site.ring, &site.org, "outsider").await;
    site.purchases_level(&outsider, &[Level::Read]).await;
    let detail = site
        .slip(outsider.account, &stock.purchase, &stock.slip)
        .await;
    for unit in &detail.units {
        let place = &unit.place;
        assert!(place.design.is_none() && place.node.is_none() && place.entry.is_none());
        assert!(!place.checked);
    }
    assert_eq!(detail.units[0].place.state, Where::Placed);
    assert_eq!(detail.units[11].place.state, Where::Unsorted);
    not_there(run!(
        &site.pool,
        &site.ring,
        site.org.id,
        outsider.account,
        |tx, auth| { purchase_units::came_from(&tx, &auth, placed[1].0, &placed[1].1) }
    ));
}

#[tokio::test]
async fn an_offer_is_held_to_the_unsorted_caps_all_or_none() {
    let site = Site::new().await;
    let stock = site.stock(2).await;
    let (a, steward) = (site.design().await, site.steward());
    let first = site
        .offer(steward, a, &stock.units[0])
        .await
        .expect("offered");
    site.take_back(steward, &stock, &stock.units[0])
        .await
        .expect("taken back");
    // 299 waiting entries of the Steward's: room for one more of theirs.
    superuser(
        "INSERT INTO unsorted_entries (organisation_id, id, design_id, added_by, ciphertext, \
                                       nonce, key_epoch) \
         SELECT organisation_id, '01JQZ' || lpad(i::text, 21, '0'), design_id, added_by, \
                ciphertext, nonce, key_epoch \
           FROM unsorted_entries, generate_series(1, 299) i WHERE id = $1",
        &[&first],
    )
    .await;
    let units = stock.units.clone();
    let out = run!(&site.pool, &site.ring, site.org.id, steward, |tx, auth| {
        purchase_units::offer(&tx, &auth, a, &units)
    });
    assert!(
        matches!(out, Err(PurchaseError::Store(DesignError::UnsortedCap(_)))),
        "{out:?}"
    );
    for unit in &stock.units {
        assert_eq!(site.row(unit).await.offer, None, "all or none");
    }
    site.offer(steward, a, &stock.units[0])
        .await
        .expect("the three hundredth");
}

fn keys_of(json: &Json) -> Vec<&str> {
    match json {
        Json::Obj(m) => m.keys().map(String::as_str).collect(),
        other => panic!("not an object: {other:?}"),
    }
}

#[tokio::test]
async fn came_from_does_not_name_someone_who_has_left() {
    let site = Site::with_stewards(2).await;
    let stock = site.stock(1).await;
    let a = site.design().await;
    let node = site.placed(a, &stock.units[0]).await;
    let reader = site.org.stewards[1].account;
    let from = || async {
        run!(&site.pool, &site.ring, site.org.id, reader, |tx, auth| {
            purchase_units::came_from(&tx, &auth, a, &node)
        })
        .unwrap()
        .body
        .expect("the home")
    };
    assert_eq!(from().await.received_by_name, "steward0");
    let if_version = site.version_of(&stock.purchase).await;
    let removed = superuser(
        "DELETE FROM memberships WHERE organisation_id = $1 AND account_id = $2",
        &[&site.org.id.to_string(), &site.steward().to_string()],
    )
    .await;
    assert_eq!(removed, 1);
    assert_eq!(from().await.received_by_name, "");

    // Nor does the refusal of a slip already recorded.
    let number = run!(&site.pool, &site.ring, site.org.id, reader, |tx, auth| {
        purchase_slips::read(&tx, &auth, None, &stock.purchase, &stock.slip)
    })
    .unwrap()
    .body
    .summary
    .number;
    let again = Receive {
        receive_id: new_ulid().to_string(),
        if_version,
        number,
        units: vec![NewUnit {
            line: stock.line.clone(),
            new_line: None,
            serial: String::new(),
        }],
        ..Receive::default()
    };
    match run!(&site.pool, &site.ring, site.org.id, reader, |tx, auth| {
        purchase_slips::record(&tx, &auth, &stock.purchase, &again)
    }) {
        Err(PurchaseError::SlipRecorded(found)) => assert_eq!(found.by_name, ""),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn the_routes_not_covered_elsewhere_answer_in_the_shapes_their_module_names() {
    let site = Site::new().await;
    let stock = site.stock(2).await;
    let (a, steward, unit) = (site.design().await, site.steward(), stock.units[0].clone());
    let addr = serve(&site.pool, Arc::clone(&site.ring)).await;
    let editor = sign_in(addr, &site.org.stewards[0]).await;
    let org = format!("/organisations/{}", site.org.id);
    let design = format!("{org}/designs/{a}");
    let units = format!("{org}/purchases/{}/units", stock.purchase);
    let read = |answer: (String, Vec<u8>)| {
        assert_eq!(answer.0, "200", "{}", String::from_utf8_lossy(&answer.1));
        Json::parse_canonical(&answer.1).expect("canonical")
    };
    const UNIT: [&str; 9] = [
        "checked",
        "claimMine",
        "claimUntil",
        "design",
        "entry",
        "id",
        "node",
        "placedMine",
        "state",
    ];

    let made = editor
        .made(
            &format!("{design}/purchase-offers"),
            obj(&[("units", Json::Arr(vec![s(&unit)]))]),
        )
        .await;
    assert_eq!(keys_of(at(&made, &["offered", "0"])), ["entry", "unit"]);
    let waiting = read(editor.get(&format!("{units}/{unit}")).await);
    assert_eq!(keys_of(at(&waiting, &["unit"])), UNIT);
    assert_eq!(text_at(&waiting, &["unit", "state"]), "unsorted");
    let back = editor
        .made(&format!("{units}/{unit}/take-back"), obj(&[]))
        .await;
    assert_eq!(text_at(&back, &["unit", "state"]), "waiting");

    let claimed = editor
        .made(
            &format!("{design}/purchase-claims"),
            obj(&[(
                "items",
                Json::Arr(vec![obj(&[("unit", s(&unit)), ("kind", s("chassis"))])]),
            )]),
        )
        .await;
    assert_eq!(
        keys_of(at(&claimed, &["claims", "0"])),
        ["node", "unit", "until"]
    );
    let node = text_at(&claimed, &["claims", "0", "node"]);
    assert!(node.starts_with("chassis:"));
    let released = editor
        .made(
            &format!("{design}/purchase-claims/release"),
            obj(&[("nodes", Json::Arr(vec![s(&node)]))]),
        )
        .await;
    assert_eq!(text_at(&released, &["released", "0"]), node);

    let node = site.placed(a, &unit).await;
    let from = read(editor.get(&format!("{design}/came-from/{node}")).await);
    assert_eq!(
        keys_of(at(&from, &["cameFrom"])),
        [
            "poNumber",
            "purchase",
            "receivedAt",
            "receivedBy",
            "receivedByName",
            "slip",
            "slipNumber",
            "supplier",
            "unit"
        ]
    );
    // Who received it, by name: the Steward recorded the slip.
    assert!(!text_at(&from, &["cameFrom", "receivedByName"]).is_empty());
    let slip = read(
        editor
            .get(&format!(
                "{org}/purchases/{}/slips/{}",
                stock.purchase, stock.slip
            ))
            .await,
    );
    let listed = keys_of(at(&slip, &["slip", "units", "0"]));
    assert!(UNIT.iter().all(|k| listed.contains(k)), "{listed:?}");

    site.write(steward, Way::Change, a, &Edit::end(&node))
        .await
        .expect("ended");
    let (status, _) = editor
        .post(
            &format!("{units}/{unit}/put-back"),
            obj(&[("reason", s(""))]),
        )
        .await;
    assert_eq!(status, "422", "a reason is needed");
    let back = editor
        .made(
            &format!("{units}/{unit}/put-back"),
            obj(&[("reason", s("Made up: not wanted there"))]),
        )
        .await;
    assert_eq!(text_at(&back, &["unit", "state"]), "waiting");
    let from = read(editor.get(&format!("{design}/came-from/{node}")).await);
    assert_eq!(at(&from, &["cameFrom"]), &Json::Null);
}

#[tokio::test]
async fn a_placed_unit_tells_only_the_person_who_placed_it_that_it_is_theirs() {
    let site = Site::new().await;
    let stock = site.stock(1).await;
    let (a, unit) = (site.design().await, stock.units[0].clone());
    let other = a_member(&site.pool, &site.ring, &site.org, "other-reader").await;
    site.purchases_level(&other, &[Level::Receive]).await;
    site.folder_grant(&other, site.folder, Capability::Read, 3600)
        .await;
    let mine = |who: AccountId| {
        let (site, purchase, unit) = (&site, stock.purchase.clone(), unit.clone());
        async move {
            run!(&site.pool, &site.ring, site.org.id, who, |tx, auth| {
                purchase_units::where_is(&tx, &auth, Some(&site.heads), &purchase, &unit)
            })
            .expect("read")
            .body
            .place
            .placed_mine
        }
    };
    assert!(!mine(site.steward()).await, "nobody's while it waits");
    site.placed(a, &unit).await;
    assert!(mine(site.steward()).await);
    assert!(!mine(other.account).await);
}
