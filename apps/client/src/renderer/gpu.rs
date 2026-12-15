//! Phase-2 primitive renderer built directly on wgpu.

use std::sync::Arc;
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use winit::window::Window;

use crate::asset_runtime::SpriteResource;
use crate::display::{
    RenderScale, SurfaceResizeAction, WorldTargetAction, classify_framebuffer_resize,
    classify_world_target_resize, internal_render_size,
};

use super::camera::{
    Camera, FOOTNOTE_LOGICAL_HEIGHT, PixelViewport, constrained_pixel_viewport, is_usable_surface,
};
#[cfg(feature = "dev-diagnostics")]
use super::rf_diag::{
    RfAbPanel, RfAbSlot, rf_ab_camera, rf_ab_layout, rf_ab_panel_source, rf_ab_scene_quads,
};

const SHADER: &str = include_str!("shaders/primitive.wgsl");
const BLIT_SHADER: &str = include_str!("shaders/blit.wgsl");
/// Offscreen world target. Independent of swapchain format so it is always
/// sampleable. Blit converts to the surface format.
const WORLD_TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// Coverage samples for [`WorldMsaa::X4`]. Thin skeleton/placeholder quads stay
/// in world units; MSAA approximates pixel coverage at whatever internal
/// resolution Render Scale selected, then the resolve is linearly blitted.
const WORLD_MSAA_X4: u32 = 4;

/// World-pass coverage samples. Production default is 4× when the offscreen
/// format supports it. 1× (`Off`) is compatibility / diagnostic fallback only.
/// Does not change camera FOV or gameplay visibility.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WorldMsaa {
    Off,
    #[default]
    X4,
}

impl WorldMsaa {
    pub const ALL: [Self; 2] = [Self::Off, Self::X4];

    #[must_use]
    pub const fn sample_count(self) -> u32 {
        match self {
            Self::Off => 1,
            Self::X4 => WORLD_MSAA_X4,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::X4 => "4×",
        }
    }
}

/// True when `Rgba8UnormSrgb` can be a 4× render target that resolves.
#[must_use]
pub fn world_format_supports_4x_msaa(flags: wgpu::TextureFormatFeatureFlags) -> bool {
    flags.sample_count_supported(WORLD_MSAA_X4)
        && flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE)
}
const LETTERBOX_CLEAR: wgpu::Color = wgpu::Color {
    r: 0.047,
    g: 0.063,
    b: 0.125,
    a: 1.0,
};

const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 4] = [
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x2,
        offset: 0,
        shader_location: 0,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 8,
        shader_location: 1,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x2,
        offset: 24,
        shader_location: 2,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32,
        offset: 32,
        shader_location: 3,
    },
];
const DUMMY_UVS: [[f32; 2]; 4] = [[0.0, 0.0]; 4];
/// Hard cap on world quads uploaded this frame. Excess is truncated.
pub const MAX_QUADS: usize = 192;
/// Gameplay mesh budget for Development Master V1.
///
/// One body is 1608 vertices and 5580 indices. Ten bodies fit with the world
/// quad budget inside the `u16` index space. Each character is one group and
/// is skipped whole when the remainder cannot hold it. The cap is this
/// production admission limit. It is not a benchmark target, and a run that
/// skips groups is not a full-character render.
pub const MAX_MESH_VERTICES: usize = 10 * 1608;
/// Triangle-list indices for those bodies, not quad indices.
pub const MAX_MESH_INDICES: usize = 10 * 5580;
pub(crate) const WORLD_VERTEX_CAPACITY: usize = MAX_QUADS * 4 + MAX_MESH_VERTICES;
pub(crate) const WORLD_INDEX_CAPACITY: usize = MAX_QUADS * 6 + MAX_MESH_INDICES;

/// Renderer/client identity for a texture used by a world sprite.
///
/// This is deliberately separate from content, visual, filesystem, and
/// gameplay identities.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpriteTextureId(u32);

impl SpriteTextureId {
    #[cfg(test)]
    pub const HEADWEAR: Self = Self(1);

    pub(crate) const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    pub(crate) const fn raw(self) -> u32 {
        self.0
    }
}

/// Colored rectangle (or triangle) in world units. Presentation only.
///
/// Axis-aligned callers use [`DrawQuad::rect`] / [`DrawQuad::triangle`].
/// Oriented cutouts use [`DrawQuad::oriented`]; convex four-corner solids use
/// [`DrawQuad::convex`]. Textured sprites use [`DrawQuad::textured_sprite`].
/// The GPU still uploads the same world-space vertices. This type does not
/// know about bones or slots.
#[derive(Clone, Copy, Debug)]
pub struct DrawQuad {
    pub center: [f32; 2],
    pub size: [f32; 2],
    pub color: [f32; 4],
    /// When true, vertices form an upward triangle instead of an AABB.
    pub triangle: bool,
    uvs: [[f32; 2]; 4],
    sprite_texture: Option<SpriteTextureId>,
    layout: QuadLayout,
}

#[derive(Clone, Copy, Debug)]
enum QuadLayout {
    AxisAligned,
    Oriented {
        pivot: [f32; 2],
        local_center: [f32; 2],
        rotation: f32,
    },
    Convex {
        pivot: [f32; 2],
        rotation: f32,
        local_corners: [[f32; 2]; 4],
    },
}

impl DrawQuad {
    #[must_use]
    pub const fn rect(center: [f32; 2], size: [f32; 2], color: [f32; 4]) -> Self {
        Self {
            center,
            size,
            color,
            triangle: false,
            uvs: DUMMY_UVS,
            sprite_texture: None,
            layout: QuadLayout::AxisAligned,
        }
    }

    #[must_use]
    pub const fn triangle(center: [f32; 2], size: [f32; 2], color: [f32; 4]) -> Self {
        Self {
            center,
            size,
            color,
            triangle: true,
            uvs: DUMMY_UVS,
            sprite_texture: None,
            layout: QuadLayout::AxisAligned,
        }
    }

    /// Solid rectangle. Corners: `world = pivot + R(rotation) × local_corner`,
    /// where each local corner is `local_center ± half size`.
    #[must_use]
    pub fn oriented(
        pivot: [f32; 2],
        size: [f32; 2],
        local_center: [f32; 2],
        rotation: f32,
        color: [f32; 4],
    ) -> Self {
        let (sin, cos) = rotation.sin_cos();
        let visual = rotate_local(local_center, sin, cos);
        Self {
            center: [pivot[0] + visual[0], pivot[1] + visual[1]],
            size,
            color,
            triangle: false,
            uvs: DUMMY_UVS,
            sprite_texture: None,
            layout: QuadLayout::Oriented {
                pivot,
                local_center,
                rotation,
            },
        }
    }

    /// Solid convex quad from four local-space corners.
    ///
    /// `world = pivot + R(rotation) × local_corner`. Winding must match
    /// [`oriented`]: bottom-left, bottom-right, top-right, top-left (CCW).
    /// Not a general polygon API; callers supply a convex four-corner solid.
    #[must_use]
    pub fn convex(
        pivot: [f32; 2],
        local_corners: [[f32; 2]; 4],
        rotation: f32,
        color: [f32; 4],
    ) -> Self {
        let (sin, cos) = rotation.sin_cos();
        let centroid = [
            (local_corners[0][0] + local_corners[1][0] + local_corners[2][0] + local_corners[3][0])
                * 0.25,
            (local_corners[0][1] + local_corners[1][1] + local_corners[2][1] + local_corners[3][1])
                * 0.25,
        ];
        let visual = rotate_local(centroid, sin, cos);
        let min_x = local_corners
            .iter()
            .map(|p| p[0])
            .fold(f32::INFINITY, f32::min);
        let max_x = local_corners
            .iter()
            .map(|p| p[0])
            .fold(f32::NEG_INFINITY, f32::max);
        let min_y = local_corners
            .iter()
            .map(|p| p[1])
            .fold(f32::INFINITY, f32::min);
        let max_y = local_corners
            .iter()
            .map(|p| p[1])
            .fold(f32::NEG_INFINITY, f32::max);
        Self {
            center: [pivot[0] + visual[0], pivot[1] + visual[1]],
            size: [max_x - min_x, max_y - min_y],
            color,
            triangle: false,
            uvs: DUMMY_UVS,
            sprite_texture: None,
            layout: QuadLayout::Convex {
                pivot,
                rotation,
                local_corners,
            },
        }
    }

    /// Textured convex sprite. Same world corners as [`Self::convex`].
    /// UVs follow GPU winding (bottom-left, bottom-right, top-right, top-left).
    #[must_use]
    pub fn textured_sprite(
        sprite_texture: SpriteTextureId,
        pivot: [f32; 2],
        local_corners: [[f32; 2]; 4],
        uvs: [[f32; 2]; 4],
        rotation: f32,
    ) -> Self {
        let mut quad = Self::convex(pivot, local_corners, rotation, [1.0, 1.0, 1.0, 1.0]);
        quad.uvs = uvs;
        quad.sprite_texture = Some(sprite_texture);
        quad
    }

    /// Mirror presentation geometry around a world-space vertical origin.
    #[must_use]
    pub fn mirror_x_about(self, root: [f32; 2]) -> Self {
        match self.layout {
            QuadLayout::AxisAligned => Self {
                center: [root[0] * 2.0 - self.center[0], self.center[1]],
                ..self
            },
            QuadLayout::Oriented {
                pivot,
                local_center,
                rotation,
            } => Self::oriented(
                [root[0] * 2.0 - pivot[0], pivot[1]],
                self.size,
                [-local_center[0], local_center[1]],
                -rotation,
                self.color,
            ),
            QuadLayout::Convex {
                pivot,
                rotation,
                local_corners,
            } => {
                let mirror = |corner: [f32; 2]| [-corner[0], corner[1]];
                Self::textured_or_solid_convex(
                    [root[0] * 2.0 - pivot[0], pivot[1]],
                    [
                        mirror(local_corners[1]),
                        mirror(local_corners[0]),
                        mirror(local_corners[3]),
                        mirror(local_corners[2]),
                    ],
                    -rotation,
                    self.color,
                    self.sprite_texture,
                    [self.uvs[1], self.uvs[0], self.uvs[3], self.uvs[2]],
                )
            }
        }
    }

