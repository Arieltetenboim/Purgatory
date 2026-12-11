# Phase 12 C5: Backup and verified restore

Status: rehearsal recorded for the existing PostgreSQL architecture. Production behavior is unchanged. Phase 12 remains open. Root `PHASE` stays `12.12C`. This record is not production disaster-recovery certification.

Baseline: `phase12/c4-map-channel-continuity` at `9f0f7c409ddbe8fc7944da98631170011e7f2029`.
Branch: `phase12/c5-backup-restore`.
Database: disposable `postgres:18` container `purgatory-12c-c5`, maintenance database `purgatory_12a_test` on `127.0.0.1:5433`. Source database `p12a_db_c5_src`. Restore databases `p12a_db_c5_rst` and `p12a_db_c5_old`. Schema `purgatory_game`. Deployment id `p12a-c5`. `Purgatory_dev` was not used.

The recovery procedure is in [`PHASE_12_C5_RECOVERY_PROCEDURE.md`](PHASE_12_C5_RECOVERY_PROCEDURE.md).

## Representative committed state

The source database was created with the existing disposable administration path: distinct non-superuser migration and runtime roles, `create_database`, schema `purgatory_game`, and deployment id `p12a-c5`.

Character `Mira` (`CharacterId(1)`, login `alice`) then received committed durable state through the persistence service:

| Field | Committed value at the current backup |
|---|---|
| Items | `ItemInstanceId(1)` content `30011` in inventory slot 0; `ItemInstanceId(3)` content `30012` in inventory slot 2; `ItemInstanceId(5)` content `30011` in inventory slot 3 |
| Equipment | `ItemInstanceId(2)` practice sword content `30006` equipped in `weapon` |
| Learned ability | Dash `40003` |
| NPC facts | `welcome.workshop.package_at_inn` = true; NPC met `npc.welcome.traveler_stayed`; dialogue heard NPC `20001` beat `intro` |
| HP | `current_health` 12, `health_revision` 1 |
| Revisions | `persistence_revision` 8, `restore_revision` 7 |
| Restore | `map.map2` / `default` |
| Retired item | `ItemInstanceId(4)` content `30011`, state `retired`, id kept |
| Allocators | `next_character_id` 2, `next_item_instance_id` 6 |

The acknowledged reward command identity, recorded independently of the backup, is `c5-reward-narrative`. Its stored result is revision 5 and minted item 3.

The later acknowledged command identity, also recorded independently, is `c5-later-ack`. Its stored result is revision 8 and minted item 5.

## Independent expected record

Before each dump, the committed rows were copied into an expected record outside the backup: durable metadata, migration versions and body digests, users, character revisions, HP, restore intent, item rows, facts, NPC state, learned abilities, and durable command keys with request and result digests.

Verification compared the restored database to that independent record.

## Backup and restore

`pg_dump` 18.6 wrote custom-format archives. The current archive is 33466 bytes. The earlier archive, taken before `c5-later-ack`, is 33433 bytes.

Each archive was restored with `pg_restore --exit-on-error` into a separate empty disposable database on the same cluster. Database `CONNECT` for the runtime and migration roles, and `CREATE` for the migration role, were granted after restore because those database-level grants are not part of the dump.

## Verified invariants

- Restored durable state matched the independent current record, including items, equipment, learned Dash, NPC facts, HP, revisions, restore intent, retired item 4, and allocator values.
- Migration history versions 1 through 4 matched the recorded body digests.
- Deployment identity remained `p12a-c5`, and cutover remained `fresh`.
- Retrying `c5-later-ack` and `c5-reward-narrative` returned the stored minted ids and revisions. Item count and character revision stayed unchanged, and the restored fingerprint still matched the independent current record.
- `PersistenceService::admit` granted a lease for the restored character. The admission restore carried HP 12, `map.map2` / `default`, the equipped sword, bag and reward items, the later item, learned Dash, and the NPC fact and met marker. Retired item 4 stayed retired.
- After that admission, unequip of the restored sword committed at revision 9, and re-equip then committed. The character resumed durable operations on the restored database.
- The earlier backup restored to the independently recorded pre-later state: revision 7, `c5-later-ack` absent, item 5 absent. Compared with the independent later record, that restore was recognized as outdated.

## Measured results

| Measurement | Value |
|---|---|
| `fsync` | `on` |
| `synchronous_commit` | `on` |
| `full_page_writes` | `on` |
| `wal_level` | `replica` |
| `archive_mode` | `off` |
| Current backup duration | 249 ms |
| Current restore duration | 754 ms |
| Earlier backup duration | 371 ms |
| Earlier restore duration | 479 ms |
| Current dump size | 33466 bytes |

Durations are wall time of one local `pg_dump` or `pg_restore` on this machine against the disposable container. They are not a recovery-time objective.

## Skipped checks

- Server process startup against the restored database was not run. UDP `127.0.0.1:5001` was already held by the existing development `purgatory-server`. That process was left running. The server binds that port before it opens PostgreSQL, so a second process could not reach the restored database. Admission was exercised through `PersistenceService::admit`, the path the server uses after startup.
- Normal-client login, visual recovery, and a client retry of a lost reply were not exercised.
- C0 through C4 suites were not repeated.
- Physical base backup, WAL archive, point-in-time recovery, replica failover, and a restore onto another host were not run.
- Hardware power-loss durability was not tested.

## Recovery limitations

- A logical `pg_dump` contains committed state at the dump snapshot. A command acknowledged after that snapshot is absent from the archive.
- A backup restored behind an already acknowledged command cannot provide zero loss of acknowledged commits. The earlier archive restored cleanly and still lacked `c5-later-ack`.
- `archive_mode` is off, so this rehearsal has no write-ahead-log archive and no point-in-time recovery.
- Database-level role grants must be reapplied on the destination. Role names must already exist on the destination cluster.
- Character leases and channel generations are ordinary tables. This rehearsal released the channel before the dump. A dump taken while a lease is live restores that lease until it expires or is released.
- Ordinary unclaimed ground is runtime state. This rehearsal retired the dropped item before the dump. Startup retirement of leftover ground was not part of this restore.
- Same-cluster restore does not prove a host move, credential rotation, or remote TLS.
- These measurements do not certify production disaster recovery, a recovery-point objective, or a recovery-time objective.

## Persistence impact

This slice records a disposable backup and restore rehearsal. It does not change authored content, durable schema, protocol, or the production writer. No production defect was confirmed, and no production code was changed.
