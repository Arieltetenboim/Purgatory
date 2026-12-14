# Phase 13 — Player Experience Foundation

**Status: officially active (owner instruction, 2026-12-13); implementation acceptance open.**
Tracking: [GitHub #145](https://github.com/Arieltetenboim/Purgatory/issues/145).

## Entry and objective

Phase 12 was [engineering-closed](PHASE_12_FINAL_CLOSEOUT.md) on 2026-12-12, not production-certified. Make the existing gameplay foundations usable through normal production player-facing flows without requiring developer diagnostics. Preserve server authority, continuity and existing ownership boundaries.

This is the canonical Phase 13 scope on DEV. Implementation is on `phase13/player-experience-foundation`. The inspected branch revision is [33fa00a](https://github.com/Arieltetenboim/Purgatory/commit/33fa00a291246ccaabb39318d513e94ee8a591b6) (VERSION 12.1.29); DEV baseline was `8598743c3fe0b5bf6d1e802f957db3f231fe1bd6` (VERSION 12.1.24). [Branch implementation evidence](https://github.com/Arieltetenboim/Purgatory/blob/33fa00a291246ccaabb39318d513e94ee8a591b6/docs/PHASE_13_PLAYER_EXPERIENCE.md) and [recorded test gates](https://github.com/Arieltetenboim/Purgatory/blob/33fa00a291246ccaabb39318d513e94ee8a591b6/docs/TEST_GATES.md) are revision-specific, not acceptance of DEV.

Root `PHASE` on `integration/unified-mmo-foundation` is `13` (owner instruction 2026-12-14: Phase 12 closed, Phase 13 active with 13A–13E and F1–F4 done). Opening/integrating the phase is **not** authorization to mark it GREEN: owner visual acceptance remains pending (#145).

## Scope and observable acceptance

| Slice | Objective | Acceptance evidence required |
|---|---|---|
| 13A | Production input and UI window routing | Enter login parity; shortcuts I/O/C/K and Settings entry; Escape closes topmost layer without reopening; normal input/focus behavior |
| 13B | Transition readiness | Fade reveals a render-ready destination frame; correct epoch/address, local pose and camera; recover on late readiness, diagnose terminal failure |
| 13C | Production channel selection/change | Server-authoritative admission and change; explicit invalid/Busy rejection, timeout and no spoofed labels; preserve character continuity |
| 13D | Basic attack | No weapon resolves to Punch; equipped weapon uses its valid mapped attack; invalid mapping rejects; native animation proof |
| 13E–13G | HUD, Attributes, Skills | Native 1280×720 and 1920×1080 checks; no obsolete Health debug HUD, no overlap, readable text, HP fill/trail and live authority; confirm latest owner-approved viewport policy |
| 13E.2 | HUD Art Kit V1 | Verify production skin and layout; reserved chat/extra meters stay preview-only until authoritative systems exist |
| F1–F4 | Corrective pass | Regression checks for late transition, pending channel lifecycle, production channel paths and truthful Skills display |

The branch report records implementation for 13A–13G and F1–F4, plus UI modularization and HUD integration. The branch TEST_GATES records an automated pass on 2026-12-12. Native visual acceptance remains explicitly open; the recorded pass does not certify the current integration candidate.

## Authority and non-goals

- UI is presentation/input routing; authoritative values are sourced from existing frontend, replica, grant and equipment owners. Do not invent level, profession, MP, stamina, XP, skill ranks or readiness. Fixture previews remain diagnostics-only.
- Reuse existing world transition, channel, ability and persistence owners. No new database migration or parallel authority.
- New progression/stat systems, chat, economy, trade, combat formulas, distributed channel topology, production authentication and production capacity are separate scopes. No 13H is authorized here.
- Phase 12 native dual-GUI isolation, production operations and capacity certification remain deferred as recorded in its closeout.
- Historical master execution plan used Phase 13 for a scalability harness. It is historical, not the current phase sequence; retain scale measurement as separately scoped work.

## Acceptance and integration

1. Record the native normal-player checks above with diagnostics closed and the actual revision; exercise failure/retry paths as appropriate.
2. Run relevant regression checks and the repository integration gate on the candidate; retain exact results and limitations.
3. Resolve or explicitly defer findings with owner approval. Record manual acceptance separately from automated results.
4. Integration into DEV still requires explicit owner merge of #159. Root `VERSION` **`13.0.0`** is the Phase 13 DEV baseline (not Phase completion); `PHASE` stays `13`. PROD `master` remains at its last stable cut (`12.0.0`) until a later owner promotion. Owner visual acceptance (#145) remains open. No master/PROD promotion is implied.

Phase 13 remains active/open until its acceptance is recorded. Do not rewrite earlier dated reports.