    fn textured_or_solid_convex(
        pivot: [f32; 2],
        local_corners: [[f32; 2]; 4],
        rotation: f32,
        color: [f32; 4],
        sprite_texture: Option<SpriteTextureId>,
        uvs: [[f32; 2]; 4],
    ) -> Self {
        let mut quad = Self::convex(pivot, local_corners, rotation, color);
        quad.sprite_texture = sprite_texture;
        quad.uvs = uvs;
        quad
    }

    #[must_use]
    pub const fn is_textured(self) -> bool {
        self.sprite_texture.is_some()
    }

    #[must_use]
    pub const fn sprite_texture_id(self) -> Option<SpriteTextureId> {
        self.sprite_texture
    }

    #[must_use]
    #[cfg_attr(not(test), allow(dead_code))]
    pub const fn uvs(self) -> [[f32; 2]; 4] {
        self.uvs
    }

    /// World-space corners in the same winding as the GPU vertex expand.
    /// Textured quads use this order for UVs as well.
    #[must_use]
    pub fn world_corners(self) -> [[f32; 2]; 4] {
        match self.layout {
            QuadLayout::AxisAligned => axis_aligned_corners(self),
            QuadLayout::Oriented {
                pivot,
                local_center,
                rotation,
            } => oriented_corners(pivot, self.size, local_center, rotation),
            QuadLayout::Convex {
                pivot,
                rotation,
                local_corners,
            } => convex_corners(pivot, local_corners, rotation),
        }
    }
}

/// Already-deformed textured triangle list. The renderer does not see bones.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshVertex {
    pub position: [f32; 2],
    pub color: [f32; 4],
    pub uv: [f32; 2],
}

