# Phase 12 closeout requirements

Status: **open / formal exit BLOCKED**. This checklist does not authorize
advancing root `PHASE` or calling Phase 12 GREEN. Engineering candidate:
[`PHASE_12_FINAL_CLOSEOUT.md`](PHASE_12_FINAL_CLOSEOUT.md) on
`fix/phase12-final-closeout` (`VERSION` 12.1.24). Harness isolation and C9
repairs are evidenced; GUI dual-client live-path proof and explicit owner
`PHASE` decision remain outstanding.

## Already recorded (not exit)

- 12A–12C accepted; C4–C8 evidence recorded; C7R cooldown continuity implemented
  with admission-time continuity (ADR-0075).
- Measured load (C6) is not a capacity claim.
- Abrupt process-crash unstaged cooldown loss remains an accepted exception.

## Required before Phase 12 exit

1. Owner-private baseline/resync and failure visibility proof.
2. Two-character isolation proof under the live client path.
3. Database recovery/backup rehearsal against the exit bar (beyond C5 development evidence).
4. Measured-load review against the exit bar (beyond C6 development evidence).
5. Continuity operations readiness:
   - Graceful shutdown settles unresolved sessions.
   - Operators can list unresolved sessions without auto-clear.
   - Authorized crash recovery after confirmed process termination/fencing.
   - Audit trail for recovery actions (future Server Administration).
6. Explicit owner decision to advance `PHASE` / cut PROD.

## Continuity operational gate (C7R revised Option A)

| Requirement | Gate |
|---|---|
| Ordinary login cannot authorize crash recovery | Automated `postgres_12c_c7r_*` |
| Foreign process cannot bypass unresolved continuity | Automated |
| Expired recovery authority cannot grant gameplay | Automated |
| Pending absolute deadlines preserved on outage recovery | Automated |
| Clean shutdown settles sessions | Automated + shutdown path |
| Committed economic state protected under recovering | Automated |
| Startup never auto-clears unresolved markers | Contract + startup log |

See [`PHASE_12_C7R_COOLDOWN_CONTINUITY.md`](PHASE_12_C7R_COOLDOWN_CONTINUITY.md),
[`PHASE_12_OPERATIONAL_RISKS.md`](PHASE_12_OPERATIONAL_RISKS.md), and
[`SERVER_ADMINISTRATION_ROADMAP.md`](SERVER_ADMINISTRATION_ROADMAP.md).
