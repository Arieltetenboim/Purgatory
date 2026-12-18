#!/usr/bin/env python3
"""Generate props/v1 atlas tilesets and inject PROPS_BEHIND / PROPS_FRONT into maps 4–8.

Run from repo root:
  python3 tools/gen_map_props_v3.py
"""

from __future__ import annotations

import json
import math
import random
import re
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path

from PIL import Image, ImageEnhance

ROOT = Path(__file__).resolve().parents[1]
PROPS_DIR = ROOT / "Graphic/assets/maps/props/v1"
PNG_DIR = PROPS_DIR / "png"
MAPS_DIR = ROOT / "Graphic/assets/maps"
AUTHORING = ROOT / "content/authoring/maps"
PLACEMENTS = ROOT / "content/server/placements"
PPU = 100.0

# Terrain tileset has 23 tiles (firstgid=1). Props start at 24.
TERRAIN_TILECOUNT = 23
PROPS_FIRSTGID = TERRAIN_TILECOUNT + 1

GRASS_KEYS = [
    "grass_small_c",
    "grass_medium_c",
    "grass_wide_seed_c",
    "grass_short_c",
    "grass_lean_left_c",
    "grass_lean_right_c",
    "grass_fern_c",
    "grass_white_flowers_c",
]
FLOWER_KEYS = [
    "flower_daisy_c",
    "flower_pink_c",
    "flower_yellow_c",
    "flower_orange_c",
    "flower_red_c",
    "flower_coral_spikes_c",
    "flower_mixed_c",
    "flower_marigold_c",
    "flower_white_bells_c",
]
BUSH_KEYS = [
    "bush_dome_green_c",
    "bush_dome_white_c",
    "bush_dome_pink_c",
    "bush_dome_red_c",
    "bush_double_c",
    "bush_sprawling_c",
    "bush_small_tree_c",
]
TREE_MED_KEYS = [
    "tree_medium_round_c",
    "tree_medium_tiered_c",
    "tree_medium_lobed_c",
    "tree_medium_pink_c",
    "tree_medium_autumn_c",
    "tree_medium_hollow_c",
]
TREE_LARGE_KEYS = [
    "tree_large_ancient_c",
    "tree_large_oak_c",
    "tree_large_broad_c",
    "tree_large_pink_c",
]
STONE_KEYS = [
    "stone_small_c",
    "stones_group_c",
    "stone_medium_mossy_c",
    "stone_large_mossy_c",
    "stone_flat_c",
]
WOOD_KEYS = ["log_fallen_c", "log_branch_c", "log_mossy_c", "stump_c"]
TUFT_KEYS = GRASS_KEYS + FLOWER_KEYS


@dataclass
class Piece:
    key: str
    file: str
    category: str
    size: tuple[int, int]
    local_id: int  # 0 = normal, 1 = back (darkened) when present
    gid: int
    has_back: bool


@dataclass
class Surface:
    x0: float  # world units
    x1: float
    y: float  # world units (foothold top)
    kind: str  # ground | platform
    map_width_wu: float


@dataclass
class Placement:
    gid: int
    x_px: float
    y_px: float
    width: float
    height: float
    layer: str  # behind | front
    key: str
    scale: float


def load_pieces() -> dict:
    return json.loads((PROPS_DIR / "pieces.json").read_text())


def darken_desaturate(im: Image.Image, value_mul: float = 0.80, sat_mul: float = 0.86) -> Image.Image:
    """Approximate mockup back-row treatment (darken + desaturate), preserve alpha."""
    rgba = im.convert("RGBA")
    rgb = rgba.convert("RGB")
    alpha = rgba.getchannel("A")
    rgb = ImageEnhance.Color(rgb).enhance(sat_mul)
    rgb = ImageEnhance.Brightness(rgb).enhance(value_mul)
    out = rgb.convert("RGBA")
    out.putalpha(alpha)
    return out