#[derive(Clone, Debug)]
pub struct MeshSplice {
    /// Insert the mesh before this quad in the same frame's quad slice.
    pub before_quad: usize,
    pub texture: SpriteTextureId,
    pub vertices: Vec<MeshVertex>,
    pub indices: Vec<u16>,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Vertex {
    position: [f32; 2],
    color: [f32; 4],
    uv: [f32; 2],
    textured: f32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DrawRun {
    texture: Option<SpriteTextureId>,
    first_index: u32,
    index_count: u32,
}

fn build_draw_runs(world_quads: &[DrawQuad]) -> Vec<DrawRun> {
    let mut runs: Vec<DrawRun> = Vec::new();
    let count = world_quads.len().min(MAX_QUADS);
    for (quad_index, quad) in world_quads.iter().take(count).enumerate() {
        let texture = quad.sprite_texture_id();
        if let Some(run) = runs.last_mut()
            && run.texture == texture
        {
            run.index_count += 6;
        } else {
            runs.push(DrawRun {
                texture,
                first_index: (quad_index * 6) as u32,
                index_count: 6,
            });
        }
    }
    runs
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum IndexWrite {
    KeepQuadPattern,
    RestoreQuadPattern,
    WriteDynamic,
}

#[must_use]
pub(crate) fn index_write(quad_pattern_resident: bool, dynamic_mesh: bool) -> IndexWrite {
    if dynamic_mesh {
        IndexWrite::WriteDynamic
    } else if quad_pattern_resident {
        IndexWrite::KeepQuadPattern
    } else {
        IndexWrite::RestoreQuadPattern
    }
}

#[must_use]
pub(crate) fn quad_index_pattern() -> Vec<u16> {
    let mut indices = Vec::with_capacity(MAX_QUADS * 6);
    for quad in 0..MAX_QUADS {
        let base = (quad * 4) as u16;
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    indices
}

struct PackedWorld {
    vertices: Vec<Vertex>,
    indices: Vec<u16>,
    runs: Vec<DrawRun>,
    dynamic_mesh: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    mesh_skipped: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    groups_requested: u32,
    #[cfg_attr(not(test), allow(dead_code))]
    groups_drawn: u32,
    slices_skipped: u32,
}

fn mesh_well_formed(mesh: &MeshSplice, quad_count: usize) -> bool {
    let verts = mesh.vertices.len();
    let index_count = mesh.indices.len();
    verts > 0
        && index_count > 0
        && index_count.is_multiple_of(3)
        && mesh.before_quad <= quad_count
        && mesh.indices.iter().all(|index| usize::from(*index) < verts)
}

fn group_fits(
    group: &[MeshSplice],
    quad_count: usize,
    used_vertices: usize,
    used_indices: usize,
) -> bool {
    if group.is_empty() {
        return false;
    }
    let mut add_vertices = 0usize;
    let mut add_indices = 0usize;
    for mesh in group {
        if !mesh_well_formed(mesh, quad_count) {
            return false;
        }
        add_vertices += mesh.vertices.len();
        add_indices += mesh.indices.len();
    }
    let vertices = used_vertices + add_vertices;
    let indices = used_indices + add_indices;
    vertices <= MAX_MESH_VERTICES
        && indices <= MAX_MESH_INDICES
        && quad_count * 4 + vertices <= WORLD_VERTEX_CAPACITY
        && quad_count * 6 + indices <= WORLD_INDEX_CAPACITY
        && quad_count * 4 + vertices <= usize::from(u16::MAX)
}

/// Admit character groups in order. A group is one character's slices.
/// The group is skipped whole when any slice is invalid or the remainder
/// of the shared budget cannot hold every slice.
fn pack_groups(quads: &[DrawQuad], groups: &[&[MeshSplice]]) -> PackedWorld {
    let quad_count = quads.len().min(MAX_QUADS);
    let mut admitted: Vec<&MeshSplice> = Vec::new();
    let mut used_vertices = 0usize;
    let mut used_indices = 0usize;
    let mut groups_drawn = 0u32;
    let mut slices_skipped = 0u32;
    let groups_requested = groups.iter().filter(|group| !group.is_empty()).count() as u32;
    for group in groups {
        if group.is_empty() {
            continue;
        }
        if group_fits(group, quad_count, used_vertices, used_indices) {
            for mesh in *group {
                used_vertices += mesh.vertices.len();
                used_indices += mesh.indices.len();
                admitted.push(mesh);
            }
            groups_drawn += 1;
        } else {
            slices_skipped += group.len() as u32;
        }
    }
    if admitted.is_empty() {
        return PackedWorld {
            vertices: quads
                .iter()
                .take(quad_count)
                .flat_map(|quad| quad_vertices(*quad))
                .collect(),
            indices: quad_index_pattern(),
            runs: build_draw_runs(quads),
            dynamic_mesh: false,
            mesh_skipped: slices_skipped > 0,
            groups_requested,
            groups_drawn,
            slices_skipped,
        };
    }
    admitted.sort_by_key(|mesh| mesh.before_quad);
    let mut vertices = Vec::with_capacity(quad_count * 4 + used_vertices);
    let mut indices = Vec::with_capacity(quad_count * 6 + used_indices);
    let mut runs = Vec::new();
    let mut cursor = 0u32;
    let mut quad_cursor = 0usize;
    for mesh in &admitted {
        let before = mesh.before_quad.min(quad_count);
        if before > quad_cursor {
            let start = vertices.len();
            for quad in quads.iter().take(before).skip(quad_cursor) {
                vertices.extend_from_slice(&quad_vertices(*quad));
            }
            for quad in 0..(before - quad_cursor) {
                push_quad_indices(&mut indices, start + quad * 4);
            }
            push_quad_runs(&mut runs, &quads[quad_cursor..before], &mut cursor);
            quad_cursor = before;
        }
        let mesh_base = vertices.len();
        for vertex in &mesh.vertices {
            vertices.push(Vertex {
                position: vertex.position,
                color: vertex.color,
                uv: vertex.uv,
                textured: 1.0,
            });
        }
        for index in &mesh.indices {
            indices.push(mesh_base as u16 + index);
        }
        push_run(
            &mut runs,
            Some(mesh.texture),
            &mut cursor,
            mesh.indices.len() as u32,
        );
    }
    if quad_cursor < quad_count {
        let start = vertices.len();
        for quad in quads.iter().take(quad_count).skip(quad_cursor) {
            vertices.extend_from_slice(&quad_vertices(*quad));
        }
        for quad in 0..(quad_count - quad_cursor) {
            push_quad_indices(&mut indices, start + quad * 4);
        }
        push_quad_runs(&mut runs, &quads[quad_cursor..quad_count], &mut cursor);
    }
    PackedWorld {
        vertices,
        indices,
        runs,
        dynamic_mesh: true,
        mesh_skipped: slices_skipped > 0,
        groups_requested,
        groups_drawn,
        slices_skipped,
    }
}

#[cfg(test)]
fn pack_world(quads: &[DrawQuad], mesh: Option<&MeshSplice>) -> PackedWorld {
    match mesh {
        Some(mesh) => pack_groups(quads, &[std::slice::from_ref(mesh)]),
        None => pack_groups(quads, &[]),
    }
}

fn elapsed_us(started: Instant) -> u32 {
    u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX)
}

/// CPU cost of packing one world submission. This is not GPU execution time.
/// Timestamp queries are not enabled on this renderer.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct WorldPackStats {
    pub vertices: usize,
    pub indices: usize,
    pub mesh_skipped: bool,
    pub dynamic_mesh: bool,
    pub pack_us: u32,
}

#[cfg(test)]
pub(crate) fn pack_world_stats(quads: &[DrawQuad], mesh: Option<&MeshSplice>) -> WorldPackStats {
    let started = Instant::now();
    let packed = pack_world(quads, mesh);
    WorldPackStats {
        vertices: packed.vertices.len(),
        indices: packed.indices.len(),
        mesh_skipped: packed.mesh_skipped,
        dynamic_mesh: packed.dynamic_mesh,
        pack_us: elapsed_us(started).max(1),
    }
}

fn push_quad_indices(indices: &mut Vec<u16>, base: usize) {
    let base = base as u16;
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

fn push_quad_runs(runs: &mut Vec<DrawRun>, quads: &[DrawQuad], cursor: &mut u32) {
    for quad in quads {
        push_run(runs, quad.sprite_texture_id(), cursor, 6);
    }
}

fn push_run(
    runs: &mut Vec<DrawRun>,
    texture: Option<SpriteTextureId>,
    cursor: &mut u32,
    count: u32,
) {
    if count == 0 {
        return;
    }
    if let Some(run) = runs.last_mut()
        && run.texture == texture
    {
        run.index_count += count;
    } else {
        runs.push(DrawRun {
            texture,
            first_index: *cursor,
            index_count: count,
        });
    }
    *cursor += count;
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct CameraUniform {
    view_proj: [[f32; 4]; 4],
}

/// How a frame attempt should be handled by the application loop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameStatus {
    Drawn,
    Skipped,
    NeedsReconfigure,
    DeviceLost,
}

/// GPU handles for a post-world overlay pass. No egui types.
pub struct OverlayPass<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub encoder: &'a mut wgpu::CommandEncoder,
    pub view: &'a wgpu::TextureView,
    pub width: u32,
    pub height: u32,
}

/// Offscreen world color target + blit bind group. Recreated when the applied
/// internal size or sample count changes.
struct WorldTarget {
    _msaa_texture: Option<wgpu::Texture>,
    /// Kept for test readback of the resolved world image.
    #[cfg_attr(not(test), allow(dead_code))]
    color_texture: wgpu::Texture,
    msaa_view: Option<wgpu::TextureView>,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    #[cfg_attr(not(feature = "dev-diagnostics"), allow(dead_code))]
    bind_group_nearest: wgpu::BindGroup,
    size: (u32, u32),
    sample_count: u32,
}

#[derive(Clone, Copy)]
struct BlitSamplers<'a> {
    linear: &'a wgpu::Sampler,
    nearest: &'a wgpu::Sampler,
}

#[cfg(feature = "dev-diagnostics")]
struct RfAbGpu {
    _camera_buffer: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    target_1x: WorldTarget,
    target_4x: WorldTarget,
    target_200: WorldTarget,
    target_400: WorldTarget,
}

/// Client-only wgpu renderer. Not a reusable engine layer.
pub struct Renderer {
    text: super::text::TextRenderer,
    ui: super::ui::UiRenderer,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline_1x: wgpu::RenderPipeline,
    pipeline_4x: Option<wgpu::RenderPipeline>,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    quad_indices_resident: bool,
    mesh_overflow_skips: u64,
    last_submit_us: u32,
    draw_runs: Vec<DrawRun>,
    camera_buffer: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    camera: Camera,
    blit_pipeline: wgpu::RenderPipeline,
    blit_bind_group_layout: wgpu::BindGroupLayout,
    blit_sampler: wgpu::Sampler,
    blit_sampler_nearest: wgpu::Sampler,
    #[cfg(feature = "dev-diagnostics")]
    camera_bind_group_layout: wgpu::BindGroupLayout,
    sprite_textures: Vec<SpriteTextureGpu>,
    world_target: Option<WorldTarget>,
    world_msaa: WorldMsaa,
    msaa_4x_supported: bool,
    render_scale: RenderScale,
    max_texture_dimension_2d: u32,
    internal_clamped: bool,
    adapter_name: String,
    backend: wgpu::Backend,
    frames_drawn: u64,
    #[cfg(feature = "dev-diagnostics")]
    rf_ab: Option<RfAbGpu>,
    #[cfg(feature = "dev-diagnostics")]
    rf_ab_elapsed: Option<f32>,
}

impl Renderer {
    pub fn new(window: Arc<Window>, resources: &[SpriteResource]) -> Result<Self, String> {
        let mut instance_desc = wgpu::InstanceDescriptor::new_without_display_handle();
        instance_desc.backends = wgpu::Backends::PRIMARY;
        let instance = wgpu::Instance::new(instance_desc);

        let surface = instance
            .create_surface(window.clone())
            .map_err(|err| format!("create surface: {err}"))?;

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .map_err(|err| format!("request adapter: {err}"))?;

        let info = adapter.get_info();
        let device_desc = wgpu::DeviceDescriptor {
            label: Some("purgatory-client-device"),
            ..Default::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&device_desc))
            .map_err(|err| format!("request device: {err}"))?;

        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let mut config = surface
            .get_default_config(&adapter, width, height)
            .ok_or_else(|| "adapter does not support the window surface".to_string())?;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("purgatory-primitive-shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });

        let camera_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("purgatory-camera-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });
        let sprite_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("purgatory-sprite-bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("purgatory-primitive-layout"),
            bind_group_layouts: &[
                Some(&camera_bind_group_layout),
                Some(&sprite_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &VERTEX_ATTRIBUTES,
        };

        let pipeline_1x = create_primitive_pipeline(
            &device,
            &shader,
            &pipeline_layout,
            vertex_layout.clone(),
            1,
            "purgatory-primitive-pipeline-1x",
        );
        let format_flags = adapter
            .get_texture_format_features(WORLD_TARGET_FORMAT)
            .flags;
        let msaa_4x_supported = world_format_supports_4x_msaa(format_flags);
        let pipeline_4x = if msaa_4x_supported {
            Some(create_primitive_pipeline(
                &device,
                &shader,
                &pipeline_layout,
                vertex_layout,
                WORLD_MSAA_X4,
                "purgatory-primitive-pipeline-4x",
            ))
        } else {
            None
        };
        let world_msaa = if msaa_4x_supported {
            WorldMsaa::X4
        } else {
            WorldMsaa::Off
        };

        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("purgatory-vertices"),
            size: (WORLD_VERTEX_CAPACITY * std::mem::size_of::<Vertex>()) as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let indices = quad_index_pattern();
        let index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("purgatory-indices"),
            size: (WORLD_INDEX_CAPACITY * std::mem::size_of::<u16>()) as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&index_buffer, 0, bytemuck::cast_slice(&indices));

        let camera = Camera::from_physical_pixels_with_height(
            width,
            height,
            FOOTNOTE_LOGICAL_HEIGHT,
            [0.0, 0.0],
        )
        .unwrap_or_else(Camera::footnote_test_dev);
        let camera_uniform = CameraUniform::from_camera(&camera);
        let camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("purgatory-camera"),
            size: std::mem::size_of::<CameraUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&camera_buffer, 0, bytemuck::bytes_of(&camera_uniform));

        let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("purgatory-camera-bg"),
            layout: &camera_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });
        let mut sprite_textures = Vec::with_capacity(resources.len());
        for resource in resources {
            sprite_textures.push(create_sprite_texture(
                &device,
                &queue,
                &sprite_bind_group_layout,
                resource.id,
                &format!("purgatory-sprite-{}", resource.id.raw()),
                &resource.image,
            )?);
        }

        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("purgatory-world-blit-shader"),
            source: wgpu::ShaderSource::Wgsl(BLIT_SHADER.into()),
        });
        let blit_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("purgatory-world-blit-bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
        let blit_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("purgatory-world-blit-layout"),
            bind_group_layouts: &[Some(&blit_bind_group_layout)],
            immediate_size: 0,
        });
        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("purgatory-world-blit-pipeline"),
            layout: Some(&blit_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &blit_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &blit_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let blit_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("purgatory-world-blit-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let blit_sampler_nearest = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("purgatory-world-blit-nearest"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let blit_samplers = BlitSamplers {
            linear: &blit_sampler,
            nearest: &blit_sampler_nearest,
        };
        let max_texture_dimension_2d = device.limits().max_texture_dimension_2d;
        let render_scale = RenderScale::DEFAULT;
        let (world_target, internal_clamped) = match constrained_pixel_viewport(width, height)
            .and_then(|vp| {
                internal_render_size(vp.width, vp.height, render_scale, max_texture_dimension_2d)
            }) {
            Some(size) => (
                Some(create_world_target(
                    &device,
                    &blit_bind_group_layout,
                    blit_samplers,
                    size.width,
                    size.height,
                    world_msaa.sample_count(),
                )),
                size.clamped,
            ),
            None => (None, false),
        };

        println!(
            "PURGATORY renderer initialized adapter='{}' backend={:?} device_type={:?} format={:?} size={}x{} world_msaa={} 4x_supported={}",
            info.name,
            info.backend,
            info.device_type,
            config.format,
            width,
            height,
            world_msaa.as_str(),
            msaa_4x_supported
        );

        let text = super::text::TextRenderer::new(&device, &queue, config.format);
        let ui = super::ui::UiRenderer::new(&device, config.format, &sprite_bind_group_layout);
        Ok(Self {
            text,
            ui,
            surface,
            device,
            queue,
            config,
            pipeline_1x,
            pipeline_4x,
            vertex_buffer,
            index_buffer,
            quad_indices_resident: true,
            mesh_overflow_skips: 0,
            last_submit_us: 0,
            draw_runs: Vec::new(),
            camera_buffer,
            camera_bind_group,
            camera,
            blit_pipeline,
            blit_bind_group_layout,
            blit_sampler,
            blit_sampler_nearest,
            #[cfg(feature = "dev-diagnostics")]
            camera_bind_group_layout,
            sprite_textures,
            world_target,
            world_msaa,
            msaa_4x_supported,
            render_scale,
            max_texture_dimension_2d,
            internal_clamped,
            adapter_name: info.name,
            backend: info.backend,
            frames_drawn: 0,
            #[cfg(feature = "dev-diagnostics")]
            rf_ab: None,
            #[cfg(feature = "dev-diagnostics")]
            rf_ab_elapsed: None,
        })
    }

    #[must_use]
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    #[must_use]
    pub fn backend(&self) -> wgpu::Backend {
        self.backend
    }

    #[must_use]
    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    #[must_use]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    #[must_use]
    pub fn max_texture_dimension_2d(&self) -> u32 {
        self.max_texture_dimension_2d
    }

    #[must_use]
    pub fn surface_size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Pixel rectangle used for the world pass (letterbox / pillarbox).
    #[must_use]
    pub fn gameplay_pixel_viewport(&self) -> Option<PixelViewport> {
        constrained_pixel_viewport(self.config.width, self.config.height)
    }

    #[must_use]
    pub fn render_scale(&self) -> RenderScale {
        self.render_scale
    }

    #[must_use]
    pub fn internal_render_extent(&self) -> Option<(u32, u32)> {
        self.world_target.as_ref().map(|target| target.size)
    }

    #[must_use]
    pub fn internal_render_clamped(&self) -> bool {
        self.internal_clamped
    }

    /// Change internal world resolution. Does not resize the window or camera FOV.
    pub fn set_render_scale(&mut self, scale: RenderScale) {
        if self.render_scale == scale {
            return;
        }
        self.render_scale = scale;
        self.ensure_world_target();
    }

    #[must_use]
    pub fn world_msaa(&self) -> WorldMsaa {
        self.world_msaa
    }

    #[must_use]
    pub fn msaa_4x_supported(&self) -> bool {
        self.msaa_4x_supported
    }

    #[must_use]
    pub fn world_msaa_sample_count(&self) -> u32 {
        self.world_target
            .as_ref()
            .map(|target| target.sample_count)
            .unwrap_or_else(|| self.applied_msaa().sample_count())
    }

    fn applied_msaa(&self) -> WorldMsaa {
        if self.world_msaa == WorldMsaa::X4 && !self.msaa_4x_supported {
            WorldMsaa::Off
        } else {
            self.world_msaa
        }
    }

    /// DEV comparison: 1× vs 4× coverage. No camera FOV or visibility change.
    /// Returns whether the applied sample count changed.
    pub fn set_world_msaa(&mut self, mode: WorldMsaa) -> bool {
        let requested = if mode == WorldMsaa::X4 && !self.msaa_4x_supported {
            eprintln!(
                "PURGATORY renderer: 4× MSAA unsupported for {:?}; staying {}",
                WORLD_TARGET_FORMAT,
                self.applied_msaa().as_str()
            );
            return false;
        } else {
            mode
        };
        if self.world_msaa == requested {
            return false;
        }
        let before = self.applied_msaa();
        self.world_msaa = requested;
        self.ensure_world_target();
        before != self.applied_msaa()
    }

    /// DEV RF1.5/RF2 compositor. `None` disables. Does not change gameplay Render Scale.
    #[cfg(feature = "dev-diagnostics")]
    pub fn set_rf_ab_proof(&mut self, elapsed: Option<f32>) {
        self.rf_ab_elapsed = elapsed.filter(|t| t.is_finite());
        if self.rf_ab_elapsed.is_some() {
            self.ensure_rf_ab();
        }
    }

    #[must_use]
    pub fn frames_drawn(&self) -> u64 {
        self.frames_drawn
    }

    #[must_use]
    pub fn camera(&self) -> Camera {
        self.camera
    }

    pub fn set_camera(&mut self, camera: Camera) {
        self.camera = camera;
        self.write_camera_uniform();
    }

    /// RGBA8 bytes of the resolved world target, top-left origin.
    #[cfg(test)]
    pub fn read_world_color(&self) -> Option<(u32, u32, Vec<u8>)> {
        let target = self.world_target.as_ref()?;
        let width = target.size.0;
        let height = target.size.1;
        let row_bytes = width.saturating_mul(4);
        let padded = row_bytes.div_ceil(256) * 256;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("purgatory-world-readback"),
            size: u64::from(padded) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("purgatory-world-readback"),
            });
        encoder.copy_texture_to_buffer(
            target.color_texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        self.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        receiver.recv().ok()?.ok()?;
        let mapped = buffer.slice(..).get_mapped_range().ok()?;
        let mut pixels = Vec::with_capacity(row_bytes as usize * height as usize);
        for row in 0..height {
            let start = row as usize * padded as usize;
            pixels.extend_from_slice(&mapped[start..start + row_bytes as usize]);
        }
        drop(mapped);
        buffer.unmap();
        Some((width, height, pixels))
    }

    /// Reconfigure the swapchain when the framebuffer size actually changes.
    /// Zero-size (minimized) and duplicate sizes are no-ops.
    pub fn resize(&mut self, width: u32, height: u32) {
        match classify_framebuffer_resize((self.config.width, self.config.height), (width, height))
        {
            SurfaceResizeAction::SkipInvalid | SurfaceResizeAction::Unchanged => {}
            SurfaceResizeAction::Reconfigure { width, height } => {
                self.config.width = width;
                self.config.height = height;
                self.surface.configure(&self.device, &self.config);
                // World FOV is independent of framebuffer size. Letterbox is
                // applied at blit time. Recreate the world target only if the
                // gameplay rect's pixel size changed.
                self.ensure_world_target();
            }
        }
    }

    pub fn reconfigure(&mut self) {
        if is_usable_surface(self.config.width, self.config.height) {
            self.surface.configure(&self.device, &self.config);
        }
    }

    pub fn render(
        &mut self,
        world_quads: &[DrawQuad],
        mesh_groups: &[&[MeshSplice]],
        ui_compositions: &[super::ui::UiComposition<'_>],
        pixels_per_unit: f32,
        overlay: impl FnOnce(OverlayPass<'_>) -> Vec<wgpu::CommandBuffer>,
    ) -> FrameStatus {
        if !is_usable_surface(self.config.width, self.config.height) {
            return FrameStatus::Skipped;
        }
        self.upload_quads(world_quads, mesh_groups);

        let surface_texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture) => texture,
            wgpu::CurrentSurfaceTexture::Suboptimal(texture) => {
                let status =
                    self.draw_surface_texture(texture, ui_compositions, pixels_per_unit, overlay);
                return match status {
                    FrameStatus::Drawn => FrameStatus::NeedsReconfigure,
                    other => other,
                };
            }
            wgpu::CurrentSurfaceTexture::Timeout => {
                eprintln!("PURGATORY renderer: surface timeout; skipping frame");
                return FrameStatus::Skipped;
            }
            wgpu::CurrentSurfaceTexture::Occluded => return FrameStatus::Skipped,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                return FrameStatus::NeedsReconfigure;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                eprintln!("PURGATORY renderer: surface validation failure");
                return FrameStatus::DeviceLost;
            }
        };

        self.draw_surface_texture(surface_texture, ui_compositions, pixels_per_unit, overlay)
    }

    fn draw_surface_texture(
        &mut self,
        surface_texture: wgpu::SurfaceTexture,
        ui_compositions: &[super::ui::UiComposition<'_>],
        pixels_per_unit: f32,
        overlay: impl FnOnce(OverlayPass<'_>) -> Vec<wgpu::CommandBuffer>,
    ) -> FrameStatus {
        self.ensure_world_target();
        let view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("purgatory-frame"),
            });

        if let Some(target) = &self.world_target {
            let color_view = target.msaa_view.as_ref().unwrap_or(&target.view);
            let resolve_target = if target.msaa_view.is_some() {
                Some(&target.view)
            } else {
                None
            };
            let store = if target.msaa_view.is_some() {
                wgpu::StoreOp::Discard
            } else {
                wgpu::StoreOp::Store
            };
            let pipeline = if target.sample_count == WORLD_MSAA_X4 {
                self.pipeline_4x.as_ref().unwrap_or(&self.pipeline_1x)
            } else {
                &self.pipeline_1x
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("purgatory-world-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    depth_slice: None,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(LETTERBOX_CLEAR),
                        store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.camera_bind_group, &[]);
            pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
            pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
            for run in &self.draw_runs {
                // Colored runs still bind a valid sprite resource because the
                // shader layout requires one. The vertex flag keeps them
                // untextured.
                let Some(texture) = run
                    .texture
                    .or_else(|| self.sprite_textures.first().map(|sprite| sprite.id))
                else {
                    continue;
                };
                let Some(sprite) = self
                    .sprite_textures
                    .iter()
                    .find(|sprite| sprite.id == texture)
                else {
                    continue;
                };
                pass.set_bind_group(1, &sprite.bind_group, &[]);
                pass.draw_indexed(run.first_index..run.first_index + run.index_count, 0, 0..1);
            }
        }

        #[cfg(feature = "dev-diagnostics")]
        self.encode_rf_ab(&mut encoder);

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("purgatory-present-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(LETTERBOX_CLEAR),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let (Some(target), Some(vp)) = (
                self.world_target.as_ref(),
                constrained_pixel_viewport(self.config.width, self.config.height),
            ) {
                pass.set_pipeline(&self.blit_pipeline);
                pass.set_bind_group(0, &target.bind_group, &[]);
                pass.set_viewport(
                    vp.x as f32,
                    vp.y as f32,
                    vp.width as f32,
                    vp.height as f32,
                    0.0,
                    1.0,
                );
                pass.set_scissor_rect(vp.x, vp.y, vp.width, vp.height);
                pass.draw(0..3, 0..1);
            }
            #[cfg(feature = "dev-diagnostics")]
            self.blit_rf_ab_panels(&mut pass);
        }

        self.ui.clear();
        self.text
            .begin_frame(&self.queue, [self.config.width, self.config.height]);
        let text_batches: Vec<_> = ui_compositions
            .iter()
            .map(|composition| {
                if composition.text.is_empty() {
                    return None;
                }
                match self.text.prepare_blocks(
                    &self.device,
                    &self.queue,
                    composition.text,
                    pixels_per_unit,
                ) {
                    Ok(batch) => Some(batch),
                    Err(error) => {
                        tracing::error!(%error, "text preparation failed");
                        None
                    }
                }
            })
            .collect();
        for (composition, text_batch) in ui_compositions.iter().zip(text_batches) {
            let ui_batch = self.ui.prepare(
                &self.device,
                &self.queue,
                composition,
                [self.config.width, self.config.height],
            );
            let sprite_textures = &self.sprite_textures;
            self.ui
                .draw_textured(ui_batch, &mut encoder, &view, |texture| {
                    sprite_textures
                        .iter()
                        .find(|sprite| sprite.id == texture)
                        .map(|sprite| &sprite.ui_bind_group)
                });
            self.ui.draw(ui_batch, &mut encoder, &view);
            if let Some(text_batch) = text_batch {
                self.text.draw(text_batch, &mut encoder, &view);
            }
        }
        let extra = overlay(OverlayPass {
            device: &self.device,
            queue: &self.queue,
            encoder: &mut encoder,
            view: &view,
            width: self.config.width,
            height: self.config.height,
        });
        self.queue
            .submit(extra.into_iter().chain(std::iter::once(encoder.finish())));
        self.queue.present(surface_texture);
        self.frames_drawn = self.frames_drawn.saturating_add(1);
        FrameStatus::Drawn
    }

    fn ensure_world_target(&mut self) {
        let Some(vp) = self.gameplay_pixel_viewport() else {
            return;
        };
        let Some(size) = internal_render_size(
            vp.width,
            vp.height,
            self.render_scale,
            self.max_texture_dimension_2d,
        ) else {
            return;
        };
        self.internal_clamped = size.clamped;
        let sample_count = self.applied_msaa().sample_count();
        let configured = self
            .world_target
            .as_ref()
            .map(|target| (target.size, target.sample_count));
        let size_action = classify_world_target_resize(
            configured.map(|(size, _)| size),
            (size.width, size.height),
        );
        let sample_changed = configured.is_some_and(|(_, samples)| samples != sample_count);
        match size_action {
            WorldTargetAction::SkipInvalid => {}
            WorldTargetAction::Unchanged if !sample_changed => {}
            WorldTargetAction::Unchanged | WorldTargetAction::Recreate { .. } => {
                self.world_target = Some(create_world_target(
                    &self.device,
                    &self.blit_bind_group_layout,
                    BlitSamplers {
                        linear: &self.blit_sampler,
                        nearest: &self.blit_sampler_nearest,
                    },
                    size.width,
                    size.height,
                    sample_count,
                ));
            }
        }
    }

    fn write_camera_uniform(&self) {
        let uniform = CameraUniform::from_camera(&self.camera);
        self.queue
            .write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&uniform));
    }

    fn upload_quads(&mut self, world_quads: &[DrawQuad], mesh_groups: &[&[MeshSplice]]) {
        let started = Instant::now();
        let packed = pack_groups(world_quads, mesh_groups);
        let vertex_bytes = bytemuck::cast_slice(&packed.vertices);
        let vertex_capacity = self.vertex_buffer.size() as usize;
        let index_capacity = self.index_buffer.size() as usize;
        if vertex_bytes.len() > vertex_capacity {
            self.mesh_overflow_skips = self.mesh_overflow_skips.saturating_add(1);
            self.last_submit_us = elapsed_us(started);
            return;
        }
        if !packed.vertices.is_empty() {
            self.queue
                .write_buffer(&self.vertex_buffer, 0, vertex_bytes);
        }
        match index_write(self.quad_indices_resident, packed.dynamic_mesh) {
            IndexWrite::KeepQuadPattern => {}
            IndexWrite::RestoreQuadPattern => {
                let pattern = quad_index_pattern();
                let bytes = bytemuck::cast_slice(&pattern);
                if bytes.len() <= index_capacity {
                    self.queue.write_buffer(&self.index_buffer, 0, bytes);
                    self.quad_indices_resident = true;
                }
            }
            IndexWrite::WriteDynamic => {
                let bytes = bytemuck::cast_slice(&packed.indices);
                if bytes.len() <= index_capacity {
                    self.queue.write_buffer(&self.index_buffer, 0, bytes);
                    self.quad_indices_resident = false;
                } else {
                    self.mesh_overflow_skips = self.mesh_overflow_skips.saturating_add(1);
                    self.last_submit_us = elapsed_us(started);
                    return;
                }
            }
        }
        if packed.slices_skipped > 0 {
            self.mesh_overflow_skips = self
                .mesh_overflow_skips
                .saturating_add(u64::from(packed.slices_skipped));
        }
        self.draw_runs = packed.runs;
        self.last_submit_us = elapsed_us(started);
    }

    #[must_use]
    pub fn last_submit_us(&self) -> u32 {
        self.last_submit_us
    }

    #[must_use]
    pub fn mesh_overflow_skips(&self) -> u64 {
        self.mesh_overflow_skips
    }

    #[cfg(feature = "dev-diagnostics")]
    fn ensure_rf_ab(&mut self) {
        if self.rf_ab.is_some() {
            return;
        }
        let samples_4x = if self.msaa_4x_supported {
            WORLD_MSAA_X4
        } else {
            1
        };
        let src_1 = rf_ab_panel_source(100);
        let src_200 = rf_ab_panel_source(200);
        let src_400 = rf_ab_panel_source(400);
        let samplers = BlitSamplers {
            linear: &self.blit_sampler,
            nearest: &self.blit_sampler_nearest,
        };
        let target_1x = create_world_target(
            &self.device,
            &self.blit_bind_group_layout,
            samplers,
            src_1.0,
            src_1.1,
            1,
        );
        let target_4x = create_world_target(
            &self.device,
            &self.blit_bind_group_layout,
            samplers,
            src_1.0,
            src_1.1,
            samples_4x,
        );
        let target_200 = create_world_target(
            &self.device,
            &self.blit_bind_group_layout,
            samplers,
            src_200.0,
            src_200.1,
            samples_4x,
        );
        let target_400 = create_world_target(
            &self.device,
            &self.blit_bind_group_layout,
            samplers,
            src_400.0,
            src_400.1,
            samples_4x,
        );
        let camera = rf_ab_camera();
        let camera_uniform = CameraUniform::from_camera(&camera);
        let camera_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("purgatory-rf-ab-camera"),
            size: std::mem::size_of::<CameraUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue
            .write_buffer(&camera_buffer, 0, bytemuck::bytes_of(&camera_uniform));
        let camera_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("purgatory-rf-ab-camera-bg"),
            layout: &self.camera_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });
        let vertex_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("purgatory-rf-ab-vertices"),
            size: (4 * 4 * std::mem::size_of::<Vertex>()) as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut rf_indices = Vec::with_capacity(4 * 6);
        for quad in 0..4 {
            push_quad_indices(&mut rf_indices, quad * 4);
        }
        let index_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("purgatory-rf-ab-indices"),
            size: (rf_indices.len() * std::mem::size_of::<u16>()) as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue
            .write_buffer(&index_buffer, 0, bytemuck::cast_slice(&rf_indices));
        self.rf_ab = Some(RfAbGpu {
            _camera_buffer: camera_buffer,
            camera_bind_group,
            vertex_buffer,
            index_buffer,
            target_1x,
            target_4x,
            target_200,
            target_400,
        });
    }

    #[cfg(feature = "dev-diagnostics")]
    fn encode_rf_ab(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let Some(elapsed) = self.rf_ab_elapsed else {
            return;
        };
        self.ensure_rf_ab();
        let Some(rf) = self.rf_ab.as_ref() else {
            return;
        };
        let quads = rf_ab_scene_quads(elapsed);
        let mut vertices = Vec::with_capacity(quads.len() * 4);
        for quad in quads {
            vertices.extend_from_slice(&quad_vertices(quad));
        }
        self.queue
            .write_buffer(&rf.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
        let index_count = (quads.len() * 6) as u32;
        let sprite_bind_group = &self.sprite_textures[0].bind_group;
        let index_buffer = &rf.index_buffer;
        let draw_1x = ColoredPassDraw {
            pipeline: &self.pipeline_1x,
            camera_bind_group: &rf.camera_bind_group,
            sprite_bind_group,
            vertex_buffer: &rf.vertex_buffer,
            index_buffer,
            index_count,
        };
        encode_colored_target(encoder, &rf.target_1x, draw_1x, "purgatory-rf-ab-1x");
        let pipeline_4x = self.pipeline_4x.as_ref().unwrap_or(&self.pipeline_1x);
        let draw_4x = ColoredPassDraw {
            pipeline: pipeline_4x,
            camera_bind_group: &rf.camera_bind_group,
            sprite_bind_group,
            vertex_buffer: &rf.vertex_buffer,
            index_buffer,
            index_count,
        };
        encode_colored_target(encoder, &rf.target_4x, draw_4x, "purgatory-rf-ab-4x");
        let draw_200 = ColoredPassDraw {
            pipeline: pipeline_4x,
            camera_bind_group: &rf.camera_bind_group,
            sprite_bind_group,
            vertex_buffer: &rf.vertex_buffer,
            index_buffer,
            index_count,
        };
        encode_colored_target(encoder, &rf.target_200, draw_200, "purgatory-rf-ab-200");
        let draw_400 = ColoredPassDraw {
            pipeline: pipeline_4x,
            camera_bind_group: &rf.camera_bind_group,
            sprite_bind_group,
            vertex_buffer: &rf.vertex_buffer,
            index_buffer,
            index_count,
        };
        encode_colored_target(encoder, &rf.target_400, draw_400, "purgatory-rf-ab-400");
    }

    #[cfg(feature = "dev-diagnostics")]
    fn blit_rf_ab_panels(&self, pass: &mut wgpu::RenderPass<'_>) {
        let Some(rf) = self.rf_ab.as_ref() else {
            return;
        };
        if self.rf_ab_elapsed.is_none() {
            return;
        }
        let fb_w = self.config.width;
        let fb_h = self.config.height;
        for panel in rf_ab_layout(self.msaa_4x_supported) {
            let bind_group = rf.blit_bind_group(panel);
            blit_panel(
                pass,
                &self.blit_pipeline,
                bind_group,
                panel.dest,
                fb_w,
                fb_h,
            );
        }
    }
}

