## Added

- Rolling context summaries (phase 1): an opt-in background job summarises durable session chunks as context grows, and a later compaction folds those chunks instead of re-summarising the whole history. Configure with `compaction.rolling` (`enabled`, `softPercent`); off by default.
