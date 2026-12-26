//! The head of each design being edited live (ADR-0063 §3).
//!
//! `Graph` is not `Send`, so heads live on a few worker threads, each owning
//! the heads of the designs that hash to it. A request sends a job and awaits
//! the answer; only bytes cross the boundary. Each shard keeps its heads in an
//! LRU capped by (estimated) bytes, and each head is keyed by the version and
//! the design chain's tip seal it was built at, so a head that no longer
//! matches storage is rebuilt rather than trusted.
//!
//! A change is applied to a copy, and the copy is held as the shard's pending
//! head until the caller reports the transaction's outcome: [`HeadStore::commit`]
//! swaps it in, [`HeadStore::abort`] drops it. A lost report only costs a
//! rebuild, because the next lookup compares the key.

use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc;
use std::thread;

use fathom_graph::{Actor, Graph, UserId};
use fathom_id::Ulid;
use fathom_workspace::{
    apply_change_in_place_with, compact, read_change, read_plain, write_plain, Reversal,
    KEEP_BATCHES,
};
use tokio::sync::oneshot;

/// What a head was built at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadKey {
    pub design: String,
    pub version: i64,
    /// The newest seal on the design's chain.
    pub tip: Vec<u8>,
}

/// What it takes to build a head from storage: a full face, and the changes
/// after it with their authors, in version order.
pub struct Rebuild {
    pub base: Vec<u8>,
    pub changes: Vec<(Vec<u8>, Ulid)>,
}

#[derive(Debug)]
pub enum HeadError {
    /// No head at that key; send the inputs to build one.
    NeedRebuild,
    /// The inputs would not load. The caller may try an older base.
    Rebuild(String),
    /// The change was refused; the reason is one sentence for the person.
    Refused(String),
    /// The worker is gone (a panic dropped the job).
    Gone,
}

/// A change applied to a copy of the head and awaiting the commit.
pub struct Applied {
    pub ticket: u64,
    /// The full face of the new head, when asked for (a checkpoint).
    pub plain: Option<Vec<u8>>,
    /// The plans this change starts, as it leaves them (sign-off r102-plan-approval): the
    /// caller refuses the change when the folder asks for approval and one has none.
    pub starting: Vec<crate::plan_approval::PlanFacts>,
    /// The keys of the tags this change renames (sign-off d86): the caller refuses a person's
    /// rename of an organisation tag inside one design.
    pub renamed_tags: std::collections::BTreeSet<String>,
    /// What a folder's stops judge those plans by (ADR-0107).
    pub stop_facts: Vec<crate::plan_stops::StartFacts>,
    /// What the change says, for a shipped trail entry (sign-off d49).
    pub facts: crate::log_ship::facts::ChangeFacts,
    /// The nodes this change makes live, or adds, by comparing the design before and after
    /// (ADR-0111 7.3): the caller looks them up among the ids Purchases gave out.
    pub arrivals: Vec<crate::purchase_placing::Arrival>,
}

/// In-memory bytes are several times the serialised size.
const COST_FACTOR: usize = 6;

struct Head {
    graph: Graph,
    version: i64,
    tip: Vec<u8>,
    cost: usize,
    used: u64,
}

#[derive(Default)]
struct Shard {
    heads: BTreeMap<String, Head>,
    pending: BTreeMap<String, (u64, Graph, usize)>,
    clock: u64,
    next_ticket: u64,
    bytes: usize,
    cap: usize,
}

type Job = Box<dyn FnOnce(&mut Shard) + Send>;

pub struct HeadStore {
    shards: Vec<mpsc::Sender<Job>>,
}

