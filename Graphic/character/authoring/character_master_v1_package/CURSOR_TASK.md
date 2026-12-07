# Branch-specific handoff — Character Master V1

Work on `character/development-master-v1` (this branch), based on `character/art-first-anatomy-v1` at `a06c60b39bcd712a36d58b6b6723785d97725fd6`. Do not create another branch unless the owner explicitly requests it. The anatomy base preserves the head silhouette and layer visibility calibration; the divergent profession outfit branch is intentionally not merged. Check git status and preserve local changes.

The verified original archive is in this directory as `character_assets.zip` (43 entries, 1576063 bytes, SHA-256 `1da31010a95c51b680b9aa167c545461d8640d7bb2eb59804ad36dc890c20a4a`). Extract it to a temporary directory outside the repository, then use its `character_master_v1` subdirectory as the source package. On PowerShell from repository root:

```powershell
$zip = Resolve-Path 'Graphic/character/authoring/character_master_v1_package/character_assets.zip'
$dest = Join-Path ([System.IO.Path]::GetTempPath()) ('purgatory-master-v1-' + [guid]::NewGuid().ToString('N'))
Expand-Archive -LiteralPath $zip -DestinationPath $dest
$source = Join-Path $dest 'character_master_v1'
```

The original task follows. Its branch selection language is superseded by the branch-specific instructions above. This commit adds assets only; no runtime acceptance is implied.

---

# PURGATORY — Development Character Master V1 integration probe

## How to run
- Cursor chat: NEW (bounded independent asset integration).
- Recommended model: Composer 2.5 (standard/default; no High or Fast escalation; separate reasoning setting N/A if unavailable). Max/extended context OFF. Model availability depends on account.
- Estimated usage cost target: $0.30–0.80 USD, low confidence; assumes a focused client-only probe using existing code and limited runs. At published standard rates $0.50/M input, $2.50/M output, with cache reads/writes and retries extra as applicable. Additional On-Demand charge may be lower/zero depending on included usage; no live account estimate. Stop and checkpoint if observed usage exceeds $0.80 or two passes yield no new evidence. Escalate only if bind/retarget ownership is demonstrably incompatible or existing rendering lacks required support.

## Objective
Load the supplied development character candidate into the existing DEV character presentation/diagnostics path and prove it is usable in the actual game. Not final art, not a new framework. Source package must be extracted and available locally; read README.md, manifest.json, mesh.json, checks/bind_comparison.json, checks/mesh_validation.json and inspect checks/05_motion.jpg, checks/06_stress.jpg. Copy only necessary runtime assets into a distinct candidate folder under Graphic/character/authoring; keep existing assets intact.

## Required initial inspection
Start `git status -sb`, local diff, branch SHA, fetch remote if available; inspect AGENTS.md and applicable rules. Remote art-first branch was 11 commits ahead of DEV d5a37e9; profession outfit branch diverged from it. Do not merge or overwrite either. Use the actual local branch with user-approved character calibration work; if uncertain, stop and report the exact branches/SHAs and conflict. Create a scoped branch only after identifying the correct base. Initial relevant paths:
- crates/skeleton/src/humanoid.rs
- apps/client/src/character_presentation/{weighted_mesh.rs,smooth_chain.rs,full_body.rs,attachment_calib.rs,mod.rs}
- relevant dev overlay/capture path and existing asset-loading path, find with rg; inspect existing test gates only as applicable.

## Implementation
1. Reuse current asset/renderer/pose ownership. Add a DEV-only candidate appearance, preserving existing FullBody appearances. No gameplay, server, wire, collision, or global skeleton topology changes. Do not touch unrelated work.
2. Import the supplied RGBA textures and offline mesh data through existing appropriate mechanisms; adapt schema explicitly, validate finite positions/UVs, indices, weights and bone IDs. Do not create a parallel production asset framework.
3. **Critical:** candidate rest translations/orientations are NOT current Humanoid V0 bind. Use art-space inverse bind and explicit retargeting of evaluated pose deltas or an existing presentation-only bind/profile mechanism. Do not silently replace rig bind, stretch art, change clips globally, or assume source vertices already in native rig bind-world. Verify neutral rest first. If a narrow adapter cannot work without changing a frozen contract, stop and report with evidence before redesign.
4. Maintain intended draw order and anatomical overlaps, near=FRONT / far=BACK, mirror the assembled pose once around ROOT. Do not use fade or blur to hide gaps. Use existing weighted mesh correction/diagnostics where relevant; test sharp bends before choosing any further deformation algorithm.
5. Run existing animation clips in game: idle, walk/run, jump/fall, attack; both facing directions. Check all limb joints, hand/foot seam coverage and far-limb placement, including 90-degree bend where applicable. Save actual runtime captures and a short note about deviations vs offline output. Measure mesh build/render cost with existing counters at 1× and existing multi-character diagnostic if available; report hardware/build configuration, no invented FPS.

## Acceptance / stop
- Neutral actual runtime appearance matches the source at reasonable visual scale (no missing limb, obvious gap, stretched head or broken pivot).
- Existing clips move all 16 bones and all intended layers correctly, no unexpected new visible holes, gross seam issues or inverted visible triangles at moderate bends. 90-degree bends may expose volume compression; report clearly rather than hiding it. Actual existing animation limits and dynamic draw ordering must be observed, not assumed.
- Closest tests, affected package checks, required repo gate when warranted; report pass/fail/skipped/blocked. Do not encode artistic positions as permanent golden tests. Preserve legacy appearance.
- If art-bind mismatch requires architectural change or the candidate remains visibly broken, checkpoint and report root cause, specific failing pose and recommended smallest next step. No broad rework.
- Commit and push scoped changes on the task branch after successful relevant checks (unless user instructs otherwise); do not merge. Report branch/commit, changed paths, tests and remaining risks. Runtime screenshots required before claiming visual acceptance.
