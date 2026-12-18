//! Tiled authoring source -> versioned PURGATORY visual-map artifact.
//!
//! Tiled is used only at this authoring/compiler boundary. The canonical output
//! contains resolved PURGATORY concepts: no GIDs, firstgids, Tiled numeric IDs,
//! object anchors, or TMX/TSX path semantics.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use tiled::{
    DrawOrder, FillMode, Layer, LayerType, ObjectAlignment, ObjectShape, Orientation, RenderOrder,
    TileLayer, TileRenderSize, Tileset,
};

use crate::error::{ContentError, ValidationIssue};
use crate::map_authoring::{MapAuthoringSource, load_map_authoring, validate_ppu};
use crate::map_presentation::{
    MAP_PRESENTATION_SCHEMA_VERSION, MapPresentation, PresentationAsset, PresentationLayer,
    PresentationLayerKind, PresentationSprite, TileTransform,
};

/// Canonical Tiled map grid used by the production sources
/// `Graphic/assets/maps/50001.tmx` and `50002.tmx`.
///
/// New Map emits this size. A later TMX with a different tile size or
/// orientation is a validation error. V1 does not migrate either one.
pub const CANONICAL_MAP_TILE_PX: u32 = 20;

/// Every authored map must contain at least one full gameplay camera viewport.
pub const MIN_MAP_HEIGHT_WU: f32 = purgatory_simulation::FOOTNOTE_TEST_VIEWPORT_HEIGHT;
pub const MIN_MAP_WIDTH_WU: f32 = MIN_MAP_HEIGHT_WU * purgatory_simulation::AOI_VIEWPORT_ASPECT;

pub fn compile_tiled_map(path: &Path) -> Result<MapPresentation, ContentError> {
    let source = load_map_authoring(path)?;
    compile_tiled_map_with_ppu(path, &source, source.pixels_per_world_unit)
}

/// Map Lab calibration entry point. This does not mutate the sidecar.
pub fn compile_tiled_map_with_ppu(
    sidecar_path: &Path,
    source: &MapAuthoringSource,
    pixels_per_world_unit: f32,
) -> Result<MapPresentation, ContentError> {
    validate_ppu(sidecar_path, pixels_per_world_unit)?;
    let tmx_path = sidecar_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(&source.visual_source);
    let mut loader = tiled::Loader::new();
    let map = loader
        .load_tmx_map(&tmx_path)
        .map_err(|error| issue(&tmx_path, "-", "tmx", error.to_string()))?;

    if map.orientation != Orientation::Orthogonal {
        return Err(issue(
            &tmx_path,
            "-",
            "orientation",
            format!(
                "unsupported {:?}; W1.3A supports orthogonal only",
                map.orientation
            ),
        ));
    }
    if map.infinite() {
        return Err(issue(
            &tmx_path,
            "-",
            "infinite",
            "unsupported; W1.3A supports finite maps only",
        ));
    }
    if map.skew_x != 0 || map.skew_y != 0 {
        return Err(issue(
            &tmx_path,
            "-",
            "skew",
            "oblique map skew is unsupported in W1.3A",
        ));
    }
    if map.background_color.is_some() {
        return Err(issue(
            &tmx_path,
            "-",
            "background_color",
            "TMX map background color is unsupported; author a BACKGROUND image layer instead",
        ));
    }
    if map.width == 0 || map.height == 0 || map.tile_width == 0 || map.tile_height == 0 {
        return Err(issue(
            &tmx_path,
            "-",
            "dimensions",
            "map and grid dimensions must be positive",
        ));
    }
    let pixel_width = map
        .width
        .checked_mul(map.tile_width)
        .ok_or_else(|| issue(&tmx_path, "-", "width", "pixel width overflow"))?;
    let pixel_height = map
        .height
        .checked_mul(map.tile_height)
        .ok_or_else(|| issue(&tmx_path, "-", "height", "pixel height overflow"))?;
    let world_width = pixel_width as f32 / pixels_per_world_unit;
    let world_height = pixel_height as f32 / pixels_per_world_unit;
    if world_width + f32::EPSILON < MIN_MAP_WIDTH_WU
        || world_height + f32::EPSILON < MIN_MAP_HEIGHT_WU
    {
        return Err(issue(
            &tmx_path,
            "-",
            "dimensions",
            format!(
                "map is {world_width:.3} × {world_height:.3} wu; minimum gameplay map is {:.3} × {:.3} wu (one full camera viewport)",
                MIN_MAP_WIDTH_WU, MIN_MAP_HEIGHT_WU
            ),
        ));
    }
    let graphic_root = graphic_root(sidecar_path)?;
    validate_tilesets(&map, &tmx_path)?;

    let mut compiler = Compiler {
        tmx_path: &tmx_path,
        graphic_root: &graphic_root,
        map_height_px: pixel_height as f32,
        ppu: pixels_per_world_unit,
        assets: BTreeMap::new(),
    };
    let mut layers = Vec::with_capacity(map.layers().len());
    for layer in map.layers() {
        layers.push(compiler.compile_layer(layer, &map)?);
    }

    Ok(MapPresentation {
        schema_version: MAP_PRESENTATION_SCHEMA_VERSION,
        map_authored: source.id.clone(),
        visual_extent_px: [pixel_width, pixel_height],
        pixels_per_world_unit,
        world_bounds: [
            0.0,
            0.0,
            pixel_width as f32 / pixels_per_world_unit,
            pixel_height as f32 / pixels_per_world_unit,
        ],
        assets: compiler.assets.into_values().collect(),
        layers,
    })
}

