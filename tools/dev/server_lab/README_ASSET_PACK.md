# PURGATORY Server Lab (formerly Developer Hub) — Final Modular UI Asset Pack

Production-ready modular UI asset pack for **PURGATORY Server Lab (formerly Developer Hub)**, designed for `egui` 9-slice rendering in direct visual continuity with the PURGATORY Splash Screen (`dark carved walnut wood` primary material + `thin muted aged-brass` accent + `45° chamfered weathered-metal riveted corners`).

> **Scope note:** Local deliverable package in `/workspace/devhub_ui_final/`. No repository files or `assets/devhub-splash-pack` were modified.

---

## 1. Directory Structure

```text
/workspace/devhub_ui_final/
├── assets/
│   ├── hub_banner.png               # 2560x400  RGB   Panoramic sky banner (zero baked text/UI)
│   ├── hub_background_tile.png      # 512x512   RGB   Seamless dark roasted-walnut backdrop
│   ├── hub_wood_tile.png            # 512x512   RGB   Seamless calm matte dark walnut (sidebars/headers/bars)
│   ├── hub_parchment_tile.png       # 512x512   RGB   Seamless warm aged parchment (card bodies/tables)
│   ├── hub_panel_frame.png          # 256x256   RGBA  9-slice dark wood + thin brass + chamfered metal frame
│   ├── hub_corner_foliage.png       # 256x256   RGBA  Selective top-left botanical corner overlay (flip H/V)
│   ├── hub_logo_plaque.png          # 800x240   RGBA  Carved wood + riveted metal logo plaque (zero text)
│   ├── hub_button_primary.png       # 384x96    RGBA  Warm burnished antique-gold/amber primary button
│   ├── hub_button_secondary.png     # 384x96    RGBA  Aged parchment secondary button
│   ├── hub_button_danger.png        # 384x96    RGBA  Muted crimson-burgundy danger button
│   ├── hub_button_dark.png          # 384x96    RGBA  Dark carved walnut utility button
│   ├── hub_icons_atlas.png          # 512x512   RGBA  8x8 grid (64x64 cells), 24 unified antique-brass icons
│   └── states/                      # 16 button state PNGs: 4 types x 4 states (normal/hover/pressed/disabled)
├── specs/
│   ├── icons_atlas_map.json         # Exact cell coordinates, names, categories, semantic notes
│   ├── nine_slice_spec.json         # 9-slice margins, display rail scale, tile seam metrics
│   └── button_states_spec.json      # Deterministic Normal/Hover/Pressed/Disabled formulas & egui recipes
├── previews/
│   ├── board_final_polish.jpg       # Focused Final Polish Review Board
│   ├── comp_1_dashboard.png         # 1440x900 Dashboard composition
│   ├── comp_2_server.png            # 1440x900 Server Runtime & Channels composition
│   └── comp_3_logs.png              # 1440x900 Live Logs & Diagnostics composition
└── README_ASSET_PACK.md
```

---

## 2. Reused Splash Screen Assets (Read-Only from `DEV`)

Do **not** duplicate or bake the game logo into `hub_logo_plaque.png`. Load the canonical transparent logo directly from the existing Splash Screen pack at runtime:
- `tools/dev/splash/assets/purgatory_brand_logo.png` (`660×185` RGBA) — composite centered inside `hub_logo_plaque.png` over `hub_banner.png`.

---

## 3. 9-Slice & Layout Guidelines (`egui`)

### Panel Frame (`hub_panel_frame.png`, `256×256` RGBA)
- **Source corner margin:** `38 px` on all 4 sides (captures the full chamfered weathered-metal corner bracket + brass rivet).
- **Interior transparency:** `100% alpha == 0` across `[44..212, 44..212]` and straight interior strips (`RGB == 0` under transparent pixels).
- **Recommended display scale:** `0.45` (renders straight dark-wood + thin-brass rail at **`8.5 px`**, inside the `6–10 px` target; use `0.40` / `~7.5 px` for compact KPI cards and toolbars).
- **Interior fill mask:** Inset the tiled parchment/wood/dark interior by `5 px` with a `9 px` chamfer so the interior never peeks outside the transparent 45° chamfered corners.

