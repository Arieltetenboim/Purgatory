//! Bind-pose authoring templates for the near-arm prototype.
//!
//! Images are diagnostic guides. The JSON manifest is the exact coordinate
//! contract. Procedural sleeve, bracer, and pauldron pictures are not
//! production art.

use image::{Rgba, RgbaImage};
use purgatory_skeleton::{
    HEAD, LOWER_ARM_FRONT, LOWER_LEG_FRONT, TORSO, UPPER_ARM_FRONT, UPPER_LEG_FRONT,
    torso_local_corners,
};

use super::smooth_arm::{
    SmoothSurface, smooth_arm_image, smooth_authoring_view, smooth_manifest_json,
};
use super::weighted_mesh::{BRACER_LOCAL, PAULDRON_LOCAL};

pub(crate) struct ArmAuthoringBundle {
    pub clean: RgbaImage,
    pub mask: RgbaImage,
    pub annotated: RgbaImage,
    pub uv: RgbaImage,
    pub texture: RgbaImage,
    pub sleeve: RgbaImage,
    pub bracer: RgbaImage,
    pub pauldron: RgbaImage,
    pub character_clean: RgbaImage,
    pub character_annotated: RgbaImage,
    pub manifest: String,
}

#[must_use]
pub(crate) fn arm_authoring_bundle() -> ArmAuthoringBundle {
    let view = smooth_authoring_view();
    let landmarks = [view.shoulder, view.elbow, view.wrist];
    let (clean, mask, annotated) = raster_arm(&view.positions, &view.indices, landmarks);
    let texture = smooth_arm_image(SmoothSurface::Skin);
    let sleeve = smooth_arm_image(SmoothSurface::Sleeve);
    let uv = raster_uv(&texture, &view.uvs, landmarks);
    let (character_clean, character_annotated) =
        raster_character(&view.positions, &view.indices, landmarks);
    ArmAuthoringBundle {
        clean,
        mask,
        annotated,
        uv,
        texture,
        sleeve,
        bracer: bracer_local_template(),
        pauldron: pauldron_local_template(),
        character_clean,
        character_annotated,
        manifest: smooth_manifest_json(),
    }
}

pub(crate) fn write_arm_authoring(directory: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(directory).map_err(|err| err.to_string())?;
    let bundle = arm_authoring_bundle();
    let files = [
        ("arm_bind_clean.png", &bundle.clean),
        ("arm_bind_mask.png", &bundle.mask),
        ("arm_topology_annotated.png", &bundle.annotated),
        ("arm_uv_layout.png", &bundle.uv),
        ("arm_texture_canvas.png", &bundle.texture),
        ("sleeve_texture_canvas.png", &bundle.sleeve),
        ("bracer_local.png", &bundle.bracer),
        ("pauldron_local.png", &bundle.pauldron),
        ("character_bind_clean.png", &bundle.character_clean),
        ("character_bind_annotated.png", &bundle.character_annotated),
    ];
    for (name, image) in files {
        image
            .save(directory.join(name))
            .map_err(|err| format!("{name}: {err}"))?;
    }
    std::fs::write(directory.join("manifest.json"), bundle.manifest).map_err(|err| err.to_string())
}

fn raster_arm(
    points: &[[f32; 2]],
    indices: &[u16],
    landmarks: [usize; 3],
) -> (RgbaImage, RgbaImage, RgbaImage) {
    let (origin, scale, width, height) = frame(points, 420.0, 28);
    let mut clean = RgbaImage::new(width, height);
    let mut mask = RgbaImage::new(width, height);
    let mut annotated = RgbaImage::new(width, height);
    for triangle in indices.chunks(3) {
        let a = px(points[usize::from(triangle[0])], origin, scale);
        let b = px(points[usize::from(triangle[1])], origin, scale);
        let c = px(points[usize::from(triangle[2])], origin, scale);
        fill_triangle(&mut clean, a, b, c, Rgba([196, 164, 138, 255]));
        fill_triangle(&mut mask, a, b, c, Rgba([255, 255, 255, 255]));
        fill_triangle(&mut annotated, a, b, c, Rgba([210, 186, 164, 255]));
    }
    for triangle in indices.chunks(3) {
        let corners = [
            px(points[usize::from(triangle[0])], origin, scale),
            px(points[usize::from(triangle[1])], origin, scale),
            px(points[usize::from(triangle[2])], origin, scale),
        ];
        for index in 0..3 {
            draw_line(
                &mut annotated,
                corners[index],
                corners[(index + 1) % 3],
                Rgba([42, 32, 28, 255]),
            );
        }
    }
    paint_dot(
        &mut annotated,
        px(points[landmarks[0]], origin, scale),
        Rgba([210, 48, 42, 255]),
    );
    paint_dot(
        &mut annotated,
        px(points[landmarks[1]], origin, scale),
        Rgba([230, 190, 40, 255]),
    );
    paint_dot(
        &mut annotated,
        px(points[landmarks[2]], origin, scale),
        Rgba([40, 90, 210, 255]),
    );
    (clean, mask, annotated)
}

