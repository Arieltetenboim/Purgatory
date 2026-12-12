# Server Administration roadmap

Status: **future work**. Not started in Phase 12. Root `PHASE` is independent.

This roadmap records operator/control-plane needs exposed by Phase 12 continuity
(ADR-0075). Do not build the administration GUI during Phase 12.

## Required capabilities

1. **Graceful shutdown and confirmed session settlement**
   - Drain gameplay, settle pending handoffs, report unsettled characters.
2. **Controlled restart and maintenance mode**
   - Refuse new admits while preserving unresolved continuity correctly.
3. **Detection and inspection of unresolved sessions**
   - Surface `continuity`, `holder_process_id`, generation, expiry.
4. **Pending handoff diagnostics**
   - Process-local pending counts and character ids for the live process.
5. **Authorized recovery after confirmed process termination or fencing**
   - Operator token + expected holder fence; settlement-only authority.
6. **Safe resolution of abandoned continuity markers**
   - Never silent auto-clear at startup; explicit recovery or settle paths.
7. **Audit logging of recovery actions**
   - Who recovered which character/generation/holder, with outcome.

## Phase 12 minimum (shipped without GUI)

| Command / path | Purpose |
|---|---|
| Startup unresolved list (log only) | Detect; do not clear |
| `--continuity-list-unresolved` | Operator inspection |
| `--continuity-crash-recover --login --character --expected-holder` | Fenced settlement |
| `PURGATORY_CRASH_RECOVERY_TOKEN` | Recovery authority secret |

Same-process outage recovery uses the live server's `PendingHandoff` and
`reclaim_outage_lease`; it is not a crash-recovery path.

## Explicit non-goals for Phase 12

- Administration GUI / Hub control plane
- Automatic crash detection that clears continuity
- Per-activation durable writes
- Weakening economic or ownership guarantees