def write_tsx(name: str, image_rel: str, w: int, h: int, tilecount: int, columns: int) -> None:
    path = PROPS_DIR / f"{name}.tsx"
    img_w = w * columns
    img_h = h * math.ceil(tilecount / columns)
    xml = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        f'<tileset version="1.10" tiledversion="1.12.2" name="{name}" '
        f'tilewidth="{w}" tileheight="{h}" tilecount="{tilecount}" columns="{columns}" '
        f'objectalignment="bottomleft">\n'
        f' <image source="{image_rel}" width="{img_w}" height="{img_h}"/>\n'
        "</tileset>\n"
    )
    path.write_text(xml)


def build_tilesets(pieces: dict) -> list[Piece]:
    """One TSX per prop. Tufts get a 2-wide strip: normal | back."""
    PNG_DIR.mkdir(parents=True, exist_ok=True)
    catalog: list[Piece] = []
    next_gid = PROPS_FIRSTGID

    for key, meta in pieces.items():
        src = PNG_DIR / meta["file"]
        if not src.is_file():
            raise FileNotFoundError(src)
        w, h = meta["size"]
        im = Image.open(src).convert("RGBA")
        if im.size != (w, h):
            raise ValueError(f"{key}: png {im.size} != meta {w,h}")

        has_back = key in TUFT_KEYS
        if has_back:
            back = darken_desaturate(im)
            strip = Image.new("RGBA", (w * 2, h), (0, 0, 0, 0))
            strip.paste(im, (0, 0))
            strip.paste(back, (w, 0))
            strip_name = f"{key}_strip.png"
            strip_path = PNG_DIR / strip_name
            strip.save(strip_path)
            write_tsx(key, f"png/{strip_name}", w, h, tilecount=2, columns=2)
            catalog.append(
                Piece(key, meta["file"], meta["category"], (w, h), 0, next_gid, True)
            )
            catalog.append(
                Piece(f"{key}__back", meta["file"], meta["category"], (w, h), 1, next_gid + 1, True)
            )
            next_gid += 2
        else:
            write_tsx(key, f"png/{meta['file']}", w, h, tilecount=1, columns=1)
            catalog.append(
                Piece(key, meta["file"], meta["category"], (w, h), 0, next_gid, False)
            )
            next_gid += 1

    # Stable lookup helpers persisted for tests / debugging
    index = {
        "firstgid": PROPS_FIRSTGID,
        "pieces": [
            {
                "key": p.key,
                "gid": p.gid,
                "local_id": p.local_id,
                "size": list(p.size),
                "category": p.category,
                "tsx": p.key.split("__")[0] + ".tsx",
            }
            for p in catalog
        ],
    }
    (PROPS_DIR / "gid_index.json").write_text(json.dumps(index, indent=2) + "\n")
    return catalog


def foothold_surfaces(map_id: int) -> list[Surface]:
    gameplay = json.loads((AUTHORING / f"map.map{map_id}.gameplay.json").read_text())
    # map pixel size from TMX
    tmx = (MAPS_DIR / f"5000{map_id}.tmx").read_text()
    m = re.search(r'width="(\d+)" height="(\d+)" tilewidth="(\d+)" tileheight="(\d+)"', tmx)
    assert m, map_id
    tw = int(m.group(3))
    W = int(m.group(1)) * tw / PPU
    surfaces: list[Surface] = []
    for fh in gameplay["foothold_paths"]:
        pts = fh["points"]
        kind = "ground" if fh["kind"] == "solid" else "platform"
        # Walk consecutive horizontal-ish segments
        for i in range(len(pts) - 1):
            (x0, y0), (x1, y1) = pts[i], pts[i + 1]
            if abs(y1 - y0) > 1e-6:
                # vertical step — skip for prop seating
                continue
            lo, hi = (x0, x1) if x0 <= x1 else (x1, x0)
            if hi - lo < 0.4:
                continue
            surfaces.append(Surface(lo, hi, y0, kind, W))
    return surfaces


