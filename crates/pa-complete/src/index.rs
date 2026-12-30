use crate::source::{Candidate, Source};
use std::sync::{PoisonError, RwLock};

/// A replaceable candidate snapshot with synchronous reads.
#[derive(Default)]
pub struct Index {
    snapshot: RwLock<Vec<Candidate>>,
}

impl Index {
    /// Refreshes from `source`, then replaces the snapshot without holding its lock across `await`.
    /// If publishes overlap, the last source to resolve wins.
    pub async fn publish<S: Source>(&self, source: &S) {
        let snapshot = source.load().await;
        let mut lock = self
            .snapshot
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *lock = snapshot;
    }

    /// Matches case-sensitively: prefix hits, other substring hits, then label; ties stay stable.
    /// `prefix` is a substring query; an empty query matches all labels. At most 500 results are returned.
    #[must_use]
    pub fn complete(&self, prefix: &str) -> Vec<Candidate> {
        let mut matches: Vec<(u8, Candidate)> = {
            let snapshot = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            snapshot
                .iter()
                .filter_map(|candidate| {
                    if !candidate.label.contains(prefix) {
                        return None;
                    }
                    let rank = u8::from(!candidate.label.starts_with(prefix));
                    Some((rank, candidate.clone()))
                })
                .collect()
        };
        matches.sort_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then_with(|| left.1.label.cmp(&right.1.label))
        });
        matches
            .into_iter()
            .map(|(_, candidate)| candidate)
            .take(500)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Index;
    use crate::{Candidate, Source};
    use std::{
        future::Future,
        pin::Pin,
        sync::{
            mpsc::{self, RecvTimeoutError},
            Arc,
        },
        task::{Context, Poll, Wake, Waker},
        thread,
        time::Duration,
    };

    struct NoopWake;

    // Allow the manual waker: RPITIT's Rust 1.75 floor predates `Waker::noop` (1.85).
    #[allow(clippy::manual_noop_waker)]
    impl Wake for NoopWake {
        fn wake(self: Arc<Self>) {}
    }

    struct ReadySource(Vec<Candidate>);

    impl Source for ReadySource {
        fn load(&self) -> impl Future<Output = Vec<Candidate>> + Send {
            std::future::ready(self.0.clone())
        }
    }

    struct HangingSource;

    impl Source for HangingSource {
        fn load(&self) -> impl Future<Output = Vec<Candidate>> + Send {
            std::future::pending()
        }
    }

    fn candidates(labels: &[&str]) -> Vec<Candidate> {
        labels
            .iter()
            .map(|label| Candidate {
                label: (*label).to_string(),
                detail: String::new(),
            })
            .collect()
    }

    fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
        let waker = Waker::from(Arc::new(NoopWake));
        let mut context = Context::from_waker(&waker);
        future.poll(&mut context)
    }

    fn publish_ready(index: &Index, source: &impl Source) {
        let mut publish = std::pin::pin!(index.publish(source));
        assert_eq!(poll_once(publish.as_mut()), Poll::Ready(()));
    }

    #[test]
    fn complete_orders_prefix_then_substring_by_label() {
        let index = Index::default();
        let source = ReadySource(candidates(&[
            "beta-alpha",
            "alpha-zeta",
            "gamma-alpha",
            "alpha-beta",
            "beta",
        ]));
        publish_ready(&index, &source);
        let expected = candidates(&["alpha-beta", "alpha-zeta", "beta-alpha", "gamma-alpha"]);
        assert_eq!(index.complete("alpha"), expected);
    }

    #[test]
    fn matcher_caps_results_at_five_hundred() {
        let numbered = |index: usize| Candidate {
            label: format!("label-{index:03}"),
            detail: String::new(),
        };
        let snapshot: Vec<Candidate> = (0..501).rev().map(&numbered).collect();
        let expected: Vec<Candidate> = (0..500).map(&numbered).collect();
        let index = Index::default();
        publish_ready(&index, &ReadySource(snapshot));
        assert_eq!(index.complete("label"), expected);
    }

    #[test]
    fn hanging_source_blocks_neither_complete_nor_publish() {
        let index = Arc::new(Index::default());
        let hanging_source = HangingSource;
        let mut hanging_publish = std::pin::pin!(index.publish(&hanging_source));
        assert_eq!(poll_once(hanging_publish.as_mut()), Poll::Pending);
        let expected = candidates(&["alpha-one", "beta-alpha"]);
        let (result_sender, result_receiver) = mpsc::channel();
        let worker_index = Arc::clone(&index);
        let worker_expected = expected.clone();
        let worker_thread = thread::spawn(move || {
            let initial = worker_index.complete("alpha");
            publish_ready(&worker_index, &ReadySource(worker_expected));
            let published = worker_index.complete("alpha");
            result_sender
                .send((initial, published))
                .expect("receiver dropped");
        });
        // Red-first: waiting for the source here fails this readiness timeout.
        let received = result_receiver.recv_timeout(Duration::from_secs(1));
        // Timeout detaches the worker; joining a blocked thread would defeat the bounded wait.
        let (initial, published) = match received {
            Ok(result) => {
                worker_thread.join().expect("snapshot worker panicked");
                result
            }
            Err(RecvTimeoutError::Disconnected) => {
                worker_thread.join().expect("snapshot worker panicked");
                panic!("snapshot worker disconnected");
            }
            Err(RecvTimeoutError::Timeout) => {
                panic!("snapshot operations blocked on a hanging source");
            }
        };
        assert_eq!((initial, published), (Vec::new(), expected));
    }
}