struct SpriteTextureGpu {
    id: SpriteTextureId,
    _texture: wgpu::Texture,
    _sampler: wgpu::Sampler,
    _ui_sampler: wgpu::Sampler,
    bind_group: wgpu::BindGroup,
    ui_bind_group: wgpu::BindGroup,
}

fn create_sprite_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    id: SpriteTextureId,
    label: &str,
    img: &image::RgbaImage,
) -> Result<SpriteTextureGpu, String> {
    let width = img.width();
    let height = img.height();
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        img.as_raw(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * width),
            rows_per_image: Some(height),
        },
        size,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("purgatory-sprite-nearest"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    });
    let ui_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("purgatory-sprite-ui-linear"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("purgatory-sprite-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    });
    let ui_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("purgatory-sprite-ui-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&ui_sampler),
            },
        ],
    });
    Ok(SpriteTextureGpu {
        id,
        _texture: texture,
        _sampler: sampler,
        _ui_sampler: ui_sampler,
        bind_group,
        ui_bind_group,
    })
}

fn create_primitive_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    vertex_layout: wgpu::VertexBufferLayout<'_>,
    sample_count: u32,
    label: &str,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(vertex_layout)],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: WORLD_TARGET_FORMAT,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: sample_count,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}

fn create_world_target(
    device: &wgpu::Device,
    blit_layout: &wgpu::BindGroupLayout,
    samplers: BlitSamplers<'_>,
    width: u32,
    height: u32,
    sample_count: u32,
) -> WorldTarget {
    let extent = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let color_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("purgatory-world-target"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: WORLD_TARGET_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = color_texture.create_view(&wgpu::TextureViewDescriptor::default());
    let (msaa_texture, msaa_view) = if sample_count > 1 {
        let msaa_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("purgatory-world-msaa"),
            size: extent,
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: WORLD_TARGET_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let msaa_view = msaa_texture.create_view(&wgpu::TextureViewDescriptor::default());
        (Some(msaa_texture), Some(msaa_view))
    } else {
        (None, None)
    };
    let bind_group = make_blit_bind_group(
        device,
        blit_layout,
        &view,
        samplers.linear,
        "purgatory-world-blit-bg",
    );
    let bind_group_nearest = make_blit_bind_group(
        device,
        blit_layout,
        &view,
        samplers.nearest,
        "purgatory-world-blit-nearest-bg",
    );
    WorldTarget {
        _msaa_texture: msaa_texture,
        color_texture,
        msaa_view,
        view,
        bind_group,
        bind_group_nearest,
        size: (width, height),
        sample_count,
    }
}

fn make_blit_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    label: &'static str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

#[cfg(feature = "dev-diagnostics")]
struct ColoredPassDraw<'a> {
    pipeline: &'a wgpu::RenderPipeline,
    camera_bind_group: &'a wgpu::BindGroup,
    sprite_bind_group: &'a wgpu::BindGroup,
    vertex_buffer: &'a wgpu::Buffer,
    index_buffer: &'a wgpu::Buffer,
    index_count: u32,
}