pub fn serialize_map_pretty(map: &MapPresentation) -> Result<Vec<u8>, ContentError> {
    let mut bytes = serde_json::to_vec_pretty(map)
        .map_err(|error| issue(Path::new("canonical-map"), "-", "json", error.to_string()))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// One registered map compiled from its authoring sidecar and environment.
///
/// Identity is the registry `ContentId`. The TMX path is a compiler input recorded
/// in `inputs` for rebuild tracking; it is not runtime map identity.
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledRegisteredMap {
    pub content_id: purgatory_common::ContentId,
    pub authored_id: String,
    pub presentation: MapPresentation,
    pub environment: crate::MapEnvironmentPresentation,
    pub inputs: Vec<PathBuf>,
}

/// Compile every map registered in `content_root` through the shared authoring contract.
///
/// Discovery starts at `ContentRegistry`, then opens
/// `authoring/maps/<authored-id>.purgatory-map.json` and the sibling environment file.
/// Sidecars and TMX files that are not registered maps are ignored.
pub fn compile_registered_map_presentations(
    content_root: &Path,
) -> Result<Vec<CompiledRegisteredMap>, ContentError> {
    let registry = crate::load_registry(content_root, crate::LoadMode::Shared)?;
    let authoring = content_root.join("authoring").join("maps");
    let mut maps: Vec<_> = registry.iter_maps().collect();
    maps.sort_by_key(|map| map.content_id.raw().unwrap_or(u32::MAX));

    let mut compiled = Vec::with_capacity(maps.len());
    for map in maps {
        let sidecar = authoring.join(format!("{}.purgatory-map.json", map.authored_id));
        if !sidecar.is_file() {
            return Err(issue(
                &sidecar,
                &map.authored_id,
                "sidecar",
                "registered map has no authoring sidecar",
            ));
        }
        let source = load_map_authoring(&sidecar)?;
        let source_id = purgatory_common::ContentId::from_raw(source.content_id);
        if source.id != map.authored_id || source_id != map.content_id {
            return Err(issue(
                &sidecar,
                &map.authored_id,
                "identity",
                format!(
                    "sidecar identity {}:{} does not match registered map {}:{}",
                    source.content_id,
                    source.id,
                    map.content_id.raw().unwrap_or(0),
                    map.authored_id
                ),
            ));
        }

        let environment_path = authoring.join(format!("{}.environment.json", map.authored_id));
        if !environment_path.is_file() {
            return Err(issue(
                &environment_path,
                &map.authored_id,
                "environment",
                "registered map has no environment authoring",
            ));
        }
        let environment_bytes = fs::read(&environment_path)
            .map_err(|error| ContentError::from_io(&environment_path, &error))?;
        let environment_authoring: crate::MapEnvironmentAuthoring =
            serde_json::from_slice(&environment_bytes).map_err(|error| {
                issue(
                    &environment_path,
                    &map.authored_id,
                    "json",
                    error.to_string(),
                )
            })?;
        if environment_authoring.schema_version != crate::MAP_ENVIRONMENT_AUTHORING_SCHEMA_VERSION {
            return Err(issue(
                &environment_path,
                &map.authored_id,
                "schema_version",
                format!(
                    "unsupported environment schema {} (want {})",
                    environment_authoring.schema_version,
                    crate::MAP_ENVIRONMENT_AUTHORING_SCHEMA_VERSION
                ),
            ));
        }
        if environment_authoring.map_authored != map.authored_id {
            return Err(issue(
                &environment_path,
                &map.authored_id,
                "map_authored",
                format!(
                    "environment map {} does not match registered map {}",
                    environment_authoring.map_authored, map.authored_id
                ),
            ));
        }

        let presentation = compile_tiled_map(&sidecar)?;
        if presentation.map_authored != map.authored_id {
            return Err(issue(
                &sidecar,
                &map.authored_id,
                "map_authored",
                format!(
                    "compiled presentation map {} does not match registered map {}",
                    presentation.map_authored, map.authored_id
                ),
            ));
        }
        let graphic = graphic_root(&sidecar)?;
        let environment = crate::compile_map_environment(&environment_authoring, &graphic)
            .map_err(|error| issue(&environment_path, &map.authored_id, "environment", error))?;
        let tmx_path = sidecar
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(&source.visual_source);
        compiled.push(CompiledRegisteredMap {
            content_id: map.content_id,
            authored_id: map.authored_id.clone(),
            presentation,
            environment,
            inputs: vec![
                sidecar,
                environment_path,
                content_root
                    .join("shared")
                    .join("maps")
                    .join(format!("{}.json", map.authored_id)),
                tmx_path,
            ],
        });
    }
    Ok(compiled)
}

struct Compiler<'a> {
    tmx_path: &'a Path,
    graphic_root: &'a Path,
    map_height_px: f32,
    ppu: f32,
    assets: BTreeMap<String, PresentationAsset>,
}

