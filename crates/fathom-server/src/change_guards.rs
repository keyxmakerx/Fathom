//! Where a new change meets the guards (`fathom_workspace::guard_change`): the head runs them
//! on a change from the browser before it is stored, and the AI's change builder runs them on
//! an idea's change, so a proposal that would be refused is refused when it is sent.
//!
//! Only a change coming in is held to them. Stored changes are replayed without, so a design
//! saved before a guard existed keeps opening (the module doc of the guards says how).

use fathom_graph::Graph;
use fathom_workspace::{guard_change, refusal_words, Change};

/// `Ok` when no guard objects to `change` applied to `before`; else every refusal, in plain
/// words, as one text.
pub fn refuse(before: &Graph, change: &Change) -> Result<(), String> {
    let refusals = guard_change(before, change);
    if refusals.is_empty() {
        Ok(())
    } else {
        Err(refusal_words(&refusals))
    }
}
