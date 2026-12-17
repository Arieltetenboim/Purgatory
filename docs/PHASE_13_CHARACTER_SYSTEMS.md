# Phase 14 — Character systems design record

Status: deferred to Phase 14 by owner decision on 2026-12-17. The original filename preserves links. Earlier design decisions remain available for review.
See the [roadmap](ROADMAP.md) and [modifier issue #11](https://github.com/Arieltetenboim/Purgatory/issues/11). [#145](https://github.com/Arieltetenboim/Purgatory/issues/145) tracks the preceding multiplayer phase.

## Decisions recovered from the owner discussion (2026-12-12 to 2026-12-14)

- Six primary attributes: STR (physical strength/power), DEX (precision/control and hit quality), AGI (agility/attack execution and movement abilities; future stamina recovery), VIT (physical resilience), INT (magical power), WIS (mental control with concrete skill effects, e.g. Focus). These are the recovered design meanings, not an approved numeric dependency matrix.
- LUK and CHA are excluded from primary attributes; Fortune is a separate future concept.
- Hybrid classes with Job Advancement; beginners start without a profession. Universal Basic Punch and Dash at level 1; some cross-class skills; manual Attribute and Skill Point allocation; job skill tiers/progression. Exact unlock, grant and cost rules remain to be defined; existing NPC grant behavior is not silently replaced.
- Basic attacks consume no resource; other skills can consume/generate resources and have cooldowns. Initial formula discussion concerns PvE, not PvP.
- Physical damage families: Slash, Pierce, Blunt; elemental damage is another layer.
- Armor contributes to Defense, not an independent flat reduction. The owner reports the defense formula discussion closed; the exact mathematical expression was not recovered. Preserve that decision, retrieve the exact formula before implementing or reopening it.
- Equipment requirements are checked continuously; a weapon may become disabled if requirements are no longer met. Durability/repair are deferred; the chosen direction is late degradation mainly of defensive performance, with attribute bonuses retained even at zero durability. Do not infer that durability alone removes those bonuses.
- Level difference should strongly affect hit chance; an illustrative +8-level enemy may cause roughly 8 misses in 10 attacks. This is a design example, not an approved probability curve.

## Confirmed owner directions (2026-12-14 continuation)

Durable directions that refine the recovered discussion. Exact formulas, coefficients and curves remain open unless marked approved below. Do not freeze illustrative numbers as contracts.

### Attributes

- Six primary attributes only: **STR**, **DEX**, **AGI**, **VIT**, **INT**, **WIS** (meanings as above).
- **LUK** excluded from primary attributes; **Fortune** is a possible separate future system; **CHA** excluded.
- Attributes do not control dialogue choices.
- Manual attribute and skill-point allocation.
- Natural opportunity costs between builds; no automatic punitive cross-attribute penalties.

### Character development

- Characters begin without a profession.
- Hybrid Classes with defined Job Advancement paths.
- Shared and profession-specific abilities; selective, intentionally authored cross-profession learning.
- Skills may have progression tiers and quest-gated advancement.
- Dash is intended as an early shared ability; Basic unarmed Punch is universally available.

### Combat

- Initial combat design concerns PvE.
- **MISS** is intentional; large effective progression gaps may produce very high miss rates.
- DEX must not become a universal mandatory investment for every build.
- Physical damage categories include Slash, Pierce and Blunt; elemental considerations are secondary.

### Equipment and defense

- Armor contributes to Defense; armor is not an independent flat damage subtraction.
- Equipment requirements are evaluated continuously; losing required attributes may disable equipped items.
- Disabled equipment does not automatically fall out of its slot.
- Durability follows a late-degradation design direction; attribute bonuses remain even at zero durability; durability primarily affects protective performance.
- Wear is primarily associated with incoming monster damage and death; repair is intended as a future economic money sink.
- Durability and repair implementation remain deferred.

### Attack Power — latest owner clarification

Weapon quality and appropriate attribute investment must both be major contributors to damage. The intended relationship is strongly interdependent.

Illustrative balance targets (not frozen constants):

- A well-developed level-100 character using a starter weapon might retain approximately 15–25% of ordinary damage.
- With the same advanced weapon, poorly matched attributes might produce 1,000 damage where optimized attributes produce 10,000.

Monks are also equipment-dependent through appropriate combat equipment.

The owner favors a strong multiplicative interaction between weapon power and attribute investment.

**The exact mathematical expression has NOT been approved.**

Do not freeze any of the following as approved formulas:

- `A + W + A*W/100`
- `WeaponAttack * AttributePower / K`
- Any illustrative attribute weighting
- Any illustrative balance constants

## Open design and implementation boundaries

Section 7, attack formula, is the current discussion checkpoint. A prior proposed expression was `BaseDamage = A + W + A*W/100`, where A is AttributePower and W is WeaponAttack. This is **not approved**; no implementation or test should freeze it. Determine the approved interaction of attributes, weapon/unarmed power, skill coefficients, hit quality and defense, including bounds and ordering. Do not invent the missing defense expression.

### Pending design (next patch / owner math work)

Create and keep this section until each item is explicitly approved:

- Exact Attack Power formula.
- Exact Defense formula if the historical expression cannot be recovered from reliable evidence.
- Attribute coefficients.
- Weapon-specific scaling.
- Damage ranges and Mastery.
- Critical chance and critical damage.
- Accuracy and Evasion formulas.
- Level-gap calculations.
- Stamina and MP formulas.
- XP and leveling curves.
- Attribute and skill-point distribution rates.
- Durability curves and repair costs.
- Equipment dependency resolution rules still requiring approval.
- Final Job Advancement mechanics.
- Modifier implementation.
- Character-system persistence and protocol changes.

Do not invent missing historical decisions. Do not implement runtime formulas from illustrations alone.

Resolve numerical attribute/derived-value dependencies, level/XP and point rules to the minimum required, skill ranks/requirements/costs, equipment and resource/cooldown interactions, and any persistence and protocol impact before implementing each slice. Keep full progression, economy, repair, PvP and unrelated systems separately scoped unless approved.

## Architectural preparation — #11 modifier path (design only)

Goal: one reusable authoritative path

`base value → gameplay modifiers → effective value → authoritative consumer`

Proposed first proof: movement speed through existing FOOTNOTE consumption (`FootnoteConfig::max_ground_speed` / `World::footnote_config`), not a second locomotion owner. This does **not** authorize AGI-based changes to walking speed, jumping or base physics in this documentation task.

### Ownership sketch

| Layer | Proposed owner | Notes |
|---|---|---|
| Base attributes | durable character state (future) + simulation read model | Not fabricated in UI |
| Derived attributes | simulation recomputation | Deterministic from base + equipment + temps |
| Equipment contributions | existing equipment definitions / grants | Continuous eligibility checks |
| Temporary modifiers | effects / ability runtime | Add/remove recomputes |
| Skill effects | ability/effect execution | Authored, not freeform |
| Authoritative consumers | FOOTNOTE, combat resolution, etc. | Never client-authored effective values |
| Client presentation | replica / private owner envelopes | Live vs preview separation preserved |

### Circular-dependency risks

Continuous equipment requirements can disable items that themselves contribute attributes. Resolution order must be explicit before implementation (pending-design item). Prefer a single recompute pass with a documented disable rule over iterative open-ended loops.

### Runtime vs durable

- Runtime effective values are recomputed; they are not a second save authority.
- Durable primary attributes / points require an explicit persistence contract and migration when implemented.
- Protocol must carry only what observers need; do not invent live ranks/points in HUD before authority exists.

### Non-goals for this preparation

- Full Unreal GAS parity.
- Premature generic frameworks beyond the minimal recompute contract.
- Runtime implementation in this documentation pass.

## Proposed sequence after Phase 14 authorization

1. Reproduce existing gameplay bugs against DEV; fix or explicitly defer each according to its acceptance criteria.
2. Define and prove a single authoritative modifier pipeline (existing [#11](https://github.com/Arieltetenboim/Purgatory/issues/11), movement speed as proposed initial proof); reuse the existing simulation, equipment, effect and ability owners.
3. Complete combat formula design, then implement narrow authoritative behavior slices. Test base values, modifier application/removal, deterministic recomputation, requirements and relevant failure paths.
4. Connect actual authoritative values and eligible skill/point actions to the current UI; define durable state and prove reconnect/restart continuity where required. No fabricated live values.
5. Track Skill Lab under [#163](https://github.com/Arieltetenboim/Purgatory/issues/163). Verify that authored changes reach the existing authoritative ability path. Keep the original cooldown reset check under #147 independent of editor delivery.

Phase 13 owns shared window interactions. Phase 14 connects authoritative character behavior to the existing windows after separate approval.