fn build(rebuild: &Rebuild) -> Result<(Graph, usize), String> {
    let mut graph = read_plain(&rebuild.base).map_err(|e| format!("base face: {e:?}"))?;
    let mut cost = rebuild.base.len();
    for (doc, author) in &rebuild.changes {
        let change = read_change(doc).map_err(|e| format!("stored change: {e}"))?;
        // A stored put-back was checked when it was written (sign-off d49).
        apply_change_in_place_with(
            &mut graph,
            &change,
            Actor::User(UserId(*author)),
            Reversal::AnyAuthor,
        )
        .map_err(|e| format!("stored change: {e}"))?;
        cost += doc.len();
    }
    Ok((graph, cost.saturating_mul(COST_FACTOR)))
}

/// `graph` compacted for a checkpoint, or `None` when it holds nothing to drop
/// or (logged) would not compact: the uncompacted head is then kept, which
/// costs bytes and never correctness.
fn compacted(design: &str, graph: &Graph) -> Option<Graph> {
    match compact(graph, KEEP_BATCHES) {
        Ok(slim) => slim,
        Err(e) => {
            tracing::error!(%design, error = ?e, "a head did not compact; kept whole");
            None
        }
    }
}

impl Shard {
    fn touch(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Forget the pending copy for `design`, and stop counting its bytes.
    fn drop_pending(&mut self, design: &str) {
        if let Some((_, _, cost)) = self.pending.remove(design) {
            self.bytes = self.bytes.saturating_sub(cost);
        }
    }

    fn insert(&mut self, design: &str, mut head: Head) {
        head.used = self.touch();
        if let Some(old) = self.heads.remove(design) {
            self.bytes -= old.cost;
        }
        self.bytes += head.cost;
        self.heads.insert(design.to_owned(), head);
        // Evict least recently used until under the cap; the head just
        // inserted stays even if it alone is over.
        while self.bytes > self.cap && self.heads.len() > 1 {
            let oldest = self
                .heads
                .iter()
                .filter(|(d, _)| d.as_str() != design)
                .min_by_key(|(_, h)| h.used)
                .map(|(d, _)| d.clone());
            let Some(oldest) = oldest else { break };
            if let Some(h) = self.heads.remove(&oldest) {
                self.bytes -= h.cost;
            }
        }
    }

    /// The head at `key`, or build it from `rebuild`.
    fn head_at(&mut self, key: &HeadKey, rebuild: Option<&Rebuild>) -> Result<(), HeadError> {
        let hit = self
            .heads
            .get(&key.design)
            .is_some_and(|h| h.version == key.version && h.tip == key.tip);
        if hit {
            let used = self.touch();
            if let Some(h) = self.heads.get_mut(&key.design) {
                h.used = used;
            }
            return Ok(());
        }
        // The key moved: whatever was pending was applied to a head that is gone.
        self.drop_pending(&key.design);
        let Some(rebuild) = rebuild else {
            return Err(HeadError::NeedRebuild);
        };
        let (graph, cost) = build(rebuild).map_err(HeadError::Rebuild)?;
        self.insert(
            &key.design,
            Head {
                graph,
                version: key.version,
                tip: key.tip.clone(),
                cost,
                used: 0,
            },
        );
        Ok(())
    }

    /// The head at `key`, compacted in place, as the full face a checkpoint stores.
    fn checkpoint(&mut self, key: &HeadKey) -> Result<Vec<u8>, HeadError> {
        self.head_at(key, None)?;
        let design = key.design.as_str();
        if let Some(slim) = compacted(design, &self.heads[design].graph) {
            let head = self.heads.get_mut(design).expect("just found");
            head.graph = slim;
        }
        let bytes = write_plain(&self.heads[design].graph)
            .map_err(|e| HeadError::Rebuild(format!("{e:?}")))?;
        let cost = bytes.len().saturating_mul(COST_FACTOR);
        let head = self.heads.get_mut(design).expect("just found");
        self.bytes = self.bytes.saturating_sub(head.cost).saturating_add(cost);
        head.cost = cost;
        Ok(bytes)
    }

    fn commit(&mut self, design: &str, ticket: u64, version: i64, tip: Vec<u8>) {
        if self.pending.get(design).is_some_and(|p| p.0 == ticket) {
            if let Some((_, graph, cost)) = self.pending.remove(design) {
                self.bytes = self.bytes.saturating_sub(cost);
                self.insert(
                    design,
                    Head {
                        graph,
                        version,
                        tip,
                        cost,
                        used: 0,
                    },
                );
            }
        }
    }

    fn apply(
        &mut self,
        key: &HeadKey,
        rebuild: Option<&Rebuild>,
        change: &[u8],
        actor: Ulid,
        want_plain: bool,
        reversal: Reversal,
    ) -> Result<Applied, HeadError> {
        self.head_at(key, rebuild)?;
        let head = &self.heads[&key.design];
        let doc = read_change(change).map_err(|e| HeadError::Refused(e.to_string()))?;
        crate::change_guards::refuse(&head.graph, &doc).map_err(HeadError::Refused)?;
        let mut next = head.graph.clone();
        apply_change_in_place_with(&mut next, &doc, Actor::User(UserId(actor)), reversal)
            .map_err(|e| HeadError::Refused(e.to_string()))?;
        crate::doc_rules::check_change(&head.graph, &next, &doc).map_err(HeadError::Refused)?;
        // A drawn face's marks are bounded and plain on the graph the change leaves (ADR-0101 §3).
        if let Some(why) = crate::drawn_models::bad_marks_in(&next) {
            return Err(HeadError::Refused(why.to_string()));
        }
        let starting = crate::plan_approval::plans_starting(&head.graph, &next);
        let renamed_tags = fathom_workspace::tags::tags_renamed(&head.graph, &next);
        let stop_facts = crate::plan_stops::start_facts(&next, &starting);
        let facts = crate::log_ship::facts::facts(&head.graph, &next, &doc);
        // Taken before `next` is compacted for a checkpoint.
        let arrivals = crate::purchase_placing::arrivals(&head.graph, &next);
        let mut cost = head.cost.saturating_add(change.len() * COST_FACTOR);
        // A checkpoint is only worth having if it reads back; one that does
        // not is skipped (the change itself still stands) and logged. It is
        // compacted (r53), and the head becomes what it holds, so a head kept
        // in memory and one rebuilt from the checkpoint refuse the same undos.
        let plain = if want_plain {
            if let Some(slim) = compacted(&key.design, &next) {
                next = slim;
            }
            match write_plain(&next) {
                Ok(bytes) if read_plain(&bytes).is_ok() => {
                    cost = bytes.len().saturating_mul(COST_FACTOR);
                    Some(bytes)
                }
                Ok(_) => {
                    tracing::error!(design = %key.design, "a checkpoint did not read back; skipped");
                    None
                }
                Err(e) => {
                    tracing::error!(design = %key.design, error = ?e, "a checkpoint did not write; skipped");
                    None
                }
            }
        } else {
            None
        };
        self.next_ticket += 1;
        let ticket = self.next_ticket;
        // Counted while pending, as `commit` and `drop_pending` expect: they
        // subtract it again. Uncounted, the next commit took the head's bytes
        // to zero and `insert` then underflowed, panicking the worker.
        if let Some((_, _, old)) = self
            .pending
            .insert(key.design.clone(), (ticket, next, cost))
        {
            self.bytes = self.bytes.saturating_sub(old);
        }
        self.bytes = self.bytes.saturating_add(cost);
        Ok(Applied {
            ticket,
            plain,
            starting,
            renamed_tags,
            stop_facts,
            facts,
            arrivals,
        })
    }
}

impl HeadStore {
    /// `threads` workers sharing `cap_bytes` between them.
    pub fn new(threads: usize, cap_bytes: usize) -> Self {
        let threads = threads.max(1);
        let mut shards = Vec::with_capacity(threads);
        for i in 0..threads {
            let (tx, rx) = mpsc::channel::<Job>();
            let cap = cap_bytes / threads;
            let spawned = thread::Builder::new()
                .name(format!("fathom-heads-{i}"))
                .spawn(move || {
                    let mut shard = Shard {
                        cap,
                        ..Shard::default()
                    };
                    for job in rx {
                        // A panic drops the job (its caller sees `Gone`) and
                        // the shard's heads, which are rebuilt on demand.
                        if catch_unwind(AssertUnwindSafe(|| job(&mut shard))).is_err() {
                            shard.heads.clear();
                            shard.pending.clear();
                            shard.bytes = 0;
                        }
                    }
                });
            if spawned.is_err() {
                tracing::error!("could not start a head worker thread");
            }
            shards.push(tx);
        }
        Self { shards }
    }

