# Animation Lab 0.4.3 — Show Sword

- Title observed: `PURGATORY Animation Lab 0.4.3`
- Preview toolbar includes **Show Sword** between Headwear proof and Guides (default OFF)
- Lab launched from `target/release/purgatory-animation-lab.exe` on this branch

## Screenshots

| File | Notes |
|---|---|
| `lab_launched_0_4_3.png` | Lab open; Show Sword checkbox visible, unchecked |
| `lab_show_sword_attempt.png` | Click automation missed egui hit targets |
| `lab_show_sword_on.png` | Same — Show Sword still OFF after click sweep |

## Automated checks

- `cargo test -p purgatory-animation-lab` — PASS (90)
- `cargo clippy -p purgatory-animation-lab --all-targets -- -D warnings` — PASS

## Owner follow-up (visual smoke still required)

1. Enable **Show Sword** and confirm exactly one Practice Sword on the front-hand grip.
2. Scrub / play Idle and Attack clips; Facing Left; rotate wrist/shoulder.
3. Confirm toggle OFF removes the sword without dirtying the document.