def portal_clear_zones(map_id: int) -> list[tuple[float, float, float]]:
    """Return list of (x_wu, y_wu, radius_wu) keep-clear zones."""
    data = json.loads((PLACEMENTS / f"map.map{map_id}.json").read_text())
    zones = []
    for pl in data["placements"]:
        if pl["kind"] != "portal":
            continue
        x, y = pl["position"]
        # Default clearance; 50005 upper portal gets the explicit mockup band.
        zones.append((x, y, 1.2))
    # Explicit mockup clear band for 50005 upper portal x=2230..2450
    if map_id == 5:
        zones.append((23.4, 9.48, 1.35))  # reinforced
    return zones


def in_portal_clear(x_wu: float, y_wu: float, zones: list[tuple[float, float, float]]) -> bool:
    for zx, zy, r in zones:
        # Clear a horizontal band around portal x; also require similar height.
        if abs(x_wu - zx) <= r and abs(y_wu - zy) <= 2.5:
            return True
    # Special rectangular clear for 50005 upper: x 22.3–24.5 any props on that platform
    return False


def special_clear_50005(x_wu: float, y_wu: float) -> bool:
    # notes: area x 2230 to 2450 cleared on upper platform
    return 22.3 <= x_wu <= 24.5 and y_wu >= 8.0


def piece_by_key(catalog: list[Piece], key: str) -> Piece:
    for p in catalog:
        if p.key == key:
            return p
    raise KeyError(key)


def pick(rng: random.Random, keys: list[str]) -> str:
    return rng.choice(keys)