    fn shard_of(&self, design: &str) -> &mpsc::Sender<Job> {
        // FNV-1a over the id: stable, no extra state.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in design.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x1000_0000_01b3);
        }
        &self.shards[(h % self.shards.len() as u64) as usize]
    }

    async fn run<T: Send + 'static>(
        &self,
        design: &str,
        job: impl FnOnce(&mut Shard) -> T + Send + 'static,
    ) -> Result<T, HeadError> {
        let (tx, rx) = oneshot::channel();
        let boxed: Job = Box::new(move |shard| {
            let _ = tx.send(job(shard));
        });
        self.shard_of(design)
            .send(boxed)
            .map_err(|_| HeadError::Gone)?;
        rx.await.map_err(|_| HeadError::Gone)
    }

    /// The head's full face at `key`.
    pub async fn plain(
        &self,
        key: &HeadKey,
        rebuild: Option<Rebuild>,
    ) -> Result<Vec<u8>, HeadError> {
        let key = key.clone();
        self.run(&key.design.clone(), move |shard| {
            shard.head_at(&key, rebuild.as_ref())?;
            write_plain(&shard.heads[&key.design].graph)
                .map_err(|e| HeadError::Rebuild(format!("{e:?}")))
        })
        .await?
    }

    /// The head at `key` compacted in place, and its full face for a
    /// checkpoint. `NeedRebuild` when the head is not in memory.
    pub async fn checkpoint(&self, key: &HeadKey) -> Result<Vec<u8>, HeadError> {
        let key = key.clone();
        self.run(&key.design.clone(), move |shard| shard.checkpoint(&key))
            .await?
    }

    /// Apply a change document to a copy of the head at `key`.
    pub async fn apply(
        &self,
        key: &HeadKey,
        rebuild: Option<Rebuild>,
        change: Vec<u8>,
        actor: Ulid,
        want_plain: bool,
        reversal: Reversal,
    ) -> Result<Applied, HeadError> {
        let key = key.clone();
        self.run(&key.design.clone(), move |shard| {
            shard.apply(&key, rebuild.as_ref(), &change, actor, want_plain, reversal)
        })
        .await?
    }

    /// The transaction that stored `ticket`'s change committed: the copy
    /// becomes the head at `version`, `tip`.
    pub fn commit(&self, design: &str, ticket: u64, version: i64, tip: Vec<u8>) {
        let shard = self.shard_of(design);
        let design = design.to_owned();
        let job: Job = Box::new(move |shard| shard.commit(&design, ticket, version, tip));
        let _ = shard.send(job);
    }

    /// The transaction did not commit: drop the copy.
    pub fn abort(&self, design: &str, ticket: u64) {
        let shard = self.shard_of(design);
        let design = design.to_owned();
        let job: Job = Box::new(move |shard| {
            if shard.pending.get(&design).is_some_and(|p| p.0 == ticket) {
                shard.drop_pending(&design);
            }
        });
        let _ = shard.send(job);
    }
}

