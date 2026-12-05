"""Split full_body_v1 hair.png into SLOT_HAIR_BACK / SLOT_HAIR_FRONT layers.

Uses the head sprite as a silhouette mask so crown/rear volume stay behind the
head disk while forehead locks paint in front. No replacement art.
"""

from __future__ import annotations

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
EXTRACTED = ROOT / "Graphic/character/authoring/full_body_v1/extracted"
SRC = EXTRACTED / "hair.png"
HEAD = EXTRACTED / "base_head.png"

# Shared presentation pivot: hair landmark (126,118), head pivot (94,138).
HAIR_PIVOT = (126, 118)
HEAD_PIVOT = (94, 138)


def main() -> None:
    src = Image.open(SRC).convert("RGBA")
    head = Image.open(HEAD).convert("RGBA")
    w, h = src.size
    hw, hh = head.size
    px = src.load()
    hp = head.load()
    back = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    front = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    bp = back.load()
    fp = front.load()

    # Head sample in hair space: hair_xy = head_xy + (HAIR_PIVOT - HEAD_PIVOT).
    dx0 = HAIR_PIVOT[0] - HEAD_PIVOT[0]
    dy0 = HAIR_PIVOT[1] - HEAD_PIVOT[1]

    def head_alpha_at_hair(x: int, y: int) -> int:
        hx = x - dx0
        hy = y - dy0
        if hx < 0 or hy < 0 or hx >= hw or hy >= hh:
            return 0
        return hp[hx, hy][3]

    for y in range(h):
        for x in range(w):
            r, g, b, a = px[x, y]
            if a == 0:
                continue
            ha = head_alpha_at_hair(x, y)
            # Forehead / face locks: hair that overlaps the lower half of the head
            # disk (below the shared pivot) should paint after the head.
            hy = y - dy0
            in_forehead = ha > 32 and hy >= HEAD_PIVOT[1] - 8
            # Keep sideburn tips that hang past the jaw but still in the face arch.
            in_face_arch = (
                ha > 8
                and hy >= HEAD_PIVOT[1] - 20
                and abs(x - HAIR_PIVOT[0]) <= 55
                and y <= HAIR_PIVOT[1] + 70
            )
            if in_forehead or (in_face_arch and hy >= HEAD_PIVOT[1] - 4):
                fp[x, y] = (r, g, b, a)
            else:
                # Full crown + rear volume stay on BACK (includes complete silhouette).
                bp[x, y] = (r, g, b, a)

    back.save(EXTRACTED / "hair_back.png")
    front.save(EXTRACTED / "hair_front.png")
    print("back", sum(1 for p in back.getdata() if p[3] > 0))
    print("front", sum(1 for p in front.getdata() if p[3] > 0))


if __name__ == "__main__":
    main()