#[cfg(feature = "dev-diagnostics")]
fn encode_colored_target(
    encoder: &mut wgpu::CommandEncoder,
    target: &WorldTarget,
    draw: ColoredPassDraw<'_>,
    label: &'static str,
) {
    let color_view = target.msaa_view.as_ref().unwrap_or(&target.view);
    let resolve_target = if target.msaa_view.is_some() {
        Some(&target.view)
    } else {
        None
    };
    let store = if target.msaa_view.is_some() {
        wgpu::StoreOp::Discard
    } else {
        wgpu::StoreOp::Store
    };
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color_view,
            depth_slice: None,
            resolve_target,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(LETTERBOX_CLEAR),
                store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(draw.pipeline);
    pass.set_bind_group(0, draw.camera_bind_group, &[]);
    pass.set_bind_group(1, draw.sprite_bind_group, &[]);
    pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
    pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
    if draw.index_count > 0 {
        pass.draw_indexed(0..draw.index_count, 0, 0..1);
    }
}

#[cfg(feature = "dev-diagnostics")]
fn blit_panel(
    pass: &mut wgpu::RenderPass<'_>,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
    dest: PixelViewport,
    fb_w: u32,
    fb_h: u32,
) {
    if dest.width == 0 || dest.height == 0 {
        return;
    }
    if dest.x.saturating_add(dest.width) > fb_w || dest.y.saturating_add(dest.height) > fb_h {
        return;
    }
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.set_viewport(
        dest.x as f32,
        dest.y as f32,
        dest.width as f32,
        dest.height as f32,
        0.0,
        1.0,
    );
    pass.set_scissor_rect(dest.x, dest.y, dest.width, dest.height);
    pass.draw(0..3, 0..1);
}

