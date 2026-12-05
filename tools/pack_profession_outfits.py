#!/usr/bin/env python3
"""Fit transparent part sheets to Full-Body V1 and pack co-registered dye ramps."""

import argparse
import colorsys
import json
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
FULL_BODY = ROOT / "Graphic/character/authoring/full_body_v1"
OUT = FULL_BODY / "profession_outfits"
ATLAS_SIZE = (1024, 512)
LOOKS = {
    "archer": ("torso", "sleeve_near", "sleeve_far", "chest", "pauldron", "bracer", "waist"),
    "mage": ("torso", "sleeve_near", "sleeve_far", "mantle", "waist"),
    "fighter": (
        "torso", "sleeve_near", "sleeve_far", "chest", "pauldron", "pauldron_far",
        "bracer", "bracer_far", "waist", "greave_near", "greave_far",
    ),
}
# The extents and pivots follow the equivalent Full-Body V1 sprite.
EXISTING = {
    "torso": "cloth_vest", "sleeve_near": "sleeve_near", "sleeve_far": "sleeve_far",
    "chest": "leather_chest", "waist": "belt_tunic", "pauldron": "pauldron", "bracer": "bracer",
}
# Custom silhouette extents for components without an equivalent sprite.
CUSTOM = {"mantle": (164, 105), "pauldron_far": (72, 68), "bracer_far": (60, 71), "greave_near": (74, 60), "greave_far": (64, 57)}
DYE_SLOTS = ("dye_primary", "dye_secondary")


def bounds(image):
    return image.getchannel("A").point(lambda value: 255 if value >= 12 else 0).getbbox()


