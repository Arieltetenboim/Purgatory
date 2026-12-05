"""Split full_body_v1 hair.png into SLOT_HAIR_BACK / SLOT_HAIR_FRONT layers.

Crown-aligns hair to the head (shared pivot Y), then uses the head silhouette so:
- crown + forehead fringe paint after the head (FRONT)
- rear/side volume stays behind the head (BACK)
- hair that would smear across the lower face stays BACK (covered by skin)

No replacement art and no geometric fringe fade/blur.
"""

from __future__ import annotations

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
EXTRACTED = ROOT / "Graphic/character/authoring/full_body_v1/extracted"
SRC = EXTRACTED / "hair.png"
HEAD = EXTRACTED / "base_head.png"

# Crown-aligned presentation pivots (PPU 600). Tops of both canvases meet at HEAD.
HAIR_PIVOT = (126, 138)
HEAD_PIVOT = (94, 138)
# Head-local Y at or above this stays on FRONT when overlapping the skull/forehead.
FOREHEAD_END_Y = 128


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

    # hair_xy = head_xy + (HAIR_PIVOT - HEAD_PIVOT); with crown align, dy == 0.
    dx0 = HAIR_PIVOT[0] - HEAD_PIVOT[0]
    dy0 = HAIR_PIVOT[1] - HEAD_PIVOT[1]

    def head_at(x: int, y: int) -> tuple[int, int]:
        hx = x - dx0
        hy = y - dy0
        if hx < 0 or hy < 0 or hx >= hw or hy >= hh:
            return 0, -1
        return hp[hx, hy][3], hy

    for y in range(h):
        for x in range(w):
            r, g, b, a = px[x, y]
            if a == 0:
                continue
            ha, hy = head_at(x, y)
            # Crown + forehead fringe over the skull.
            on_upper_skull = ha > 32 and 0 <= hy <= FOREHEAD_END_Y
            # Narrow sideburn tips that hang beside the face arch.
            sideburn = (
                ha > 8
                and 100 <= hy <= 160
                and abs(x - HAIR_PIVOT[0]) <= 55
                and abs(x - HAIR_PIVOT[0]) >= 28
            )
            if on_upper_skull or sideburn:
                fp[x, y] = (r, g, b, a)
            else:
                bp[x, y] = (r, g, b, a)

    back.save(EXTRACTED / "hair_back.png")
    front.save(EXTRACTED / "hair_front.png")
    print("pivots hair", HAIR_PIVOT, "head", HEAD_PIVOT, "dy", dy0)
    back_n = sum(1 for (_, _, _, a) in back.getdata() if a > 0)
    front_n = sum(1 for (_, _, _, a) in front.getdata() if a > 0)
    print("back", back_n)
    print("front", front_n)


if __name__ == "__main__":
    main()