#[cfg(feature = "dev-diagnostics")]
impl RfAbGpu {
    fn blit_bind_group(&self, panel: RfAbPanel) -> &wgpu::BindGroup {
        match panel.slot {
            RfAbSlot::Msaa1x | RfAbSlot::BlitNearest => &self.target_1x.bind_group_nearest,
            RfAbSlot::BlitLinear => &self.target_1x.bind_group,
            RfAbSlot::Msaa4x | RfAbSlot::Scale100 => {
                if panel.nearest {
                    &self.target_4x.bind_group_nearest
                } else {
                    &self.target_4x.bind_group
                }
            }
            RfAbSlot::Scale200 => &self.target_200.bind_group,
            RfAbSlot::Scale400 => &self.target_400.bind_group,
        }
    }
}

impl CameraUniform {
    fn from_camera(camera: &Camera) -> Self {
        let m = camera.view_proj_column_major();
        Self {
            view_proj: [
                [m[0], m[1], m[2], m[3]],
                [m[4], m[5], m[6], m[7]],
                [m[8], m[9], m[10], m[11]],
                [m[12], m[13], m[14], m[15]],
            ],
        }
    }
}

fn quad_vertices(quad: DrawQuad) -> [Vertex; 4] {
    let color = quad.color;
    let c = quad.world_corners();
    let textured = if quad.is_textured() { 1.0 } else { 0.0 };
    [
        Vertex {
            position: c[0],
            color,
            uv: quad.uvs[0],
            textured,
        },
        Vertex {
            position: c[1],
            color,
            uv: quad.uvs[1],
            textured,
        },
        Vertex {
            position: c[2],
            color,
            uv: quad.uvs[2],
            textured,
        },
        Vertex {
            position: c[3],
            color,
            uv: quad.uvs[3],
            textured,
        },
    ]
}

fn axis_aligned_corners(quad: DrawQuad) -> [[f32; 2]; 4] {
    let hx = quad.size[0] * 0.5;
    let hy = quad.size[1] * 0.5;
    let x = quad.center[0];
    let y = quad.center[1];
    if quad.triangle {
        return [[x - hx, y - hy], [x + hx, y - hy], [x, y + hy], [x, y + hy]];
    }
    [
        [x - hx, y - hy],
        [x + hx, y - hy],
        [x + hx, y + hy],
        [x - hx, y + hy],
    ]
}

fn oriented_corners(
    pivot: [f32; 2],
    size: [f32; 2],
    local_center: [f32; 2],
    rotation: f32,
) -> [[f32; 2]; 4] {
    let hx = size[0] * 0.5;
    let hy = size[1] * 0.5;
    let (sin, cos) = rotation.sin_cos();
    let locals = [
        [local_center[0] - hx, local_center[1] - hy],
        [local_center[0] + hx, local_center[1] - hy],
        [local_center[0] + hx, local_center[1] + hy],
        [local_center[0] - hx, local_center[1] + hy],
    ];
    [
        offset_pivot(pivot, rotate_local(locals[0], sin, cos)),
        offset_pivot(pivot, rotate_local(locals[1], sin, cos)),
        offset_pivot(pivot, rotate_local(locals[2], sin, cos)),
        offset_pivot(pivot, rotate_local(locals[3], sin, cos)),
    ]
}

fn rotate_local(p: [f32; 2], sin: f32, cos: f32) -> [f32; 2] {
    [cos * p[0] - sin * p[1], sin * p[0] + cos * p[1]]
}

fn offset_pivot(pivot: [f32; 2], local: [f32; 2]) -> [f32; 2] {
    [pivot[0] + local[0], pivot[1] + local[1]]
}

