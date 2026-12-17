# Phase 13 acceptance matrix

[Scope](PHASE_13_ENTRY.md) · [World entry](PHASE_13_2_WORLD_ENTRY.md) · [Gate profiles](TEST_GATES.md) · [Tracker #145](https://github.com/Arieltetenboim/Purgatory/issues/145)

All rows start **open** for the integrated candidate. Record results against a commit. A plan, an earlier branch pass or a closed issue cannot supply missing native evidence. Only the currently authorized work may proceed.

## Test setup

Use separate accounts and native clients A and B. For routing tests place C on another map of the same channel and D on another channel with the same map ID. Use a disposable PostgreSQL database for fault injection. Record build, topology, channel generations and configured capacity. Never attach credentials or raw tickets.

| Stage | Action | Observable result |
|---|---|---|
| 13.1 Foundation | Repeat the [original native matrix](PHASE_13_ENTRY.md) and check #146–#149 and #154. | Record each result independently. Keep the long cooldown proof open if short expiry masks #147. Skill Lab is deferred. |
| 13.2 Entry | Enter from Lobby, hold A for three confirmed renewals, change channel and return to character selection. | The same character persists. Selection remains usable. Exactly one process can author gameplay while installed. |
| 13.2 Retry | Drop Welcome and retry the same ticket. Attempt replacement from a second client. | One installation and one slot. Replay cannot displace the active client. |
| 13.2 Capacity | Race a login and a transfer for the final slot in both orders. Repeat from an already open selection screen. | One winner. No excess slot. Full is visible and the browsing account stays authenticated. |
| 13.2 Transfer | Lose the Director reply before and after commit. Interrupt the ownership check. Restart the destination while reserved. | Only a proven matching source clear thaws. Storage uncertainty stays frozen. Only the current destination generation consumes the reservation, once. |
| 13.2 Director | Restart the Director. Alternate failures and successes through the original deadline. Repeat with stale generation, mismatched membership and unknown occupancy. | No premature routing. Verify the original deadline survives intermittent success. Verify recovery after reconciliation and three consecutive accepted reports from the current generation. |
| 13.2 Failover, later | Kill a channel with an active player. Repeat with unresolved settlement, a revoked session and no capacity. | Demonstrate one safe automatic continuation and refusal of unsafe cases. Never resume solely on lease expiry. |
| 13.3 Presence | A moves, acts, changes equipment, changes map, transfers and reconnects while B, C and D observe. | Only eligible observers see one current replica. Old observers lose it. New observers receive the current appearance. |
| 13.4 Windows | Overlap Settings, Channels, Inventory and Equipment. Drag across boundaries, lose focus, change scale, press Escape. Repeat with Attributes and Skills at both reference resolutions. | Only the top eligible target receives input. Capture releases on cancellation. No world action leaks. Cross-window drops apply once. Preserve #154 and existing shortcuts outside text entry. |
| 13.5 Chat | A sends local and channel messages before and after a transfer. Exercise Unicode, overlength input, flooding, typing and Escape. | Initially B alone among peers receives local and B+C receive channel. D receives neither. Recompute recipients after transfer. Verify server limits and no gameplay input while composing. |
| 13.6 Integration | Run the full lifecycle under the agreed load, including reconnects, outages and a sustained run. | Compare recorded latency, resource use, errors and recovery time with predeclared limits. No duplicate authority, lost committed state or persistent ghost replicas. |

## Evidence and release decision

Use the closest regression first. Select network, persistence and disposable postgres profiles by affected paths. Use network-soak for local churn. Report multi-process load and native interaction separately. Record skipped, failed and blocked checks with reasons.

Before the load run, record hardware, build profile, channel and map distribution, clients per channel, concurrent transfers, duration, measurement points and numerical limits. These remain undecided. Local churn alone cannot certify commercial capacity.

For each run record stage, revision, date, setup, stimulus, expected and observed behavior, result, evidence link and unresolved issue. Retain the original failure when adding retest evidence. Report any deferred check and its owner decision. Phase 14 starts only after explicit acceptance and authorization.
