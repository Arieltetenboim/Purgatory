#!/usr/bin/env python3
"""PURGATORY Mob Lab v0.1 local authoring server."""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import struct
import subprocess
import sys
import threading
import tempfile
import urllib.parse
import webbrowser
from http import HTTPStatus
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import lab_http_guard
from authoring_catalog import CatalogWriteLock
from authoring_save import (
    AuthoringConflict,
    AuthoringOperation,
    AuthoringRepair,
    recover_authoring,
    source_revision,
)

HOST = "127.0.0.1"
DEFAULT_PORT = 8766
MOB_LAB_BUILD = "m3-prototype-parity-v13"
SCHEMA_VERSION = 4
ID_RE = re.compile(r"^monster\.[a-z0-9][a-z0-9._-]*$")
SPRITE_ID_RE = re.compile(r"^[a-z0-9][a-z0-9._-]*$")
AUTHORED_ID_RE = re.compile(r"^[a-z0-9][a-z0-9._-]*$")
MONSTER_CONTENT_ID_START = 10_001
MONSTER_CONTENT_ID_END = 19_999
CONTENT_WRITE_LOCK = threading.Lock()


def before_authoring_http_response() -> None:
    """Runs after the catalog lock is released and before the HTTP body is written.

    The saved document and source revision are already fixed. Tests replace this
    to interleave another save. Production does nothing.
    """
    return


def validate_monster_document(value: Any) -> list[str]:
    errors: list[str] = []
    if not isinstance(value, dict):
        return ["Monster document must be a JSON object."]

    if value.get("schema_version") != SCHEMA_VERSION:
        errors.append(f"schema_version must be {SCHEMA_VERSION}.")

    authored_id = value.get("id")
    if not isinstance(authored_id, str) or not ID_RE.fullmatch(authored_id):
        errors.append("id must use the monster.* authored-id namespace.")

    debug_name = value.get("debug_name")
    if not isinstance(debug_name, str) or not debug_name.strip():
        errors.append("debug_name must be a non-empty string.")

    sprite = value.get("sprite")
    if not isinstance(sprite, str) or not SPRITE_ID_RE.fullmatch(sprite):
        errors.append("sprite must be a valid authored sprite id.")

    for key in ("health_max", "movement_speed"):
        number = value.get(key)
        if not isinstance(number, (int, float)) or isinstance(number, bool) or number <= 0:
            errors.append(f"{key} must be greater than zero.")

    bounds = value.get("collision_bounds")
    if not isinstance(bounds, dict):
        errors.append("collision_bounds must be an object.")
    else:
        for key in ("left", "right", "bottom", "top"):
            number = bounds.get(key)
            if (
                not isinstance(number, (int, float))
                or isinstance(number, bool)
                or number < 0
            ):
                errors.append(f"collision_bounds.{key} must be a non-negative number.")
        if all(isinstance(bounds.get(k), (int, float)) for k in ("left", "right")):
            if bounds["left"] + bounds["right"] <= 0:
                errors.append("collision_bounds horizontal span must be greater than zero.")
        if all(isinstance(bounds.get(k), (int, float)) for k in ("bottom", "top")):
            if bounds["bottom"] + bounds["top"] <= 0:
                errors.append("collision_bounds vertical span must be greater than zero.")

    behavior = value.get("behavior")
    if not isinstance(behavior, dict):
        errors.append("behavior must be an object.")
    else:
        if behavior.get("kind") != "chase_contact":
            errors.append("behavior.kind must be chase_contact.")
        if behavior.get("aggro") != "when_attacked":
            errors.append("behavior.aggro must be when_attacked.")
        leash = behavior.get("home_leash_radius")
        if (
            not isinstance(leash, (int, float))
            or isinstance(leash, bool)
            or leash <= 0
        ):
            errors.append("behavior.home_leash_radius must be greater than zero.")

    allowed = {
        "schema_version",
        "id",
        "debug_name",
        "sprite",
        "health_max",
        "collision_bounds",
        "movement_speed",
        "behavior",
        "drops",
    }
    unknown = sorted(set(value) - allowed)
    if unknown:
        errors.append(f"unknown top-level field(s): {', '.join(unknown)}.")
    errors.extend(validate_drop_list(value.get("drops", []), item_stack_limits()))

    return errors


def item_stack_limits() -> dict[int, int]:
    root = Path(__file__).resolve().parents[2] / "content" / "shared" / "items"
    limits: dict[int, int] = {}
    if not root.is_dir():
        return limits
    for path in root.glob("*.json"):
        try:
            doc = json.loads(path.read_text(encoding="utf-8"))
            limits[int(doc["id"])] = int(doc["stack_limit"])
        except (OSError, json.JSONDecodeError, KeyError, TypeError, ValueError):
            continue
    return limits


def validate_drop_list(drops: Any, limits: dict[int, int]) -> list[str]:
    errors: list[str] = []
    if drops is None:
        return ["drops must be a list."]
    if not isinstance(drops, list):
        return ["drops must be a list."]
    seen: set[int] = set()
    for index, entry in enumerate(drops):
        prefix = f"drops[{index}]"
        if not isinstance(entry, dict):
            errors.append(f"{prefix} must be an object.")
            continue
        item = entry.get("item")
        chance = entry.get("chance_bps")
        low = entry.get("quantity_min")
        high = entry.get("quantity_max")
        if not isinstance(item, int) or isinstance(item, bool) or item not in limits:
            errors.append(f"{prefix}.item must reference a known item ContentId.")
            stack = None
        else:
            if item in seen:
                errors.append(f"{prefix}.item is duplicated in this drop list.")
            seen.add(item)
            stack = limits[item]
        if (
            not isinstance(chance, int)
            or isinstance(chance, bool)
            or chance < 0
            or chance > 10_000
        ):
            errors.append(f"{prefix}.chance_bps must be an integer from 0 to 10000.")
        for key, number in (("quantity_min", low), ("quantity_max", high)):
            if not isinstance(number, int) or isinstance(number, bool) or number < 1:
                errors.append(f"{prefix}.{key} must be a positive integer.")
        if (
            isinstance(low, int)
            and isinstance(high, int)
            and not isinstance(low, bool)
            and not isinstance(high, bool)
            and high < low
        ):
            errors.append(f"{prefix}.quantity_max must be >= quantity_min.")
        if stack == 1 and (low != 1 or high != 1):
            errors.append(f"{prefix} quantity must be 1 because the item does not stack.")
        if stack is not None and isinstance(high, int) and not isinstance(high, bool) and high > stack:
            errors.append(f"{prefix}.quantity_max cannot exceed the item stack limit {stack}.")
    return errors