def place_on_segment(
    rng: random.Random,
    catalog: list[Piece],
    surf: Surface,
    map_height_px: float,
    density: str,
    zones: list[tuple[float, float, float]],
    map_id: int,
) -> list[Placement]:
    """Place a rich mix of props along one foothold segment."""
    out: list[Placement] = []
    length = surf.x1 - surf.x0
    # Keep clear of walkable ends (especially platforms)
    edge = 0.55 if surf.kind == "platform" else 0.35
    usable0 = surf.x0 + edge
    usable1 = surf.x1 - edge
    if usable1 - usable0 < 0.5:
        return out

    # Density → spacing targets (wu) and count budgets for larger props
    if density == "high":
        tuft_step = 0.48
        n_bush = max(1, int(length / 2.2))
        n_stone = max(1, int(length / 3.5))
        n_wood = max(0, int(length / 5.5))
        n_tree_med = max(0, int(length / 4.5)) if length > 2.5 else 0
        n_tree_large = 1 if surf.kind == "ground" and length > 7 else 0
    elif density == "medium":
        tuft_step = 0.75
        n_bush = max(0, int(length / 3.5))
        n_stone = max(0, int(length / 4.5))
        n_wood = max(0, int(length / 7.0))
        n_tree_med = 1 if length > 4.0 else 0
        n_tree_large = 1 if surf.kind == "ground" and length > 10 else 0
    else:  # sparse
        tuft_step = 1.55
        n_bush = 1 if length > 5 and rng.random() < 0.4 else 0
        n_stone = 1 if length > 4 and rng.random() < 0.5 else 0
        n_wood = 1 if length > 6 and rng.random() < 0.3 else 0
        n_tree_med = 0
        n_tree_large = 0

    if surf.kind == "platform":
        n_tree_large = 0
        if length < 3.5:
            n_tree_med = 0
            n_bush = min(n_bush, 1)
            n_wood = min(n_wood, 1)
        elif length < 6.0:
            n_tree_med = min(n_tree_med, 1)
        bush_keys = [k for k in BUSH_KEYS if "small" in k or "dome" in k or "sprawling" in k]
    else:
        bush_keys = BUSH_KEYS

    def blocked(tx: float) -> bool:
        if map_id == 5 and special_clear_50005(tx, surf.y):
            return True
        return in_portal_clear(tx, surf.y, zones)

    # --- main tuft row ---
    x = usable0 + rng.uniform(0.05, 0.25)
    main_tufts: list[tuple[float, str, float]] = []  # x, key, scale
    while x < usable1:
        if blocked(x):
            x += tuft_step * 0.5
            continue
        key = pick(rng, TUFT_KEYS)
        scale = rng.uniform(0.95, 1.05)
        main_tufts.append((x, key, scale))
        x += tuft_step * rng.uniform(0.75, 1.2)

    # Promote ~25% of tufts to front; rest stay behind as main row
    front_count = max(1, int(round(len(main_tufts) * 0.25))) if main_tufts else 0
    front_idx = set(rng.sample(range(len(main_tufts)), front_count)) if front_count else set()

    for i, (tx, key, scale) in enumerate(main_tufts):
        piece = piece_by_key(catalog, key)
        w, h = piece.size
        if i in front_idx:
            scale = rng.uniform(0.90, 1.08)
            # Subtle overlap of grass lip (object.y slightly below foothold in Tiled y-down).
            y_px = map_height_px - surf.y * PPU + rng.uniform(2.0, 8.0)
            layer = "front"
        else:
            y_px = map_height_px - surf.y * PPU + rng.uniform(0.0, 3.0)
            layer = "behind"
        out.append(
            Placement(
                gid=piece.gid,
                x_px=tx * PPU - (w * scale) * 0.5,
                y_px=y_px,
                width=w * scale,
                height=h * scale,
                layer=layer,
                key=key,
                scale=scale,
            )
        )

    # --- back row (extra darkened/scaled tufts) ---
    if density != "sparse" and main_tufts:
        back_n = int(round(len(main_tufts) * (0.42 if density == "high" else 0.32)))
        for _ in range(back_n):
            tx = rng.uniform(usable0, usable1)
            if blocked(tx):
                continue
            key = pick(rng, TUFT_KEYS)
            back = piece_by_key(catalog, f"{key}__back")
            scale = rng.uniform(0.62, 0.78)
            w, h = back.size
            out.append(
                Placement(
                    gid=back.gid,
                    x_px=tx * PPU - (w * scale) * 0.5,
                    y_px=map_height_px - surf.y * PPU - rng.uniform(4.0, 14.0),
                    width=w * scale,
                    height=h * scale,
                    layer="behind",
                    key=back.key,
                    scale=scale,
                )
            )

    def place_count(
        keys: list[str],
        count: int,
        scale_range=(0.9, 1.0),
        platform_scale=(0.75, 0.85),
        end_margin: float = 0.55,
    ) -> None:
        if count <= 0 or not keys:
            return
        for i in range(count):
            # Spread across the segment
            t = (i + 0.5) / count
            tx = usable0 + (usable1 - usable0) * t + rng.uniform(-0.15, 0.15)
            tx = min(max(tx, usable0), usable1)
            if blocked(tx):
                continue
            key = pick(rng, keys)
            piece = piece_by_key(catalog, key)
            scale = rng.uniform(*(platform_scale if surf.kind == "platform" else scale_range))
            w, h = piece.size
            half = (w * scale) / PPU * 0.5
            if tx - half < surf.x0 + end_margin or tx + half > surf.x1 - end_margin:
                if surf.kind == "platform" or half > 1.2:
                    continue
            out.append(
                Placement(
                    gid=piece.gid,
                    x_px=tx * PPU - (w * scale) * 0.5,
                    y_px=map_height_px - surf.y * PPU + rng.uniform(0.0, 2.0),
                    width=w * scale,
                    height=h * scale,
                    layer="behind",
                    key=key,
                    scale=scale,
                )
            )

    place_count(bush_keys, n_bush, end_margin=0.65)
    place_count(STONE_KEYS, n_stone, scale_range=(0.95, 1.05), platform_scale=(0.8, 0.95), end_margin=0.45)
    place_count(WOOD_KEYS, n_wood, scale_range=(0.95, 1.05), platform_scale=(0.75, 0.9), end_margin=0.55)
    place_count(
        TREE_MED_KEYS,
        n_tree_med,
        scale_range=(0.95, 1.0),
        platform_scale=(0.8, 0.92),
        end_margin=0.85,
    )
    if surf.kind == "ground":
        place_count(TREE_LARGE_KEYS, n_tree_large, scale_range=(0.9, 1.0), end_margin=1.1)

    return out


