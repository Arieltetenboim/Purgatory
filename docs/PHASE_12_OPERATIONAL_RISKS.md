# Phase 12 known operational risks

Status: living list for Phase 12 continuity operations. Phase 12 is
engineering-closed (`PHASE` = `12.closeout`); production ops remain unverified.
See [`PHASE_12_FINAL_CLOSEOUT.md`](PHASE_12_FINAL_CLOSEOUT.md).

## Accepted / mitigated in C7R revised Option A

| Risk | Mitigation |
|---|---|
| Cross-process admit after lease expiry resets unstaged cooldowns | Admission-time `continuity=live`; expiry alone → `Unresolved` |
| Logout-time fence fails when Postgres is down at staging | Marker created at admit; process-local `PendingHandoff` |
| Ordinary login treated as crash recovery | Operator token + holder fence required (ADR-0075); claim-scoped auto-settle is ADR-0087 only |
| Expired recovering lease silently grants play | Ordinary admit still blocked while `recovering` |
| Startup auto-clears abandoned markers | Forbidden; list/log only (claim-scoped ADR-0087 exception after channel generation expiry) |

## Remaining accepted limitations

| Risk | Owner acceptance |
|---|---|
| Abrupt process crash loses unstaged cooldowns | Yes — exception does not weaken economic durability |
| Unresolved characters unavailable until authorized recovery | Yes — availability cost of fencing |
| Lease expiry mistaken for crash | Explicitly not proof; recovery remains operator-authorized |
| Controlled migration `0006` requires stopped servers | Documented prerequisite |

## Mitigated in final closeout (C9) — still not a Phase 12 exit

- Normal-operation pending-handoff recovery (no shutdown/login required)
- Pending-handoff capacity refusal without silent eviction
- Truthful shutdown fields: pending remaining + channel release failure
- Authority-loss logout retains same-process recoverable handoff

## Future Server Administration must address

- Graceful shutdown confirmation UX / Hub surfacing of settlement reporting
- Maintenance mode / controlled restart
- Unresolved-session inspection UI
- Richer pending-handoff operator diagnostics
- Authorized recovery workflow with audit logging
- Safe resolution of abandoned continuity markers after confirmed fencing

Until that tooling exists, operators use:

```text
purgatory-server --continuity-list-unresolved
purgatory-server --continuity-crash-recover --login <dev> --character <u64> --expected-holder <process-id>
```

with `PURGATORY_CRASH_RECOVERY_TOKEN` set. See
[`SERVER_ADMINISTRATION_ROADMAP.md`](SERVER_ADMINISTRATION_ROADMAP.md).