fn raster_uv(source: &RgbaImage, uvs: &[[f32; 2]], landmarks: [usize; 3]) -> RgbaImage {
    let mut image = source.clone();
    let width = (image.width().saturating_sub(1)) as f32;
    let height = (image.height().saturating_sub(1)) as f32;
    for uv in uvs {
        let x = (uv[0] * width).round() as i32;
        let y = (uv[1] * height).round() as i32;
        paint_dot(&mut image, (x, y), Rgba([20, 20, 20, 180]));
    }
    for (index, color) in [
        (landmarks[0], Rgba([210, 48, 42, 255])),
        (landmarks[1], Rgba([230, 190, 40, 255])),
        (landmarks[2], Rgba([40, 90, 210, 255])),
    ] {
        let uv = uvs[index];
        let x = (uv[0] * width).round() as i32;
        let y = (uv[1] * height).round() as i32;
        paint_dot(&mut image, (x, y), color);
    }
    image
}

fn raster_character(
    positions: &[[f32; 2]],
    indices: &[u16],
    landmarks: [usize; 3],
) -> (RgbaImage, RgbaImage) {
    let world = bind_pose();
    let mut points = Vec::new();
    for bone in [
        UPPER_ARM_FRONT,
        LOWER_ARM_FRONT,
        purgatory_skeleton::HAND_FRONT,
        UPPER_LEG_FRONT,
        LOWER_LEG_FRONT,
        purgatory_skeleton::FOOT_FRONT,
        TORSO,
        HEAD,
    ] {
        if let Some(joint) = world.get(bone) {
            points.push(joint.translation);
        }
    }
    for corner in torso_local_corners(1.0) {
        points.push(world.get(TORSO).unwrap().transform_point(corner));
    }
    for corner in head_local_corners() {
        points.push(world.get(HEAD).unwrap().transform_point(corner));
    }
    points.extend_from_slice(positions);
    let (origin, scale, width, height) = frame(&points, 220.0, 24);
    let mut clean = RgbaImage::new(width, height);
    let mut annotated = RgbaImage::new(width, height);
    let torso = torso_local_corners(1.0).map(|corner| {
        px(
            world.get(TORSO).unwrap().transform_point(corner),
            origin,
            scale,
        )
    });
    let head = head_local_corners().map(|corner| {
        px(
            world.get(HEAD).unwrap().transform_point(corner),
            origin,
            scale,
        )
    });
    fill_quad(&mut clean, torso, Rgba([194, 164, 130, 255]));
    fill_quad(&mut annotated, torso, Rgba([194, 164, 130, 255]));
    fill_quad(&mut clean, head, Rgba([214, 186, 162, 255]));
    fill_quad(&mut annotated, head, Rgba([214, 186, 162, 255]));
    for (parent, child) in [
        (UPPER_ARM_FRONT, LOWER_ARM_FRONT),
        (LOWER_ARM_FRONT, purgatory_skeleton::HAND_FRONT),
        (UPPER_LEG_FRONT, LOWER_LEG_FRONT),
        (LOWER_LEG_FRONT, purgatory_skeleton::FOOT_FRONT),
    ] {
        let a = px(world.get(parent).unwrap().translation, origin, scale);
        let b = px(world.get(child).unwrap().translation, origin, scale);
        draw_line(&mut clean, a, b, Rgba([92, 74, 60, 255]));
        draw_line(&mut annotated, a, b, Rgba([92, 74, 60, 255]));
    }
    for triangle in indices.chunks(3) {
        let corners = [
            px(positions[usize::from(triangle[0])], origin, scale),
            px(positions[usize::from(triangle[1])], origin, scale),
            px(positions[usize::from(triangle[2])], origin, scale),
        ];
        fill_triangle(
            &mut clean,
            corners[0],
            corners[1],
            corners[2],
            Rgba([186, 154, 128, 255]),
        );
        fill_triangle(
            &mut annotated,
            corners[0],
            corners[1],
            corners[2],
            Rgba([186, 154, 128, 255]),
        );
    }
    paint_dot(
        &mut annotated,
        px(positions[landmarks[0]], origin, scale),
        Rgba([210, 48, 42, 255]),
    );
    paint_dot(
        &mut annotated,
        px(positions[landmarks[1]], origin, scale),
        Rgba([230, 190, 40, 255]),
    );
    paint_dot(
        &mut annotated,
        px(positions[landmarks[2]], origin, scale),
        Rgba([40, 90, 210, 255]),
    );
    let shoulder = world.get(UPPER_ARM_FRONT).unwrap();
    let forearm = world.get(LOWER_ARM_FRONT).unwrap();
    stroke_quad(
        &mut annotated,
        PAULDRON_LOCAL.map(|corner| px(shoulder.transform_point(corner), origin, scale)),
        Rgba([70, 64, 58, 255]),
    );
    stroke_quad(
        &mut annotated,
        BRACER_LOCAL.map(|corner| px(forearm.transform_point(corner), origin, scale)),
        Rgba([112, 74, 46, 255]),
    );
    (clean, annotated)
}

