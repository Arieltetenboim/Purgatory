"""Split full_body_v1 hair.png into SLOT_HAIR_BACK / SLOT_HAIR_FRONT layers.

Uses only the existing painted pixels. No replacement art.
"""

from __future__ import annotations

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
EXTRACTED = ROOT / "Graphic/character/authoring/full_body_v1/extracted"
SRC = EXTRACTED / "hair.png"


def main() -> None:
    src = Image.open(SRC).convert("RGBA")
    w, h = src.size
    px = src.load()
    back = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    front = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    bp = back.load()
    fp = front.load()
    # Landmark head pivot in hair.png is (126, 118). Fringe = locks hanging into
    # the face arch only; rear volume stays behind the head disk.
    for y in range(h):
        for x in range(w):
            r, g, b, a = px[x, y]
            if a == 0:
                continue
            # Face-arch fringe: central downward tips below the crown landmark.
            dx = abs(x - 126)
            in_fringe = y >= 128 and y <= 172 and dx <= 48 and y >= (118 + dx * 0.35)
            if in_fringe:
                fp[x, y] = (r, g, b, a)
            else:
                bp[x, y] = (r, g, b, a)
    back.save(EXTRACTED / "hair_back.png")
    front.save(EXTRACTED / "hair_front.png")
    print("back", sum(1 for p in back.getdata() if p[3] > 0))
    print("front", sum(1 for p in front.getdata() if p[3] > 0))


if __name__ == "__main__":
    main()
