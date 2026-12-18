//! One change the server builds itself: a copy of the graph with one batch open, the
//! provenance records each op names, and the canonical value of each field it sets. Shared by
//! [`crate::links_to_cables`] and the organisation tag changes ([`crate::tags`]), so both end
//! the batch and assemble the [`Change`] the same way.

use std::any::Any;

use fathom_canon::Json;
use fathom_graph::{
    Actor, BatchId, Confidence, ElementId, Graph, Origin, ProvenanceId, ProvenanceRecord, Timestamp,
};
use fathom_id::Ulid;
use fathom_ir::bag::FieldKey;
use fathom_ir::generated::accessors::slot_to_canon;
use fathom_ir::scalar::Text;

use crate::change::{Change, ChangeError};

pub(crate) struct ChangeBuilder<F> {
    pub(crate) g: Graph,
    pub(crate) actor: Actor,
    pub(crate) at: Timestamp,
    pub(crate) next_id: F,
    confidence: Confidence,
    provenance: Vec<ProvenanceRecord>,
    values: Vec<Json>,
}

impl<F: FnMut() -> Ulid> ChangeBuilder<F> {
    /// A copy of `graph` with batch `batch` open under `label`, and `note` as its comment when
    /// it is not empty.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open(
        graph: &Graph,
        batch: BatchId,
        label: &str,
        note: &str,
        actor: Actor,
        at: Timestamp,
        confidence: Confidence,
        next_id: F,
    ) -> Result<Self, ChangeError> {
        let mut g = graph.clone();
        g.begin_batch(batch, label)?;
        if !note.is_empty() {
            g.set_batch_comment(Text(note.to_owned()))?;
        }
        Ok(Self {
            g,
            actor,
            at,
            next_id,
            confidence,
            provenance: Vec::new(),
            values: Vec::new(),
        })
    }

    /// A new provenance record for one op, by the builder's actor.
    pub(crate) fn record(&mut self) -> ProvenanceRecord {
        let rec = ProvenanceRecord {
            id: ProvenanceId((self.next_id)()),
            origin: Origin::Hand,
            asserted_at: self.at,
            asserted_by: self.actor,
            confidence: self.confidence,
            supersedes: None,
        };
        self.provenance.push(rec.clone());
        rec
    }

    pub(crate) fn set<T: Any>(
        &mut self,
        el: ElementId,
        key: FieldKey,
        value: T,
    ) -> Result<(), ChangeError> {
        self.values
            .push(slot_to_canon(key, &value).map_err(ChangeError::Value)?);
        let rec = self.record();
        self.g.set_field(el, key, value, rec)?;
        Ok(())
    }

    pub(crate) fn tombstone(&mut self, el: ElementId) -> Result<(), ChangeError> {
        self.g.tombstone(el, self.at, self.actor)?;
        Ok(())
    }

    /// Close the batch and hand back the change.
    pub(crate) fn finish(mut self) -> Result<Change, ChangeError> {
        self.g.end_batch()?;
        let batch = self.g.log().last().cloned().expect("the batch just closed");
        self.provenance.sort_by_key(|r| r.id);
        Ok(Change {
            batch,
            provenance: self.provenance,
            values: self.values,
        })
    }
}