impl Compiler<'_> {
    fn compile_layer(
        &mut self,
        layer: Layer<'_>,
        map: &tiled::Map,
    ) -> Result<PresentationLayer, ContentError> {
        validate_layer(self.tmx_path, &layer)?;
        let kind;
        let sprites = match layer.layer_type() {
            LayerType::Image(image_layer) => {
                kind = PresentationLayerKind::Image;
                if image_layer.repeat_x || image_layer.repeat_y {
                    return Err(issue(
                        self.tmx_path,
                        &layer.name,
                        "repeat",
                        "image-layer repeat is unsupported",
                    ));
                }
                let image = image_layer.image.as_ref().ok_or_else(|| {
                    issue(
                        self.tmx_path,
                        &layer.name,
                        "image",
                        "image layer has no image",
                    )
                })?;
                if image.transparent_colour.is_some() {
                    return Err(issue(
                        self.tmx_path,
                        &layer.name,
                        "image.trans",
                        "color-key transparency is unsupported; use PNG alpha",
                    ));
                }
                let (asset_id, size) =
                    self.register_image(&image.source, image.width, image.height)?;
                vec![self.sprite(
                    asset_id,
                    [0, 0, size[0], size[1]],
                    [layer.offset_x, layer.offset_y],
                    [size[0] as f32, size[1] as f32],
                    true,
                    1.0,
                    TileTransform::default(),
                    0,
                )?]
            }
            LayerType::Tiles(tile_layer) => {
                kind = PresentationLayerKind::Tile;
                self.compile_tile_layer(&layer, tile_layer, map)?
            }
            LayerType::Objects(object_layer) => {
                kind = PresentationLayerKind::Object;
                self.compile_object_layer(&layer, object_layer)?
            }
            LayerType::Group(_) => {
                return Err(issue(
                    self.tmx_path,
                    &layer.name,
                    "group",
                    "group nesting is unsupported in W1.3A",
                ));
            }
        };
        Ok(PresentationLayer {
            name: layer.name.clone(),
            kind,
            visible: layer.visible,
            opacity: layer.opacity,
            sprites,
        })
    }

    fn compile_tile_layer(
        &mut self,
        layer: &Layer<'_>,
        tile_layer: TileLayer<'_>,
        map: &tiled::Map,
    ) -> Result<Vec<PresentationSprite>, ContentError> {
        let TileLayer::Finite(finite) = tile_layer else {
            return Err(issue(
                self.tmx_path,
                &layer.name,
                "tile_layer",
                "infinite tile layers are unsupported",
            ));
        };
        let (xs, ys) = render_axes(map.render_order, finite.width(), finite.height());
        let mut sprites = Vec::new();
        for y in ys {
            for &x in &xs {
                let Some(tile) = finite.get_tile(x as i32, y as i32) else {
                    continue;
                };
                let tileset = tile.get_tileset();
                validate_tile_usage(self.tmx_path, &layer.name, tileset, tile.get_tile())?;
                let rect = tile_source_rect(self.tmx_path, &layer.name, tile.id(), tileset)?;
                let image = tileset.image.as_ref().expect("validated atlas tileset");
                let (asset_id, _) =
                    self.register_image(&image.source, image.width, image.height)?;
                let size = [tileset.tile_width as f32, tileset.tile_height as f32];
                let top_left = [
                    x as f32 * map.tile_width as f32 + layer.offset_x + tileset.offset_x as f32,
                    (y + 1) as f32 * map.tile_height as f32 - size[1]
                        + layer.offset_y
                        + tileset.offset_y as f32,
                ];
                sprites.push(self.sprite(
                    asset_id,
                    rect,
                    top_left,
                    size,
                    true,
                    1.0,
                    TileTransform {
                        flip_horizontal: tile.flip_h,
                        flip_vertical: tile.flip_v,
                        flip_diagonal: tile.flip_d,
                    },
                    sprites.len() as u32,
                )?);
            }
        }
        Ok(sprites)
    }

    fn compile_object_layer(
        &mut self,
        layer: &Layer<'_>,
        object_layer: tiled::ObjectLayer<'_>,
    ) -> Result<Vec<PresentationSprite>, ContentError> {
        let mut indices: Vec<_> = (0..object_layer.object_data().len()).collect();
        if object_layer.draw_order == DrawOrder::TopDown {
            indices.sort_by(|&a, &b| {
                object_layer.object_data()[a]
                    .y
                    .total_cmp(&object_layer.object_data()[b].y)
                    .then(a.cmp(&b))
            });
        }
        let mut sprites = Vec::new();
        for index in indices {
            let object = object_layer
                .get_object(index)
                .expect("index from object data");
            let Some(tile) = object.get_tile() else {
                continue;
            };
            if object.rotation.abs() > f32::EPSILON {
                return Err(issue(
                    self.tmx_path,
                    &layer.name,
                    "object.rotation",
                    "rotated tile objects are unsupported in W1.3A",
                ));
            }
            let tileset = tile.get_tileset();
            validate_tile_usage(self.tmx_path, &layer.name, tileset, tile.get_tile())?;
            let rect = tile_source_rect(self.tmx_path, &layer.name, tile.id(), tileset)?;
            let image = tileset.image.as_ref().expect("validated atlas tileset");
            let (asset_id, _) = self.register_image(&image.source, image.width, image.height)?;
            let (raw_width, raw_height) = match object.shape {
                ObjectShape::Rect { width, height } => (width, height),
                _ => {
                    return Err(issue(
                        self.tmx_path,
                        &layer.name,
                        "object.shape",
                        "tile object must use rectangular bounds",
                    ));
                }
            };
            let size = [
                if raw_width > 0.0 {
                    raw_width
                } else {
                    tileset.tile_width as f32
                },
                if raw_height > 0.0 {
                    raw_height
                } else {
                    tileset.tile_height as f32
                },
            ];
            let alignment = match tileset.object_alignment {
                ObjectAlignment::Unspecified => ObjectAlignment::BottomLeft,
                other => other,
            };
            let anchor_offset = object_anchor_top_left(alignment, size);
            let top_left = [
                object.x + layer.offset_x + anchor_offset[0] + tileset.offset_x as f32,
                object.y + layer.offset_y + anchor_offset[1] + tileset.offset_y as f32,
            ];
            sprites.push(self.sprite(
                asset_id,
                rect,
                top_left,
                size,
                object.visible,
                object.opacity,
                TileTransform {
                    flip_horizontal: tile.flip_h,
                    flip_vertical: tile.flip_v,
                    flip_diagonal: tile.flip_d,
                },
                sprites.len() as u32,
            )?);
        }
        Ok(sprites)
    }

    #[allow(clippy::too_many_arguments)]
    fn sprite(
        &self,
        asset_id: String,
        source_rect_px: [u32; 4],
        top_left_px: [f32; 2],
        size_px: [f32; 2],
        visible: bool,
        opacity: f32,
        transform: TileTransform,
        draw_order: u32,
    ) -> Result<PresentationSprite, ContentError> {
        if !top_left_px
            .iter()
            .chain(size_px.iter())
            .all(|v| v.is_finite())
            || size_px.iter().any(|v| *v <= 0.0)
        {
            return Err(issue(
                self.tmx_path,
                "-",
                "sprite.geometry",
                "sprite geometry must be finite and positive",
            ));
        }
        validate_opacity(self.tmx_path, "-", "sprite.opacity", opacity)?;
        Ok(PresentationSprite {
            asset_id,
            source_rect_px,
            position_world: [
                (top_left_px[0] + size_px[0] * 0.5) / self.ppu,
                (self.map_height_px - top_left_px[1] - size_px[1] * 0.5) / self.ppu,
            ],
            size_world: [size_px[0] / self.ppu, size_px[1] / self.ppu],
            visible,
            opacity,
            transform,
            draw_order,
        })
    }

    fn register_image(
        &mut self,
        source: &Path,
        width: i32,
        height: i32,
    ) -> Result<(String, [u32; 2]), ContentError> {
        if width <= 0 || height <= 0 {
            return Err(issue(
                self.tmx_path,
                "-",
                "image.dimensions",
                "image dimensions must be positive",
            ));
        }
        let canonical = source.canonicalize().map_err(|error| {
            issue(
                self.tmx_path,
                "-",
                "image.source",
                format!("cannot resolve {}: {error}", source.display()),
            )
        })?;
        let relative = canonical.strip_prefix(self.graphic_root).map_err(|_| {
            issue(
                self.tmx_path,
                "-",
                "image.source",
                format!("image must be under Graphic/: {}", source.display()),
            )
        })?;
        let source_path = relative.to_string_lossy().replace('\\', "/");
        let id = stable_asset_id(&source_path);
        let size = [width as u32, height as u32];
        let asset = PresentationAsset {
            id: id.clone(),
            source_path,
            image_size_px: size,
        };
        if let Some(existing) = self.assets.get(&id) {
            if existing != &asset {
                return Err(issue(
                    self.tmx_path,
                    "-",
                    "asset_id",
                    format!("stable asset identity collision for {id}"),
                ));
            }
        } else {
            self.assets.insert(id.clone(), asset);
        }
        Ok((id, size))
    }
}

