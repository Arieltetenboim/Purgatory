# TextBox V1 — supplied art pack

This pack contains 15 transparent RGBA PNG skins and two password-visibility icons. Authored specifically for PURGATORY using the existing V2 UI kit as the visual reference; these are original layered raster treatments, not screenshots or crops. No Photoshop source is supplied.

## Visual references
- [panel_body_9slice](PNG/panel_body_9slice.png): slate outline, warm cream interior and warm inset bevel.
- [panel_dark_9slice](PNG/panel_dark_9slice.png): blue-gray metal material.
- [slot_normal](PNG/slot_normal.png) and [slot_selected](PNG/slot_selected.png): cream recess and gold active accent.
- [button_normal](PNG/button_normal.png) and [chat_input_9slice](PNG/chat_input_9slice.png): rounded metal endcaps and existing field proportions.

## Actual exported assets

| Profile | Normal | Hover | Focused | Invalid | Disabled |
| --- | --- | --- | --- | --- | --- |
| UI | ![ui normal](PNG/textbox_ui_normal_9slice.png) | ![ui hover](PNG/textbox_ui_hover_9slice.png) | ![ui focused](PNG/textbox_ui_focused_9slice.png) | ![ui invalid](PNG/textbox_ui_invalid_9slice.png) | ![ui disabled](PNG/textbox_ui_disabled_9slice.png) |
| GAMEPLAY | ![gameplay normal](PNG/textbox_gameplay_normal_9slice.png) | ![gameplay hover](PNG/textbox_gameplay_hover_9slice.png) | ![gameplay focused](PNG/textbox_gameplay_focused_9slice.png) | ![gameplay invalid](PNG/textbox_gameplay_invalid_9slice.png) | ![gameplay disabled](PNG/textbox_gameplay_disabled_9slice.png) |
| SETTING | ![setting normal](PNG/textbox_setting_normal_9slice.png) | ![setting hover](PNG/textbox_setting_hover_9slice.png) | ![setting focused](PNG/textbox_setting_focused_9slice.png) | ![setting invalid](PNG/textbox_setting_invalid_9slice.png) | ![setting disabled](PNG/textbox_setting_disabled_9slice.png) |

Password visibility: ![Show](PNG/textbox_icon_eye.png) ![Hide](PNG/textbox_icon_eye_off.png). Dark slate icons are intended for the light field interior.

## Native geometry

| Profile | Native texture | Nine-slice L/T/R/B | Suggested logical height | Suggested font | Inner horizontal padding |
| --- | --- | --- | --- | --- | --- |
| UI | 128 × 46 | 9/9/9/9 | 46 | 18 | 12 |
| GAMEPLAY | 96 × 28 | 5/5/5/5 | 28 | 14 | 7 |
| SETTING | 80 × 24 | 4/4/4/4 | 24 | 13 | 5 |

Logical measurements are starting values, subject to existing scale/metric conventions. Use the registered V2 nine-slice loader; preserve corners and avoid stretching the entire bitmap. Icons are 24 × 24, not nine-sliced; draw at appropriate scaled size with a distinct hit region.

The interior is cream, not dark: use dark slate text (e.g. #354953), readable muted placeholder, and a selection color that preserves text contrast. Text, caret, selection, focus/error combinations, read-only indicator and validation message remain runtime overlays. For focused invalid, keep the invalid skin and add an unambiguous caret/focus indicator without replacing the error. Disabled has highest skin precedence. Selection is an overlay, not a skin. Read-only can use a normal or hover skin with muted text and optional distinct indicator; it must not imply disabled if selectable. Password icon is an independent control, not baked into the skin.

All skins are registered in Graphic/ui/asset_manifest.json. No legacy atlas changes or existing skin replacement. These are final supplied inputs for the implementation task; Cursor must not author replacement artwork. Report any art-related runtime issue with a screenshot for the artist to address.

## Validation scope

The reference assets were visually inspected; all 15 new skins were visually inspected together at their native heights, including horizontally expanded narrow textures. PNGs were generated with explicit RGBA transparency and fixed geometry. Runtime GPU loading, vertical stretching, final text contrast and in-game placement have not yet been exercised; the implementation task must verify these.
