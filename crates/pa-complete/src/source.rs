use std::future::Future;

/// One completion row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Candidate {
    /// Text shown and inserted by the caller.
    pub label: String,
    /// Short text shown beside the label; empty when there is none.
    pub detail: String,
}

/// Loads replacement candidates for an [`Index`](crate::Index).
///
/// Implementations resolve to a complete next snapshot on a `Send` future. Hosts run refreshes on background executors; implementations must not hold an index lock while loading.
pub trait Source: Send + Sync {
    /// Starts one asynchronous refresh.
    fn load(&self) -> impl Future<Output = Vec<Candidate>> + Send;
}
