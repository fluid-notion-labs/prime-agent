//! Synchronous completion over asynchronously refreshed snapshots.

mod index;
mod normalize;
mod source;

pub use index::Index;
pub use normalize::normalize_label;
pub use source::{Candidate, Source};
