# Phase 13 — Multiplayer & Client Foundations

**Active.** Opened 2026-12-13. The owner revised the scope on 2026-12-17. Acceptance remains open.
Tracking: [GitHub #145](https://github.com/Arieltetenboim/Purgatory/issues/145). Use the [acceptance matrix](PHASE_13_ACCEPTANCE.md) for the integrated candidate. The scope in [#161](https://github.com/Arieltetenboim/Purgatory/pull/161) is historical.

## Entry and objective

Phase 12 was [engineering-closed](PHASE_12_FINAL_CLOSEOUT.md) on 2026-12-12, not production-certified. Make the existing gameplay foundations usable through normal production player-facing flows without requiring developer diagnostics. Preserve server authority, continuity and existing ownership boundaries.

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

## Multiplayer acceptance

Use the [stage checks](PHASE_13_ACCEPTANCE.md) alongside the original native matrix below. Stage labels are planning identifiers. They do not change root VERSION.

The 2026-12-17 decision moves the 2026-12-14 [character-system extension](PHASE_13_CHARACTER_SYSTEMS.md) to Phase 14. Preserve working windows and basic combat. Keep existing regression checks.

- **13.2** Exercise Lobby → character selection → channel → gameplay → channel change → character selection. Test a lost Welcome, replay, a restarted destination, competing claims on the last slot in both orders and ambiguous transfer outcomes. Hold a real character through three renewals. Prove one authority and one occupied slot per character. A full channel preserves the browsing session. Demonstrate automatic recovery when safe and a safe return to Lobby when authority cannot be established. A fallback alone cannot pass automatic recovery.
- **13.3** Use two native clients to verify spawn, motion, actions and equipment updates. Change map, transfer, disconnect and reconnect. Verify old observers lose the replica and new observers see exactly one.
- **13.4** Reuse shared chrome and input routing. One window manager owns focus, stacking, pointer capture, clipping and dismissal. Each window owns content and opts into behaviors. Keep HUD placement independent. Convert Settings and channel selection first, then Inventory and Equipment together, then Attributes and Skills shells. Check overlapping windows, cross-window drops, scaling, Escape and lost focus. No click may also act on the world.
- **13.5** Route local chat within a map instance and channel chat within a channel. Verify recipient sets across transfers, rate and length limits, Unicode and typing without gameplay shortcuts. Defer private messages and history persistence.
- **13.6** Record revision, topology, workload, duration, latency and resource thresholds before load and soak runs. Compare measured results to those thresholds. Include outage and restart drills. Report untested capacity separately.

## Authority and non-goals

- UI is presentation/input routing; authoritative values are sourced from existing frontend, replica, grant and equipment owners. Do not invent level, profession, MP, stamina, XP, skill ranks or readiness. Fixture previews remain diagnostics-only.
- Reuse existing world transition, channel, ability and persistence owners. No parallel authority; any new durable character state requires an explicitly scoped persistence contract and migration, not a change under this documentation task.
- Defer deeper combat, progression, economy, trade, content balancing and unrelated infrastructure.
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

Keep unresolved native checks visible through closeout. Track deferred character design under Phase 14. A deferred editor must not hide a runtime regression.

| Issue | Topic | Disposition | Foundation-blocking? |
|---|---|---|---|
| #154 | Escape closes all / opens Settings; HUD launchers toggle | **Fixed** on `phase13/continue-from-dev` (`apps/client/src/app.rs`); unit tests green | No (UX shell); still needed for 13A native accept |
| #148 | Dash off map edge into void | **Fixed** in FOOTNOTE `glue_to_support` miss arm: clamp X + retry before fall; regression tests added | **Yes** for movement authority edge correctness; not for design docs |
| #147 | Dash flickers/fails after death/respawn | **Fixed** on `phase13/continue-from-dev` — do not predict/present/arm Dash during `RespawnRecovery`; consume press without client cooldown write. Server Busy/ActorDead gates remain | **Yes** (predicted ability gate before server accept) |
| #146 | Respawn camera/pose snap | **Fixed** — while local `RespawnRecovery` oneshot is active, prediction samples idle but keeps held locomotion keys; first post-recovery tick can send held direction | **Yes** (prediction must honor authoritative locks) |
| #149 | Held Punch fails to cycle | **Fixed** — track `ability_held`; auto-fire at legal gaps; restart Attack clip when oneshot `until_tick` refreshes | **Yes** (shared basic-attack + Attack oneshot path) |

## World entry and Wave 3 authorization

Follow ADR-0089 and [world entry](PHASE_13_2_WORLD_ENTRY.md). On 2026-12-17 the owner authorized **Wave 3 Director recovery only** on `phase13/continue-from-dev`. Wave 2 was local at review. Preserve it separately. This does not accept 13.2, L3 or L4, authorize automatic failover implementation, migrate Purgatory_dev or promote a version.

Keep one recovery decision in the existing channel heartbeat path. The Director owns routing availability. Persistence owns generation and lease authority. Reuse existing registration and reconciliation paths. Do not introduce a second registry or a new service.

- Track the original outage deadline independently of the consecutive success count. Reject stale generations. Require current registration or reconciliation, matching membership and capacity, and three consecutive accepted heartbeats before declaring recovery. A failed attempt breaks the streak. Unknown capacity cannot establish recovery.
- Test a Director restart, a stale process, mismatched counts, success/failure oscillation through the original deadline and a clean recovery. Verify actual routing availability as well as local state. If the current interface cannot prove reconciliation, document the missing evidence before changing a contract.
- Reference comparison: [Cosmic](https://github.com/P0nk/Cosmic/blob/master/src/main/java/net/server/Server.java) and its upstream [HeavenMS](https://github.com/ronancpl/HeavenMS/blob/master/src/net/server/Server.java) delegate channel lookup to the world. [Valhalla](https://github.com/Hucaru/Valhalla/blob/master/world/server.go) clears the disconnected channel endpoint and population and republishes channel information. Use that separation for routing. Removing an endpoint cannot prove that a previous process stopped writing.

## Acceptance and integration

1. Record the native normal-player checks above with diagnostics closed and the actual revision; exercise failure/retry paths as appropriate.
2. Run relevant regression checks and the repository integration gate on the candidate; retain exact results and limitations.
3. Resolve or explicitly defer findings with owner approval. Record manual acceptance separately from automated results.
4. Record acceptance for the original foundation and each multiplayer slice on the integrated revision. Keep `PHASE` at 13 pending explicit owner acceptance. No production promotion is implied.

Retain historical reports. Record native and automated results separately.
