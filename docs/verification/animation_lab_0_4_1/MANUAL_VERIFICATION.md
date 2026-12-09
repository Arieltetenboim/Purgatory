# Animation Lab 0.4.1 — timeline layout polish

- Title observed: `PURGATORY Animation Lab 0.4.1`
- Layout: files / preview / inspector in the **upper band only**; Timeline is a **full-width strip beneath**
- Toolbar: wrapped groups with ASCII labels (Prev Key / Next Key, no symbol tofu)
- Screenshots: `lab_central_timeline.png`, `lab_central_br_crop.png`

## Overlap check (pixel sample)

On `lab_central_timeline.png` (1936x1048):

| Region | Bright text-like pixels |
|---|---|
| Upper-right (inspector) | high |
| Bottom-right (timeline end) | near zero |
| Bottom-center (timeline tools) | present |

Inspector content is confined to the upper band; the timeline strip is not covered by History/Bones.

## Follow-up (owner)

Icon-only timeline toolbar with tooltips — deferred by request ("נעשה מהם אייקונים עם TOOLTIP בהמשך").
