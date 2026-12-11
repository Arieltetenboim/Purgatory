# Server gameplay module review

**Status** — Proposed follow-up. Reviewed on DEV at `9d97763`.

## Findings

[gameplay.rs](../apps/server/src/network/gameplay.rs) contains 11,049 lines at the reviewed revision. The inline test block accounts for 5,493. The production module also incorporates 1,932 lines from `durable_owner_methods.rs` through `include!`. Moving tests improves navigation immediately. Future feature work also needs a clear home for command handling, session authority, persistence and replication.

Keep `GameplayOwner` as the authoritative coordinator. Keep `drain` and `simulate_tick` readable together so command ordering, authority checks, simulation steps, health persistence and snapshot publication can be reviewed in execution order. The expected benefit is maintainability. Server capacity was not measured.

## Suggested implementation order

| Slice | Change | Acceptance criteria |
| --- | --- | --- |
| 1. Tests and channels | Extract the inline tests to `gameplay/tests.rs`. Move the command types, `GameplayTx` and channel construction to a child module. | Preserve existing test discovery, including nested test includes. Existing callers compile with the same import paths. Queue bounds and dispatch order stay identical. |
| 2. Development commands and snapshots | Extract development handlers and the owner-side snapshot publication method into separate child modules. | Development commands continue to use shared gameplay operations. Snapshot publication keeps its tick position and uses existing replication policy and fan-out. |
| 3. Player commands | Group ability, equipment and interaction handlers by player action, one domain per change. | Each request can be traced through authorization, world mutation and response. Simulation rules retain their existing owner. |
| 4. Session authority and persistence | Trace entry, restore, authority loss and late persistence results before extracting lifecycle or durable methods. | Verify a disconnect and reconnect while an equipment or pickup operation is pending. Check which session receives the result and that a retried operation applies only once. |

## Verification for the implementation

Before the first move, record the discovered server tests with `cargo test -p purgatory-server -- --list`. Compare discovery after extraction and run the affected tests. Check held movement across death and respawn, stale input after a map transition, and pending durable operations across disconnect. Run `cargo test -p purgatory-server` and the repository quality gate before integration. If an extraction requires a new writer to world state, a change to tick order or a persistence contract change, review that decision separately before proceeding.