/// Reject tile-size or orientation drift from the canonical map grid.
///
/// Width and height may change. Tile size and orientation may not.
pub fn validate_canonical_map_grid(tmx_path: &Path) -> Result<(), ContentError> {
    let mut loader = tiled::Loader::new();
    let map = loader
        .load_tmx_map(tmx_path)
        .map_err(|error| issue(tmx_path, "-", "tmx", error.to_string()))?;
    if map.orientation != Orientation::Orthogonal {
        return Err(issue(
            tmx_path,
            "-",
            "orientation",
            format!(
                "orientation {:?} does not match the canonical orthogonal map; orientation migration is not supported",
                map.orientation
            ),
        ));
    }
    if map.tile_width != CANONICAL_MAP_TILE_PX || map.tile_height != CANONICAL_MAP_TILE_PX {
        return Err(issue(
            tmx_path,
            "-",
            "tile_size",
            format!(
                "tile size {}×{} px does not match the canonical {CANONICAL_MAP_TILE_PX}×{CANONICAL_MAP_TILE_PX} px map grid; tile-size migration is not supported",
                map.tile_width, map.tile_height
            ),
        ));
    }
    Ok(())
}

fn validate_tilesets(map: &tiled::Map, path: &Path) -> Result<(), ContentError> {
    for tileset in map.tilesets() {
        if tileset.source == map.source {
            return Err(issue(
                path,
                &tileset.name,
                "tileset.source",
                "embedded tilesets are unsupported; use an external TSX",
            ));
        }
        let image = tileset.image.as_ref().ok_or_else(|| {
            issue(
                path,
                &tileset.name,
                "tileset.image",
                "collection-of-images tilesets are unsupported",
            )
        })?;
        if image.width <= 0 || image.height <= 0 {
            return Err(issue(
                path,
                &tileset.name,
                "tileset.image.dimensions",
                "atlas image dimensions must be positive",
            ));
        }
        if image.transparent_colour.is_some() {
            return Err(issue(
                path,
                &tileset.name,
                "tileset.image.trans",
                "color-key transparency is unsupported; use PNG alpha",
            ));
        }
        if tileset.tile_width == 0
            || tileset.tile_height == 0
            || tileset.columns == 0
            || tileset.tilecount == 0
        {
            return Err(issue(
                path,
                &tileset.name,
                "tileset.dimensions",
                "atlas dimensions, columns, and tile count must be positive",
            ));
        }
        if tileset.tile_render_size != TileRenderSize::Tile
            || tileset.fill_mode != FillMode::Stretch
        {
            return Err(issue(
                path,
                &tileset.name,
                "tileset.rendering",
                "grid render size and preserve-aspect fill are unsupported",
            ));
        }
    }
    Ok(())
}

fn validate_layer(path: &Path, layer: &Layer<'_>) -> Result<(), ContentError> {
    for (field, value) in [
        ("offset_x", layer.offset_x),
        ("offset_y", layer.offset_y),
        ("parallax_x", layer.parallax_x),
        ("parallax_y", layer.parallax_y),
    ] {
        if !value.is_finite() {
            return Err(issue(path, &layer.name, field, "must be finite"));
        }
    }
    validate_opacity(path, &layer.name, "opacity", layer.opacity)?;
    if (layer.parallax_x - 1.0).abs() > f32::EPSILON
        || (layer.parallax_y - 1.0).abs() > f32::EPSILON
    {
        return Err(issue(
            path,
            &layer.name,
            "parallax",
            "layer parallax is unsupported in W1.3A",
        ));
    }
    if layer.tint_color.is_some() {
        return Err(issue(
            path,
            &layer.name,
            "tint_color",
            "layer tint is unsupported in W1.3A",
        ));
    }
    if layer.blend_mode != "normal" {
        return Err(issue(
            path,
            &layer.name,
            "blend_mode",
            "non-normal blend modes are unsupported in W1.3A",
        ));
    }
    Ok(())
}

fn validate_opacity(
    path: &Path,
    definition: &str,
    field: &str,
    value: f32,
) -> Result<(), ContentError> {
    if value.is_finite() && (0.0..=1.0).contains(&value) {
        Ok(())
    } else {
        Err(issue(path, definition, field, "must be within 0..=1"))
    }
}

