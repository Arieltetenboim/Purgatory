# Equipment visual coverage

Audit of the official Master V1 equipment path. Inventory icons are not equipped artwork. A visual is painted only when its presentation key is registered in `AssetRuntime`. Unregistered keys are omitted.

The cloth-cap Side registration is not production headwear. `headwear_proof::register_assets` aliases `equipment.debug.cloth_cap.side` to proof cell `equipment.debug.headwear_proof.a.side`. There is no dedicated cap painting and no back-view cell.

| Item | Content ID | Inventory icon | Equipped visual | Presentation | Registered | Side | Back | Missing |
|---|---|---|---|---|---|---|---|---|
| Practice sword | 30006 | `item.training_sword` | `Graphic/items/practice_sword/Practice_Sword_papaperdoll.png` | yes, hand overlay | side key | yes | no back key | back view, if a back sword is required |
| Cloth cap | 30001 | none | proof cell A, aliased | yes, crown overlay | side alias only | proof stand-in | key authored, no image | dedicated side art, back art, icon |
| Iron boots | 30003 | none | none found | yes, per-foot overlays | no | keys only | keys only | paper-dolls for `foot_front` and `foot_back`, both views |
| Leather gloves | 30004 | none | none found | yes, per-hand overlays | no | keys only | no back keys | paper-dolls for `hand_front` and `hand_back` |
| Tunic | 30007 | none | none found | yes, torso and sleeves | no | keys only | keys only | paper-dolls for torso and both sleeves, both views |
| Cloth pants | 30002 | none | none found | yes, thigh and shin overlays | no | keys only | keys only | paper-dolls for both thighs and both shins, both views |
| Plate cuirass | 30005 | none | none found | yes, `replace_base` torso | no | key only | key only | side and back plate art. This does not remove Master V1 limbs |
| Red bandana | 30000 | `Graphic/items/item.red_bandana.png` | none | no `equipment_presentation` file | no | no | no | presentation definition, side paper-doll, back paper-doll. Do not reuse the icon |

Searched `content/shared`, `Graphic/items`, `Graphic/character/headwear_side`, Character Lab / Item Lab sources, and `full_body_v1` extracts. The extracted body pieces (`boot_near`, `belt_tunic`, and the rest) are the Master V1 body, not equipment overlays.

Future pieces register through the existing presentation JSON and `AssetRuntime` visual key. They do not need a new renderer branch.
