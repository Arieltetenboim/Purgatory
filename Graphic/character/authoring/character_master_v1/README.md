# Development Character Master V1 (runtime candidate)

DEV-only presentation candidate. Not production art and not a replacement for
`full_body_v1`. Copied from the verified offline package for the in-game probe.

## Runtime contents

- `textures/` — 11 RGBA layers used by the client (`character.master_v1.*`)
- `mesh.json` — offline art-bind LBS mesh adapted by `apps/client/.../master_v1.rs`
- `manifest.json`, `bind_comparison.json` — authoring / bind evidence
- `checks/` — offline motion/stress references used during integration review

Existing Full-Body V1 assets under `full_body_v1/` stay untouched.