fn validate_tile_usage(
    path: &Path,
    layer: &str,
    tileset: &Tileset,
    tile: Option<tiled::Tile<'_>>,
) -> Result<(), ContentError> {
    let tile = tile.ok_or_else(|| {
        issue(
            path,
            layer,
            "tile",
            "tile reference is outside its tileset (hexagonal bit 29 is not valid here)",
        )
    })?;
    if tile.animation.is_some() {
        return Err(issue(
            path,
            layer,
            "tile.animation",
            "tile animation is unsupported in W1.3A",
        ));
    }
    if tileset.image.is_none() {
        return Err(issue(
            path,
            layer,
            "tileset.image",
            "collection-of-images tilesets are unsupported",
        ));
    }
    Ok(())
}

fn tile_source_rect(
    path: &Path,
    layer: &str,
    local_id: u32,
    tileset: &Tileset,
) -> Result<[u32; 4], ContentError> {
    // For atlas tilesets Tiled can legally carry explicitly-authored tile IDs
    // beyond tilecount. Presence is already validated through rs-tiled's
    // get_tile(); the atlas rectangle is the actual renderability bound here.
    let col = local_id % tileset.columns;
    let row = local_id / tileset.columns;
    let x = tileset.margin + col * (tileset.tile_width + tileset.spacing);
    let y = tileset.margin + row * (tileset.tile_height + tileset.spacing);
    let rect = [x, y, tileset.tile_width, tileset.tile_height];
    let image = tileset.image.as_ref().expect("validated atlas");
    if x.saturating_add(rect[2]) > image.width as u32
        || y.saturating_add(rect[3]) > image.height as u32
    {
        return Err(issue(
            path,
            layer,
            "source_rect",
            format!("tile {local_id} source rectangle exceeds atlas"),
        ));
    }
    Ok(rect)
}

fn render_axes(order: RenderOrder, width: u32, height: u32) -> (Vec<u32>, Vec<u32>) {
    let mut xs: Vec<_> = (0..width).collect();
    let mut ys: Vec<_> = (0..height).collect();
    if matches!(order, RenderOrder::LeftDown | RenderOrder::LeftUp) {
        xs.reverse();
    }
    if matches!(order, RenderOrder::RightUp | RenderOrder::LeftUp) {
        ys.reverse();
    }
    (xs, ys)
}

fn object_anchor_top_left(alignment: ObjectAlignment, size: [f32; 2]) -> [f32; 2] {
    let [w, h] = size;
    match alignment {
        ObjectAlignment::Unspecified | ObjectAlignment::BottomLeft => [0.0, -h],
        ObjectAlignment::TopLeft => [0.0, 0.0],
        ObjectAlignment::Top => [-w * 0.5, 0.0],
        ObjectAlignment::TopRight => [-w, 0.0],
        ObjectAlignment::Left => [0.0, -h * 0.5],
        ObjectAlignment::Center => [-w * 0.5, -h * 0.5],
        ObjectAlignment::Right => [-w, -h * 0.5],
        ObjectAlignment::Bottom => [-w * 0.5, -h],
        ObjectAlignment::BottomRight => [-w, -h],
    }
}

fn stable_asset_id(path: &str) -> String {
    let mut id = String::from("graphic.");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'-' {
            id.push(byte as char);
        } else {
            id.push('_');
            id.push_str(&format!("{byte:02X}"));
        }
    }
    id
}

fn graphic_root(sidecar: &Path) -> Result<PathBuf, ContentError> {
    for ancestor in sidecar.ancestors() {
        let graphic = ancestor.join("Graphic");
        if graphic.is_dir() {
            return graphic.canonicalize().map_err(|error| {
                issue(
                    sidecar,
                    "-",
                    "Graphic",
                    format!("cannot resolve {}: {error}", graphic.display()),
                )
            });
        }
    }
    Err(issue(
        sidecar,
        "-",
        "Graphic",
        "cannot locate repository Graphic/ root",
    ))
}

