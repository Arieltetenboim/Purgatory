#!/usr/bin/env python3
"""Reproduce the Full-Body Art-First V1 extraction package.

The two owner PNGs remain byte-for-byte source files. Crops only clear the
nearly-transparent red selection fringe (alpha <= 4); opaque painted pixels
are never recolored or eroded.
"""

from __future__ import annotations

import json
import hashlib
from pathlib import Path

from PIL import Image, ImageDraw


ROOT = Path(__file__).resolve().parents[1]
PACKAGE = ROOT / "Graphic/character/authoring/full_body_v1"
EXTRACTED = PACKAGE / "extracted"

# x, y, width, height. Landmarks are crop-local source pixels.
ASSETS = [
    # Connected anatomical source.
    # Keep the complete chin through source row 202 and padding before the torso.
    ("base_head", "full_body_connections_v1.png", (280, 12, 190, 192),
     "head", "shared", "rigid", {"neck": [94, 177]},
     ["torso"], "Owner-supplied three-quarter head."),
    ("base_torso", "full_body_connections_v1.png", (289, 202, 150, 164),
     "torso", "shared", "rigid",
     {"neck": [75, 4], "shoulder_near": [21, 54],
      "shoulder_far": [128, 54], "waist": [75, 159]},
     ["head", "pelvis", "arm_near", "arm_far"], "Bare chest and neck."),
    ("base_pelvis", "full_body_connections_v1.png", (291, 368, 161, 100),
     "pelvis", "shared", "rigid",
     {"waist": [80, 4], "hip_near": [50, 93], "hip_far": [111, 93]},
     ["torso", "leg_near", "leg_far"], "Bare waist coverage under clothing."),
    ("arm_near", "full_body_connections_v1.png", (467, 184, 96, 172),
     "arm", "near", "smooth_chain",
     {"shoulder": [48, 11], "elbow": [38, 84], "wrist": [47, 163]},
     ["torso", "hand_near"], "Near arm; authored reference bend is calibrated."),
    ("arm_far", "full_body_connections_v1.png", (582, 187, 99, 169),
     "arm", "far", "smooth_chain",
     {"shoulder": [49, 9], "elbow": [52, 83], "wrist": [51, 160]},
     ["torso", "hand_far"],
     "Far bare arm shows the intended inner elbow; not a mirrored near arm."),
    ("hand_near", "full_body_connections_v1.png", (483, 363, 93, 82),
     "hand", "near", "rigid", {"wrist": [48, 10]},
     ["arm_near", "bracer"], "Near fist."),
    ("hand_far", "full_body_connections_v1.png", (602, 359, 95, 85),
     "hand", "far", "rigid", {"wrist": [48, 12]},
     ["arm_far"], "Far fist with distinct palm/knuckle view."),
    ("leg_near", "full_body_connections_v1.png", (286, 470, 94, 200),
     "leg", "near", "smooth_chain",
     {"hip": [48, 7], "knee": [48, 91], "ankle": [48, 191]},
     ["pelvis", "foot_near"], "Near bare leg."),
    ("leg_far", "full_body_connections_v1.png", (382, 470, 92, 200),
     "leg", "far", "smooth_chain",
     {"hip": [46, 7], "knee": [46, 91], "ankle": [46, 191]},
     ["pelvis", "foot_far"], "Far bare leg with independent fit."),
    ("foot_near", "full_body_connections_v1.png", (747, 386, 114, 108),
     "foot", "near", "rigid", {"ankle": [55, 10]},
     ["leg_near", "boot_near"], "Bare near foot; required anatomical base."),
    ("foot_far", "full_body_connections_v1.png", (868, 386, 132, 105),
     "foot", "far", "rigid", {"ankle": [55, 10]},
     ["leg_far", "boot_far"], "Bare far foot; distinct three-quarter view."),
    # Clothing and equipment source.
    ("hair", "owner_modular_source.png", (536, 8, 253, 193),
     "hair", "shared", "rigid", {"head": [126, 118]},
     ["head"], "Source combined hair; split layers are available in DEV calibration."),
    ("cloth_vest", "owner_modular_source.png", (497, 210, 112, 140),
     "torso", "shared", "rigid", {"neck": [56, 6], "waist": [56, 134]},
     ["torso", "belt"], "Flexible cloth represented rigidly in V1."),
    ("leather_chest", "owner_modular_source.png", (652, 216, 127, 127),
     "torso", "shared", "rigid", {"neck": [64, 5], "waist": [64, 121]},
     ["cloth_vest", "belt", "pauldron"], "Rigid/hybrid chest overlay."),
    ("belt_tunic", "owner_modular_source.png", (811, 249, 140, 95),
     "pelvis", "shared", "rigid", {"waist": [70, 8]},
     ["torso", "trousers"], "Belt, buckle and lower tunic panels."),
    ("sleeve_near", "owner_modular_source.png", (552, 355, 87, 136),
     "arm", "near", "smooth_chain",
     {"shoulder": [44, 9], "elbow": [35, 67], "wrist": [44, 127]},
     ["torso", "hand_near", "bracer"], "Near cloth sleeve."),
    ("sleeve_far", "owner_modular_source.png", (678, 358, 79, 133),
     "arm", "far", "smooth_chain",
     {"shoulder": [40, 8], "elbow": [44, 65], "wrist": [40, 124]},
     ["torso", "hand_far"],
     "PROVISIONAL: depth/shading/elbow wrinkles remain ambiguous and resemble near sleeve."),
    ("trousers", "owner_modular_source.png", (287, 523, 137, 128),
     "pelvis", "shared", "rigid", {"waist": [69, 6]},
     ["belt_tunic", "trouser_leg_near", "trouser_leg_far"], "Shared trouser pelvis."),
    ("trouser_leg_near", "owner_modular_source.png", (598, 519, 92, 141),
     "leg", "near", "smooth_chain",
     {"hip": [46, 7], "knee": [46, 65], "ankle": [46, 132]},
     ["trousers", "boot_near"], "Near trouser leg."),
    ("trouser_leg_far", "owner_modular_source.png", (696, 521, 81, 139),
     "leg", "far", "smooth_chain",
     {"hip": [41, 7], "knee": [41, 65], "ankle": [41, 130]},
     ["trousers", "boot_far"], "Far trouser leg."),
    ("boot_near", "owner_modular_source.png", (808, 549, 88, 115),
     "foot", "near", "rigid", {"ankle": [44, 10]},
     ["trouser_leg_near"], "Near boot."),
    ("boot_far", "owner_modular_source.png", (909, 552, 101, 109),
     "foot", "far", "rigid", {"ankle": [43, 9]},
     ["trouser_leg_far"], "Far boot."),
    ("pauldron", "owner_modular_source.png", (799, 83, 109, 77),
     "shoulder", "near", "rigid", {"shoulder": [57, 55]},
     ["sleeve_near", "leather_chest"], "Illustrated shoulder armor."),
    ("bracer", "owner_modular_source.png", (933, 102, 70, 79),
     "forearm", "near", "rigid", {"wrist": [34, 69]},
     ["sleeve_near", "hand_near"], "Illustrated forearm bracer."),
]


