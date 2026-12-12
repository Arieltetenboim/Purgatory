# PURGATORY HUD • art kit 01

The production art is in PNG/. Each image is RGBA with no baked labels or gameplay values. The toolbar art was redrawn from the approved direction. The steel and parchment skins are procedural. No font is embedded.

## UI V2 integration
Integrated: `Graphic/ui/asset_manifest.json` references these sprites in place as `HUD_V1/PNG/<file>.png` (no duplicate copy into `Graphic/ui/PNG/`). The fragment `HUD.assets.json` remains the kit-local source of truth for authoring. Manifest version 2 and sliceLTRB left,top,right,bottom ordering are preserved. Use plain sprites for records without a slice. The separate HUD.png / HUD.atlas.json pair is an alternative for atlas consumers. Coordinates start at top left, in pixels, without rotation. Each sprite has a three-pixel transparent gutter. Use clamp and pixel-aligned sampling.

## Assembly
See Source/preview.cjs for exact layout. At width 1280 the bottom 48 px hold status, with an optional 34 px chat rail above it. Keep the player and feet clear of both active rails. The optional chat log and shortcuts occupy the corners above the rails. HUD-empty-1280.png is a transparent, text-free placement reference. Use the individual assets for runtime drawing.

Draw the empty segments first. Overlay the filled segments clipped to the exact current / maximum fraction of the inside width. The trail sprite is available for damage feedback. Update numerical HP immediately. Reset visual interpolation when the active character changes. Keep unavailable resources, chat and key bindings out of live UI until supported. All names, keys, values and messages in the two previews are examples.

## Regeneration
From this folder with Node.js and Liberation Sans installed, run

    npm install --no-save @napi-rs/canvas@0.1.100
    node Source/build.cjs
    node Source/preview.cjs

The preview renderer reads the packed atlas and JSON. It is a visual reference, not a Rust client capture.