### Logo Plaque ↔ Version/Details Bar Connection
- Draw the **Version/Details extension rail** (`Server Lab | Phase 13 | v13.1.9 | DEV | DEBUG`) *behind* the right edge of `hub_logo_plaque.png` (12–24 px horizontal tuck), aligned flush with the plaque's lower bevel (`y = 62..98` when the plaque is at `x=14, y=6, w=376, h=112` on a `1440×900` viewport).
- Fill with `hub_wood_tile.png`, thin muted aged-brass top/bottom trim (`#9C7C4A` / `#7E6238`), dark espresso outer hairline (`#1A100A`), and a 7 px chamfered weathered-metal right end cap (`#605448`) with a brass rivet (`#B08848`). This lets the bar resize dynamically in `egui` while feeling physically bolted to the plaque.

### Selective Botanical Overlay (`hub_corner_foliage.png`, `256×256` RGBA)
- Never bake foliage into 9-slice frames. Overlay selectively on top-right or top-left corners of hero dashboard cards (flipped horizontally for top-right, scaled to `62–76 px`), and omit on dense tables and log canvases.

---

## 4. Seamless Tile Seam Verification

| Tile | Size | Seam L/R (mean RGB) | Seam T/B (mean RGB) | Normal Neighbour Diff (H / V) |
|---|---:|---:|---:|---:|
| `hub_background_tile.png` | 512×512 | 2.16 | 3.08 | 2.11 / 3.14 |
| `hub_wood_tile.png` | 512×512 | 1.36 | 3.15 | 1.31 / 2.91 |
| `hub_parchment_tile.png` | 512×512 | 2.92 | 2.59 | 2.59 / 2.68 |

---

## 5. Button States & Deterministic `egui` Formula

All 4 button types (`primary`, `secondary`, `danger`, `dark`, `384×96` RGBA) ship with pre-rendered PNGs for all 4 states in `assets/states/` and match the deterministic formulas in `specs/button_states_spec.json`:

- **Normal:** Base `hub_button_{type}.png`, `tint = [255, 255, 255, 255]`, `y_offset = 0`.
- **Hover:** Warm top-light lift (`+8%` base, `+10%` top gradient), `y_offset = 0`.
- **Pressed:** Inward recessed shadow (`-15%` avg, darker top bevel), `y_offset = +1 px` on text/icon.
- **Disabled (deterministic pixel formula):**
  1. `L = 0.299*R + 0.587*G + 0.114*B`
  2. `WG = (min(255, L*1.04), L*0.98, L*0.90)`
  3. `C1 = 0.32*RGB + 0.68*WG` *(68% desaturation toward warm gray)*
  4. `C2 = 0.72*(C1 * 0.82) + 0.28*(92, 83, 73)` *(-18% brightness, 72% contrast toward `#5C5349`)*
  5. `A_out = round(A * 0.65)` *(65% opacity; `alpha == 0` stays `0`)*
  - **Fast `egui` tint fallback:** `Color32::from_rgba_unmultiplied(156, 146, 134, 166)` with muted text (`#C0B4A2` primary, `#443A30` secondary, `#C8B8B0` danger, `#B2A696` dark) and `CursorIcon::NotAllowed`.

---

## 6. Unified Icon Atlas (`hub_icons_atlas.png`, `512×512` RGBA)

8×8 grid of `64×64` cells; cells `0–23` populated (see `specs/icons_atlas_map.json`), verified at `16×16` and `24×24` on both dark walnut wood and warm parchment:
- **Unified Antique Brass (20 icons):** `0 Dashboard`, `1 World`, `2 Clients`, `3 Server`, `4 Maps`, `5 Assets`, `6 Logs`, `7 Settings`, `8 Play`, `10 Restart`, `11 Add/Plus`, `12 Folder/Open`, `16 Search`, `17 Refresh`, `18 Filter`, `19 Export`, `20 Wrench`, `21 Quality/Shield`, `22 QuickAction/Bolt`, `23 Terminal/Chevron`.
- **Restrained Semantic Accents (4 icons):** `9 Stop` & `15 Error/Cross` (muted crimson `#B83830`), `13 Warning` (warm amber `#D48828`), `14 Check` (muted emerald `#4E9A54`).
