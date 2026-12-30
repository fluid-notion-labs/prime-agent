# pa-complete

`pa-complete` matches labels against an in-memory snapshot. Sources refresh asynchronously; `Index::publish` replaces the snapshot after a source resolves, while `Index::complete` only reads the current snapshot.

## Scope

- Define `Candidate` (label plus detail text), label normalization, and the `Source` contract.
- Publish asynchronously loaded candidates and complete prefixes synchronously.
- Rank prefix matches before other substring matches, then by label with stable ties.

## Non-goals

- Reading files, refs, sessions, or daemon state.
- Fuzzy matching, recency ranking, or interactive UI state.
- Workspace crate dependencies and third-party dependencies.

## Public API

`Candidate`, `Source`, `Index`, and `normalize_label`. Callers own candidate labels and source snapshots; the index snapshot is private.

## Dependencies

None.

This leaf crate has no tracing dependency; instrumentation lives at the consumer's call site.
