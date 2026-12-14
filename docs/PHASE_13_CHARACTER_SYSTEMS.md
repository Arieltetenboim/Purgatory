# Phase 13 — Character systems design record

Status: scope approved 2026-12-14; design in progress. Not implementation evidence. Canonical phase scope: [entry](PHASE_13_ENTRY.md); [roadmap](ROADMAP.md); [#145](https://github.com/Arieltetenboim/Purgatory/issues/145).

## Decisions recovered from the owner discussion (2026-12-12 to 2026-12-14)

- Six primary attributes: STR (physical strength/power), DEX (precision/control and hit quality), AGI (agility/attack execution and movement abilities; future stamina recovery), VIT (physical resilience), INT (magical power), WIS (mental control with concrete skill effects, e.g. Focus). These are the recovered design meanings, not an approved numeric dependency matrix.
- LUK and CHA are excluded from primary attributes; Fortune is a separate future concept.
- Hybrid classes with Job Advancement; beginners start without a profession. Universal Basic Punch and Dash at level 1; some cross-class skills; manual Attribute and Skill Point allocation; job skill tiers/progression. Exact unlock, grant and cost rules remain to be defined; existing NPC grant behavior is not silently replaced.
- Basic attacks consume no resource; other skills can consume/generate resources and have cooldowns. Initial formula discussion concerns PvE, not PvP.
- Physical damage families: Slash, Pierce, Blunt; elemental damage is another layer.
- Armor contributes to Defense, not an independent flat reduction. The owner reports the defense formula discussion closed; the exact mathematical expression was not recovered. Preserve that decision, retrieve the exact formula before implementing or reopening it.
- Equipment requirements are checked continuously; a weapon may become disabled if requirements are no longer met. Durability/repair are deferred; the chosen direction is late degradation mainly of defensive performance, with attribute bonuses retained even at zero durability. Do not infer that durability alone removes those bonuses.
- Level difference should strongly affect hit chance; an illustrative +8-level enemy may cause roughly 8 misses in 10 attacks. This is a design example, not an approved probability curve.

## Open design and implementation boundaries

Section 7, attack formula, is the current discussion checkpoint. A prior proposed expression was `BaseDamage = A + W + A*W/100`, where A is AttributePower and W is WeaponAttack. This is **not approved**; no implementation or test should freeze it. Determine the approved interaction of attributes, weapon/unarmed power, skill coefficients, hit quality and defense, including bounds and ordering. Do not invent the missing defense expression.

Resolve numerical attribute/derived-value dependencies, level/XP and point rules to the minimum required, skill ranks/requirements/costs, equipment and resource/cooldown interactions, and any persistence and protocol impact before implementing each slice. Keep full progression, economy, repair, PvP and unrelated systems separately scoped unless approved.

## Implementation sequence and proof

1. Reproduce existing gameplay bugs against DEV; fix or explicitly defer each according to its acceptance criteria.
2. Define and prove a single authoritative modifier pipeline (existing [#11](https://github.com/Arieltetenboim/Purgatory/issues/11), movement speed as proposed initial proof); reuse the existing simulation, equipment, effect and ability owners.
3. Complete combat formula design, then implement narrow authoritative behavior slices. Test base values, modifier application/removal, deterministic recomputation, requirements and relevant failure paths.
4. Connect actual authoritative values and eligible skill/point actions to the current UI; define durable state and prove reconnect/restart continuity where required. No fabricated live values.
5. Keep 13A–13G/F1–F4 acceptance open until verified. Assign new slice IDs only after design/dependencies are approved.

Candidate Phase 14 is a broader functional player UI/interaction foundation, not an active phase. Phase 13 still includes the UI needed to verify current systems; the larger follow-up must not discard or rebuild working UI without evidence.