/// A face rebuilt from storage without touching any cache (a past version, or
/// a caller with no store).
pub async fn replay(rebuild: Rebuild) -> Result<Vec<u8>, HeadError> {
    tokio::task::spawn_blocking(move || {
        let (graph, _) = build(&rebuild).map_err(HeadError::Rebuild)?;
        write_plain(&graph).map_err(|e| HeadError::Rebuild(format!("{e:?}")))
    })
    .await
    .map_err(|_| HeadError::Gone)?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(version: i64) -> HeadKey {
        HeadKey {
            design: "d".into(),
            version,
            tip: vec![1],
        }
    }

    #[test]
    fn a_pending_copy_is_counted_and_a_moved_key_clears_it() {
        let mut shard = Shard {
            cap: 1 << 20,
            ..Shard::default()
        };
        shard.head(Graph::new(), key(1), 100);
        shard.pending.insert("d".into(), (7, Graph::new(), 500));
        shard.bytes += 500;
        assert_eq!(shard.bytes, 600);

        // The same key keeps it; a moved key (a commit that never reported)
        // drops it and its bytes.
        shard.head_at(&key(1), None).unwrap();
        assert_eq!(shard.pending.len(), 1);
        assert!(matches!(
            shard.head_at(&key(2), None),
            Err(HeadError::NeedRebuild)
        ));
        assert!(shard.pending.is_empty());
        assert_eq!(shard.bytes, 100);
    }

    /// A change adding one rack, as a client sends it: batch `n` on top of `g`.
    fn add_rack(g: &mut Graph, n: u128) -> Vec<u8> {
        use fathom_graph::{
            BatchId, Confidence, Origin, ProvenanceId, ProvenanceRecord, Timestamp,
        };
        use fathom_ir::generated::ir_types::NodeKind;
        let u = |x: u128| Ulid::from_parts(1_700_000_000_000, x).unwrap();
        let prov = ProvenanceRecord {
            id: ProvenanceId(u(1_000 + n)),
            origin: Origin::Hand,
            asserted_at: Timestamp(1_700_000_000_000 + n as u64),
            asserted_by: Actor::User(UserId(u(1))),
            confidence: Confidence::Asserted,
            supersedes: None,
        };
        g.begin_batch(BatchId(u(2_000 + n)), "add a rack").unwrap();
        g.insert_node(NodeKind::Rack, u(3_000 + n), prov.clone())
            .unwrap();
        g.end_batch().unwrap();
        fathom_workspace::write_change(&fathom_workspace::Change {
            batch: g.log().last().unwrap().clone(),
            provenance: vec![prov],
            values: Vec::new(),
        })
    }

    #[test]
    fn changes_applied_and_committed_one_after_another_keep_the_count_whole() {
        let mut shard = Shard {
            cap: 1 << 20,
            ..Shard::default()
        };
        let mut client = Graph::new();
        shard.head(Graph::new(), key(1), 100);
        for n in 1..=3u128 {
            let change = add_rack(&mut client, n);
            let version = n as i64;
            let applied = shard
                .apply(
                    &key(version),
                    None,
                    &change,
                    Ulid::from_parts(1_700_000_000_000, 1).unwrap(),
                    false,
                    Reversal::OwnOnly,
                )
                .expect("applies");
            let pending = shard.pending["d"].2;
            assert_eq!(shard.bytes, shard.heads["d"].cost + pending);
            // This used to underflow on the second change and panic the worker.
            shard.commit("d", applied.ticket, version + 1, vec![1]);
            assert!(shard.pending.is_empty());
            assert_eq!(shard.heads["d"].version, version + 1);
            assert_eq!(shard.bytes, pending);
            assert_eq!(shard.heads["d"].graph.log().len(), n as usize);
        }
    }

    impl Shard {
        fn head(&mut self, graph: Graph, key: HeadKey, cost: usize) {
            self.insert(
                &key.design,
                Head {
                    graph,
                    version: key.version,
                    tip: key.tip,
                    cost,
                    used: 0,
                },
            );
        }
    }
}