def density_for(map_id: int, surf: Surface) -> str:
    """Match mockup density profiles across maps 4–8."""
    mid = (surf.x0 + surf.x1) * 0.5
    if map_id == 5:
        # Dense forest throughout; platforms also dense
        return "high"
    if map_id == 7:
        # Left dense, center sparse, right terrace medium
        if mid < 12.0:
            return "high"
        if mid < 24.0 and surf.kind == "ground":
            return "sparse"
        return "medium"
    if map_id == 4:
        # Trees on platforms emphasis; ground medium-high
        if surf.kind == "platform":
            return "high"
        return "medium" if mid < 8 else "high"
    if map_id == 6:
        # Climb: platforms get props; ground medium-high
        return "medium" if surf.kind == "platform" and (surf.x1 - surf.x0) < 3.5 else "high"
    if map_id == 8:
        # Floating islands: alive but readable edges
        return "medium" if surf.kind == "platform" else "high"
    return "medium"


def map_pixel_height(map_id: int) -> float:
    tmx = (MAPS_DIR / f"5000{map_id}.tmx").read_text()
    m = re.search(r'width="(\d+)" height="(\d+)" tilewidth="(\d+)" tileheight="(\d+)"', tmx)
    assert m
    return int(m.group(2)) * int(m.group(4))


def unique_tsx_order(catalog: list[Piece]) -> list[tuple[str, int]]:
    """Return [(tsx_stem, firstgid), ...] in GID order, one entry per TSX."""
    seen = {}
    for p in catalog:
        stem = p.key.split("__")[0]
        if stem not in seen:
            # first gid for this tsx is the normal tile
            seen[stem] = p.gid if p.local_id == 0 else p.gid - 1
    return sorted(seen.items(), key=lambda kv: kv[1])


def _objectgroup_xml(name: str, layer_id: int, items: list[Placement], start_oid: int) -> tuple[str, int]:
    lines = [f' <objectgroup id="{layer_id}" name="{name}" draworder="topdown">']
    oid = start_oid
    for p in items:
        lines.append(
            f'  <object id="{oid}" gid="{p.gid}" x="{p.x_px:.2f}" y="{p.y_px:.2f}" '
            f'width="{p.width:.2f}" height="{p.height:.2f}"/>'
        )
        oid += 1
    lines.append(" </objectgroup>")
    return "\n".join(lines) + "\n", oid


def rewrite_tmx(map_id: int, catalog: list[Piece], placements: list[Placement]) -> dict:
    """Surgically inject props tilesets + object layers without rewriting tile CSV."""
    path = MAPS_DIR / f"5000{map_id}.tmx"
    text = path.read_text()

    # Strip previous props injection (re-run safe)
    text = re.sub(
        r' <tileset firstgid="\d+" source="props/v1/[^"]+"/>\n',
        "",
        text,
    )
    text = re.sub(
        r' <objectgroup id="\d+" name="PROPS_(?:BEHIND|FRONT)"[^>]*>[\s\S]*? </objectgroup>\n',
        "",
        text,
    )

    behind = [p for p in placements if p.layer == "behind"]
    front = [p for p in placements if p.layer == "front"]
    behind.sort(key=lambda p: (-p.height, p.y_px, p.x_px))
    front.sort(key=lambda p: (p.y_px, p.x_px))

    tileset_lines = []
    for stem, firstgid in unique_tsx_order(catalog):
        tileset_lines.append(
            f' <tileset firstgid="{firstgid}" source="props/v1/{stem}.tsx"/>\n'
        )
    tileset_block = "".join(tileset_lines)

    # Insert tilesets immediately after the terrain tileset line
    terrain_re = re.compile(
        r'( <tileset firstgid="1" source="terrain/terrain_grass_v1\.tsx"/>\n)'
    )
    m = terrain_re.search(text)
    if not m:
        raise RuntimeError(f"{path}: missing terrain tileset reference")
    text = terrain_re.sub(m.group(1) + tileset_block, text, count=1)

    next_oid = 1
    behind_xml, next_oid = _objectgroup_xml("PROPS_BEHIND", 10, behind, next_oid)
    front_xml, next_oid = _objectgroup_xml("PROPS_FRONT", 11, front, next_oid)

    # PROPS_BEHIND before GROUND_MAIN
    ground_re = re.compile(r'( <layer id="\d+" name="GROUND_MAIN")')
    gm = ground_re.search(text)
    if not gm:
        raise RuntimeError(f"{path}: missing GROUND_MAIN")
    text = text[: gm.start()] + behind_xml + text[gm.start() :]

    # PROPS_FRONT after the last </layer>
    last_layer_end = text.rfind("</layer>")
    if last_layer_end < 0:
        raise RuntimeError(f"{path}: no </layer>")
    insert_at = last_layer_end + len("</layer>\n")
    text = text[:insert_at] + front_xml + text[insert_at:]

    text = re.sub(r'nextlayerid="\d+"', 'nextlayerid="12"', text, count=1)
    text = re.sub(
        r'nextobjectid="\d+"',
        f'nextobjectid="{next_oid}"',
        text,
        count=1,
    )

    path.write_text(text)
    return {
        "map": map_id,
        "behind": len(behind),
        "front": len(front),
        "total": len(placements),
        "by_category": _count_categories(placements, catalog),
    }


