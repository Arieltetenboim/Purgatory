# Full-Body V1 profession outfits

The Side art fits the existing Humanoid V0 rig at 600 source pixels per world unit. The client exposes Archer, Mage, and Fighter as development appearances in **Skeleton → Character presentation**. Base body art, trousers, and boots come from the existing pack. The name of a development appearance does not authorize equipment or assign it to a profession in gameplay.

## Paired body parts

Author near and far from one fixed Side camera. Place the corresponding shoulder, upper arm, forearm, hand, leg, or foot on its opposite anatomical socket before projecting to the sprite. Keep body scale and lighting fixed. Follow the actual silhouette, visible surfaces, fastener placement, and direction of each opening. In the Side view, the near shoulder faces out of the screen toward the camera. The far shoulder faces into the screen, away from the camera. The near plate can show its broad exterior. The breastplate occludes the far plate; its surviving outline comes from the rim seen across the body. Its fastening starts inboard near the sternum. A scaled copy retains the wrong surfaces. A horizontal flip of an isolated finished sprite also flips the screen lighting and its apparent orientation. The runtime mirrors the assembled Side pose to face left.

Review each pair isolated and on the figure, in bind and the relevant bent pose. Keep attachment margins opaque where they will tuck under adjacent art. Judge intersection and opening direction in the assembled silhouette before tuning an offset. This is a Side pack. A Back pack needs its own artwork, fits, and masks.

## Art, UVs, and dye

- `parts/` contains the fitted RGBA textures the development appearance loads. Sleeves use the existing deforming meshes; chest, mantle, waist, guards, and bracers use rigid attachments.
- `manifest.json` records each part's pixel rectangle and half-texel-inset UV bounds. The origin is the atlas's upper left.
- `uv/side_art.png` and both dye masks share the same layout and dimensions. Each dye mask uses Red for highlight, Green for base, and Blue for shadow. A zero sum means the pixel keeps its original color. Primary and secondary regions are mutually exclusive.
- The packed masks are authoring inputs to the recolor design. The development appearances currently show original colors. There is no in-game dye binding in this pack.

Run `python tools/pack_profession_outfits.py <source-sheet-directory>` with the six named transparent source sheets. The packer fits the cells, packs the art and the masks together, and writes the UV metadata.
