# Phase 13 — Player Experience & Character Systems Foundation

**Status: officially active (owner instruction, 2026-12-13); implementation acceptance open; character-system scope extension approved 2026-12-14.**
Tracking: [GitHub #145](https://github.com/Arieltetenboim/Purgatory/issues/145). Docs alignment: [#161](https://github.com/Arieltetenboim/Purgatory/pull/161).

## Entry and objective

Phase 12 was [engineering-closed](PHASE_12_FINAL_CLOSEOUT.md) on 2026-12-12, not production-certified. Make the existing gameplay foundations usable through normal production player-facing flows without requiring developer diagnostics. Preserve server authority, continuity and existing ownership boundaries. The owner expanded Phase 13 on 2026-12-14 to include the authoritative character-system foundations behind the existing UI. See [`PHASE_13_CHARACTER_SYSTEMS.md`](PHASE_13_CHARACTER_SYSTEMS.md).

This is the canonical Phase 13 scope on DEV. The original foundation was implemented on `phase13/player-experience-foundation` and integrated into `DEV` by [#159](https://github.com/Arieltetenboim/Purgatory/pull/159) at `0b9d08f`. Its historical inspected branch revision is [33fa00a](https://github.com/Arieltetenboim/Purgatory/commit/33fa00a291246ccaabb39318d513e94ee8a591b6) (VERSION 12.1.29); DEV baseline was `8598743c3fe0b5bf6d1e802f957db3f231fe1bd6` (VERSION 12.1.24). [Branch implementation evidence](https://github.com/Arieltetenboim/Purgatory/blob/33fa00a291246ccaabb39318d513e94ee8a591b6/docs/PHASE_13_PLAYER_EXPERIENCE.md) and [recorded test gates](https://github.com/Arieltetenboim/Purgatory/blob/33fa00a291246ccaabb39318d513e94ee8a591b6/docs/TEST_GATES.md) are revision-specific, not acceptance of DEV.

Root `PHASE` on `DEV` is `13` (owner instruction 2026-12-14: Phase 12 closed, Phase 13 active with 13A–13E and F1–F4 done). Opening/integrating the phase is **not** authorization to mark it GREEN: owner visual acceptance remains pending (#145).

## Scope and observable acceptance

| Slice | Objective | Acceptance evidence required |
|---|---|---|
| 13A | Production input and UI window routing | Enter login parity; shortcuts I/O/C/K and Settings entry; Escape closes all visible player windows or opens Settings if none were open (#154; owner clarification); normal input/focus behavior |
| 13B | Transition readiness | Fade reveals a render-ready destination frame; correct epoch/address, local pose and camera; recover on late readiness, diagnose terminal failure |
| 13C | Production channel selection/change | Server-authoritative admission and change; explicit invalid/Busy rejection, timeout and no spoofed labels; preserve character continuity |
| 13D | Basic attack | No weapon resolves to Punch; equipped weapon uses its valid mapped attack; invalid mapping rejects; native animation proof |
| 13E–13G | HUD, Attributes, Skills | Native 1280×720 and 1920×1080 checks; no obsolete Health debug HUD, no overlap, readable text, HP fill/trail and live authority; confirm latest owner-approved viewport policy |
| 13E.2 | HUD Art Kit V1 | Verify production skin and layout; reserved chat/extra meters stay preview-only until authoritative systems exist |
| F1–F4 | Corrective pass | Regression checks for late transition, pending channel lifecycle, production channel paths and truthful Skills display |

The branch report records implementation for 13A–13G and F1–F4, plus UI modularization and HUD integration. The branch TEST_GATES records an automated pass on 2026-12-12. Native visual acceptance remains explicitly open; the recorded pass does not certify the current integration candidate.

## Character-system extension (approved scope; design in progress)

- Reproduce the high-priority gameplay defects (#146–#149); resolve or explicitly defer defects against current DEV. Preserve the original foundation acceptance criteria.
- Establish the six primary attributes and a reusable authoritative derived-value/modifier path (#11); define the minimum stacking and ownership rules before implementation.
- Complete the defense and attack formula design before implementing the relevant combat calculations; defense was agreed in discussion but exact expression is not yet recovered, attack remains open.
- Establish equipment effects/continuous requirements, skill foundations and manual attribute/skill allocation, with minimum live UI and persistence proofs for the actual implemented state.
- Split implementation into narrow slices after the design and dependency order are agreed. No blanket authorization for a new 13H or a complete progression/economy system.
- Candidate Phase 14: larger player UI/interaction foundation after these mechanics are available. Existing UI correctness and the minimum UI needed for current gameplay stay in Phase 13.

## Authority and non-goals

- UI is presentation/input routing; authoritative values are sourced from existing frontend, replica, grant and equipment owners. Do not invent level, profession, MP, stamina, XP, skill ranks or readiness. Fixture previews remain diagnostics-only.
- Reuse existing world transition, channel, ability and persistence owners. No parallel authority; any new durable character state requires an explicitly scoped persistence contract and migration, not a change under this documentation task.
- Chat, economy, trade, complete progression/content balancing, distributed topology and unrelated infrastructure are outside this extension. Do not invent formulas, rank/point rules or new sub-stage IDs before design approval.
- Phase 12 native dual-GUI isolation, production operations and capacity certification remain deferred as recorded in its closeout.
- Historical master execution plan used Phase 13 for a scalability harness. It is historical, not the current phase sequence; retain scale measurement as separately scoped work.

## Native acceptance matrix (`phase13/continue-from-dev`)

Record results against the revision under test. Automation alone does **not** close #145 or promote PHASE/VERSION. This agent session has no interactive game display; remaining native rows stay **PENDING**.

| Gate | Status | Notes |
|---|---|---|
| 13A login Enter | **PENDING** | Requires native client + display |
| 13A shortcuts I/O/C/K/Settings | **PENDING** | Requires native client + display |
| 13A Escape close-all / open Settings (#154) | **FIXED (unit)** / **PENDING** native | Client unit tests green; visual confirm still required |
| 13B map transition readiness | **PENDING** | Requires native multi-map run |
| 13C channel admission/change | **PENDING** | Requires native multi-client or operator path |
| 13D Punch vs weapon / invalid reject | **PENDING** | Requires native combat UI |
| 13E–13G + 13E.2 HUD layouts | **PENDING** | Requires 1280×720 and 1920×1080 observation |
| F1 transition regression | **PENDING** | Manual |
| F2 channel regression | **PENDING** | Manual |
| F3–F4 Skills authority | **PENDING** | Manual / prior unit coverage on DEV |
| D — Two independent accounts/clients | **PENDING** | Same-channel visibility, movement/combat presentation, different-channel isolation, reunion after transfer, independent monster/loot, disconnect/reconnect, no duplicated characters. Explicitly deferred for later native acceptance — do not classify as passed. |
| E — Capacity | **PENDING** | Two channels with capacity 1; full destination non-selectable; authoritative capacity enforcement; refresh after a player leaves. Explicitly deferred — do not classify as passed. |
| B3 — Intentional stop and process adoption | **PENDING** | Confirm intentionally stopped processes are not re-adopted while exiting; confirm proper graceful restart. |
| F — Large topology | **PENDING** | Nine-channel operational readiness; vertical layout owner-accepted; horizontal layout still requires correction evidence. |

## Foundation bug triage (#146–#149, #154)

Blocking rule: character-systems **design** may proceed in parallel. Only defects that break authority / movement / ability / persist continuity that new systems will sit on block **future implementation**.

| Issue | Topic | Disposition | Foundation-blocking? |
|---|---|---|---|
| #154 | Escape closes all / opens Settings; HUD launchers toggle | **Fixed** on `phase13/continue-from-dev` (`apps/client/src/app.rs`); unit tests green | No (UX shell); still needed for 13A native accept |
| #148 | Dash off map edge into void | **Fixed** in FOOTNOTE `glue_to_support` miss arm: clamp X + retry before fall; regression tests added | **Yes** for movement authority edge correctness; not for design docs |
| #147 | Dash flickers/fails after death/respawn | **Fixed** on `phase13/continue-from-dev` — do not predict/present/arm Dash during `RespawnRecovery`; consume press without client cooldown write. Server Busy/ActorDead gates remain | **Yes** (predicted ability gate before server accept) |
| #146 | Respawn camera/pose snap | **Fixed** — while local `RespawnRecovery` oneshot is active, prediction samples idle but keeps held locomotion keys; first post-recovery tick can send held direction | **Yes** (prediction must honor authoritative locks) |
| #149 | Held Punch fails to cycle | **Fixed** — track `ability_held`; auto-fire at legal gaps; restart Attack clip when oneshot `until_tick` refreshes | **Yes** (shared basic-attack + Attack oneshot path) |

## World entry (13.2 design)

On `phase13/continue-from-dev`, Lobby roster and creation are implemented. L3 acceptance remains open. The playable channel frontend stays until native Lobby parity. Complete the current World Session work before resuming attributes and combat formulas. See [world entry](PHASE_13_2_WORLD_ENTRY.md) and the [World Session plan](PHASE_13_2_WORLD_SESSION_PLAN.md) for scope, H1/H2 and separate native acceptance.

## Acceptance and integration

1. Record the native normal-player checks above with diagnostics closed and the actual revision; exercise failure/retry paths as appropriate.
2. Run relevant regression checks and the repository integration gate on the candidate; retain exact results and limitations.
3. Resolve or explicitly defer findings with owner approval. Record manual acceptance separately from automated results.
4. The original foundation is already integrated via #159; record acceptance of the actual integrated revision and each subsequent character-system slice. Root `VERSION` **`13.0.0`** is the Phase 13 DEV baseline (not Phase completion); `PHASE` stays `13`. PROD `master` remains at its last stable cut (`12.0.0`) until a later owner promotion. Owner visual acceptance (#145) remains open. No master/PROD promotion is implied.

Phase 13 remains active/open until the original foundation and the approved character-system scope have appropriate acceptance evidence and owner approval. Do not rewrite earlier dated reports.
