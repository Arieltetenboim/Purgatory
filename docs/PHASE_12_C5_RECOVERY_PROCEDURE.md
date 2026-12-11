# Phase 12 C5 recovery procedure

This is the disposable rehearsal procedure for a logical PostgreSQL backup and a verified restore. It uses the existing database administration path and `pg_dump` / `pg_restore`. It is not a production disaster-recovery runbook and it does not certify disaster recovery.

Never point these steps at `Purgatory_dev`. Use a disposable local container and database names that start with `p12a_db_`. Keep passwords in the process environment. Do not write them into the repository, logs, or this document.

## Prepare

1. Start a disposable `postgres:18` container bound to `127.0.0.1:5433`. Do not use the development server on `127.0.0.1:5432`.
2. Create distinct non-superuser migration and runtime roles on that container.
3. Create the source database with the existing disposable administration path, schema `purgatory_game`, and a deployment id that is not `purgatory-dev`. The database name must start with `p12a_db_`.
4. Open the source database with the runtime role. Create the representative character state through the persistence service: inventory items, equipped item, learned ability, NPC fact, NPC-met marker, dialogue-heard beat, stored HP, revisions, and a retired item id.
5. Record each acknowledged command key, its stored result, and the expected durable rows in a file outside the backup.
6. Release any channel claim held for the seed. Record `fsync`, `synchronous_commit`, `full_page_writes`, `wal_level`, and `archive_mode`.

## Back up

1. If an outdated-backup check is required, take the earlier archive after the independent record is written and before the later acknowledged command.
2. Commit the later acknowledged command. Write the later command identity and the expected state independently of the backup.
3. Run `pg_dump` in custom format against the source database. Record the backup duration and archive size.

```text
pg_dump -h 127.0.0.1 -p 5433 -U postgres -d p12a_db_c5_src -Fc --no-password -f <archive>
```

## Restore

1. Create a separate empty disposable database. Do not restore over the source database, and do not restore over `Purgatory_dev`.
2. Restore the archive into that database and stop on the first error.

```text
pg_restore -h 127.0.0.1 -p 5433 -U postgres -d p12a_db_c5_rst --exit-on-error --no-password <archive>
```

3. Grant `CONNECT` on the restored database to the runtime and migration roles, and `CREATE` to the migration role. Those database-level grants are not stored in the dump.
4. Record the restore duration.

## Verify

1. Compare restored durable metadata, migration history, deployment identity, character rows, items, equipment, facts, NPC state, learned abilities, retired ids, and durable command keys with the independent expected record.
2. Open the restored database with the runtime role and the stored deployment id.
3. Retry each recorded acknowledged command key with the original command. The stored result must return, and item count plus character revision must stay unchanged.
4. Admit the restored character through the existing admission path. Confirm the restored items, equipment, learned ability, NPC facts, HP, and restore location. Then commit a later durable operation with the granted lease.
5. Restore the earlier archive into another separate disposable database. Compare it with the independent later record. Treat the backup as outdated when the later acknowledged command key is absent, the character revision is behind that record, and the later item is absent.

## Stop conditions

- A missing later acknowledged command means the archive is behind that commit. Do not treat that restore as current.
- A deployment id or migration history that does not match the independent record fails verification.
- Do not repair a failed restore by writing `Purgatory_dev`, creating a blank character, or replaying an acknowledged command as a new command.
- Do not start admission against a restore that has not passed the independent comparison.

## Limitations

This procedure restores one logical dump onto the same disposable cluster. It does not configure WAL archiving, replicas, or a production recovery objective. A backup taken before a later acknowledged command restores the earlier committed state and must be recognized as outdated before admission is treated as current.