def clean_crop(source: Image.Image, rect: tuple[int, int, int, int]) -> Image.Image:
    x, y, width, height = rect
    crop = source.crop((x, y, x + width, y + height)).copy()
    pixels = crop.load()
    for py in range(height):
        for px in range(width):
            r, g, b, a = pixels[px, py]
            if a <= 4 and r >= 180 and r > g * 1.5 and r > b * 1.5:
                pixels[px, py] = (0, 0, 0, 0)
    return crop


def main() -> None:
    EXTRACTED.mkdir(parents=True, exist_ok=True)
    sources: dict[str, Image.Image] = {}
    manifest_assets = []
    for name, source_name, rect, region, side, strategy, landmarks, coverage, note in ASSETS:
        source = sources.setdefault(source_name, Image.open(PACKAGE / source_name).convert("RGBA"))
        crop = clean_crop(source, rect)
        output = EXTRACTED / f"{name}.png"
        crop.save(output, optimize=False)
        manifest_assets.append({
            "id": name,
            "file": f"extracted/{name}.png",
            "source": source_name,
            "source_crop_px": list(rect),
            "original_dimensions_px": [rect[2], rect[3]],
            "cleaned_dimensions_px": list(crop.size),
            "landmarks_px": landmarks,
            "region": region,
            "side": side,
            "bind_orientation": "authored_right_three_quarter",
            "deformation": strategy,
            "coverage_relationships": coverage,
            "note": note,
        })

    # SLOT_HAIR_BACK / SLOT_HAIR_FRONT from the combined hair crop (no new paint).
    from split_hair_layers_v1 import main as split_hair

    split_hair()
    hair_meta = next(asset for asset in manifest_assets if asset["id"] == "hair")
    for layer_id, note in (
        ("hair_back", "SLOT_HAIR_BACK rear volume (split from hair.png)."),
        ("hair_front", "SLOT_HAIR_FRONT fringe (split from hair.png)."),
    ):
        layer = dict(hair_meta)
        layer["id"] = layer_id
        layer["file"] = f"extracted/{layer_id}.png"
        layer["note"] = note
        layer["cleaned_dimensions_px"] = list(
            Image.open(EXTRACTED / f"{layer_id}.png").size
        )
        manifest_assets.append(layer)

    manifest = {
        "schema_version": 1,
        "kind": "purgatory_full_body_art_first_v1",
        "authored_facing": "right",
        "pixels_per_unit": 600,
        "sources": [
            {
                "file": "owner_modular_source.png",
                "sha256": hashlib.sha256((PACKAGE / "owner_modular_source.png").read_bytes()).hexdigest(),
                "role": "identity_clothing_hair_accessories",
            },
            {
                "file": "full_body_connections_v1.png",
                "sha256": hashlib.sha256((PACKAGE / "full_body_connections_v1.png").read_bytes()).hexdigest(),
                "role": "connected_anatomical_supplement",
            },
        ],
        "appearance": {
            "base": ["base_head", "base_torso", "base_pelvis", "arm_far", "hand_far",
                     "leg_far", "foot_far", "leg_near", "foot_near", "arm_near", "hand_near"],
            "cloth": ["base_head", "base_torso", "cloth_vest",
                      "trousers", "sleeve_far", "hand_far", "trouser_leg_far", "boot_far",
                      "trouser_leg_near", "boot_near", "sleeve_near", "hand_near"],
            "armored": ["base_head", "cloth_vest", "leather_chest",
                        "belt_tunic", "trousers", "sleeve_far", "hand_far", "trouser_leg_far",
                        "boot_far", "trouser_leg_near", "boot_near", "sleeve_near", "bracer",
                        "hand_near", "pauldron"],
        },
        "assets": manifest_assets,
    }
    (PACKAGE / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")

    cell_w, cell_h, columns = 240, 230, 5
    rows = (len(manifest_assets) + columns - 1) // columns
    sheet = Image.new("RGBA", (cell_w * columns, cell_h * rows), (26, 27, 31, 255))
    draw = ImageDraw.Draw(sheet)
    for index, asset in enumerate(manifest_assets):
        image = Image.open(PACKAGE / asset["file"]).convert("RGBA")
        image.thumbnail((cell_w - 24, cell_h - 46), Image.Resampling.LANCZOS)
        ox = index % columns * cell_w
        oy = index // columns * cell_h
        x = ox + (cell_w - image.width) // 2
        y = oy + 28 + (cell_h - 40 - image.height) // 2
        sheet.alpha_composite(image, (x, y))
        draw.text((ox + 8, oy + 7), asset["id"], fill=(240, 240, 244, 255))
        draw.rectangle((ox, oy, ox + cell_w - 1, oy + cell_h - 1), outline=(74, 77, 86, 255))
    sheet.save(PACKAGE / "contact_sheet.png", optimize=False)


if __name__ == "__main__":
    main()