fn issue(path: &Path, definition: &str, field: &str, reason: impl Into<String>) -> ContentError {
    ContentError::one(ValidationIssue::new(
        path.display().to_string(),
        definition,
        field,
        reason,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_sidecar() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../content/authoring/maps/map.map1.purgatory-map.json")
    }

    #[test]
    fn production_maps_use_the_canonical_tile_grid() {
        let maps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Graphic/assets/maps");
        for name in [
            "50001.tmx",
            "50002.tmx",
            "50004.tmx",
            "50005.tmx",
            "50006.tmx",
            "50007.tmx",
            "50008.tmx",
        ] {
            validate_canonical_map_grid(&maps.join(name)).expect(name);
        }
    }

    #[test]
    fn map4_world_units_reject_floating_monster_point_near_upper_platform() {
        // Map 4 uses world units (1 tile = 1 world unit at 20px/tile compile).
        // At x=10.93: solid floor y=4.08 and one-way platform y=6.48.
        // Proposed local-only placement (10.93, 6.8) floats above the platform.
        let gameplay_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../content/authoring/maps/map.map4.gameplay.json");
        let gameplay: crate::MapGameplayAuthoring =
            serde_json::from_str(&fs::read_to_string(gameplay_path).expect("map4 gameplay"))
                .expect("map4 gameplay json");
        let surfaces = crate::foothold_surface_ys_at(&gameplay.foothold_paths, 10.93);
        assert!(
            surfaces.iter().any(|y| (*y - 6.48).abs() < 1e-3),
            "expected one-way floor 6.48 at x=10.93, got {surfaces:?}"
        );
        assert!(
            surfaces.iter().any(|y| (*y - 4.08).abs() < 1e-3),
            "expected solid floor 4.08 at x=10.93, got {surfaces:?}"
        );
        assert!(!crate::is_foothold_floor_contact(
            &gameplay.foothold_paths,
            [10.93, 6.8],
            crate::FOOTHOLD_SURFACE_TOLERANCE,
        ));
        assert!(crate::is_foothold_floor_contact(
            &gameplay.foothold_paths,
            [10.93, 6.48],
            crate::FOOTHOLD_SURFACE_TOLERANCE,
        ));
        let placements_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../content/server/placements/map.map4.json");
        let placements: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(placements_path).expect("map4 placements"))
                .expect("map4 placements json");
        let has_mob_001 = placements["placements"]
            .as_array()
            .expect("placements")
            .iter()
            .any(|p| p["id"].as_str() == Some("placement.mob_001"));
        assert!(
            !has_mob_001,
            "placement.mob_001 must remain absent until committed at a valid ground-contact point"
        );
    }

    #[test]
    fn new_platform_maps_compile_from_sidecars() {
        let authoring = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/authoring/maps");
        for name in [
            "map.map4.purgatory-map.json",
            "map.map5.purgatory-map.json",
            "map.map6.purgatory-map.json",
            "map.map7.purgatory-map.json",
            "map.map8.purgatory-map.json",
        ] {
            let path = authoring.join(name);
            let map = compile_tiled_map(&path).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert!(!map.layers.is_empty(), "{name} has no visual layers");
            assert!(map.world_bounds[2] > map.world_bounds[0], "{name}");
            assert!(map.world_bounds[3] > map.world_bounds[1], "{name}");
        }
    }

    #[test]
    fn platform_map_environments_resolve_two_parallax_layers() {
        let content_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content");
        let graphic = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Graphic");
        let compiled =
            compile_registered_map_presentations(&content_root).expect("registered maps compile");
        for raw in [50004_u32, 50005, 50006, 50007, 50008] {
            let map = compiled
                .iter()
                .find(|entry| entry.content_id.raw() == Some(raw))
                .unwrap_or_else(|| panic!("missing compiled map {raw}"));
            assert_eq!(
                map.environment.parallax_layers.len(),
                2,
                "{} should compile with far+mid parallax layers",
                map.authored_id
            );
            assert!(
                map.environment.foreground_layers.is_empty(),
                "{} should have no foreground layers",
                map.authored_id
            );
            for layer in &map.environment.parallax_layers {
                let path = graphic.join(&layer.asset_path);
                assert!(
                    path.is_file(),
                    "{} layer {} missing Graphic asset {}",
                    map.authored_id,
                    layer.id,
                    path.display()
                );
            }
        }
    }

    #[test]
    fn platform_maps_include_props_v1_with_draw_order_and_assets() {
        let authoring = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/authoring/maps");
        let graphic = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Graphic");
        let props_root = graphic.join("assets/maps/props/v1");
        let pieces: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(props_root.join("pieces.json")).expect("pieces.json"),
        )
        .expect("pieces.json parses");
        let pieces_obj = pieces.as_object().expect("pieces object");
        assert_eq!(pieces_obj.len(), 43, "v3 prop set must contain 43 pieces");
        for (key, meta) in pieces_obj {
            let file = meta
                .get("file")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| panic!("{key} missing file"));
            let png = props_root.join("png").join(file);
            assert!(
                png.is_file(),
                "missing prop png for {key}: {}",
                png.display()
            );
            let tsx = props_root.join(format!("{key}.tsx"));
            assert!(
                tsx.is_file(),
                "missing prop tsx for {key}: {}",
                tsx.display()
            );
        }

        for name in [
            "map.map4.purgatory-map.json",
            "map.map5.purgatory-map.json",
            "map.map6.purgatory-map.json",
            "map.map7.purgatory-map.json",
            "map.map8.purgatory-map.json",
        ] {
            let map = compile_tiled_map(&authoring.join(name))
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            let layer_names: Vec<&str> =
                map.layers.iter().map(|layer| layer.name.as_str()).collect();
            let behind = layer_names
                .iter()
                .position(|n| *n == "PROPS_BEHIND")
                .unwrap_or_else(|| panic!("{name}: missing PROPS_BEHIND"));
            let ground = layer_names
                .iter()
                .position(|n| *n == "GROUND_MAIN")
                .unwrap_or_else(|| panic!("{name}: missing GROUND_MAIN"));
            let front = layer_names
                .iter()
                .position(|n| *n == "PROPS_FRONT")
                .unwrap_or_else(|| panic!("{name}: missing PROPS_FRONT"));
            assert!(
                behind < ground,
                "{name}: PROPS_BEHIND must draw before GROUND_MAIN (behind terrain)"
            );
            assert!(
                front > ground,
                "{name}: PROPS_FRONT must draw after GROUND_MAIN (in front of terrain)"
            );
            assert!(
                map.layers[behind].kind == PresentationLayerKind::Object
                    && !map.layers[behind].sprites.is_empty(),
                "{name}: PROPS_BEHIND must be a non-empty object layer"
            );
            assert!(
                map.layers[front].kind == PresentationLayerKind::Object
                    && !map.layers[front].sprites.is_empty(),
                "{name}: PROPS_FRONT must be a non-empty object layer"
            );

            for asset in &map.assets {
                if !asset.source_path.contains("maps/props/v1/") {
                    continue;
                }
                let path = graphic.join(&asset.source_path);
                assert!(
                    path.is_file(),
                    "{name}: compiled prop asset missing {}",
                    path.display()
                );
                let (width, height) = image_size_from_path(&path);
                assert_eq!(
                    asset.image_size_px,
                    [width, height],
                    "{name}: asset size mismatch for {}",
                    asset.source_path
                );
            }

            // Front layer is tufts only: grass/flower strip atlases (or single-tile PNGs).
            for sprite in &map.layers[front].sprites {
                let asset = map
                    .assets
                    .iter()
                    .find(|a| a.id == sprite.asset_id)
                    .unwrap_or_else(|| panic!("{name}: missing asset {}", sprite.asset_id));
                let path = asset.source_path.replace('\\', "/");
                assert!(
                    path.contains("/grass_") || path.contains("/flower_"),
                    "{name}: PROPS_FRONT must only reference grass/flower assets, got {path}"
                );
            }

            // Portals must stay clear of props (especially front tufts).
            let map_key = name.trim_end_matches(".purgatory-map.json");
            let placements_path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../content/server/placements")
                .join(format!("{map_key}.json"));
            let placements: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(&placements_path).expect("placements"),
            )
            .expect("placements json");
            let portals: Vec<[f32; 2]> = placements["placements"]
                .as_array()
                .expect("placements array")
                .iter()
                .filter(|p| p["kind"].as_str() == Some("portal"))
                .map(|p| {
                    let pos = p["position"].as_array().expect("portal position");
                    [
                        pos[0].as_f64().unwrap() as f32,
                        pos[1].as_f64().unwrap() as f32,
                    ]
                })
                .collect();
            for (layer_idx, layer_label) in [(behind, "PROPS_BEHIND"), (front, "PROPS_FRONT")] {
                for sprite in &map.layers[layer_idx].sprites {
                    let [sx, sy] = sprite.position_world;
                    for [px, py] in &portals {
                        let clear_x = if map_key == "map.map5" && (*px - 23.4).abs() < 0.05 {
                            1.35
                        } else {
                            1.2
                        };
                        assert!(
                            (sx - px).abs() > clear_x || (sy - py).abs() > 2.5,
                            "{name}: {layer_label} sprite at ({sx:.2},{sy:.2}) collides with portal ({px:.2},{py:.2})"
                        );
                    }
                }
            }
            if map_key == "map.map5" {
                for (layer_idx, layer_label) in [(behind, "PROPS_BEHIND"), (front, "PROPS_FRONT")] {
                    for sprite in &map.layers[layer_idx].sprites {
                        let [sx, sy] = sprite.position_world;
                        assert!(
                            !((22.3..=24.5).contains(&sx) && sy >= 8.0),
                            "{name}: {layer_label} sprite at ({sx:.2},{sy:.2}) inside 50005 upper clear band"
                        );
                    }
                }
            }
        }
    }

    fn image_size_from_path(path: &Path) -> (u32, u32) {
        // PNG IHDR is at a fixed offset for standard PNGs authored here.
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert!(bytes.len() >= 24, "{} too small", path.display());
        assert_eq!(
            &bytes[0..8],
            b"\x89PNG\r\n\x1a\n",
            "{} not PNG",
            path.display()
        );
        let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
        let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
        (width, height)
    }

    #[test]
    fn real_fixture_compiles_to_valid_nonempty_visual_map() {
        let path = fixture_sidecar();
        let source = load_map_authoring(&path).expect("fixture sidecar loads");
        let map = compile_tiled_map(&path).expect("fixture compiles");

        assert_eq!(map.schema_version, MAP_PRESENTATION_SCHEMA_VERSION);
        assert_eq!(map.map_authored, source.id);
        assert!(map.visual_extent_px[0] > 0);
        assert!(map.visual_extent_px[1] > 0);
        assert!(map.pixels_per_world_unit.is_finite());
        assert!(map.pixels_per_world_unit > 0.0);
        assert!(map.world_bounds.iter().all(|value| value.is_finite()));
        assert!(map.world_bounds[2] > map.world_bounds[0]);
        assert!(map.world_bounds[3] > map.world_bounds[1]);
        assert!(!map.layers.is_empty());

        let expected_width = map.visual_extent_px[0] as f32 / map.pixels_per_world_unit;
        let expected_height = map.visual_extent_px[1] as f32 / map.pixels_per_world_unit;
        assert!((map.world_bounds[2] - expected_width).abs() < 1e-5);
        assert!((map.world_bounds[3] - expected_height).abs() < 1e-5);
    }

    #[test]
    fn world_conversion_is_map_local_y_up_and_free_position_is_not_snapped() {
        let compiler = Compiler {
            tmx_path: Path::new("synthetic.tmx"),
            graphic_root: Path::new("."),
            map_height_px: 1000.0,
            ppu: 100.0,
            assets: BTreeMap::new(),
        };
        let sprite = compiler
            .sprite(
                "graphic.synthetic".to_owned(),
                [0, 0, 40, 20],
                [123.0, 456.0],
                [40.0, 20.0],
                true,
                1.0,
                TileTransform::default(),
                0,
            )
            .unwrap();

        assert_eq!(sprite.size_world, [0.4, 0.2]);
        assert!((sprite.position_world[0] - 1.43).abs() < 1e-5);
        assert!((sprite.position_world[1] - 5.34).abs() < 1e-5);
    }

    #[test]
    fn compiled_sprite_asset_refs_and_source_rects_are_valid() {
        let map = compile_tiled_map(&fixture_sidecar()).unwrap();

        for layer in &map.layers {
            for sprite in &layer.sprites {
                let asset = map
                    .assets
                    .iter()
                    .find(|asset| asset.id == sprite.asset_id)
                    .expect("every sprite asset id resolves");
                let [x, y, width, height] = sprite.source_rect_px;
                assert!(width > 0);
                assert!(height > 0);
                assert!(x.saturating_add(width) <= asset.image_size_px[0]);
                assert!(y.saturating_add(height) <= asset.image_size_px[1]);
                assert!(sprite.position_world.iter().all(|value| value.is_finite()));
                assert!(
                    sprite
                        .size_world
                        .iter()
                        .all(|value| value.is_finite() && *value > 0.0)
                );
            }
        }
    }

    #[test]
    fn ppu_changes_world_extent_without_changing_tmx_extent() {
        let path = fixture_sidecar();
        let source = load_map_authoring(&path).unwrap();
        let baseline =
            compile_tiled_map_with_ppu(&path, &source, source.pixels_per_world_unit).unwrap();
        let preview_ppu = source.pixels_per_world_unit * 0.5;
        let scaled = compile_tiled_map_with_ppu(&path, &source, preview_ppu).unwrap();

        assert_eq!(scaled.visual_extent_px, baseline.visual_extent_px);
        assert!((scaled.world_bounds[2] - baseline.world_bounds[2] * 2.0).abs() < 1e-5);
        assert!((scaled.world_bounds[3] - baseline.world_bounds[3] * 2.0).abs() < 1e-5);
    }

    #[test]
    fn canonical_serialization_roundtrips_and_is_byte_stable() {
        let map = compile_tiled_map(&fixture_sidecar()).unwrap();
        let first = serialize_map_pretty(&map).unwrap();
        let decoded: MapPresentation = serde_json::from_slice(&first).unwrap();
        assert_eq!(decoded, map);
        assert_eq!(first, serialize_map_pretty(&decoded).unwrap());
        assert_eq!(
            first,
            serialize_map_pretty(&compile_tiled_map(&fixture_sidecar()).unwrap()).unwrap()
        );
    }

    #[test]
    fn orthogonal_flip_flags_are_canonical_not_raw_gids() {
        let transform = TileTransform {
            flip_horizontal: true,
            flip_vertical: true,
            flip_diagonal: true,
        };
        let json = serde_json::to_string(&transform).unwrap();
        assert_eq!(
            json,
            r#"{"flip_horizontal":true,"flip_vertical":true,"flip_diagonal":true}"#
        );
    }

    #[test]
    fn anchors_cover_tiled_orthogonal_tile_object_alignment() {
        assert_eq!(
            object_anchor_top_left(ObjectAlignment::BottomLeft, [12.0, 8.0]),
            [0.0, -8.0]
        );
        assert_eq!(
            object_anchor_top_left(ObjectAlignment::Center, [12.0, 8.0]),
            [-6.0, -4.0]
        );
        assert_eq!(
            object_anchor_top_left(ObjectAlignment::TopRight, [12.0, 8.0]),
            [-12.0, 0.0]
        );
    }

    /// Issue #169 maps-only fix: platform maps must not author vertical Solid
    /// corner connectors, and every OneWay must have a surface within jump
    /// reach (~1.68 wu; lock at 1.60) directly below across its span.
    #[test]
    fn platform_maps_4_through_8_have_no_vertical_solid_corners_and_oneway_clearances() {
        const MAX_ONEWAY_CLEARANCE: f32 = 1.60;
        const PLAYER_HALF_Y: f32 = 0.6;
        let authoring = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/authoring/maps");
        for name in [
            "map.map4.gameplay.json",
            "map.map5.gameplay.json",
            "map.map6.gameplay.json",
            "map.map7.gameplay.json",
            "map.map8.gameplay.json",
        ] {
            let path = authoring.join(name);
            let gameplay: crate::MapGameplayAuthoring =
                serde_json::from_str(&fs::read_to_string(&path).unwrap_or_else(|e| {
                    panic!("{name}: read failed: {e}");
                }))
                .unwrap_or_else(|e| panic!("{name}: parse failed: {e}"));
            assert!(
                !gameplay.foothold_paths.is_empty(),
                "{name}: expected authored FOOTNOTE paths"
            );

            let mut ids = std::collections::HashSet::new();
            for foothold in &gameplay.foothold_paths {
                assert!(
                    ids.insert(foothold.id.as_str()),
                    "{name}: duplicate foothold id {}",
                    foothold.id
                );
                assert!(
                    foothold.points.len() >= 2,
                    "{name}: {} needs ≥2 points",
                    foothold.id
                );
                if foothold.kind == crate::FootholdKind::Solid {
                    assert!(
                        !foothold.drop_through,
                        "{name}: Solid {} must not be drop-through",
                        foothold.id
                    );
                }
                for pair in foothold.points.windows(2) {
                    assert_ne!(
                        pair[0], pair[1],
                        "{name}: {} has a zero-length segment",
                        foothold.id
                    );
                    let vertical = (pair[0][0] - pair[1][0]).abs() <= f32::EPSILON
                        && (pair[0][1] - pair[1][1]).abs() > f32::EPSILON;
                    assert!(
                        !(foothold.kind == crate::FootholdKind::Solid && vertical),
                        "{name}: Solid {} has a vertical corner connector {:?}→{:?} (Issue #169)",
                        foothold.id,
                        pair[0],
                        pair[1]
                    );
                }
            }

            let default = gameplay
                .spawn_points
                .iter()
                .find(|spawn| spawn.id == "default")
                .unwrap_or_else(|| panic!("{name}: missing default spawn"));
            let feet = [default.position[0], default.position[1] - PLAYER_HALF_Y];
            assert!(
                crate::is_foothold_floor_contact(
                    &gameplay.foothold_paths,
                    feet,
                    crate::FOOTHOLD_SURFACE_TOLERANCE,
                ),
                "{name}: default spawn feet {feet:?} must sit on a FOOTNOTE surface"
            );

            for foothold in &gameplay.foothold_paths {
                if foothold.kind != crate::FootholdKind::OneWay {
                    continue;
                }
                let y = foothold.points[0][1];
                let x0 = foothold
                    .points
                    .iter()
                    .map(|p| p[0])
                    .fold(f32::INFINITY, f32::min);
                let x1 = foothold
                    .points
                    .iter()
                    .map(|p| p[0])
                    .fold(f32::NEG_INFINITY, f32::max);
                for x in [x0, (x0 + x1) * 0.5, x1] {
                    let below: Vec<f32> =
                        crate::foothold_surface_ys_at(&gameplay.foothold_paths, x)
                            .into_iter()
                            .filter(|surface| *surface < y - 1e-4)
                            .collect();
                    assert!(
                        !below.is_empty(),
                        "{name}: {} at x={x} y={y} has no surface below",
                        foothold.id
                    );
                    let gap = y - below.into_iter().fold(f32::NEG_INFINITY, f32::max);
                    assert!(
                        gap <= MAX_ONEWAY_CLEARANCE + 1e-3,
                        "{name}: {} clearance {gap} at x={x} exceeds {MAX_ONEWAY_CLEARANCE}",
                        foothold.id
                    );
                }
            }
        }
    }
}
