//! JSON that arrives from an AI app. The reader is shared with the paste readers and lives in
//! `fathom_canon::outside`; this module keeps the server's name for it.

pub use fathom_canon::outside::{parse, MAX_DEPTH};