fn convex_corners(pivot: [f32; 2], local_corners: [[f32; 2]; 4], rotation: f32) -> [[f32; 2]; 4] {
    let (sin, cos) = rotation.sin_cos();
    [
        offset_pivot(pivot, rotate_local(local_corners[0], sin, cos)),
        offset_pivot(pivot, rotate_local(local_corners[1], sin, cos)),
        offset_pivot(pivot, rotate_local(local_corners[2], sin, cos)),
        offset_pivot(pivot, rotate_local(local_corners[3], sin, cos)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 1e-5;

    fn corners_eq(a: [[f32; 2]; 4], b: [[f32; 2]; 4]) -> bool {
        a.iter()
            .zip(b.iter())
            .all(|(p, q)| (p[0] - q[0]).abs() < EPS && (p[1] - q[1]).abs() < EPS)
    }

    #[test]
    fn textured_sprite_matches_convex_corners() {
        let pivot = [2.0, -1.0];
        let locals = [[-0.5, -0.3], [0.5, -0.3], [0.5, 0.7], [-0.5, 0.7]];
        let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
        let solid = DrawQuad::convex(pivot, locals, 0.25, [1.0; 4]);
        let sprite = DrawQuad::textured_sprite(SpriteTextureId::HEADWEAR, pivot, locals, uvs, 0.25);
        assert!(sprite.is_textured());
        assert_eq!(sprite.sprite_texture_id(), Some(SpriteTextureId::HEADWEAR));
        assert!(!solid.is_textured());
        assert!(corners_eq(sprite.world_corners(), solid.world_corners()));
        assert_eq!(sprite.color, [1.0, 1.0, 1.0, 1.0]);
    }

    fn test_sprite(texture: SpriteTextureId) -> DrawQuad {
        DrawQuad::textured_sprite(
            texture,
            [0.0, 0.0],
            [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]],
            [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            0.0,
        )
    }

    #[test]
    fn draw_runs_preserve_a_b_a_order() {
        let a = SpriteTextureId::from_raw(1);
        let b = SpriteTextureId::from_raw(2);
        let runs = build_draw_runs(&[test_sprite(a), test_sprite(b), test_sprite(a)]);
        assert_eq!(
            runs,
            [
                DrawRun {
                    texture: Some(a),
                    first_index: 0,
                    index_count: 6
                },
                DrawRun {
                    texture: Some(b),
                    first_index: 6,
                    index_count: 6
                },
                DrawRun {
                    texture: Some(a),
                    first_index: 12,
                    index_count: 6
                }
            ]
        );
    }

    #[test]
    fn draw_runs_keep_colored_quads_in_sequence() {
        let a = SpriteTextureId::from_raw(1);
        let runs = build_draw_runs(&[
            test_sprite(a),
            DrawQuad::rect([0.0, 0.0], [1.0, 1.0], [1.0; 4]),
            test_sprite(a),
        ]);
        assert_eq!(
            runs.iter().map(|run| run.texture).collect::<Vec<_>>(),
            vec![Some(a), None, Some(a)]
        );
        assert_eq!(
            runs.iter().map(|run| run.first_index).collect::<Vec<_>>(),
            vec![0, 6, 12]
        );
    }

    #[test]
    fn draw_runs_merge_consecutive_same_texture() {
        let a = SpriteTextureId::from_raw(1);
        let runs = build_draw_runs(&[test_sprite(a), test_sprite(a), test_sprite(a)]);
        assert_eq!(
            runs,
            [DrawRun {
                texture: Some(a),
                first_index: 0,
                index_count: 18
            }]
        );
    }

    #[test]
    fn draw_runs_truncate_at_max_quads() {
        let a = SpriteTextureId::from_raw(1);
        let b = SpriteTextureId::from_raw(2);
        let mut quads = vec![test_sprite(a); MAX_QUADS];
        quads.push(test_sprite(b));
        let runs = build_draw_runs(&quads);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].first_index, 0);
        assert_eq!(runs[0].index_count, (MAX_QUADS * 6) as u32);
    }

    #[test]
    fn mesh_splice_preserves_painter_order_and_uvs() {
        let a = SpriteTextureId::from_raw(1);
        let mesh_texture = SpriteTextureId::from_raw(7);
        let quads = [test_sprite(a), test_sprite(a)];
        let mesh = MeshSplice {
            before_quad: 1,
            texture: mesh_texture,
            vertices: vec![
                MeshVertex {
                    position: [1.0, 2.0],
                    color: [1.0, 1.0, 1.0, 1.0],
                    uv: [0.1, 0.2],
                },
                MeshVertex {
                    position: [3.0, 2.0],
                    color: [1.0, 1.0, 1.0, 1.0],
                    uv: [0.3, 0.2],
                },
                MeshVertex {
                    position: [2.0, 4.0],
                    color: [1.0, 1.0, 1.0, 1.0],
                    uv: [0.2, 0.4],
                },
            ],
            indices: vec![0, 1, 2],
        };
        let packed = pack_world(&quads, Some(&mesh));
        assert!(packed.dynamic_mesh);
        assert!(!packed.mesh_skipped);
        assert_eq!(packed.vertices[4].uv, [0.1, 0.2]);
        assert_eq!(packed.vertices[5].uv, [0.3, 0.2]);
        assert_eq!(packed.vertices[6].uv, [0.2, 0.4]);
        assert_eq!(
            packed
                .runs
                .iter()
                .map(|run| run.texture)
                .collect::<Vec<_>>(),
            vec![Some(a), Some(mesh_texture), Some(a)]
        );
        assert_eq!(packed.runs[0].first_index, 0);
        assert_eq!(packed.runs[1].first_index, 6);
        assert_eq!(packed.runs[1].index_count, 3);
        assert_eq!(packed.runs[2].first_index, 9);
        assert_eq!(&packed.indices[6..9], &[4, 5, 6]);
    }

    #[test]
    fn disabling_the_mesh_restores_the_quad_index_pattern() {
        let a = SpriteTextureId::from_raw(1);
        let quads = [test_sprite(a)];
        let mesh = MeshSplice {
            before_quad: 0,
            texture: SpriteTextureId::from_raw(3),
            vertices: vec![
                MeshVertex {
                    position: [0.0, 0.0],
                    color: [1.0; 4],
                    uv: [0.0, 0.0],
                },
                MeshVertex {
                    position: [1.0, 0.0],
                    color: [1.0; 4],
                    uv: [1.0, 0.0],
                },
                MeshVertex {
                    position: [0.0, 1.0],
                    color: [1.0; 4],
                    uv: [0.0, 1.0],
                },
            ],
            indices: vec![0, 1, 2],
        };
        let off = pack_world(&quads, None);
        let on = pack_world(&quads, Some(&mesh));
        let off_again = pack_world(&quads, None);
        assert!(!off.dynamic_mesh);
        assert!(on.dynamic_mesh);
        assert_ne!(on.indices, off.indices);
        assert_eq!(off_again.indices, quad_index_pattern());
        assert_eq!(off.indices, quad_index_pattern());
        let mut resident = true;
        assert_eq!(index_write(resident, false), IndexWrite::KeepQuadPattern);
        assert_eq!(index_write(resident, true), IndexWrite::WriteDynamic);
        resident = false;
        assert_eq!(index_write(resident, false), IndexWrite::RestoreQuadPattern);
        resident = true;
        assert_eq!(index_write(resident, false), IndexWrite::KeepQuadPattern);
    }

    #[test]
    fn mesh_overflow_skips_the_whole_mesh() {
        let quad = test_sprite(SpriteTextureId::from_raw(1));
        let mesh = MeshSplice {
            before_quad: 0,
            texture: SpriteTextureId::from_raw(2),
            vertices: vec![
                MeshVertex {
                    position: [0.0, 0.0],
                    color: [1.0; 4],
                    uv: [0.0, 0.0],
                };
                MAX_MESH_VERTICES + 1
            ],
            indices: vec![0, 0, 0],
        };
        let packed = pack_world(&[quad], Some(&mesh));
        assert!(packed.mesh_skipped);
        assert!(!packed.dynamic_mesh);
        assert_eq!(packed.indices, quad_index_pattern());
        assert_eq!(packed.groups_requested, 1);
        assert_eq!(packed.groups_drawn, 0);
    }

    fn tiny_triangle(before_quad: usize, texture: u32) -> MeshSplice {
        MeshSplice {
            before_quad,
            texture: SpriteTextureId::from_raw(texture),
            vertices: vec![
                MeshVertex {
                    position: [0.0, 0.0],
                    color: [1.0; 4],
                    uv: [0.0, 0.0],
                },
                MeshVertex {
                    position: [1.0, 0.0],
                    color: [1.0; 4],
                    uv: [1.0, 0.0],
                },
                MeshVertex {
                    position: [0.0, 1.0],
                    color: [1.0; 4],
                    uv: [0.0, 1.0],
                },
            ],
            indices: vec![0, 1, 2],
        }
    }

    #[test]
    fn character_groups_keep_painter_order_and_skip_overflow_whole() {
        let quads = [
            test_sprite(SpriteTextureId::from_raw(1)),
            test_sprite(SpriteTextureId::from_raw(1)),
        ];
        let near = tiny_triangle(1, 3);
        let far = tiny_triangle(0, 4);
        let character = [far, near];
        let character_slice: &[MeshSplice] = &character;
        let packed = pack_groups(&quads, &[character_slice]);
        assert_eq!(packed.groups_drawn, 1);
        assert!(!packed.mesh_skipped);
        assert_eq!(packed.vertices.len(), 2 * 4 + 6);
        assert_eq!(&packed.indices[..3], &[0, 1, 2]);
        let mut oversized = tiny_triangle(0, 5);
        oversized.vertices = vec![
            MeshVertex {
                position: [0.0, 0.0],
                color: [1.0; 4],
                uv: [0.0, 0.0],
            };
            MAX_MESH_VERTICES
        ];
        let one = tiny_triangle(0, 6);
        let second = [one, oversized];
        let second_slice: &[MeshSplice] = &second;
        let limited = pack_groups(&quads, &[character_slice, second_slice]);
        assert_eq!(limited.groups_requested, 2);
        assert_eq!(limited.groups_drawn, 1);
        assert_eq!(limited.slices_skipped, 2);
        assert!(limited.mesh_skipped);
        assert!(MAX_QUADS * 4 + MAX_MESH_VERTICES <= usize::from(u16::MAX));
        assert!(MAX_QUADS * 6 + MAX_MESH_INDICES <= usize::from(u16::MAX));
    }

    #[test]
    fn ten_master_v1_bodies_fit_and_the_eleventh_is_skipped_whole() {
        let body = MeshSplice {
            before_quad: 0,
            texture: SpriteTextureId::from_raw(2),
            vertices: vec![
                MeshVertex {
                    position: [0.0, 0.0],
                    color: [1.0; 4],
                    uv: [0.0, 0.0],
                };
                1608
            ],
            indices: vec![0; 5580],
        };
        let mut characters = Vec::new();
        for _ in 0..11 {
            characters.push(vec![body.clone()]);
        }
        let groups: Vec<&[MeshSplice]> = characters.iter().map(Vec::as_slice).collect();
        let packed = pack_groups(&[], &groups);
        assert_eq!(packed.groups_requested, 11);
        assert_eq!(packed.groups_drawn, 10);
        assert_eq!(packed.slices_skipped, 1);
    }

    #[test]
    fn synthetic_characters_report_requested_against_fully_drawn() {
        let region = MeshSplice {
            before_quad: 0,
            texture: SpriteTextureId::from_raw(7),
            vertices: vec![
                MeshVertex {
                    position: [0.0, 0.0],
                    color: [1.0; 4],
                    uv: [0.0, 0.0],
                };
                5 * 33
            ],
            indices: vec![0, 0, 0],
        };
        let mut characters = Vec::new();
        for _ in 0..50 {
            characters.push(vec![region.clone(), region.clone()]);
        }
        let groups: Vec<&[MeshSplice]> = characters.iter().map(Vec::as_slice).collect();
        let packed = pack_groups(&[], &groups);
        let verts_per_character = region.vertices.len() * 2;
        let fully = (MAX_MESH_VERTICES / verts_per_character) as u32;
        println!(
            "CAPACITY synthetic=true kind=geometry_admission gpu=not_submitted vm=software_raster_not_native requested_characters=50 fully_rendered={} groups_drawn={} slices_skipped={} verts_per_character={verts_per_character} budget_vertices={MAX_MESH_VERTICES} note=a run with skipped groups is not a successful full-character render",
            packed.groups_drawn, packed.groups_drawn, packed.slices_skipped
        );
        assert_eq!(packed.groups_requested, 50);
        assert_eq!(packed.groups_drawn, fully);
        assert!(packed.groups_drawn < 50);
        assert_eq!(packed.slices_skipped, (50 - fully) * 2);
    }

    #[test]
    fn complete_full_body_group_fits_without_partial_geometry() {
        let quads = vec![test_sprite(SpriteTextureId::from_raw(1)); 14];
        let region = MeshSplice {
            before_quad: 0,
            texture: SpriteTextureId::from_raw(2),
            vertices: vec![
                MeshVertex {
                    position: [0.0, 0.0],
                    color: [1.0; 4],
                    uv: [0.0, 0.0],
                };
                5 * 33
            ],
            indices: vec![0; (5 - 1) * (33 - 1) * 6],
        };
        let character = [region.clone(), region.clone(), region.clone(), region];
        let packed = pack_groups(&quads, &[&character]);
        assert_eq!(packed.groups_requested, 1);
        assert_eq!(packed.groups_drawn, 1);
        assert_eq!(packed.slices_skipped, 0);
        assert!(!packed.mesh_skipped);
        assert_eq!(packed.vertices.len(), 14 * 4 + 4 * 5 * 33);
        assert_eq!(packed.indices.len(), 14 * 6 + 4 * (5 - 1) * (33 - 1) * 6);
    }

    #[test]
    fn colored_quad_has_no_sprite_texture_identity() {
        let colored = DrawQuad::rect([0.0, 0.0], [1.0, 1.0], [1.0; 4]);
        assert_eq!(colored.sprite_texture_id(), None);
    }

    #[test]
    fn axis_aligned_rect_corners_match_legacy_aabb() {
        let q = DrawQuad::rect([1.0, -2.0], [4.0, 6.0], [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(
            q.world_corners(),
            [[-1.0, -5.0], [3.0, -5.0], [3.0, 1.0], [-1.0, 1.0]]
        );
    }

    #[test]
    fn axis_aligned_triangle_corners_match_legacy_peak() {
        let q = DrawQuad::triangle([0.0, 0.0], [2.0, 4.0], [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(
            q.world_corners(),
            [[-1.0, -2.0], [1.0, -2.0], [0.0, 2.0], [0.0, 2.0]]
        );
    }

    #[test]
    fn oriented_rotation_zero_is_pivot_plus_local_center() {
        let pivot = [3.0, 1.0];
        let local_center = [0.0, -0.05];
        let size = [0.08, 0.10];
        let q = DrawQuad::oriented(pivot, size, local_center, 0.0, [1.0; 4]);
        let hx = 0.04;
        let hy = 0.05;
        let expected = [
            [
                pivot[0] + local_center[0] - hx,
                pivot[1] + local_center[1] - hy,
            ],
            [
                pivot[0] + local_center[0] + hx,
                pivot[1] + local_center[1] - hy,
            ],
            [
                pivot[0] + local_center[0] + hx,
                pivot[1] + local_center[1] + hy,
            ],
            [
                pivot[0] + local_center[0] - hx,
                pivot[1] + local_center[1] + hy,
            ],
        ];
        assert!(corners_eq(q.world_corners(), expected));
    }

    #[test]
    fn oriented_90_ccw_around_non_central_pivot() {
        let pivot = [1.0, 2.0];
        let local_center = [0.0, -0.05];
        let size = [0.08, 0.10];
        let q = DrawQuad::oriented(
            pivot,
            size,
            local_center,
            std::f32::consts::FRAC_PI_2,
            [1.0; 4],
        );
        // local (x, y) -> (-y, x) at 90° CCW, then + pivot.
        let expected = [[1.10, 1.96], [1.10, 2.04], [1.00, 2.04], [1.00, 1.96]];
        assert!(corners_eq(q.world_corners(), expected));
    }

    #[test]
    fn oriented_rotation_preserves_pivot() {
        let pivot = [4.0, -1.0];
        let local_center = [0.2, -0.3];
        let size = [0.5, 0.8];
        let a = DrawQuad::oriented(pivot, size, local_center, 0.4, [1.0; 4]).world_corners();
        let b = DrawQuad::oriented(pivot, size, local_center, -1.1, [1.0; 4]).world_corners();
        for corners in [a, b] {
            for p in corners {
                let dx = p[0] - pivot[0];
                let dy = p[1] - pivot[1];
                let dist = (dx * dx + dy * dy).sqrt();
                assert!(dist > 0.01);
            }
        }
        let dist = |c: [[f32; 2]; 4]| {
            c.map(|p| {
                let dx = p[0] - pivot[0];
                let dy = p[1] - pivot[1];
                (dx * dx + dy * dy).sqrt()
            })
        };
        let da = dist(a);
        let db = dist(b);
        for i in 0..4 {
            assert!((da[i] - db[i]).abs() < EPS);
        }
    }

    #[test]
    fn convex_zero_rotation_is_pivot_plus_local_corners() {
        let pivot = [2.0, -1.0];
        let locals = [[-0.2, -0.3], [0.1, -0.3], [0.25, 0.4], [-0.25, 0.4]];
        let q = DrawQuad::convex(pivot, locals, 0.0, [1.0; 4]);
        let expected = [
            [pivot[0] + locals[0][0], pivot[1] + locals[0][1]],
            [pivot[0] + locals[1][0], pivot[1] + locals[1][1]],
            [pivot[0] + locals[2][0], pivot[1] + locals[2][1]],
            [pivot[0] + locals[3][0], pivot[1] + locals[3][1]],
        ];
        assert!(corners_eq(q.world_corners(), expected));
        assert!(!q.triangle);
    }

    #[test]
    fn convex_rotates_around_supplied_pivot() {
        let pivot = [1.0, 2.0];
        let locals = [[-0.2, -0.4], [0.1, -0.4], [0.3, 0.2], [-0.3, 0.2]];
        let q = DrawQuad::convex(pivot, locals, std::f32::consts::FRAC_PI_2, [1.0; 4]);
        // local (x, y) -> (-y, x) at 90° CCW, then + pivot.
        let expected = [[1.4, 1.8], [1.4, 2.1], [0.8, 2.3], [0.8, 1.7]];
        assert!(corners_eq(q.world_corners(), expected));
        for p in q.world_corners() {
            let dx = p[0] - pivot[0];
            let dy = p[1] - pivot[1];
            assert!(dx * dx + dy * dy > 0.01);
        }
    }

    #[test]
    fn oriented_rect_is_unchanged_beside_convex() {
        let pivot = [0.0, 0.0];
        let size = [0.08, 0.10];
        let local_center = [0.0, -0.05];
        let oriented = DrawQuad::oriented(pivot, size, local_center, 0.3, [1.0; 4]);
        let again = DrawQuad::oriented(pivot, size, local_center, 0.3, [1.0; 4]);
        assert!(corners_eq(oriented.world_corners(), again.world_corners()));
        let _ = DrawQuad::convex(
            pivot,
            [[-0.2, -0.3], [0.2, -0.3], [0.3, 0.3], [-0.3, 0.3]],
            0.3,
            [1.0; 4],
        );
        assert!(corners_eq(oriented.world_corners(), again.world_corners()));
    }

    fn corners_aabb(corners: [[f32; 2]; 4]) -> ([f32; 2], [f32; 2]) {
        let mut min = [f32::INFINITY, f32::INFINITY];
        let mut max = [f32::NEG_INFINITY, f32::NEG_INFINITY];
        for p in corners {
            min[0] = min[0].min(p[0]);
            min[1] = min[1].min(p[1]);
            max[0] = max[0].max(p[0]);
            max[1] = max[1].max(p[1]);
        }
        (min, max)
    }

    #[test]
    fn limb_world_and_output_bounds_ignore_render_scale() {
        use super::super::camera::{Camera, constrained_pixel_viewport};
        use crate::display::{RenderScale, internal_render_size};

        let camera = Camera::footnote_test_dev();
        let gameplay = constrained_pixel_viewport(1920, 1080).expect("16:9");
        let matrix = camera.view_proj_column_major();
        // Matches `skeleton_debug` ARM_PLACEHOLDER_WIDTH × CHARACTER_VISUAL_SCALE_115.
        let width = 0.0944 * 1.15;
        let length = 0.40;
        let quad = DrawQuad::oriented(
            [0.0, 0.0],
            [width, length],
            [0.0, -length * 0.5],
            0.0,
            [1.0; 4],
        );
        let world = quad.world_corners();
        let (wmin, wmax) = corners_aabb(world);
        let output = camera.world_aabb_to_gameplay_px(wmin, wmax, gameplay);
        let scales = [RenderScale::P50, RenderScale::P100, RenderScale::P200];
        let mut internals = Vec::new();
        for scale in scales {
            let internal =
                internal_render_size(gameplay.width, gameplay.height, scale, 8192).expect("valid");
            internals.push((internal.width, internal.height));
            assert_eq!(camera.view_proj_column_major(), matrix);
            assert!(corners_eq(quad.world_corners(), world));
            assert!((wmax[0] - wmin[0] - width).abs() < 1e-4);
            let now = camera.world_aabb_to_gameplay_px(wmin, wmax, gameplay);
            for i in 0..4 {
                assert!(
                    (output[i] - now[i]).abs() < 1e-4,
                    "output bounds moved at {scale:?}: {output:?} vs {now:?}"
                );
            }
            let internal_px = width * (internal.width as f32 / camera.viewport_width);
            assert!(
                internal_px > 0.5,
                "limb vanished from the internal grid at {scale:?}"
            );
        }
        assert_ne!(internals[0], internals[1]);
        assert_ne!(internals[1], internals[2]);
        let sampling_50 = width * (internals[0].0 as f32 / camera.viewport_width);
        let sampling_100 = width * (internals[1].0 as f32 / camera.viewport_width);
        let sampling_200 = width * (internals[2].0 as f32 / camera.viewport_width);
        assert!((sampling_100 - 2.0 * sampling_50).abs() < 1e-3);
        assert!((sampling_200 - 4.0 * sampling_50).abs() < 1e-3);
        assert!((sampling_200 - 2.0 * sampling_100).abs() < 1e-3);
        assert_eq!(WorldMsaa::Off.sample_count(), 1);
        assert_eq!(WorldMsaa::X4.sample_count(), 4);
        assert_eq!(WORLD_MSAA_X4, 4);
        assert!(world_format_supports_4x_msaa(
            wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4
                | wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE
        ));
        assert!(!world_format_supports_4x_msaa(
            wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4
        ));
    }
}
