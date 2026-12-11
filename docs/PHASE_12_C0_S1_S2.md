# Phase 12 C0: S1 and S2 diagnostic evidence

Status: investigation only. Production behavior is unchanged. Phase 12 remains open.

Baseline: `origin/DEV` at `9d977635931d753cd1c2a43b0723bc44174a028d`.
Branch: `phase12/c0-s1-s2-diagnostics`.
Database: disposable `postgres:18` container `purgatory-12c-c0`, database `purgatory_12a_test` on `127.0.0.1:5433`. `Purgatory_dev` was not used.

## Commands

```text
cargo test -p purgatory-server --bin purgatory-server c0_unknown_retry_key_after_successful_snapshot_report -- --ignored --nocapture
cargo test -p purgatory-server --bin purgatory-server postgres_12c_c0 -- --ignored --nocapture --test-threads=1
cargo test -p purgatory-persistence --lib c0_stale_snapshot_returns_success_without_changing_committed_revision -- --ignored --nocapture --test-threads=1
```

The contract assertions in the S1 and S2 diagnostics fail while the defects are present. That failure is the reproduction record.

## S1 — CONFIRMED

Unknown `place_new` retry keeps the original key when no snapshot report is adopted.

Observed control:

```text
C0_S1_CONTROL original_key=c1-r1-pickup-new-15233829208808488961 retry_key=c1-r1-pickup-new-15233829208808488961 items_after_commit=[ItemInstanceId(1)] revision_after_commit=2
C0_S1_CONTROL retry_minted=[ItemInstanceId(1)] items_after_retry=[ItemInstanceId(1)] revision_after_retry=2
```

Observed defect path:

```text
C0_S1 original_key=c1-r1-pickup-new-9298699372315279361 original_expected=[(CharacterId(1), 1)] session_before=1 items_after_commit=[ItemInstanceId(1)] revision_after_commit=2 session_after_snapshot=2 db_revision_after_snapshot=2 db_health_revision=1 saved=[(CharacterId(1), 2)] retry_key=c1-r2-pickup-new-9298699372315279361 retry_expected=[(CharacterId(1), 2)] retry=err <postgresql>: conflict: unique constraint item_live_inventory_slot items_after_retry=[ItemInstanceId(1)] revision_after_retry=2
C0_S1 duplicate_probe=moved_to_slot_1 revision_before_probe=3 probe=Ok(DurableCommandResult { revisions: [(CharacterId(1), 4)], minted_item_ids: [ItemInstanceId(2)] }) items=[ItemInstanceId(1), ItemInstanceId(2)]
C0_S1 items_after_settle=[ItemInstanceId(1), ItemInstanceId(2)] world_inventory=[] last_pickup=Some(PickupRejected { seq: 1, reason: StateBlocked }) session_after_settle=2
```

Unit observation:

```text
C0_S1_UNIT original_key=c4-r1-drop-3809540918155935745 retry_key=c4-r2-drop-3809540918155935745 retry_expected=[(CharacterId(4), 2)] session=2
```

The original command key changed. The stored result was not returned. The first retry did not mint a second item because slot 0 was still occupied. After that item was moved to slot 1, the rewritten command minted `ItemInstanceId(2)`. The committed pickup was then rejected as `StateBlocked`, and `World` inventory stayed empty.

## S2 — CONFIRMED

Persistence observation:

```text
C0_S2_STORE stale_result=Ok(()) revision_before=3 revision_after=3 restore_before=map.map2/kept restore_after=map.map2/kept health_before=Some(8000) health_after=Some(4000) health_revision_before=1 health_revision_after=2
```

A stale snapshot returns success, leaves `persistence_revision` unchanged, and can still write a newer `health_revision`.

Session observation:

```text
C0_S2 session_before=1 db_before=1 health_before=None snapshot_revision=2 queued=[2] session_while_stalled=1 db_advanced=3 restore_advanced=map.map1/default health_advanced=None health_revision_advanced=0 saved=[(CharacterId(1), 2)] db_after_stale=3 restore_after=map.map1/default health_after=Some(15000) health_revision_after=1 session_after=2 items=[ItemInstanceId(1), ItemInstanceId(2)]
```

The ignored stale snapshot reported success for revision 2. The session `committed_revision` advanced from 1 to 2. The committed database revision stayed 3. Restore stayed `map.map1/default`. The stale snapshot also wrote health `15000` at health revision 1.

## C1

C1 keeps the C0 reproductions as regressions. A submitted durable command keeps its identity, expected revisions, and payload across an unknown retry. A snapshot report advances the session revision only when the restore was applied. An ignored stale snapshot can still persist a newer health revision, and that health write does not advance `committed_revision`.
