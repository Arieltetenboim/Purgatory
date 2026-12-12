# Phase 13 — Player Experience Foundation (branch evidence)

Working branch: `phase13/player-experience-foundation`  
Root `PHASE` remains `12.closeout`. This document records implemented Stage evidence on the dedicated branch. It does **not** authorize Phase 13 promotion into `DEV`/`master`.

## UI bindings

| Affordance | Binding / entry |
|---|---|
| Inventory | `I`, HUD launcher |
| Equipment | `O`, HUD launcher |
| Settings | HUD launcher / Settings control; Escape closes topmost window/modal |
| Character Attributes | `C`, HUD launcher |
| Skills | `K`, HUD launcher |
| Login submit | Enter / Numpad Enter (parity with Login button) |
| Settings close | Escape (topmost layer only; no reopen on same event) |

## HUD and window data ownership

Production surfaces bind only currently authoritative values:

| Surface | Live source | Deferred / preview-only |
|---|---|---|
| HUD identity | Frontend selected character name | Profession, Level |
| HUD resources | Replica local health | MP, Stamina, XP |
| HUD world | Replica observer channel + content map display/authored id | — |
| Attributes window | Name + HP | Profession, Level, XP, attribute points, primary/derived stats, MP/Stamina |
| Skills window | Ability grants + equipped weapon mapping + Dash prediction cooldown | Rank, skill points, upgrade controls |

Development diagnostics overlay enables fixture previews for the complete future layouts. Preview values are never presented as live gameplay state.

## Transition readiness contract (13B)

Fade reveal waits for a destination frame that is both logically and renderably ready:

- authoritative destination address + transition epoch
- membership / destination-ready owners already present in the transition path
- required map/collision presentation available
- visuals ready (background/foreground/essential textures)
- local player destination pose present
- camera synchronized for map transitions
- a hidden destination frame has already been produced (`frame_ready`)

Reveal is not gated by arbitrary sleeps or longer fade duration. Blocking readiness should remain diagnosable from the existing transition owner.

## Channel authority (13C)

- Frontend channel selection feeds production `EnterCharacter { character_id, channel }`.
- In-game Settings uses production `ChangeChannel` (not `DevSetChannel`).
- Server validates channel range; rejection is explicit (`ChannelChangeRejected`).
- Durable restore map/point remains independent of the requested runtime channel.
- No silent fallback channel; no client-only channel label spoofing.

## Basic attack selection (13D)

- Client requests generic `skill.basic.strike`.
- Server resolves: no weapon → Punch/basic strike; valid weapon → mapped weapon attack; invalid weapon mapping → explicit reject (no silent Punch fallback).
- Unarmed presentation uses dedicated `a5_punch` clip; weapon keep existing attack clip.

## Persistence Impact

| Stage | Data class | Owner / commit boundary | Pending | Stale / retry | Disconnect / restart | Migration |
|---|---|---|---|---|---|---|
| 13A | none | UI input routing only | — | — | — | none |
| 13B | none (runtime presentation) | existing map fade / membership owner | optional asset waits intentionally excluded | stale destination packets ignored by epoch/address match | disconnect clears transition pending | none |
| 13C | runtime membership channel; durable restore unchanged | server gameplay admission/transfer | distributed multi-process topology not introduced | rejected transfer preserves session when permitted | reconnect uses authoritative restore + requested channel rules | none (protocol bump for production channel envelopes) |
| 13D | none new; uses existing grants/equipment | server ability authorization | attribute/combat formulas deferred | invalid weapon mapping rejects | reconnect restores grants/equipment | none |
| 13E–13G | presentation only | client UI consumes replica/frontend/grants | progression systems deferred | character switch / screen change cancels pointer and refreshes from live sources | reconnect uses authoritative grants/HP/equipment | none |

## Corrective pass (branch, post-13A–13G)

Correctness repairs F1–F4 landed first, then player-UI modularization and presentation fixes. Root `PHASE` stays `12.closeout`.

| Item | Result |
|---|---|
| F1 late transition readiness | Stall recovers when matching membership arrives before fail timeout; terminal Hold + login dialog on hard fail |
| F2 pending channel lifecycle | Drop → Busy reject; client pending timeout; wording “Select a gameplay channel” |
| F3 production channel tests | Admission + ChangeChannel paths covered without DevSetChannel |
| F4 Skills authority | No Punch while weapon equipped (including invalid mapping → Unavailable/Blocked); Dash cooldown Unknown / ~seconds, never invented Ready |
| `player_ui/` modularization | Production windows owned under `apps/client/src/player_ui/` (`include!` split + `ui_panel` facade) |
| Debug Health HUD | Removed from ordinary gameplay; production HUD is the HP surface |
| Compact HUD + safe area | Full-width ~56u bottom bar, light HUD text, camera bottom safe band |
| HP meter animation V1 | Auth numeric immediate; fill ~140ms; damage trail ~320ms; resets on character identity change |
| Skills / Attributes typography | Skills rows advance by `measure_text` height; Attributes live layout compact without duplicate Character heading |

## Visual verification still required

Native rendered acceptance for login/settings, transitions, channel switch, Punch animation, compact HUD (no top-left Health), Attributes, and Skills remains owner-local. Confirm with diagnostics closed: no obsolete Health HUD, player feet above the bottom bar at ordinary ground poses, Skills status not overlapping wrapped descriptions.

## HUD art kit V1

The [HUD art kit](../Graphic/ui/HUD_V1/README.md) contains 34 sprites, a UI V2 manifest fragment, atlas coordinates and editable sources. See the [1280 px preview](../Graphic/ui/HUD_V1/HUD-1280.png) and [1920 px preview](../Graphic/ui/HUD_V1/HUD-1920.png). These are layout examples with sample data.

For future integration, reuse `apps/client/src/player_ui/hud.rs` and `resource_meter.rs`. Preserve the camera safe area, existing HP animation and live data bindings. The kit is staged separately from the active asset catalog. Keep unsupported controls and sample values out of gameplay.