def _count_categories(placements: list[Placement], catalog: list[Piece]) -> dict:
    gid_to_cat = {}
    for p in catalog:
        base = p.key.split("__")[0]
        meta_cat = p.category
        gid_to_cat[p.gid] = meta_cat
    counts: dict[str, int] = defaultdict(int)
    for pl in placements:
        counts[gid_to_cat.get(pl.gid, "?")] += 1
    return dict(counts)


def generate_map(map_id: int, catalog: list[Piece], seed: int) -> dict:
    rng = random.Random(seed + map_id * 97)
    surfaces = foothold_surfaces(map_id)
    zones = portal_clear_zones(map_id)
    map_h = map_pixel_height(map_id)
    placements: list[Placement] = []
    for surf in surfaces:
        dens = density_for(map_id, surf)
        placements.extend(
            place_on_segment(rng, catalog, surf, map_h, dens, zones, map_id)
        )
    # Deduplicate extreme overlaps of identical gid at nearly same x (keep first)
    placements = _thin_overlaps(placements)
    stats = rewrite_tmx(map_id, catalog, placements)
    return stats


def _thin_overlaps(placements: list[Placement], min_dx: float = 18.0) -> list[Placement]:
    """Light thinning so stacks of the same large tree don't completely coincide."""
    by_layer: dict[str, list[Placement]] = defaultdict(list)
    for p in placements:
        by_layer[p.layer].append(p)
    out: list[Placement] = []
    for layer, items in by_layer.items():
        items.sort(key=lambda p: (p.y_px, p.x_px))
        kept: list[Placement] = []
        for p in items:
            # Only thin trees/bushes against same-ish footprint
            if "tree_" in p.key or "bush_" in p.key:
                conflict = False
                for k in kept:
                    if abs(k.y_px - p.y_px) < 20 and abs(k.x_px - p.x_px) < max(min_dx, p.width * 0.35):
                        if ("tree_" in k.key and "tree_" in p.key) or (
                            "bush_" in k.key and "bush_" in p.key
                        ):
                            conflict = True
                            break
                if conflict:
                    continue
            kept.append(p)
        out.extend(kept)
    return out


def main() -> None:
    pieces = load_pieces()
    assert len(pieces) == 43, len(pieces)
    catalog = build_tilesets(pieces)
    print(f"tileset GIDs: {PROPS_FIRSTGID}..{catalog[-1].gid} ({len(catalog)} tiles)")

    all_stats = []
    for map_id in range(4, 9):
        stats = generate_map(map_id, catalog, seed=20260317)
        all_stats.append(stats)
        print(
            f"map{map_id}: total={stats['total']} behind={stats['behind']} "
            f"front={stats['front']} cats={stats['by_category']}"
        )

    (PROPS_DIR / "placement_stats.json").write_text(json.dumps(all_stats, indent=2) + "\n")
    print("done")


if __name__ == "__main__":
    main()