fn bracer_local_template() -> RgbaImage {
    local_plate(BRACER_LOCAL, [112, 74, 46, 255])
}

fn pauldron_local_template() -> RgbaImage {
    local_plate(PAULDRON_LOCAL, [86, 78, 70, 255])
}

fn local_plate(corners: [[f32; 2]; 4], fill: [u8; 4]) -> RgbaImage {
    let mut points = corners.to_vec();
    points.push([0.0, 0.0]);
    let (origin, scale, width, height) = frame(&points, 900.0, 16);
    let mut image = RgbaImage::new(width, height);
    let painted = corners.map(|corner| px(corner, origin, scale));
    fill_quad(&mut image, painted, Rgba(fill));
    stroke_quad(&mut image, painted, Rgba([32, 24, 20, 255]));
    paint_dot(
        &mut image,
        px([0.0, 0.0], origin, scale),
        Rgba([255, 0, 255, 255]),
    );
    image
}

fn bind_pose() -> purgatory_skeleton::WorldPose {
    let def = purgatory_skeleton::humanoid_v0();
    let local = purgatory_skeleton::LocalPose::from_bind(def);
    let mut world = purgatory_skeleton::WorldPose::new(def);
    purgatory_skeleton::evaluate(def, &local, &mut world).expect("bind pose");
    world
}

fn head_local_corners() -> [[f32; 2]; 4] {
    let width = 0.14 * 2.0 * 1.10;
    let height = 0.16 * 2.0;
    [
        [-width * 0.38, 0.0],
        [width * 0.38, 0.0],
        [width * 0.56, height],
        [-width * 0.22, height],
    ]
}

fn frame(points: &[[f32; 2]], scale: f32, pad: i32) -> ([f32; 2], f32, u32, u32) {
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for point in points {
        min_x = min_x.min(point[0]);
        min_y = min_y.min(point[1]);
        max_x = max_x.max(point[0]);
        max_y = max_y.max(point[1]);
    }
    let width = ((max_x - min_x) * scale).ceil() as i32 + pad * 2;
    let height = ((max_y - min_y) * scale).ceil() as i32 + pad * 2;
    let origin = [pad as f32 - min_x * scale, pad as f32 + max_y * scale];
    (origin, scale, width.max(1) as u32, height.max(1) as u32)
}

fn px(point: [f32; 2], origin: [f32; 2], scale: f32) -> (i32, i32) {
    let x = origin[0] + point[0] * scale;
    let y = origin[1] - point[1] * scale;
    (x.round() as i32, y.round() as i32)
}

fn fill_quad(image: &mut RgbaImage, corners: [(i32, i32); 4], color: Rgba<u8>) {
    fill_triangle(image, corners[0], corners[1], corners[2], color);
    fill_triangle(image, corners[0], corners[2], corners[3], color);
}