def fitted(sheet, cell, part, columns=3, rows=3, *, look=None):
    column, row = cell % columns, cell // columns
    w, h = sheet.size
    raw = sheet.crop((w * column // columns, h * row // rows, w * (column + 1) // columns, h * (row + 1) // rows))
    crop = bounds(raw)
    if crop is None or min(crop[0], crop[1], raw.width-crop[2], raw.height-crop[3]) < 3:
        raise ValueError(f"empty or clipped sheet cell {cell}: {part}")
    if part in EXISTING:
        template = Image.open(FULL_BODY / "extracted" / (EXISTING[part] + ".png")).convert("RGBA")
        size = template.size
        target = bounds(template)
    else:
        size = CUSTOM[part]
        target = (2, 2, size[0] - 2, size[1] - 2)
    if (look, part) == ("mage", "torso"):
        # The stand-alone tunic is narrow at the near arm opening. Widen it
        # around the existing torso anchor; retain padding on both sides.
        size = (130, size[1])
        target = (1, target[1], size[0] - 1, target[3])
    result = Image.new("RGBA", size)
    result.paste(raw.crop(crop).resize((target[2]-target[0], target[3]-target[1]), Image.Resampling.LANCZOS), target[:2])
    return result, [column, row], list(crop)


def material(look, part, rgb):
    h, s, v = colorsys.rgb_to_hsv(*(value/255 for value in rgb))
    if v < .24 or s < .15:
        return None
    degrees = h * 360
    brass = 33 <= degrees <= 55 and s >= .46 and v >= .54
    if brass:
        return None
    if look == "archer":
        if part in ("torso", "sleeve_near", "sleeve_far", "waist") and 39 <= degrees <= 78:
            return 0
        if part in ("chest", "pauldron", "bracer", "waist") and 12 <= degrees <= 35:
            return 1
    if look == "mage" and part in ("torso", "sleeve_near", "sleeve_far", "mantle", "waist"):
        if 224 <= degrees <= 344:
            return 0
        if part == "waist" and 12 <= degrees <= 32 and s > .29:
            return 1
    if look == "fighter":
        if part in ("torso", "sleeve_near", "sleeve_far", "waist") and (degrees <= 16 or degrees >= 350) and s > .30:
            return 0
        if part in ("chest", "pauldron", "pauldron_far", "waist") and 14 <= degrees <= 32 and s > .42 and v > .34:
            return 1
    return None


def weighted_masks(look, part, rgba):
    source = list(rgba.get_flattened_data()) if hasattr(rgba, "get_flattened_data") else list(rgba.getdata())
    slots = [material(look, part, pixel[:3]) if pixel[3] >= 12 else None for pixel in source]
    masks = []
    for slot in range(len(DYE_SLOTS)):
        tones = [sum(x*y for x,y in zip(p[:3], (.2126, .7152, .0722))) for p,j in zip(source, slots) if j == slot]
        mask = Image.new("RGB", rgba.size)
        if tones:
            tones.sort()
            lo, mid, hi = (tones[round((len(tones)-1)*p)] for p in (.12,.5,.90))
            colors = []
            for p,j in zip(source, slots):
                if j != slot:
                    colors.append((0, 0, 0))
                    continue
                tone = sum(x*y for x,y in zip(p[:3], (.2126,.7152,.0722)))
                highlight = round(p[3]*min(1,max(0,(tone-mid)/max(hi-mid,1))))
                shadow = round(p[3]*min(1,max(0,(mid-tone)/max(mid-lo,1))))
                colors.append((highlight, p[3]-highlight-shadow, shadow))
            mask.putdata(colors)
        masks.append(mask)
    return masks


def pack(source_directory):
    (OUT / "parts").mkdir(parents=True, exist_ok=True)
    (OUT / "uv").mkdir(parents=True, exist_ok=True)
    atlas = Image.new("RGBA", ATLAS_SIZE)
    masks = [Image.new("RGB", ATLAS_SIZE) for _ in DYE_SLOTS]
    placements = []
    x = y = 3
    row_height = 0
    replacements = {
        ("fighter", "greave_near"): ("greaves.png", 0, 2),
        ("fighter", "greave_far"): ("greaves.png", 1, 2),
        ("fighter", "pauldron_far"): ("far_fighter.png", 0, 3),
        ("fighter", "sleeve_far"): ("far_fighter.png", 1, 3),
        ("fighter", "bracer_far"): ("far_fighter.png", 2, 3),
        ("archer", "sleeve_far"): ("far_cloth.png", 0, 2),
        ("mage", "sleeve_far"): ("far_cloth.png", 1, 2),
    }
    sources = {name: Image.open(source_directory / name).convert("RGBA")
               for name in ("far_fighter.png", "far_cloth.png", "greaves.png")}
    for look, parts in LOOKS.items():
        sheet = Image.open(source_directory / f"{look}.png").convert("RGBA")
        cells = (0,1,2,3,4) if look == "mage" else (0,1,2,3,4,5,6) if look == "archer" else range(11)
        for part, cell in zip(parts, cells, strict=True):
            replacement = replacements.get((look, part))
            if replacement:
                source_name, source_index, columns = replacement
                art, sheet_cell, source_bounds = fitted(sources[source_name], source_index, part, columns, 1)
            else:
                source_name = f"{look}.png"
                art, sheet_cell, source_bounds = fitted(sheet, cell, part, look=look)
            asset = f"{look}_{part}"
            art.save(OUT / "parts" / f"{asset}.png")
            w, h = art.size
            if x + w + 3 > atlas.width:
                x, y, row_height = 3, y + row_height + 6, 0
            if y + h + 3 > atlas.height:
                raise ValueError("outfit atlas capacity exceeded")
            atlas.paste(art, (x, y))
            part_masks = weighted_masks(look, part, art)
            active_slots = []
            for slot, (mask, region) in enumerate(zip(masks, part_masks, strict=True)):
                mask.paste(region, (x, y))
                if region.getbbox():
                    active_slots.append(DYE_SLOTS[slot])
            placements.append({
                "id": asset, "look": look, "part": part, "png": f"parts/{asset}.png",
                "source_sheet": source_name, "source_cell_xy": sheet_cell, "source_cell_bounds_ltrb": source_bounds,
                "rect_px": [x,y,w,h],
                "uv_tlbr": [(x+.5)/atlas.width,(y+.5)/atlas.height,(x+w-.5)/atlas.width,(y+h-.5)/atlas.height],
                "dye_slots": active_slots,
            })
            x += w + 6
            row_height = max(row_height, h)
    atlas.save(OUT / "uv" / "side_art.png")
    for slot, mask in zip(DYE_SLOTS, masks, strict=True):
        mask.save(OUT / "uv" / f"side_{slot}.png")
    metadata = {
        "schema_version": 1, "view": "side", "authored_facing": "right",
        "runtime_fit": "FullBody V1", "size_px": list(ATLAS_SIZE),
        "art_atlas": "uv/side_art.png", "mask_encoding": "rgb_ramp_weights_v1",
        "mask_channels": ["highlight", "base", "shadow"],
        "mask_atlases": {slot:f"uv/side_{slot}.png" for slot in DYE_SLOTS},
        "uv_origin": "top_left_texel_center", "regions": placements,
    }
    (OUT / "manifest.json").write_text(json.dumps(metadata, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source_directory", type=Path, help="directory with the three outfit sheets, two far-side correction sheets, and greaves.png")
    pack(parser.parse_args().source_directory)
