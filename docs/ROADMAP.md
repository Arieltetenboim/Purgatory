# PURGATORY Roadmap

This is the current development map for PURGATORY. Documentation authority and historical-vs-current rules are indexed in [`README.md`](README.md).

The root [`PHASE`](../PHASE) file is the exact gameplay-phase marker. Parallel tooling / presentation tracks do **not** change `PHASE` unless explicitly promoted into the main gameplay sequence.

## Current

- **ERA II — Combat & First Playable Loop**
- **Phase 12 — Character Continuity: formally closed for engineering development**
- **Phase 13 — Multiplayer & Client Foundations** is active. See [scope and acceptance](PHASE_13_ENTRY.md) and [#145](https://github.com/Arieltetenboim/Purgatory/issues/145).
- **Root `PHASE` is `13`**. #159 integrated 13A–13G and F1–F4. [#172](https://github.com/Arieltetenboim/Purgatory/pull/172) landed the Phase 13 continuation line on `DEV` (2026-12-18). Acceptance remains open.
- **Version:** `13.1.9` on `DEV` (root [`VERSION`](../VERSION)). `13.0.0` remains the Phase 13 DEV baseline, not Phase 13 completion. PROD `master` remains `12.0.0` until a later owner cut. See [`PHASE_13_PLAYER_EXPERIENCE.md`](PHASE_13_PLAYER_EXPERIENCE.md) and [`VERSIONING.md`](VERSIONING.md).
- **Hub / Lobby on `DEV`:** multi-channel world supervision with owned Auth, Lobby admission tickets for Lobby-launched Enter World, and the admission Welcome black-screen fix ([#173](https://github.com/Arieltetenboim/Purgatory/pull/173)). Further Hub readiness / Lobby-only admission cutover and Server Lab Hub chrome remain on unmerged branches (see Phase 13 progress note below).
- **FORGE M:** M4 implementation merged; #75 remains open for manual two-Monster visual/runtime acceptance evidence before final M4/M5 closeout
- **Character Lab:** current Hub-launched Template V1 / visual-pack authoring path is integrated
- **Character presentation:** smooth arm + full-body V1 owner-art path on `DEV`; Animation Lab editor **`0.4.3`** (independent of root `VERSION`)
- **Production client UI:** Inventory foundation + player-facing Settings + production Glyphon text foundation are merged; approved red bandana inventory icon is on `DEV`
- **Item Lab / loot:** Item Lab V1, Mob Lab drop authoring, and runtime monster loot are integrated; PR #127 isolates two CI fixtures that had coupled runtime tests to editable sword/drop content. The dated Item Lab closeout audit owns the remaining acceptance evidence.
- **Main gameplay:** Phase 12 engineering closed ([`PHASE_12_FINAL_CLOSEOUT.md`](PHASE_12_FINAL_CLOSEOUT.md)); native dual-GUI isolation and production ops remain deferred
- **Dash / learned abilities:** authoritative Dash + NPC `GrantAbility` restored; presentation polish continues on `DEV`
- **Protocol: v40** (authoritative: [`PROTOCOL.md`](PROTOCOL.md#version); independent of root `VERSION`)

---

# Main gameplay sequence

## Foundation — complete

| Phase | Name | Status |
|---:|---|---|
| 0 | Bootstrap | complete |
| 1 | Custom runtime and clock | complete |
| 2 | Client window + renderer foundation | complete |
| 3 | Input + local character | complete |
| 4 | World / entity / movement foundation | complete |
| 5 | Networking, replication, prediction and load foundation | complete |
| 6 | Runtime, content, persistence, AOI and replication architecture | complete |
| 7 | Capacity, parallelism and production scaling | complete + closeout |
| 8 | Character Presentation + Equipment Runtime | complete + closeout |

Detailed reports remain under `docs/PHASE_*` and are historical evidence, not the active roadmap.

## 9 — Ability & Combat Runtime — complete

| Slice | Name | Status |
|---|---|---|
| 9A | Ability Contracts | complete |
| 9B | Delivery & Effects | complete |
| 9C | Combat Integration | complete |
| 9D | Combat Presentation Events | complete |

Historical implementation also included the minimal creature combat-driver bridge recorded as `9E`; that work is complete and was subsequently absorbed into the Phase 10 PvE loop.

## 10 — PvE Integration & Combat Loop — complete

| Slice | Name | Status |
|---|---|---|
| 10A | Normal-Session Creature Spawn | complete |
| 10B | Target Acquisition & Approach | complete |
| 10C | Creature Ability Driver | complete |
| 10D | Player Death & Respawn | complete |
| 10E | End-to-End PvE Proof | complete |

Phase 10 is closed. Known presentation rough edges belong to the later polish pass unless new evidence shows a runtime failure.

## 11 — Item Loop — complete + closeout

| Slice | Name | Status |
|---|---|---|
| 11A | Item Definitions | complete |
| 11B1 | Authoritative Item Runtime State + World-Drop Manifestation | complete |
| 11B2 | Pickup Transaction | complete |
| 11C | Inventory | complete |
| 11D | Equipment | complete |
| 11E | Equip → Gameplay / Presentation Proof | complete |

Goal: establish the first complete item loop without redesigning the already-proven Character Presentation / Equipment foundation.

Phase 11 is closed. At closeout, the report recorded the successful normal
client/server runtime proof and deferred production Inventory UI, persistence,
advanced stacking, trading, currency, and economy work:
[`PHASE_11_CLOSEOUT_REPORT.md`](https://github.com/Arieltetenboim/Purgatory/blob/d7ec48796fd62ec8623443918402b37eae458fe7/docs/PHASE_11_CLOSEOUT_REPORT.md).

The later parallel **Production UI I1** foundation implements the first read-only
Inventory window without reopening Phase 11 or starting Phase 12. Currency
authority, item interaction, bags/capacity policy, and persistence remain
deferred.

## 12 — Character Continuity — formally closed (engineering)

Phase 11 remains closed. Issue #10 accepted the original file-backed design,
preserved in [`PHASE_12_DURABILITY_CONTRACT.md`](PHASE_12_DURABILITY_CONTRACT.md).
The owner subsequently selected PostgreSQL and chose to clear ordinary
unclaimed ground items on clean shutdown **and** crash. Its implementation
recipe is superseded by the revised
[`PHASE_12_POSTGRESQL_CONTINUITY_CONTRACT.md`](PHASE_12_POSTGRESQL_CONTINUITY_CONTRACT.md)
and ADR-0069. Draft PR #116 implements the older rule and must not merge
unchanged. The PostgreSQL 12A writer is accepted in
[`PHASE_12A_POSTGRESQL.md`](PHASE_12A_POSTGRESQL.md). 12B lifecycle is accepted in
[`PHASE_12B_LIFECYCLE.md`](PHASE_12B_LIFECYCLE.md) and ADR-0071.
12C is accepted in [`PHASE_12C_GAMEPLAY.md`](PHASE_12C_GAMEPLAY.md): existing
NPC facts, learned grants and item rewards use one atomic commit. See
[`PHASE_12_ENTRY.md`](PHASE_12_ENTRY.md).

Owner-accepted engineering closure 2026-12-12:
[`PHASE_12_FINAL_CLOSEOUT.md`](PHASE_12_FINAL_CLOSEOUT.md). Root `PHASE` is
`12.closeout` at engineering closure. **Not** production-certified. Phase 13 was subsequently opened on 2026-12-13; see its entry below.

| Slice | Name | Status |
|---|---|---|
| 12A | PostgreSQL durable foundation | accepted 2026-09-29 |
| 12B | Save / Load and lifecycle | accepted 2026-09-30 |
| 12C | Existing item and NPC-earned state integration | accepted 2026-10-01 |
| Phase 12 exit | Continuity, isolation, recovery and measured-load proof | **closed for engineering** 2026-12-12; native dual-GUI isolation + production ops **deferred** |

12A is the accepted storage foundation, 12B the accepted save/load lifecycle,
and 12C the accepted existing-gameplay integration. Normal-client reconnect,
clean restart, committed-state crash recovery, and same-session HP/portal then
item actions were observed. The former exit requirements for owner-private
baseline/resync, failure visibility, isolation, backup/restore and measured
load were reconciled by the owner in the final engineering closeout.
Measured load evidence for the existing persistence path is recorded in C6
and is not a capacity claim. The cooldown continuity policy is accepted in C7
and implemented for player ability cooldowns in C7R, including admission-time
continuity fencing (ADR-0075). Closeout requirements and operational risks are
recorded in [`PHASE_12_CLOSEOUT_REQUIREMENTS.md`](PHASE_12_CLOSEOUT_REQUIREMENTS.md)
and [`PHASE_12_OPERATIONAL_RISKS.md`](PHASE_12_OPERATIONAL_RISKS.md). Future
operator tooling lives in
[`SERVER_ADMINISTRATION_ROADMAP.md`](SERVER_ADMINISTRATION_ROADMAP.md) and is
not started in Phase 12. Live Quests, progression, currency, Trade and
production authentication remain separately scoped. Engineering closure does not imply production certification.
C3 keeps owner-private ability grants on the same bounded retry used for
inventory baselines. A grant baseline that cannot enter a full interact
channel is retried with the current authoritative grant set.

C4 records that existing portal travel and the current channel change keep
character-owned items, equipment, learned abilities, NPC facts, persisted
HP, and a valid restore location. See
[`PHASE_12_C4_MAP_CHANNEL.md`](PHASE_12_C4_MAP_CHANNEL.md). This is not a
Phase 12 exit.

C5 records a disposable `pg_dump` backup and verified restore of committed
character state, including recognition of a backup that lacks a later
acknowledged command. See
[`PHASE_12_C5_BACKUP_RESTORE.md`](PHASE_12_C5_BACKUP_RESTORE.md). This is
not a Phase 12 exit and not production disaster-recovery certification.

C6 records a bounded measured persistence load at 1, 8, and 32 active
characters against disposable PostgreSQL, including durable command latency,
`simulate_tick` timing versus the 33.33 ms wall interval, save-queue
pressure/recovery, and acknowledged-command integrity. See
[`PHASE_12_C6_MEASURED_LOAD.md`](PHASE_12_C6_MEASURED_LOAD.md). This is not a
Phase 12 exit and not a production capacity claim.

C7 accepts the cooldown continuity policy: logout must not create an
unintended cooldown-reset advantage; ordinary respawn and map/channel
transitions keep ability cooldowns; restart-safe continuity uses durable
wall-clock expiry. See
[`PHASE_12_C7_COOLDOWN_CONTINUITY.md`](PHASE_12_C7_COOLDOWN_CONTINUITY.md).
This is not a Phase 12 exit.

C7R implements that continuity for all player ability cooldowns via
`character_ability_cooldowns` absolute deadlines on the existing leased
snapshot path. See
[`PHASE_12_C7R_COOLDOWN_CONTINUITY.md`](PHASE_12_C7R_COOLDOWN_CONTINUITY.md).
This is not a Phase 12 exit and does not advance `PHASE`.

C8 records development-acceptance evidence for the C0–C7 integration
candidate: restored-database process startup on an alternate bind port,
live PostgreSQL-backed two-client and reconnect-churn workloads, commit
disconnect recovery, inventory failure visibility, overflow session stop,
and measured reconnect timing versus the 2 s Dash cooldown. See
[`PHASE_12_C8_FINAL_ACCEPTANCE.md`](PHASE_12_C8_FINAL_ACCEPTANCE.md).
C8 was not itself a Phase 12 exit. Engineering exit later closed under owner
acceptance in [`PHASE_12_FINAL_CLOSEOUT.md`](PHASE_12_FINAL_CLOSEOUT.md)
(`PHASE` = `12.closeout`). Production readiness remains unverified.

The owner-private outcome queue stays capped at 32. Queued outcomes are not
dropped to make room. The next outcome that cannot be queued is held in one
recovery slot, player actions stop, and the session is not treated as
synchronized until the retained outcomes and current inventory and ability
baselines are delivered. A further outcome while that slot is occupied stops
the session instead of discarding a retained outcome.

## 13 — Multiplayer & Client Foundations

Opened 2026-12-13. The owner revised the scope on 2026-12-17. Preserve the existing foundation and complete the following work in order. Slice labels do not promote versions or authorize later implementation. See [entry and acceptance](PHASE_13_ENTRY.md).

| Slice | Scope | Status |
|---|---|---|
| 13A | Production input and window routing | integrated on `DEV`; native acceptance open |
| 13B | Destination readiness and transitions | integrated on `DEV`; acceptance open |
| 13C | Production channel admission and change | integrated on `DEV`; acceptance open |
| 13D | Authoritative basic attack selection | integrated on `DEV`; acceptance open |
| 13E–13G | HUD, Attributes and Skills; HUD Art Kit V1 (13E.2) | integrated on `DEV`; native visual acceptance open |
| Corrective pass | F1–F4, UI ownership and presentation fixes | integrated on `DEV`; acceptance open |
| Existing gameplay stabilization | Reproduce and resolve or explicitly defer #146–#149 and other in-scope acceptance defects | #146–#149/#154 fixed and merged to `DEV` via [#172](https://github.com/Arieltetenboim/Purgatory/pull/172); native confirm still open |
| 13.2 World entry | Complete Waves 1–5 and verify the [world entry lifecycle](PHASE_13_2_WORLD_ENTRY.md) across processes. | On `DEV`: L0–L4 plus Lobby-launched Enter World (L5 path with `PURGATORY_LOBBY_URL`), Wave 3 Director recovery through `d7ec4879`, Hub Auth/supervision (`13.1.7`+), and admission Welcome Connected fix ([#173](https://github.com/Arieltetenboim/Purgatory/pull/173), `13.1.9`). Ordinary clients without that variable still use the channel-hosted frontend. L6 legacy retirement and L7 acceptance are **not** started on `DEV`. Further Hub readiness / Lobby-only admission work is on unmerged `fix/l6a-readiness-probe` (see progress note). |
| 13.3 Presence | Verify visibility, motion and appearance across maps and channels. | planned |
| 13.4 Windows | Share interaction rules across existing windows. | planned |
| 13.5 Chat | Local and channel delivery with focused text input. | planned |
| 13.6 Integration | Native multi-client acceptance, failures, load and sustained operation. | open |

[#159](https://github.com/Arieltetenboim/Purgatory/pull/159) integrated the [original foundation](PHASE_13_PLAYER_EXPERIENCE.md) into DEV at `0b9d08f`. [#172](https://github.com/Arieltetenboim/Purgatory/pull/172) (2026-12-18) merged the Phase 13 continuation line, including Hub multi-channel supervision, Lobby admission Enter World, platform maps map4–map8, and the approved red bandana inventory icon. Owner visual acceptance remains open. The earlier scalability harness numbering is superseded.

### Progress note — 2026-12-18 / 2026-12-19

Verified from git history on `origin/DEV` and active remote branches. Do not treat unmerged branch tips as `DEV`.

**Already on `DEV` (tip `176656bc`, 2026-12-18; no further `DEV` commits yet on 2026-12-19):**

- Phase 13 continuation integration ([#172](https://github.com/Arieltetenboim/Purgatory/pull/172)): Hub Start World owns Auth; multi-channel supervision with bounded restarts and named failures; human-facing `13.1.7` for that supervision landing.
- Lobby Enter World → admission ticket → channel Welcome path; Lobby admission key for the Director; login form remains usable after failed account sign-in.
- Admission Welcome publishes `Connected` so Enter World leaves the black screen ([#173](https://github.com/Arieltetenboim/Purgatory/pull/173)); `VERSION` on `DEV` is `13.1.9`.
- Forced stop for a multi-channel world (including Lobby) that ignores shutdown.
- Approved red bandana inventory icon (via the Phase 13 continuation line / [#165](https://github.com/Arieltetenboim/Purgatory/pull/165)).

**Completed so far on active branches — pending merge (not on `DEV`):**

- `origin/fix/l6a-readiness-probe` (2026-12-18 evening through 2026-12-19): unified Hub world lifecycle for one-to-nine channels; readiness probe when development login is disabled; per-channel handshake and DEV admin plane before Ready; Server Commands stay on the selected channel with a binding epoch so recreated worlds cannot apply older replies; every playable client and load bot routes through Lobby admission; Lobby session closes on entry failure with clear account-rejection messages and a 30 s account-service HTTP wait; channels refuse player development and session-token Hellos (admission ticket, transfer ticket, and readiness probe only). Branch `VERSION` remains `13.1.9`.
- `origin/ui/dev-hub-splash-theme` (2026-12-19): rests on the readiness-probe line through `561e1be9` and does **not** yet include tip `7a1ecb2b` (channel Hello refusal). Developer Hub restyled with Server Lab chrome and selectable logs; PURGATORY Font Family v2 integrated onto Hub chrome (`VERSION` `13.1.10` on this branch only).
- `origin/assets/server-lab-ui-pack` (2026-12-19): Server Lab modular UI asset pack (V3) staged; not merged to `DEV`.
- `origin/assets/devhub-splash-pack`: verified Developer Hub splash asset pack staged earlier; still not on `DEV`.

## 14 — Character & Gameplay Foundations — planned

Preserve the [character design record](PHASE_13_CHARACTER_SYSTEMS.md) under its original filename. Plan attributes, derived values, equipment requirements, combat formulas, skills and Skill Lab here. Defer deeper progression, durability, economy and trade to 14 or later. No Phase 14 implementation is authorized.

---

# Parallel character / presentation tracks

These tracks can progress beside the gameplay roadmap. They are deliberately separated so tools and visual-content work do not accidentally reopen gameplay phases.

## Production UI / frontend foundations

- **Inventory I1:** complete read-only production window foundation.
- **Game Settings V1:** merged. It reuses the existing client-owned Display settings model rather than creating a second authority. The OS window is intentionally non-resizable; UI scale, display/render settings, return-to-login, and full exit actions are player-facing controls.
- **Production text 2A:** merged. Production UI text uses the Glyphon/cosmic-text path documented in [`TEXT_RENDERING.md`](TEXT_RENDERING.md); the old fixed-raster path is retired.
- **Authority boundary:** window state, tabs, dragging, settings interaction, and text presentation are client-local. Gameplay/item/display authority remains with the existing owners.
- **Inventory deferred scope:** item use/equip/drag/drop interaction, bags/capacity policy, authoritative currency, persistence, shops/trading, and economy tuning.
- **Tracked UI follow-ups:** Issues #51–#58 remain the place for unresolved renderer ordering, icon, budget, storage/currency, and chrome concerns. Do not infer that all UI debt is closed merely because Settings/text landed.


## FORGE N — NPC Authoring & Runtime

The N track now has two proven layers:

- **NPC Lab N0-N6b:** authoring, typed conditions/actions, pools, synthetic Test Bench, player-facing preview and compact selection diagnostics are implemented and locally verified.
- **Runtime N10a-N10f:** the authored model is integrated into the normal server-authoritative game runtime. N10 is complete and merged (originally to `master`; the active line is now `DEV`).

The current runtime contract is [`NPC_DIALOGUE_RUNTIME.md`](NPC_DIALOGUE_RUNTIME.md). Earlier design and slice handoff documents remain historical implementation evidence and should not be used as current-status sources.

### N10 — NPC Dialogue Runtime — complete

| Slice | Name | Status |
|---|---|---|
| N10a | Runtime Content + Identity | complete + merged |
| N10b | Social NPC + Humanoid Idle | complete + merged |
| N10c | Dialogue Session + NPC Bubble | complete + merged |
| N10d | Choices + Continuation | complete + merged |
| N10e | Narrative State + Authoritative Actions | complete + merged + manually verified |
| N10f | Local Presentation + Multiplayer Isolation | complete + merged + manually verified |

N10f includes the server-authoritative per-player dialogue reopen guard. The normal dialogue flow, authoritative actions, multiplayer isolation, local-only facing/animation and reopen cooldown were accepted manually on 2026-09-12.

### N track — remaining work

These are follow-ups, not unfinished N10 slices:

- close active dialogue when the player or target NPC dies; the current interaction validator does not yet treat Health/death as an invalidation condition;
- persist per-player narrative facts, NPC Met and Dialogue Heard when Character Continuity / Phase 12 resumes;
- N7 Behavior & Activity only after real NPC content proves a stable vocabulary;
- N8 broader Presentation authoring bridge where future NPCs need additional reusable presentation references beyond the proven dialogue cue path;
- N9 Voice authoring/runtime only when the content workflow actually needs it;
- define rare-pool cadence only when real authored content requires it;
- later polish: final bubble art/responsive layout, richer text/localization, controller navigation, schedules, shops and other NPC systems as separate scoped work.

Do not build a generic quest manager, scripting engine, behavior framework or voice pipeline merely to advance the N numbering.

## FORGE M — Monster Authoring & Runtime

Purpose: turn the proven single-creature PvE fixture into a validated, content-backed Monster authoring/runtime path. The current contract is
[`MONSTER_AUTHORING_RUNTIME.md`](MONSTER_AUTHORING_RUNTIME.md).

| Slice | Name | Status |
|---|---|---|
| M0 | Monster Contract + Ownership | complete + merged |
| M1 | Monster Content + Validation | complete + merged |
| M2 | Content-backed Red Slime Runtime | complete + merged + manually verified |
| M2.1 | Damage-triggered aggro + passive contact contract | complete + merged + manually verified |
| M3 | Mob Lab v0.1 + creature manifest v2 + DEV spawn wiring | complete + merged |
| M4 | Multi-monster runtime identity + presentation + test-arena proof | implementation merged; automated GREEN; manual visual smoke pending; #75 |
| M5 | Hub integration + v0.1 closeout | Hub integration landed; final closeout waits on #75 acceptance evidence |

The old `forge/mob-lab`, recovered `forge/mob-lab-v01`, M3, and M4 branches are historical reference only. M4's per-entity Monster identity, presentation selection, de-specialization, and per-Monster approach geometry landed on the integration line. Issue #75 stays open only because the required manual two-Monster visual/runtime smoke has not been recorded. Continue new FORGE M work from current `DEV` (see [`VERSIONING.md`](VERSIONING.md)); do not add unused ability, loot, placement, AI-tree or presentation fields before a real runtime consumer requires them.

## ART-R — Character ART Integration v1

Purpose: integrate authored base-character art through the existing skeleton / Character Presentation / Paper Doll architecture.

The original R1–R5 plan has been **partially overtaken by implementation already on the integration line (`DEV`)**. Do not execute the old table as if all slices were untouched.

| Slice | Name | Current evidence |
|---|---|---|
| ART-R1 | Multi-Atlas Renderer Foundation | foundation present: renderer uses stable `SpriteTextureId` identities and can submit textured character/world quads from multiple registered resources |
| ART-R2 | VisualAssetRegistry + Visual Pack Loader | present: client `AssetRuntime` + Character Visual Pack v1 resolve embedded visual keys to texture/atlas regions |
| ART-R3 | Base Body → Textured Skeleton | present for the current Side `character.base.dev_01` pack; authored visuals are transformed by the existing Humanoid skeleton |
| ART-R4 | Character Presentation Proof | partially proven in the shared local/remote presentation path; no separate ART-R4 closeout record was found, so treat broader acceptance as unclosed |
| ART-R5 | Equipment Bridge | partial/proof-only: existing Headwear attachment proof uses the shared asset/texture machinery, but a generic equipment visual-pack bridge is not closed |

**Current rule:** before starting more ART-R work, inspect the live Character Presentation / `AssetRuntime` / `character_assets.rs` path and scope only the remaining gap. Do not rebuild R1–R3 as parallel systems.


---

## C — Character Lab / Character Visual Pack Tool

Purpose: maintain a near-automatic authoring path from Humanoid v0 artwork to the current client-consumable Character Visual Pack without inventing a second runtime model.

**Current status: integrated (on `DEV`).** The older C1–C8 planning list is superseded by the implemented tool and should not be used as execution status.

Current proven path:

- Hub launch opens the standalone browser-based Character Lab and refreshes the live Humanoid v0 authoring contract.
- Template V1 is a fixed **2048×2048** authoring surface at **512 px per presentation unit**; import validates exact dimensions/cells and conversion rejects artwork that cannot fit at preserved world scale.
- Character Lab can load/save its authoring project, import/convert Template V1 art, resolve the current runtime visual-pack shape, and validate the repository client fixture.
- Current client fixture is `character.base.dev_01`: `Graphic/character/base/character.base.dev_01.visual-pack.json` plus its side atlas, compile-embedded and validated by `apps/client/src/character_assets.rs`.
- The current visual pack exposes 14 authored visual parts; runtime skeleton/presentation remains the motion/draw owner. Character Lab does not move gameplay authority into authored art.
- Authored project/calibration/atlas/visual-pack files are production assets. Do not overwrite current authored art as an incidental tool refactor.

Open work must be scoped from current `DEV` evidence. Recolor authoring remains a separate tracked direction; broader generic equipment/clothing authoring should reuse the visual-pack/asset-runtime path rather than create a parallel character renderer.


---

## A — Character Animation / Animation Lab

Canonical detail: [`CHARACTER_ANIMATION_ROADMAP.md`](CHARACTER_ANIMATION_ROADMAP.md).

| Slice | Name | Status |
|---|---|---|
| A0 | Documents / Contracts | complete |
| A1 | One Bone / Minimal Keyframes | complete |
| A2 | Clock + Looping | complete |
| A3 | Semantic Activity → Playback | complete |
| A4 | Jump / Fall + Transition Smoothing | complete |
| A5 | Attack / Hurt One-Shots | complete |
| A6 | Data-Driven `.anim` Assets + Walk Prototype | complete |
| A7.0 | Animation Lab Core | complete |
| A7.1 | Authoring QoL + Depth / Foreshortening | complete |
| A7.2 | Curves + Better Interpolation | not started |
| Notify Runtime | Marker dispatch runtime | not started |

### Animation Lab current capability

A7.0 established the standalone authoring loop: New/Open/Save/Save As, timeline/dope sheet, direct pose editing, key editing, Undo/Redo and authored `.anim` files using the same parser/runtime path as the client.

A7.1 added copy/paste, pose copy/paste, multi-select, batch key operations, snapping, facing preview, A→B transition preview and authored `depth_angle` foreshortening.

Editor version (independent of root game `VERSION`): **`0.4.3`** — see `tools/animation_lab/VERSION`, [`CHARACTER_ANIMATION_ROADMAP.md`](CHARACTER_ANIMATION_ROADMAP.md) (product releases), and [`VERSIONING.md`](VERSIONING.md).

**Current stop:** do not start A7.2 automatically. Global A7 is not complete.

---

## ES — Equipment Socket Foundation (parallel presentation track)

Status: **ES1–ES4 authorized for one bounded front-hand slice; implementation and acceptance pending.** ES5+ are planned only. This track does not reopen Phase 8/11 or change root `PHASE`.

Goal: equipment follows the actual rendered character through animation, using the existing rig, attachment, visual-pack and item contracts. Current validation asset: the existing Practice Sword and authored sword attack clip(s). No new weapon artwork is required.

| Slice | Scope | Acceptance / dependency |
|---|---|---|
| ES1 | Diagnose engine vs Master V1 art-presentation transforms | Compare hand, grip and item pivot/axes in both spaces; establish position and rotation evidence before changing calibration |
| ES2 | Shared presentation attachment evaluation | Lab and client resolve the same evaluated hand frame, socket-local transform and item grip/pivot; preserve engine-space contracts; verify Master V1 equipment draw submission |
| ES3 | Front-hand calibration | Reuse existing authoring tools/data for socket-local X/Y/rotation and separate item grip/pivot calibration; save/reload and verify actual runtime consumption |
| ES4 | Front-hand end-to-end proof | Existing sword in idle, movement, attack and transitions; both facings, scale, depth/draw ordering; compare Lab and normal client, including equipment on/off; synthetic invariant tests and owner visual evidence |
| ES5 | Rear-hand grip and off-hand equipment | After ES4 acceptance and suitable authored assets: front/back identity, mirror, occlusion and ordering |
| ES6 | Additional body sockets and stowed equipment | Add only when a real consumer requires them; back, hip/sheath, head or other anchors; explicit attachment and layer ownership |
| ES7 | Advanced grips | Two-handed constraints, optional IK, and presentation variants only when required by actual assets/animations |

Execution boundaries:

- ES1 is a diagnostic gate: prove the failing transform/draw path, then repair the current owner. Do not compensate for mixed spaces with per-item, per-clip or per-facing offsets.
- Preserve gameplay equipment slots, simulation/replication and existing engine rig contracts. A visual socket is a bone-local frame; item grip/pivot is separate authored data. Use the final displayed bone/hand transform, including applicable retargeting, scale, orientation and mirroring, exactly once. Explicitly preserve the intended depth/layer policy.
- Reuse the existing Character Lab / item authoring / Animation Lab workflow. No new lab, manager or parallel attachment renderer. Clothing and multipart paper-doll layers are not all rigid sockets.
- ES1–ES4 may be implemented in one scoped task with checkpoints. Do not start ES5+ or change existing authored attack clips merely to conceal attachment defects. Preserve unrelated authored work. Automated tests protect transform and draw invariants, not exact art calibration. Record unrun manual checks as pending; do not claim acceptance without evidence.

---

## D — Diagnostics

Canonical detail: [`DIAGNOSTICS_ROADMAP.md`](DIAGNOSTICS_ROADMAP.md).

- D0–D4 complete.
- D4 compile-time separates privileged development diagnostics from shipping-style client builds.
- D5+ remains future work unless explicitly started.

---

# Engineering history & phase notes

This section intentionally preserves useful project archaeology: decisions, regressions, measurements, constraints and small details that explain **why the system looks the way it does**. These are historical notes, not current execution instructions.

## Early world / movement foundation

### Phase 3

- Input became semantic at the client boundary; physical `KeyCode` values stay client-side.
- `World` owns the gameplay entity loop and orchestrates intent, gravity, jump and integration.
- Renderer originally presented simulation AABBs only; early visuals were deliberately placeholders.

### Phase 4 / 4.1

- `World` introduced generational `EntityId` slots; stale IDs are rejected rather than accidentally aliasing a reused slot.
- `EntityId` was explicitly kept separate from authored Content IDs.
- The debug overlay was built as client-only egui over the existing winit/wgpu window — not a second OS window and not simulation ownership.
- Inspection and mutation were separated: snapshot-style read state vs explicit debug actions.

### FOOTNOTE — 4.5–4.8

- FOOTNOTE became the movement/platform interaction layer: acceleration/deceleration, air control, Solid + OneWay platforms and drop-through.
- Down + Jump ignores the supporting OneWay until the character has actually cleared its top; this closed an early floor-dependent drop-through bug.
- Vertical collision was changed to choose the nearest crossed surface, fixing overlap/jump teleports.
- Collision later moved to crossing-based normal response using previous→proposed AABBs rather than stale-overlap nearest-face pushes.
- A separate capped Solid penetration recovery path was kept for bad starting states instead of mixing penetration correction into normal motion.
- `CONTACT_EPSILON` was centralized after seam/corner/head-bonk regressions exposed repeated magic tolerances.
- The development arena accumulated intentionally ugly test geometry: stacked OneWays, seams, momentum routes, approximate slopes and isolated overlap regressions.
- `WorldBounds` became simulation-owned; camera follow/clamp and parallax remained presentation-only.

## Networking evolution

### Phase 5.0 — connection foundation

- Quinn/QUIC + Tokio became the transport stack.
- `ConnectionId` was deliberately kept distinct from `EntityId` and later world/map identities.
- The client starts from an explicit Connection Frontend. Auto-connect was deliberately avoided in the normal development build.
- A stale connection attempt cannot mutate a newer one; client lifecycle uses a local `ConnectionAttemptId` barrier.
- Lifecycle events and droppable RTT telemetry were eventually split after bounded-channel pressure exposed that they have different reliability requirements.
- Admission caps were treated as concurrency safety, **not** player-capacity claims.
- QUIC encryption was never treated as client honesty; network payloads do not directly mutate `World`.
- Severe protocol/abuse violations disconnect; decoders are bounded and expected to survive arbitrary bytes without panic.
- Stress/chaos success was defined as **convergence back to baseline**, not simply “the process survived.”
- Bind failure became a normal typed startup error; the server does not log “listening” until bind actually succeeds.

### Protocol golden-vector lesson

- Wire bytes became frozen by golden vectors early. Matching encoder+decoder changes are not sufficient evidence of compatibility.
- Intentional wire changes therefore require an explicit protocol version review and deliberate fixture update.

### Phase 5.1–5.5 — authority, replication, prediction

- Client input is intent-only; the server owns actual FOOTNOTE movement.
- Full snapshots arrived before interpolation/prediction so authority stayed obvious while each layer was added.
- Remote interpolation uses bounded history and a delayed render tick; snapshot arrival jitter must never rewind presentation time.
- Local prediction reuses the same simulation movement path rather than maintaining a separate “client physics” implementation.
- Raw predicted-vs-latest-authoritative distance was explicitly rejected as a divergence detector because visible lead is normal under latency.
- The useful metric became **aligned residual** after matching authoritative state against predicted history.
- Input emission was aligned to the same fixed simulation tick/sample consumed by prediction, closing a systematic ±1-tick press/release/jump phase error.
- Phase 5.5 added input epoch + sequence acknowledgement and restore/replay reconciliation.
- Late input collapse is intentional authoritative compaction; acknowledgement does not imply each historical held command received an individual physics step.
- `jump_pressed` collapsing behavior was recorded as movement-specific, not a generic policy for future skill actions.

### Phase 5.6–5.7 — impairment and load

- The impairment lab distinguishes reliable-stream delay/stall/head-of-line blocking from imaginary packet disappearance semantics.
- The load harness uses real headless QUIC bots instead of a second fake network stack.
- A dropped input-handoff issue was isolated and closed; final recorded runs showed `input_handoff_dropped = 0` at 100/150/200/256 connected clients.
- Localhost load numbers were never promoted directly into production player-capacity promises.

## Runtime / MMO architecture — Phase 6

### Identity and composition

- `WorldAddress` introduced explicit location identity while preserving the distinction between runtime entity, connection, character and content identities.
- Runtime composition stayed on the existing slot-vector World rather than introducing an ECS crate simply because the system became more component-like.
- Transform, Health and other runtime domains became optional composition with per-domain revision/dirty information.

### Interaction and content

- `InteractionSession` is authoritative gameplay/session state, not a UI window.
- `ContentId` is authored identity; runtime `MapId` is registry-assigned identity.
- Portals eventually received their own activation semantics; generic `E` interaction and portal activation were deliberately separated.
- Portal destination is authored transition metadata, not matching by `InteractableKind`.

### AOI — Area of Interest

AOI means **Area of Interest**: the server-side visibility/relevance region used to decide which world entities an observer needs.

- AOI became server-derived; the client does not report a trusted camera rectangle.
- The interest envelope follows the actual visible-view model plus prefetch/hysteresis rather than a simplistic player-centered radius.
- WorldAddress transitions are readiness-gated. Visibility does not reappear merely because a fade timer elapsed.
- Transition gameplay input is neutralized server-side and locked client-side until FadeIn completes.
- The final local presentation pose is shared by draw and camera so reconciliation smoothing does not let the camera and character disagree.

### Persistence

- `CharacterId` is server-minted and persists across reconnects; `EntityId` is a live runtime identity and changes.
- Duplicate live login is rejected rather than spawning a second authority for one Character.
- File persistence lives outside the repository. Source/install location is not writable game-state storage.
- Persistence I/O was kept off the 30 Hz simulation thread and revisions protect saves from stale completion.
- Restore intent was explicitly separated from current WorldAddress.

### Runtime scheduler / dirty replication

- Phase 6F used the existing World as owner instead of creating a generic `RuntimeServices` bag.
- Dirty/delta ownership stayed based on domain revisions and per-observer committed state rather than inventing a second parallel dirty-state model.
- Critical and Deferred runtime work received explicit scheduling/budget concepts.

## Phase 6G — scaling archaeology

This phase produced several of the project's most useful “measure first” lessons.

- A previously observed ~128-client stall was investigated rather than immediately labeled a simulation bottleneck.
- On the tested machine it was **not reproduced as a server-domain hang/blow-up** under the new timing instrumentation.
- Capacity instrumentation recorded coarse tick domains plus process CPU/memory into artifacts.
- Targeted AOI work roughly halved idle AOI/tick cost at 256 in the recorded environment, while continuous-motion AOI remained the important case.
- The 256-motion result was recorded as a characterized limit; 128 had healthy headroom. This was treated as evidence, not a reason to redesign blindly.
- Global interest generation was removed in favor of incremental observer/spatial invalidation.
- Exact enter/leave XOR invalidation eventually made tiny movement dirty essentially the mover/local neighborhood rather than the world.
- Dirty-driven replication changed fan-out from “scan everybody every time” toward changed-entity → interested-observer pending work.
- Relationship/density/budget policy reduced hotspot stranger updates by roughly **3×** versus the recorded baseline.
- This closed the replication **architecture**. Future production tuning was deliberately separated from reopening the architecture.

## Phase 7 — capacity / production scaling

- Phase 7 intentionally began with measurement rather than another architecture rewrite.
- The project recorded that “128-client degradation” was not itself proof of a server simulation bottleneck.
- 7.1–7.8 remained focused on evidence-backed single-process capacity, representative workload and attribution.
- The Phase 7 production performance gate closed YELLOW rather than forcing a fake GREEN.
- A weak-client-authority audit was part of closeout, keeping scaling work from quietly expanding client trust.

## Phase 8 — Character Presentation + Equipment

### Equipment model

- Equipment became six authoritative optional slots with `None` as a valid empty value — no fake sentinel ContentId.
- Equipment dirty state is slot-level inside the existing replication/revision model.
- Gameplay equipment definitions and client presentation definitions share identity but not authority responsibilities.

### Presentation bridge

- Local predicted and remote interpolated players share `CharacterPresentationState` / `SkeletonInput` presentation logic.
- `BoneTarget` is bound to Humanoid rig bones once per presentation set rather than resolved repeatedly per frame.
- Equipped content resolves to bound attachments when equipment changes, not every draw.
- Attachment composition is bone world transform ∘ authored local anchor ∘ correction.

### Draw-order contract

- Character Presentation owns semantic layering: `ArmBack → LegBack → Core → LegFront → Head → ArmFront`.
- Attachments inherit their semantic bone layer instead of gaining arbitrary numeric Z.
- Back view hides front-authored limbs/attachments and remaps the surviving near limbs into the visible paint positions.
- `hidden_base` remains narrowly scoped to hiding matching base-body pieces rather than becoming a generic visibility override.

### ClimbBack / view selection

- Activity determines `PresentationView`; `ClimbBack` maps to Back instead of inferring orientation from velocity.
- `ClimbBack` samples the authored `climb_back.anim` through the same animation runtime path as other activities.
- Missing authored animation at compile time fails via `include_str!`; invalid parse falls back to bind/no-animation, not silently to Idle.
- Equipment selects Side/Back visual keys from the view; missing Back visual means omission, not an automatic Side-as-Back substitute.
- 8F closeout deliberately removed a leftover identity `playback_activity()` remap and kept one canonical activity → view → clip → pose → draw-plan path.

## Character Animation track

- Animation is presentation-only; gameplay authority never depends on sampling a client animation clip.
- A0–A6 established keyframes, playback, activity mapping, Jump/Fall transition smoothing, Attack/Hurt one-shots and data-driven `.anim` assets.
- The runtime still compile-embeds current development `.anim` assets; client rebuild is required to see authored changes in-game.

### Animation Lab A7.0

- Built as a standalone eframe tool launched from Developer Hub rather than stuffing authoring UI into the game client's Skeleton/Debug page.
- Uses the same parse → `AnimationClip::try_new` → sample → skeleton evaluate path as runtime.
- New/Open/Save/Save As, timeline/dope sheet, direct pose editing and command/history Undo/Redo are core functionality.
- The 0.01 s key-time grid is a document/storage rule, not merely visual snapping.
- Root remains non-keyable; translation channels are restricted to selected central bones.

### Animation Lab A7.1

- Added copy/paste, Copy Pose/Paste Pose, multi-selection and batch key operations.
- Snapping is editor state; stored key times remain on the document grid.
- Facing-left preview does not rewrite the asset.
- A→B transition preview is an authoring preview, not a runtime state machine.
- `depth_angle` became authored data and shares the runtime `sample_and_project` path, preparing Paper Doll foreshortening without giving the editor separate motion semantics.
- A7.2 Curves remains intentionally separate; global A7 is not complete.

## Diagnostics track

- Diagnostics progressively separated domain snapshots/commands from presentation UI.
- D4 made privileged diagnostics compile-time optional (`dev-diagnostics`).
- Shipping-style `--no-default-features` means the debug overlay and privileged diagnostics code are absent by compilation, not merely hidden.
- The external-observer direction remains deferred; the project did not prematurely build a second diagnostics application.

## Combat — Phase 9

- Ability lifecycle reuses the existing Action Runtime (`Windup / Active / Recovery`) rather than creating an ability-specific scheduler.
- `AbilityDefinition` is content-driven; damage executes through an `AbilityEffect` path rather than direct ability-specific Health writes.
- Health remains optional; Alive/Dead is derived.
- The first Basic Strike uses a forward AABB query and can successfully activate even if it hits nothing.
- Client sends ability intent, never damage values.
- Server authorizes ownership/grant/activation shape before requesting the ability from World.
- Ability execution produces Attack presentation; authoritative non-lethal damage produces Hurt; Health <= 0 produces persistent Dead.
- Dead presentation overrides transient Attack/Hurt.

## PvE loop — Phase 10

- Normal-session creature spawning, acquisition/approach, creature ability driving, player death/respawn and the full end-to-end PvE proof are complete.
- Final manual proof included a live creature pursuing the player, attacks producing Hurt, death presentation after repeated hits and creature pursuit stopping against the dead player.
- The current awkward/frozen Dead visual is a known presentation rough edge, **not** evidence that the combat loop failed.
- NPC Hurt/Dead/Respawn presentation was wired using existing Health/lifecycle events rather than inventing a second combat presentation state.
- Phase 10 closed with an end-to-end normal-session integration proof.

## Known polish / future revisit bucket

These are intentionally not phase reopeners unless new evidence shows a shared runtime problem.

- Animation Lab still has authoring/UI rough edges that deserve a dedicated polish pass.
- Current Dead presentation is a placeholder/rough edge.
- Rendering / art integration still needs the ART-R track before the character stops looking like geometric/debug presentation.
- Production replication policy values remain tuning work; the replication architecture itself was closed in 6G.
- Manual/debug-tool improvements should not silently redefine authority or frozen gameplay contracts.

---

# Important architecture references

- [`ARCHITECTURE.md`](ARCHITECTURE.md) — overall runtime architecture
- [`DECISIONS.md`](DECISIONS.md) — Architecture Decision Records (ADRs) and frozen contracts
- [`CHARACTER_SKELETON_ARCHITECTURE.md`](CHARACTER_SKELETON_ARCHITECTURE.md) — humanoid skeleton
- [`CHARACTER_ANIMATION_ARCHITECTURE.md`](CHARACTER_ANIMATION_ARCHITECTURE.md) — animation runtime
- [`CHARACTER_ANIMATION_ROADMAP.md`](CHARACTER_ANIMATION_ROADMAP.md) — detailed A-track
- [`DIAGNOSTICS_ROADMAP.md`](DIAGNOSTICS_ROADMAP.md) — detailed D-track
- [`TEST_GATES.md`](TEST_GATES.md) — validation gates
- [`PERFORMANCE_BUDGETS.md`](PERFORMANCE_BUDGETS.md) — measured performance budgets

# Roadmap rule

The roadmap records **current intended order and durable parallel tracks**, while the Engineering History preserves useful project archaeology. Detailed proof remains in phase reports / ADRs. Historical stop instructions must not be mistaken for current execution guidance.