fn stroke_quad(image: &mut RgbaImage, corners: [(i32, i32); 4], color: Rgba<u8>) {
    for index in 0..4 {
        draw_line(image, corners[index], corners[(index + 1) % 4], color);
    }
}

fn fill_triangle(
    image: &mut RgbaImage,
    a: (i32, i32),
    b: (i32, i32),
    c: (i32, i32),
    color: Rgba<u8>,
) {
    let min_x = a.0.min(b.0).min(c.0).max(0);
    let max_x = a.0.max(b.0).max(c.0).min(image.width() as i32 - 1);
    let min_y = a.1.min(b.1).min(c.1).max(0);
    let max_y = a.1.max(b.1).max(c.1).min(image.height() as i32 - 1);
    let area = edge(a, b, c);
    if area == 0 {
        return;
    }
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let p = (x, y);
            let w0 = edge(b, c, p);
            let w1 = edge(c, a, p);
            let w2 = edge(a, b, p);
            let inside = if area > 0 {
                w0 >= 0 && w1 >= 0 && w2 >= 0
            } else {
                w0 <= 0 && w1 <= 0 && w2 <= 0
            };
            if inside {
                image.put_pixel(x as u32, y as u32, color);
            }
        }
    }
}

fn edge(a: (i32, i32), b: (i32, i32), c: (i32, i32)) -> i32 {
    (c.0 - a.0) * (b.1 - a.1) - (c.1 - a.1) * (b.0 - a.0)
}

fn draw_line(image: &mut RgbaImage, mut a: (i32, i32), b: (i32, i32), color: Rgba<u8>) {
    let dx = (b.0 - a.0).abs();
    let dy = (b.1 - a.1).abs();
    let sx = if a.0 < b.0 { 1 } else { -1 };
    let sy = if a.1 < b.1 { 1 } else { -1 };
    let mut err = dx - dy;
    loop {
        if a.0 >= 0 && a.1 >= 0 && (a.0 as u32) < image.width() && (a.1 as u32) < image.height() {
            image.put_pixel(a.0 as u32, a.1 as u32, color);
        }
        if a == b {
            break;
        }
        let doubled = err * 2;
        if doubled > -dy {
            err -= dy;
            a.0 += sx;
        }
        if doubled < dx {
            err += dx;
            a.1 += sy;
        }
    }
}

fn paint_dot(image: &mut RgbaImage, center: (i32, i32), color: Rgba<u8>) {
    for y in -2..=2 {
        for x in -2..=2 {
            let px = center.0 + x;
            let py = center.1 + y;
            if px >= 0 && py >= 0 && (px as u32) < image.width() && (py as u32) < image.height() {
                image.put_pixel(px as u32, py as u32, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_matches_the_fixture_and_is_not_production_art() {
        let bundle = arm_authoring_bundle();
        let value: serde_json::Value = serde_json::from_str(&bundle.manifest).unwrap();
        assert_eq!(value["status"], "smooth_art_candidate");
        assert_eq!(value["not_production_art"], true);
        assert_eq!(value["mesh"]["rows"], 97);
        assert_eq!(value["mesh"]["columns"], 17);
        assert_eq!(value["mesh"]["vertices"].as_array().unwrap().len(), 17 * 97);
        assert_eq!(value["mesh"]["triangles"].as_array().unwrap().len(), 3072);
        assert_eq!(
            value["coordinate_space"]["texture"]["skin"]["width"],
            bundle.texture.width()
        );
        assert!(bundle.texture.width() > 64);
        assert!(
            value["deformation"]
                .as_str()
                .unwrap()
                .contains("curved centerline")
        );
        assert!(bundle.mask.pixels().any(|pixel| pixel[3] == 255));
        assert!(bundle.clean.pixels().any(|pixel| pixel[3] == 0));
        assert!(bundle.bracer.width() > 8);
        assert!(bundle.pauldron.width() > 8);
    }

    #[test]
    fn export_templates_when_requested() {
        let Some(directory) = std::env::var_os("PURGATORY_EXPORT_ARM_TEMPLATES") else {
            return;
        };
        write_arm_authoring(std::path::Path::new(&directory)).unwrap();
    }
}
