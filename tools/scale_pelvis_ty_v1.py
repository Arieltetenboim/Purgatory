"""Scale standing pelvis.ty keyframes to the art-first BIND_PELVIS height."""

from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ANIM = ROOT / "content/shared/animations"
OLD = 0.40
NEW = 0.35
FACTOR = NEW / OLD

# Standing-height clips that hardcode ~0.40. Crouch/sit keep absolute authored lows.
TARGETS = {
    "dev/a3_idle.anim",
    "dev/a3_move.anim",
    "dev/a3_run.anim",
    "dev/dash.anim",
    "dev/land.anim",
    "dev/pickup.anim",
    "dev/celebrate.anim",
    "dev/dead.anim",
    "dev/respawn_recovery.anim",
}


def scale_line(line: str) -> str:
    match = re.match(r"^(ty\s+)([0-9.]+)(\s+)([-0-9.]+)(\s+Linear\s*)$", line)
    if not match:
        return line
    value = float(match.group(4))
    # Scale values near standing height; leave deep crouch/sit alone if present.
    if value >= 0.28:
        value = round(value * FACTOR, 3)
    return f"{match.group(1)}{match.group(2)}{match.group(3)}{value:.3f}{match.group(5)}"


def main() -> None:
    for rel in sorted(TARGETS):
        path = ANIM / rel
        text = path.read_text(encoding="utf-8")
        out = []
        in_pelvis = False
        for line in text.splitlines(keepends=True):
            stripped = line.strip()
            if stripped.startswith("track "):
                in_pelvis = stripped == "track pelvis"
            elif stripped == "endtrack":
                in_pelvis = False
            if in_pelvis and stripped.startswith("ty "):
                ending = "\n" if line.endswith("\n") else ""
                core = line[:-1] if ending else line
                out.append(scale_line(core) + ending)
            else:
                out.append(line)
        path.write_text("".join(out), encoding="utf-8")
        print("updated", rel)


if __name__ == "__main__":
    main()