def load_numeric_catalog(repo_root: Path) -> dict[str, int]:
    source = (repo_root / "crates" / "common" / "src" / "content_catalog.rs").read_text(
        encoding="utf-8"
    )
    constants = {
        name: int(raw.replace("_", ""))
        for name, raw in re.findall(
            r"pub const ([A-Z0-9_]+): ContentId = ContentId::from_raw\(([0-9_]+)\);",
            source,
        )
    }
    labels: dict[str, int] = {}
    for label, constant in re.findall(r'"([^"]+)" => ([A-Z0-9_]+),', source):
        raw = constants.get(constant)
        if raw is not None:
            labels[label] = raw
    return labels


def monster_constant_name(authored_id: str) -> str:
    if not ID_RE.fullmatch(authored_id):
        raise ValueError("Monster id must use monster.* and lowercase authored-id characters.")
    suffix = authored_id.removeprefix("monster.")
    constant = "MONSTER_" + re.sub(r"[^A-Za-z0-9]+", "_", suffix).strip("_").upper()
    if constant == "MONSTER_":
        raise ValueError("Monster id must contain a name after monster.")
    return constant


def monster_reserved_ids(repo_root: Path) -> set[int]:
    source = (
        repo_root / "crates" / "common" / "src" / "content_catalog.rs"
    ).read_text(encoding="utf-8")
    used = {
        int(raw.replace("_", ""))
        for raw in re.findall(
            r"pub const MONSTER_[A-Z0-9_]+: ContentId = ContentId::from_raw\(([0-9_]+)\);",
            source,
        )
    }
    ledger = (repo_root / "content" / "CONTENT_ID_CATALOG.md").read_text(
        encoding="utf-8"
    )
    used.update(
        int(raw)
        for raw in re.findall(r"^\| `(1[0-9]{4})` \| `monster\.", ledger, flags=re.MULTILINE)
    )
    return {
        raw
        for raw in used
        if MONSTER_CONTENT_ID_START <= raw <= MONSTER_CONTENT_ID_END
    }


def monster_ledger_labels(repo_root: Path) -> dict[str, tuple[int, str]]:
    ledger = (repo_root / "content" / "CONTENT_ID_CATALOG.md").read_text(
        encoding="utf-8"
    )
    return {
        label: (int(raw), status.strip())
        for raw, label, status in re.findall(
            r"^\| `(1[0-9]{4})` \| `(monster\.[^`]+)` \| ([^|]+)\|\r?$",
            ledger,
            flags=re.MULTILINE,
        )
    }


def next_monster_content_id(repo_root: Path) -> int:
    used = monster_reserved_ids(repo_root)
    for raw in range(MONSTER_CONTENT_ID_START, MONSTER_CONTENT_ID_END + 1):
        if raw not in used:
            return raw
    raise ValueError("Monster ContentId block is exhausted.")


def prepare_monster_allocation(
    repo_root: Path, authored_id: str
) -> tuple[int, list[tuple[Path, bytes, bytes]]]:
    existing = load_numeric_catalog(repo_root)
    if authored_id in existing:
        return existing[authored_id], []

    ledger_labels = monster_ledger_labels(repo_root)
    if authored_id in ledger_labels:
        raw, status = ledger_labels[authored_id]
        raise ValueError(
            f"{authored_id} already has ledger allocation {raw} with status '{status}' "
            "but is not active in the runtime catalog; refusing to reuse or silently reactivate it."
        )

    content_id = next_monster_content_id(repo_root)
    constant = monster_constant_name(authored_id)
    catalog_path = repo_root / "crates" / "common" / "src" / "content_catalog.rs"
    ledger_path = repo_root / "content" / "CONTENT_ID_CATALOG.md"
    catalog_old = catalog_path.read_bytes()
    ledger_old = ledger_path.read_bytes()
    # Authoring output must be repository-stable LF even on Windows.
    # Preserve the original bytes only for rollback; do not propagate a CRLF
    # checkout into generated catalog/ledger content because git diff --check
    # treats the staged CR bytes as trailing whitespace.
    catalog = catalog_old.decode("utf-8").replace("\r\n", "\n").replace("\r", "\n")
    ledger = ledger_old.decode("utf-8").replace("\r\n", "\n").replace("\r", "\n")
    catalog_newline = "\n"
    ledger_newline = "\n"

    if re.search(rf"\b{re.escape(constant)}\b", catalog):
        raise ValueError(f"Catalog constant {constant} already exists.")

    constant_matches = list(
        re.finditer(
            r"^pub const MONSTER_[A-Z0-9_]+: ContentId = ContentId::from_raw\([0-9_]+\);\r?$",
            catalog,
            flags=re.MULTILINE,
        )
    )
    if not constant_matches:
        raise ValueError("Monster constant block was not found in content_catalog.rs.")
    last = constant_matches[-1]
    numeric = f"{content_id // 1000}_{content_id % 1000:03d}"
    catalog = (
        catalog[: last.end()]
        + f"{catalog_newline}pub const {constant}: ContentId = ContentId::from_raw({numeric});"
        + catalog[last.end() :]
    )

    label_matches = list(
        re.finditer(
            r'^\s*"monster\.[^"]+"\s*=>\s*MONSTER_[A-Z0-9_]+,\r?$',
            catalog,
            flags=re.MULTILINE,
        )
    )
    if not label_matches:
        raise ValueError("Monster label block was not found in content_catalog.rs.")
    last = label_matches[-1]
    indent = re.match(r"^\s*", last.group(0)).group(0)
    catalog = (
        catalog[: last.end()]
        + f'{catalog_newline}{indent}"{authored_id}" => {constant},'
        + catalog[last.end() :]
    )

    reverse_matches = list(
        re.finditer(
            r'^\s*MONSTER_[A-Z0-9_]+\s*=>\s*"monster\.[^"]+",\r?$',
            catalog,
            flags=re.MULTILINE,
        )
    )
    if not reverse_matches:
        raise ValueError("Monster reverse-label block was not found in content_catalog.rs.")
    last = reverse_matches[-1]
    indent = re.match(r"^\s*", last.group(0)).group(0)
    catalog = (
        catalog[: last.end()]
        + f'{catalog_newline}{indent}{constant} => "{authored_id}",'
        + catalog[last.end() :]
    )

    monster_rows = list(
        re.finditer(
            r"^\| `1[0-9]{4}` \| `monster\.[^`]+` \| [^|]+\|\r?$",
            ledger,
            flags=re.MULTILINE,
        )
    )
    if not monster_rows:
        raise ValueError("No Monster allocation rows were found in CONTENT_ID_CATALOG.md.")
    last = monster_rows[-1]
    new_row = f"| `{content_id}` | `{authored_id}` | active |"
    ledger = (
        ledger[: last.end()]
        + ledger_newline
        + new_row
        + ledger[last.end() :]
    )

    return content_id, [
        (catalog_path, catalog_old, catalog.encode("utf-8")),
        (ledger_path, ledger_old, ledger.encode("utf-8")),
    ]

