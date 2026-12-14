# Phase 13 — Player Experience Foundation (branch evidence)

Working line: `integration/unified-mmo-foundation` (carries `phase13/player-experience-foundation`).
Root `PHASE` is `13` on the integration branch (owner instruction 2026-12-14). This document records implemented Stage evidence (13A–13E, F1–F4). **Owner visual acceptance remains pending**; this is not GREEN closeout and does not authorize `master`/PROD promotion.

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

- Standalone slots 0 and 1 or the connected account endpoint feed production `EnterCharacter { character_id, channel }`.
- In-game Settings uses production `ChangeChannel` (not `DevSetChannel`).
- Server validates channel range; rejection is explicit (`ChangeChannelRejected`).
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

Correctness repairs F1–F4 landed first, then player-UI modularization and presentation fixes. Root `PHASE` is `13` on the integration branch; acceptance still open.

| Item | Result |
|---|---|
| F1 late transition readiness | Stall recovers when matching membership arrives before fail timeout; terminal Hold + login dialog on hard fail |
| F2 pending channel lifecycle | Drop → Busy reject; client pending timeout; wording “Select a gameplay channel” |
| F3 production channel tests | Admission + ChangeChannel paths covered without DevSetChannel |
| F4 Skills authority | No Punch while weapon equipped (including invalid mapping → Unavailable/Blocked); Dash cooldown Unknown / ~seconds, never invented Ready |
| `player_ui/` modularization | Production windows owned under `apps/client/src/player_ui/` (`include!` split + `ui_panel` facade) |
| Debug Health HUD | Removed from ordinary gameplay; production HUD is the HP surface |
| Compact HUD + safe area | Full-width 48u production status rail; camera bottom safe band; no empty chat row in live play |
| HP meter animation V1 | Auth numeric immediate; fill ~140ms; damage trail ~320ms via `hud_trail`; resets on character identity change |
| Skills / Attributes typography | Skills rows advance by `measure_text` height; Attributes live layout compact without duplicate Character heading |
| 13E.2 HUD Art Kit V1 | Approved kit integrated into `Graphic/ui/asset_manifest.json` and production `GameplayHud` |

## HUD Art Kit V1 integration (13E.2)

Kit source: [HUD_V1](../Graphic/ui/HUD_V1/README.md). Reference previews: [HUD-1280.png](../Graphic/ui/HUD_V1/HUD-1280.png), [HUD-1920.png](../Graphic/ui/HUD_V1/HUD-1920.png), [HUD-empty-1280.png](../Graphic/ui/HUD_V1/HUD-empty-1280.png).

### Catalog

All 34 HUD V1 logical IDs are merged into `Graphic/ui/asset_manifest.json` (version 2, `sliceLTRB` LTRB order preserved). File paths resolve as `HUD_V1/PNG/<file>.png` relative to `Graphic/ui/` (no duplicate PNG copies). The standalone `HUD.png` / `HUD.atlas.json` pair remains available for future atlas consumers; runtime uses individual PNGs through existing UI V2 loaders.

### Integrated into production HUD

| Role | Assets |
|---|---|
| Status rail | `hud_rail` |
| Identity panels | `hud_dark` / `hud_dark_normal`, `hud_cream` |
| Resource track + segments | `hud_track`, `hud_empty`, `hud_hp`, `hud_trail` |
| Launcher chrome + icons | `hud_dark_{normal,hover,pressed,disabled}`, `hud_character/skills/inventory/equipment/settings_{32,64}` |

### Reserved for diagnostics preview / future systems

| Role | Assets |
|---|---|
| Chat rail / input | `hud_chat`, `hud_input`, `hud_down`, `hud_minus` |
| Chat log / quickslots | `hud_log`, `hud_key` |
| Extra meters | `hud_mp`, `hud_sta`, `hud_exp` |
| Cream button family / visual MENU·SHORTCUT | `hud_cream_{normal,hover,pressed,disabled}` |

### Live vs preview ownership

- **Live:** character name, authoritative channel + map label, replica HP (numeric + animated fill/trail), five production window icon launchers (`C`/`K`/`I`/`O`/Settings). No invented level/profession/MP/STA/XP. No chat row.
- **Preview (dev-diagnostics overlay only):** synthetic level/profession, MP/STA/EXP meters, chat rail/input/log, QWERASDF key tiles, non-interactive MENU/SHORTCUT chrome. Preview never opens windows by itself beyond the existing launcher actions.

### Layout and animation

- Production height 48 UI units, bottom-anchored, full width; preview expands upward (chat + upper band) without moving the bottom edge.
- Segmented meters draw empty segments, then continuous-clipped trail/fill so 51% ≠ 59% visually.
- `ResourceMeterAnimator` remains the sole HP presentation owner; no gameplay authority added.

### Native visual evidence

Automated catalog/layout/meter/input tests cover integration. Owner-local native capture still required for final art acceptance at 1280×720 / 1920×1080, diagnostics preview, damage/heal animation, feet-above-HUD, and Attributes/Skills windows. Do not treat compilation alone as native visual acceptance.

## Visual verification still required

Native rendered acceptance for login/settings, transitions, channel switch, Punch animation, HUD Art Kit V1 skin (no top-left Health), Attributes, and Skills remains owner-local. Confirm with diagnostics closed: no obsolete Health HUD, player feet above the 48u status rail at ordinary ground poses, Skills status not overlapping wrapped descriptions.