def _positive_pair(value: Any) -> bool:
    return (
        isinstance(value, list)
        and len(value) == 2
        and all(
            isinstance(item, (int, float))
            and not isinstance(item, bool)
            and item > 0
            for item in value
        )
    )


def _png_dimensions(path: Path) -> tuple[int, int]:
    signature = b"\x89PNG\r\n\x1a\n"
    with path.open("rb") as stream:
        header = stream.read(24)
    if len(header) != 24 or header[:8] != signature or header[12:16] != b"IHDR":
        raise ValueError("atlas is not a valid PNG")
    width, height = struct.unpack(">II", header[16:24])
    if width == 0 or height == 0:
        raise ValueError("atlas PNG dimensions must be positive")
    return width, height


def _is_integer(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def _validate_v2_sprite_manifest(
    manifest_path: Path, manifest: dict[str, Any], atlas_path: Path
) -> dict[str, Any]:
    errors: list[str] = []
    if manifest.get("kind") != "purgatory_sprite_animation":
        errors.append('kind must be "purgatory_sprite_animation"')
    sprite_id = manifest.get("id")
    if not isinstance(sprite_id, str) or not AUTHORED_ID_RE.fullmatch(sprite_id):
        errors.append("id must use lowercase authored-id characters.")

    pixels_per_unit = manifest.get("pixels_per_unit")
    if (
        not isinstance(pixels_per_unit, (int, float))
        or isinstance(pixels_per_unit, bool)
        or not math.isfinite(pixels_per_unit)
        or pixels_per_unit <= 0
    ):
        errors.append("pixels_per_unit must be finite and greater than zero.")
    if manifest.get("authored_facing") not in ("left", "right"):
        errors.append("authored_facing must be left or right")

    try:
        atlas_width, atlas_height = _png_dimensions(atlas_path)
    except (OSError, struct.error, ValueError) as exc:
        errors.append(str(exc))
        atlas_width = atlas_height = 0

    frames = manifest.get("frames")
    if not isinstance(frames, list) or not frames:
        errors.append("frames must be a non-empty array")
        frames = []
    for index, frame in enumerate(frames):
        if not isinstance(frame, dict):
            errors.append(f"frames[{index}] must be an object")
            continue
        rect = frame.get("rect_px")
        if (
            not isinstance(rect, list)
            or len(rect) != 4
            or not all(_is_integer(value) for value in rect)
        ):
            errors.append(f"frames[{index}].rect_px must contain four integers")
            rect = None
        if rect is not None:
            x, y, width, height = rect
            if x < 0 or y < 0 or width <= 0 or height <= 0:
                errors.append(f"frames[{index}].rect_px has invalid bounds")
            elif (
                atlas_width == 0
                or x + width > atlas_width
                or y + height > atlas_height
            ):
                errors.append(f"frames[{index}].rect_px does not fit inside atlas")

        origin = frame.get("origin_px")
        if (
            not isinstance(origin, list)
            or len(origin) != 2
            or not all(_is_integer(value) for value in origin)
        ):
            errors.append(f"frames[{index}].origin_px must contain two integers")

        sockets = frame.get("sockets", {})
        if not isinstance(sockets, dict):
            errors.append(f"frames[{index}].sockets must be an object")
            sockets = {}
        for name, coordinates in sockets.items():
            if not isinstance(name, str) or not AUTHORED_ID_RE.fullmatch(name):
                errors.append(f"frames[{index}] has an invalid socket name")
            if (
                not isinstance(coordinates, list)
                or len(coordinates) != 2
                or not all(_is_integer(value) for value in coordinates)
            ):
                errors.append(f"frames[{index}].sockets.{name} must contain two integers")

    clips = manifest.get("clips")
    if not isinstance(clips, dict) or not clips:
        errors.append("clips must be a non-empty object")
        clips = {}
    for name, clip in clips.items():
        if not isinstance(name, str) or not AUTHORED_ID_RE.fullmatch(name):
            errors.append("clip names must use lowercase authored-id characters")
        if not isinstance(clip, dict):
            errors.append(f"{name} clip must be an object")
            continue
        if not isinstance(clip.get("loop"), bool):
            errors.append(f"{name}.loop must be boolean")
        steps = clip.get("steps")
        if not isinstance(steps, list) or not steps:
            errors.append(f"{name}.steps must be a non-empty array")
            steps = []
        for step_index, step in enumerate(steps):
            if not isinstance(step, dict):
                errors.append(f"{name}.steps[{step_index}] must be an object")
                continue
            frame_index = step.get("frame")
            if (
                not _is_integer(frame_index)
                or frame_index < 0
                or frame_index >= len(frames)
            ):
                errors.append(f"{name}.steps[{step_index}].frame is invalid")
            duration = step.get("duration_ms")
            if not _is_integer(duration) or duration <= 0:
                errors.append(
                    f"{name}.steps[{step_index}].duration_ms must be a positive integer"
                )

        annotations = clip.get("annotations", [])
        if not isinstance(annotations, list):
            errors.append(f"{name}.annotations must be an array")
            annotations = []
        for annotation_index, annotation in enumerate(annotations):
            prefix = f"{name}.annotations[{annotation_index}]"
            if not isinstance(annotation, dict):
                errors.append(f"{prefix} must be an object")
                continue
            annotation_name = annotation.get("name")
            if (
                not isinstance(annotation_name, str)
                or not AUTHORED_ID_RE.fullmatch(annotation_name)
            ):
                errors.append(f"{prefix}.name is invalid")
            annotation_step = annotation.get("step")
            if (
                not _is_integer(annotation_step)
                or annotation_step < 0
                or annotation_step >= len(steps)
            ):
                errors.append(f"{prefix}.step is invalid")
                step = None
            else:
                step = steps[annotation_step]
            offset = annotation.get("offset_ms")
            if not _is_integer(offset) or offset < 0:
                errors.append(f"{prefix}.offset_ms must be a non-negative integer")
            elif (
                isinstance(step, dict)
                and _is_integer(step.get("duration_ms"))
                and offset >= step["duration_ms"]
            ):
                errors.append(f"{prefix}.offset_ms must be smaller than step duration")
            socket = annotation.get("socket")
            if socket is not None:
                if not isinstance(socket, str) or not AUTHORED_ID_RE.fullmatch(socket):
                    errors.append(f"{prefix}.socket is invalid")
                elif isinstance(step, dict) and _is_integer(step.get("frame")):
                    frame_index = step["frame"]
                    if (
                        0 <= frame_index < len(frames)
                        and isinstance(frames[frame_index], dict)
                        and socket not in frames[frame_index].get("sockets", {})
                    ):
                        errors.append(f"{prefix}.socket is missing from referenced frame")

    if "idle" not in clips:
        errors.append("sprite manifest is missing required idle clip")
    if errors:
        raise ValueError("; ".join(errors))
    return {
        "atlas_size_px": [atlas_width, atlas_height],
        "pixels_per_unit": float(pixels_per_unit),
        "frames": frames,
        "clips": manifest["clips"],
    }


def _sprite_record_from_document(
    repo_root: Path, manifest_path: Path, manifest: Any
) -> dict[str, Any]:
    if not isinstance(manifest, dict):
        raise ValueError("manifest must be an object")
    sprite_id = manifest.get("id")
    if not isinstance(sprite_id, str) or not SPRITE_ID_RE.fullmatch(sprite_id):
        raise ValueError("unsupported sprite manifest header")

    atlas = manifest.get("atlas")
    if not isinstance(atlas, str) or Path(atlas).name != atlas:
        raise ValueError("atlas must be a local file name")
    atlas_path = manifest_path.parent / atlas
    if not atlas_path.is_file():
        raise ValueError(f"atlas not found: {atlas}")

    if manifest.get("schema_version") == 2:
        validated = _validate_v2_sprite_manifest(manifest_path, manifest, atlas_path)
        return {
            "schema_version": 2,
            "id": sprite_id,
            "manifest_path": manifest_path.relative_to(repo_root).as_posix(),
            "atlas": atlas,
            "atlas_path": atlas_path,
            "atlas_size_px": validated["atlas_size_px"],
            "pixels_per_unit": validated["pixels_per_unit"],
            "authored_facing": manifest["authored_facing"],
            "frames": validated["frames"],
            "clips": validated["clips"],
            "document": manifest,
        }

    if (
        manifest.get("schema_version") != 1
        or manifest.get("kind") != "purgatory_sprite_animation"
    ):
        raise ValueError("unsupported sprite manifest header")

    frame_size = manifest.get("frame_size_px")
    if (
        not isinstance(frame_size, list)
        or len(frame_size) != 2
        or any(not isinstance(item, int) or item <= 0 for item in frame_size)
    ):
        raise ValueError("frame_size_px must contain two positive integers")

    grid_size = manifest.get("grid_size")
    if grid_size is not None and (
        not isinstance(grid_size, list)
        or len(grid_size) != 2
        or any(not isinstance(item, int) or item <= 0 for item in grid_size)
    ):
        raise ValueError("grid_size must contain two positive integers")

    if not _positive_pair(manifest.get("world_size")):
        raise ValueError("world_size must contain two positive numbers")
    frame_seconds = manifest.get("frame_seconds")
    if (
        not isinstance(frame_seconds, (int, float))
        or isinstance(frame_seconds, bool)
        or frame_seconds <= 0
    ):
        raise ValueError("frame_seconds must be greater than zero")
    if manifest.get("authored_facing") not in ("left", "right"):
        raise ValueError("authored_facing must be left or right")

    clips = manifest.get("clips")
    if not isinstance(clips, dict) or not clips:
        raise ValueError("clips must be a non-empty object")
    for name, clip in clips.items():
        if not isinstance(name, str) or not name:
            raise ValueError("clip names must be non-empty strings")
        frames = clip.get("frames") if isinstance(clip, dict) else None
        if not isinstance(frames, list) or not frames or any(
            not isinstance(frame, int) or frame < 0 for frame in frames
        ):
            raise ValueError(f"{name} clip must contain frame indices")
        if not isinstance(clip.get("loop"), bool):
            raise ValueError(f"{name}.loop must be boolean")
        if grid_size is not None:
            total_frames = grid_size[0] * grid_size[1]
            if any(frame >= total_frames for frame in frames):
                raise ValueError(
                    f"{name} clip references a frame outside grid_size "
                    f"{grid_size[0]}x{grid_size[1]}"
                )

    if "idle" not in clips:
        raise ValueError("sprite manifest is missing required idle clip")

    idle_frames = clips["idle"]["frames"]
    return {
        "id": sprite_id,
        "manifest_path": manifest_path.relative_to(repo_root).as_posix(),
        "atlas": atlas,
        "atlas_path": atlas_path,
        "frame_size_px": frame_size,
        "grid_size": grid_size,
        "idle_frames": idle_frames,
        "clips": manifest["clips"],
        "frame_seconds": float(frame_seconds),
        "world_size": [float(manifest["world_size"][0]), float(manifest["world_size"][1])],
        "authored_facing": manifest["authored_facing"],
    }


def _sprite_record(repo_root: Path, manifest_path: Path) -> dict[str, Any]:
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    return _sprite_record_from_document(repo_root, manifest_path, manifest)


def scan_sprite_manifests(repo_root: Path) -> tuple[list[dict[str, Any]], list[str]]:
    root = repo_root / "Graphic" / "creature"
    items: list[dict[str, Any]] = []
    issues: list[str] = []
    if not root.is_dir():
        return items, [f"Sprite root not found: {root}"]
    for manifest_path in sorted(root.glob("*/manifest.json")):
        try:
            items.append(_sprite_record(repo_root, manifest_path))
        except (OSError, ValueError, json.JSONDecodeError) as exc:
            issues.append(f"{manifest_path.relative_to(repo_root).as_posix()}: {exc}")
    items.sort(key=lambda item: item["id"])
    return items, issues


def load_sprite_record(repo_root: Path, sprite_id: str) -> dict[str, Any]:
    items, issues = scan_sprite_manifests(repo_root)
    for item in items:
        if item["id"] == sprite_id:
            return item
    detail = f" ({'; '.join(issues)})" if issues else ""
    raise ValueError(f"Sprite '{sprite_id}' was not found in Graphic/creature{detail}.")


def find_sprite_manifest_path(repo_root: Path, sprite_id: str) -> Path:
    if not isinstance(sprite_id, str) or not SPRITE_ID_RE.fullmatch(sprite_id):
        raise ValueError("Invalid sprite id.")
    root = repo_root / "Graphic" / "creature"
    if not root.is_dir():
        raise ValueError(f"Sprite root not found: {root}")
    for manifest_path in sorted(root.glob("*/manifest.json")):
        try:
            doc = json.loads(manifest_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        if isinstance(doc, dict) and doc.get("id") == sprite_id:
            return manifest_path
    raise ValueError(f"Sprite manifest '{sprite_id}' was not found.")


def load_sprite_manifest_document(repo_root: Path, sprite_id: str) -> tuple[Path, dict[str, Any]]:
    path = find_sprite_manifest_path(repo_root, sprite_id)
    doc = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(doc, dict):
        raise ValueError("Sprite manifest must be an object.")
    return path, doc


def save_sprite_manifest_document(
    repo_root: Path, sprite_id: str, doc: Any
) -> tuple[dict[str, Any], dict[str, Any]]:
    if not isinstance(doc, dict):
        raise ValueError("Sprite manifest must be an object.")
    if doc.get("id") != sprite_id:
        raise ValueError("Sprite manifest id cannot be changed from Mob Lab.")

    path = find_sprite_manifest_path(repo_root, sprite_id)
    _sprite_record_from_document(repo_root, path, doc)
    original = path.read_bytes()
    encoded = (json.dumps(doc, ensure_ascii=False, indent=2) + "\n").encode("utf-8")
    atomic_write(path, encoded)
    try:
        reloaded = json.loads(path.read_text(encoding="utf-8"))
        if reloaded != doc:
            raise ValueError("saved sprite manifest did not survive reload unchanged")
        return reloaded, _sprite_record_from_document(repo_root, path, reloaded)
    except (OSError, ValueError, json.JSONDecodeError):
        atomic_write(path, original)
        raise


def sprite_public_record(item: dict[str, Any]) -> dict[str, Any]:
    if item.get("schema_version") == 2:
        payload = dict(item["document"])
        payload.update(
            {
                "manifest_path": item["manifest_path"],
                "atlas_size_px": item["atlas_size_px"],
            }
        )
        return payload
    return {
        "id": item["id"],
        "manifest_path": item["manifest_path"],
        "atlas": item["atlas"],
        "frame_size_px": item["frame_size_px"],
        "grid_size": item["grid_size"],
        "idle_frames": item["idle_frames"],
        "clips": item["clips"],
        "frame_seconds": item["frame_seconds"],
        "world_size": item["world_size"],
        "authored_facing": item["authored_facing"],
    }


def presentation_payload(item: dict[str, Any]) -> dict[str, Any]:
    sprite_id = item["id"]
    payload = sprite_public_record(item)
    payload.update(
        {
            "available": True,
            "manifest_id": sprite_id,
            "atlas_url": "/api/presentation-atlas?sprite="
            + urllib.parse.quote(sprite_id, safe=""),
        }
    )
    return payload


def new_monster_document(
    authored_id: str,
    debug_name: str,
    sprite_id: str,
) -> dict[str, Any]:
    return {
        "schema_version": SCHEMA_VERSION,
        "id": authored_id,
        "debug_name": debug_name,
        "sprite": sprite_id,
        "health_max": 20.0,
        "collision_bounds": {
            "left": 0.4,
            "right": 0.4,
            "bottom": 0.6,
            "top": 0.6,
        },
        "movement_speed": 2.0,
        "behavior": {
            "kind": "chase_contact",
            "aggro": "when_attacked",
            "home_leash_radius": 3.0,
        },
    }


def clone_monster_document(
    source: Any, authored_id: str, debug_name: str, sprite_id: str
) -> dict[str, Any]:
    errors = validate_monster_document(source)
    if errors:
        raise ValueError("Source Monster is invalid: " + "; ".join(errors))
    cloned = json.loads(json.dumps(source))
    cloned["id"] = authored_id
    cloned["debug_name"] = debug_name
    cloned["sprite"] = sprite_id
    return cloned


def resolve_monster_path(root: Path, relative: str) -> Path:
    candidate = (root / relative).resolve()
    resolved_root = root.resolve()
    if candidate.parent != resolved_root or candidate.suffix.lower() != ".json":
        raise ValueError("Monster path must be one JSON file directly under definitions/monsters.")
    return candidate


def safe_filename(authored_id: str) -> str:
    if not ID_RE.fullmatch(authored_id):
        raise ValueError("New monster id must use monster.* and lowercase authored-id characters.")
    return f"{authored_id}.json"


def atomic_write(path: Path, payload: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(
        prefix=f".{path.name}.", suffix=".tmp", dir=path.parent
    )
    tmp = Path(tmp_name)
    try:
        with os.fdopen(fd, "wb") as fh:
            fh.write(payload)
            fh.flush()
            os.fsync(fh.fileno())
        os.replace(tmp, path)
    except BaseException:
        tmp.unlink(missing_ok=True)
        raise


def validate_runtime_pack(repo_root: Path) -> tuple[bool, str]:
    completed = subprocess.run(
        ["cargo", "run", "-q", "-p", "purgatory-content-validator"],
        cwd=repo_root,
        capture_output=True,
        text=True,
        check=False,
    )
    output = (completed.stdout + completed.stderr).strip()
    return completed.returncode == 0, output


def list_item_choices(repo_root: Path) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    presentation = repo_root / "content" / "shared" / "item_presentation"
    icons = repo_root / "Graphic" / "items"
    for path in sorted((repo_root / "content" / "shared" / "items").glob("*.json")):
        try:
            doc = json.loads(path.read_text(encoding="utf-8"))
            pres_path = presentation / path.name
            pres = json.loads(pres_path.read_text(encoding="utf-8")) if pres_path.is_file() else {}
        except (OSError, json.JSONDecodeError, KeyError):
            continue
        icon = str(pres.get("icon", ""))
        rows.append(
            {
                "content_id": int(doc["id"]),
                "label": doc.get("label", ""),
                "category": doc.get("category", ""),
                "stack_limit": int(doc.get("stack_limit", 1)),
                "display_name": pres.get("display_name") or doc.get("label", ""),
                "icon": icon,
                "icon_file": (icons / f"{icon}.png").is_file() if icon else False,
            }
        )
    return rows


def item_lab_launch_command(
    repo_root: Path, windows: bool | None = None
) -> tuple[list[str], dict[str, Any]]:
    """Command line and Popen kwargs that start Item Lab without a browser tab.

    Windows keeps the PowerShell launcher in its own console. Elsewhere run the
    server directly: ``creationflags`` is Windows-only and raises ValueError on
    POSIX, so a detached session is requested instead.
    """
    if windows is None:
        windows = os.name == "nt"
    if windows:
        launcher = repo_root / "tools" / "item_lab" / "run.ps1"
        if not launcher.is_file():
            raise RuntimeError(f"Item Lab launcher was not found: {launcher}")
        return (
            [
                "powershell.exe",
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                str(launcher),
                "-NoBrowser",
            ],
            {"creationflags": 0x00000010},
        )
    server_py = repo_root / "tools" / "item_lab" / "server.py"
    if not server_py.is_file():
        raise RuntimeError(f"Item Lab server was not found: {server_py}")
    return (
        [sys.executable, str(server_py), "--port", "8767"],
        {"start_new_session": True},
    )


def ensure_item_lab(repo_root: Path) -> str:
    import time
    import urllib.request

    health_url = "http://127.0.0.1:8767/api/health"
    page = "http://127.0.0.1:8767/"

    def read_health() -> dict[str, Any] | None:
        try:
            with urllib.request.urlopen(health_url, timeout=1) as response:
                return json.loads(response.read().decode("utf-8"))
        except Exception:
            return None

    def matches(health: dict[str, Any] | None) -> bool:
        if not health or health.get("tool") != "item-lab" or health.get("build") != "item-lab-v1":
            return False
        workspace = health.get("workspace")
        if not workspace:
            return False
        return Path(workspace).resolve() == repo_root.resolve()

    health = read_health()
    if health is not None:
        if matches(health):
            return page
        if health.get("tool") == "item-lab":
            raise RuntimeError(
                "Port 8767 is Item Lab for a different workspace or an older build. "
                "Stop it before opening this checkout."
            )
        raise RuntimeError(
            "Port 8767 is in use by something other than the current Item Lab. "
            "Close that process before opening Item Lab."
        )
    argv, popen_kwargs = item_lab_launch_command(repo_root)
    subprocess.Popen(argv, cwd=repo_root, **popen_kwargs)
    for _ in range(40):
        time.sleep(0.25)
        health = read_health()
        if matches(health):
            return page
    raise RuntimeError("Item Lab did not become ready. Check its console window or output.")


class MobLabHandler(SimpleHTTPRequestHandler):
    repo_root: Path
    definitions_root: Path

    def __init__(self, *args: Any, directory: str | None = None, **kwargs: Any) -> None:
        super().__init__(*args, directory=directory, **kwargs)

    # Set by main() only when the operator passes --allow-remote.
    allow_remote = False

    def parse_request(self) -> bool:
        # Host / Origin / Content-Type guard for every request.
        if not super().parse_request():
            return False
        return not lab_http_guard.guard_request(self)

    def log_message(self, fmt: str, *args: Any) -> None:
        print(f"MOB_LAB|{self.address_string()}|{fmt % args}")

    def end_headers(self) -> None:
        self.send_header("Cache-Control", "no-store, no-cache, must-revalidate, max-age=0")
        self.send_header("Pragma", "no-cache")
        self.send_header("Expires", "0")
        super().end_headers()

    def _json_response(self, value: Any, status: HTTPStatus = HTTPStatus.OK) -> None:
        encoded = (json.dumps(value, ensure_ascii=False, indent=2) + "\n").encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(encoded)))
        self.end_headers()
        self.wfile.write(encoded)

    def _read_json_body(self) -> Any:
        length = lab_http_guard.parse_content_length(self.headers)
        raw = self.rfile.read(length)
        return json.loads(raw.decode("utf-8"))

    def _query_value(self, key: str) -> str:
        parsed = urllib.parse.urlparse(self.path)
        values = urllib.parse.parse_qs(parsed.query).get(key, [])
        if len(values) != 1:
            raise ValueError(f"Expected one '{key}' query parameter.")
        return values[0]

    def do_GET(self) -> None:
        parsed = urllib.parse.urlparse(self.path)
        if parsed.path == "/authoring_chart.js":
            chart = self.repo_root / "tools" / "authoring_chart.js"
            body = chart.read_bytes()
            self.send_response(HTTPStatus.OK)
            self.send_header("Content-Type", "text/javascript")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if parsed.path == "/api/health":
            self._json_response(
                {
                    "ok": True,
                    "tool": "mob-lab",
                    "slice": "M3",
                    "build": MOB_LAB_BUILD,
                }
            )
            return
        if parsed.path == "/api/monsters":
            self._handle_list()
            return
        if parsed.path == "/api/monster":
            self._handle_open()
            return
        if parsed.path == "/api/sprites":
            self._handle_sprites()
            return
        if parsed.path == "/api/presentation":
            self._handle_presentation()
            return
        if parsed.path == "/api/sprite-manifest":
            self._handle_sprite_manifest()
            return
        if parsed.path == "/api/presentation-atlas":
            self._handle_presentation_atlas()
            return
        if parsed.path == "/api/items":
            self._json_response({"items": list_item_choices(self.repo_root)})
            return
        if parsed.path == "/":
            self.path = "/index.html"
        super().do_GET()

    def do_POST(self) -> None:
        parsed = urllib.parse.urlparse(self.path)
        if parsed.path == "/api/monster":
            self._handle_save()
            return
        if parsed.path == "/api/new":
            self._handle_new()
            return
        if parsed.path == "/api/sprite-manifest":
            self._handle_save_sprite_manifest()
            return
        if parsed.path == "/api/open-item-lab":
            try:
                body = self._read_json_body()
                content_id = int(body.get("content_id"))
                page = ensure_item_lab(self.repo_root)
                self._json_response({"ok": True, "url": f"{page}?item={content_id}"})
            except (RuntimeError, TypeError, ValueError, OSError) as exc:
                self._json_response({"error": str(exc)}, HTTPStatus.BAD_REQUEST)
            return
        if parsed.path == "/api/validate":
            self._handle_validate()
            return
        self._json_response({"error": "Unknown API route."}, HTTPStatus.NOT_FOUND)

    def _handle_sprites(self) -> None:
        items, issues = scan_sprite_manifests(self.repo_root)
        self._json_response(
            {
                "items": [sprite_public_record(item) for item in items],
                "issues": issues,
            }
        )

    def _handle_sprite_manifest(self) -> None:
        try:
            sprite_id = self._query_value("sprite")
            path, doc = load_sprite_manifest_document(self.repo_root, sprite_id)
            self._json_response(
                {
                    "sprite": sprite_id,
                    "path": path.relative_to(self.repo_root).as_posix(),
                    "document": doc,
                }
            )
        except (ValueError, OSError, json.JSONDecodeError) as exc:
            self._json_response({"error": str(exc)}, HTTPStatus.BAD_REQUEST)

    def _handle_save_sprite_manifest(self) -> None:
        try:
            sprite_id = self._query_value("sprite")
            doc = self._read_json_body()
            with CONTENT_WRITE_LOCK:
                saved_doc, record = save_sprite_manifest_document(
                    self.repo_root, sprite_id, doc
                )
            self._json_response(
                {
                    "ok": True,
                    "sprite": sprite_id,
                    "path": record["manifest_path"],
                    "document": saved_doc,
                    "presentation": presentation_payload(record),
                }
            )
        except (ValueError, OSError, json.JSONDecodeError) as exc:
            self._json_response(
                {"error": f"Sprite manifest save rejected: {exc}"},
                HTTPStatus.UNPROCESSABLE_ENTITY,
            )

    def _handle_presentation(self) -> None:
        try:
            sprite_id = self._query_value("sprite")
            self._json_response(presentation_payload(load_sprite_record(self.repo_root, sprite_id)))
        except (ValueError, OSError, json.JSONDecodeError) as exc:
            self._json_response({"error": str(exc)}, HTTPStatus.BAD_REQUEST)

    def _handle_presentation_atlas(self) -> None:
        try:
            sprite_id = self._query_value("sprite")
            item = load_sprite_record(self.repo_root, sprite_id)
            payload = item["atlas_path"].read_bytes()
            self.send_response(HTTPStatus.OK)
            self.send_header("Content-Type", "image/png")
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
        except (ValueError, OSError, json.JSONDecodeError) as exc:
            self._json_response({"error": str(exc)}, HTTPStatus.BAD_REQUEST)

    def _handle_list(self) -> None:
        items: list[dict[str, Any]] = []
        catalog = load_numeric_catalog(self.repo_root)
        for path in sorted(self.definitions_root.glob("*.json")):
            entry: dict[str, Any] = {
                "path": path.name,
                "id": None,
                "debug_name": None,
                "sprite": None,
                "schema_version": None,
                "valid": False,
                "error": None,
                "content_id": None,
            }
            try:
                doc = json.loads(path.read_text(encoding="utf-8"))
                errors = validate_monster_document(doc)
                authored = doc.get("id") if isinstance(doc, dict) else None
                entry.update(
                    {
                        "id": authored,
                        "content_id": catalog.get(authored) if isinstance(authored, str) else None,
                        "debug_name": doc.get("debug_name") if isinstance(doc, dict) else None,
                        "sprite": doc.get("sprite") if isinstance(doc, dict) else None,
                        "schema_version": doc.get("schema_version") if isinstance(doc, dict) else None,
                        "valid": not errors,
                        "error": "; ".join(errors) if errors else None,
                    }
                )
            except (OSError, json.JSONDecodeError) as exc:
                entry["error"] = str(exc)
            items.append(entry)
        self._json_response({"items": items})

    def _handle_open(self) -> None:
        try:
            path = resolve_monster_path(self.definitions_root, self._query_value("path"))
            if not path.is_file():
                self._json_response({"error": "Monster file not found."}, HTTPStatus.NOT_FOUND)
                return
            with CONTENT_WRITE_LOCK, CatalogWriteLock(self.repo_root):
                recover_authoring(self.repo_root)
                if not path.is_file():
                    self._json_response({"error": "Monster file not found."}, HTTPStatus.NOT_FOUND)
                    return
                raw = path.read_bytes()
                doc = json.loads(raw.decode("utf-8"))
                authored = doc.get("id") if isinstance(doc, dict) else None
                content_id = (
                    load_numeric_catalog(self.repo_root).get(authored)
                    if isinstance(authored, str)
                    else None
                )
            self._json_response(
                {
                    "path": path.name,
                    "document": doc,
                    "content_id": content_id,
                    "validation_errors": validate_monster_document(doc),
                    "revision": source_revision(raw),
                }
            )
        except AuthoringRepair as exc:
            self._json_response({"error": str(exc), "repair": True}, HTTPStatus.CONFLICT)
        except TimeoutError as exc:
            self._json_response({"error": str(exc)}, HTTPStatus.SERVICE_UNAVAILABLE)
        except (ValueError, OSError, json.JSONDecodeError) as exc:
            self._json_response({"error": str(exc)}, HTTPStatus.BAD_REQUEST)

    def _handle_validate(self) -> None:
        try:
            doc = self._read_json_body()
            errors = validate_monster_document(doc)
            self._json_response({"ok": not errors, "validation_errors": errors})
        except (ValueError, json.JSONDecodeError) as exc:
            self._json_response({"error": str(exc)}, HTTPStatus.BAD_REQUEST)

    def _save_candidate(
        self, path: Path, doc: Any, expected_revision: str | None = None
    ) -> tuple[bool, list[str], str]:
        errors = validate_monster_document(doc)
        if errors:
            return False, errors, ""
        try:
            load_sprite_record(self.repo_root, doc["sprite"])
        except (ValueError, OSError, json.JSONDecodeError) as exc:
            return False, [str(exc)], ""
        if expected_revision is not None:
            current = source_revision(path.read_bytes()) if path.is_file() else ""
            if expected_revision != current:
                raise AuthoringConflict("The monster changed on disk. Reload before saving.")

        encoded = (json.dumps(doc, ensure_ascii=False, indent=2) + "\n").encode("utf-8")
        operation = AuthoringOperation(self.repo_root)
        operation.stage(path, encoded)
        try:
            operation.publish()
            ok, output = validate_runtime_pack(self.repo_root)
            if not ok:
                operation.rollback()
                return False, ["Runtime content validation failed; save rolled back."], output
            operation.finish()
        except Exception:
            operation.rollback()
            raise
        return True, [], output

    def _handle_save(self) -> None:
        try:
            path = resolve_monster_path(self.definitions_root, self._query_value("path"))
            doc = self._read_json_body()
            expected = self.headers.get("X-Source-Revision")
            if not expected:
                self._json_response(
                    {
                        "error": "Save is missing the source revision. Reload the monster.",
                        "conflict": True,
                    },
                    HTTPStatus.CONFLICT,
                )
                return
            with CONTENT_WRITE_LOCK, CatalogWriteLock(self.repo_root):
                recover_authoring(self.repo_root)
                ok, errors, output = self._save_candidate(path, doc, expected)
                if not ok:
                    payload = {
                        "error": "Monster save rejected.",
                        "validation_errors": errors,
                        "validator_output": output,
                    }
                    status = HTTPStatus.UNPROCESSABLE_ENTITY
                else:
                    raw = path.read_bytes()
                    payload = {
                        "ok": True,
                        "path": path.name,
                        "document": json.loads(raw.decode("utf-8")),
                        "revision": source_revision(raw),
                        "validation_errors": [],
                        "validator_output": output,
                    }
                    status = HTTPStatus.OK
            before_authoring_http_response()
            self._json_response(payload, status)
        except AuthoringConflict as exc:
            self._json_response({"error": str(exc), "conflict": True}, HTTPStatus.CONFLICT)
        except TimeoutError as exc:
            self._json_response({"error": str(exc)}, HTTPStatus.SERVICE_UNAVAILABLE)
        except AuthoringRepair as exc:
            self._json_response({"error": str(exc), "repair": True}, HTTPStatus.CONFLICT)
        except (ValueError, OSError, json.JSONDecodeError) as exc:
            self._json_response({"error": str(exc)}, HTTPStatus.BAD_REQUEST)

    def _handle_new(self) -> None:
        try:
            request = self._read_json_body()
            if not isinstance(request, dict):
                raise ValueError("New monster request must be an object.")
            authored_id = str(request.get("id", "")).strip()
            debug_name = str(request.get("debug_name", "")).strip()
            sprite_id = str(request.get("sprite", "")).strip()
            template_path = request.get("template_path")
            if template_path is not None and not isinstance(template_path, str):
                raise ValueError("template_path must be a Monster JSON file name.")
            if not ID_RE.fullmatch(authored_id):
                raise ValueError(
                    "New monster id must use monster.* and lowercase authored-id characters."
                )
            if not debug_name:
                raise ValueError("New monster requires a debug name.")
            sprite = load_sprite_record(self.repo_root, sprite_id)

            with CONTENT_WRITE_LOCK, CatalogWriteLock(self.repo_root):
                recover_authoring(self.repo_root)
                path = resolve_monster_path(
                    self.definitions_root, safe_filename(authored_id)
                )
                if path.exists():
                    raw = path.read_bytes()
                    existing = json.loads(raw.decode("utf-8"))
                    if isinstance(existing, dict) and existing.get("id") == authored_id:
                        payload = {
                            "ok": True,
                            "path": path.name,
                            "document": existing,
                            "content_id": load_numeric_catalog(self.repo_root).get(authored_id),
                            "idempotent": True,
                            "revision": source_revision(raw),
                        }
                        status = HTTPStatus.OK
                    else:
                        payload = {"error": f"Monster already exists at {path.name}."}
                        status = HTTPStatus.CONFLICT
                else:
                    content_id, allocation_writes = prepare_monster_allocation(
                        self.repo_root, authored_id
                    )
                    if template_path:
                        source_path = resolve_monster_path(
                            self.definitions_root, template_path
                        )
                        if not source_path.is_file():
                            raise ValueError(
                                f"Duplicate source Monster not found: {template_path}."
                            )
                        source_raw = source_path.read_bytes()
                        source_doc = json.loads(source_raw.decode("utf-8"))
                        doc = clone_monster_document(
                            source_doc, authored_id, debug_name, sprite["id"]
                        )
                    else:
                        doc = new_monster_document(authored_id, debug_name, sprite["id"])
                    encoded = (json.dumps(doc, ensure_ascii=False, indent=2) + "\n").encode(
                        "utf-8"
                    )
                    operation = AuthoringOperation(self.repo_root)
                    for target, _old, new in allocation_writes:
                        operation.stage(target, new)
                    operation.stage(path, encoded)
                    try:
                        operation.publish()
                        ok, output = validate_runtime_pack(self.repo_root)
                        if not ok:
                            raise RuntimeError(output or "runtime content validation failed")
                        operation.finish()
                    except Exception:
                        operation.rollback()
                        raise
                    raw = path.read_bytes()
                    payload = {
                        "ok": True,
                        "path": path.name,
                        "document": json.loads(raw.decode("utf-8")),
                        "content_id": content_id,
                        "revision": source_revision(raw),
                        "validator_output": output,
                    }
                    status = HTTPStatus.CREATED
            before_authoring_http_response()
            self._json_response(payload, status)
        except AuthoringConflict as exc:
            self._json_response({"error": str(exc), "conflict": True}, HTTPStatus.CONFLICT)
        except TimeoutError as exc:
            self._json_response({"error": str(exc)}, HTTPStatus.SERVICE_UNAVAILABLE)
        except AuthoringRepair as exc:
            self._json_response({"error": str(exc), "repair": True}, HTTPStatus.CONFLICT)
        except RuntimeError as exc:
            self._json_response(
                {
                    "error": (
                        "New monster failed runtime validation; allocation and file were rolled back."
                    ),
                    "validator_output": str(exc),
                },
                HTTPStatus.UNPROCESSABLE_ENTITY,
            )
        except (ValueError, OSError, json.JSONDecodeError) as exc:
            self._json_response({"error": str(exc)}, HTTPStatus.BAD_REQUEST)

def main() -> int:
    parser = argparse.ArgumentParser(description="PURGATORY Mob Lab local server")
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--host", default=HOST)
    parser.add_argument("--port", type=int, default=DEFAULT_PORT)
    parser.add_argument("--open", action="store_true")
    parser.add_argument(
        "--allow-remote",
        action="store_true",
        help="Allow binding a non-loopback --host (unauthenticated; writes repository content)",
    )
    args = parser.parse_args()
    try:
        lab_http_guard.check_bind_host(args.host, args.allow_remote)
    except ValueError as exc:
        raise SystemExit(str(exc))

    repo_root = args.root.resolve()
    web_root = repo_root / "tools" / "mob_lab" / "web"
    definitions_root = repo_root / "content" / "definitions" / "monsters"
    if not web_root.is_dir():
        raise SystemExit(f"Mob Lab web root not found: {web_root}")
    if not definitions_root.is_dir():
        raise SystemExit(f"Monster definitions root not found: {definitions_root}")
    try:
        for note in recover_authoring(repo_root):
            print(f"MOB_LAB|RECOVERY|{note}")
    except AuthoringRepair as error:
        raise SystemExit(str(error)) from error

    MobLabHandler.repo_root = repo_root
    MobLabHandler.definitions_root = definitions_root
    MobLabHandler.allow_remote = args.allow_remote
    handler = lambda *hargs, **hkwargs: MobLabHandler(
        *hargs, directory=str(web_root), **hkwargs
    )
    server = ThreadingHTTPServer((args.host, args.port), handler)
    url = f"http://{args.host}:{args.port}/"
    print(f"MOB_LAB|READY|{url}")
    if args.open:
        threading.Timer(0.35, lambda: webbrowser.open(url)).start()
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
