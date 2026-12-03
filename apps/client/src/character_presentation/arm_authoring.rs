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

use super::weighted_mesh::{
    ANATOMICAL_ARM_KEY, ARM_ROW_ELBOW, ARM_ROW_SHOULDER, ARM_ROW_WRIST, BRACER_LOCAL,
    DIAGNOSTIC_HEIGHT, DIAGNOSTIC_WIDTH, PAULDRON_LOCAL, SLEEVE_ARM_KEY, anatomical_arm_image,
    arm_joint_indices, near_arm_mesh, sleeve_arm_image,
};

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
    let mesh = near_arm_mesh();
    let joints = arm_joint_indices();
    let (clean, mask, annotated) = raster_arm(mesh, joints);
    let uv = raster_uv(mesh, joints);
    let (character_clean, character_annotated) = raster_character(mesh, joints);
    let manifest = manifest_json(mesh, joints);
    ArmAuthoringBundle {
        clean,
        mask,
        annotated,
        uv,
        texture: anatomical_arm_image(),
        sleeve: sleeve_arm_image(),
        bracer: bracer_local_template(),
        pauldron: pauldron_local_template(),
        character_clean,
        character_annotated,
        manifest,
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

fn manifest_json(mesh: &super::weighted_mesh::WeightedMesh, joints: [usize; 7]) -> String {
    let vertices: Vec<serde_json::Value> = mesh
        .vertices()
        .iter()
        .enumerate()
        .map(|(index, vertex)| {
            serde_json::json!({
                "index": index,
                "position": vertex.position,
                "uv": vertex.uv,
                "weights": vertex.influence_slice().iter().map(|influence| {
                    serde_json::json!({
                        "bone": influence.bone.as_usize(),
                        "weight": influence.weight,
                    })
                }).collect::<Vec<_>>(),
            })
        })
        .collect();
    let triangles: Vec<[u16; 3]> = mesh
        .indices()
        .chunks(3)
        .map(|triangle| [triangle[0], triangle[1], triangle[2]])
        .collect();
    let shoulder = mesh.vertices()[joints[ARM_ROW_SHOULDER]].position;
    let elbow = mesh.vertices()[joints[ARM_ROW_ELBOW]].position;
    let wrist = mesh.vertices()[joints[ARM_ROW_WRIST]].position;
    let value = serde_json::json!({
        "kind": "purgatory_arm_v2_authoring",
        "status": "diagnostic_template",
        "not_production_art": true,
        "reference_image": "Graphic/character/reference/approved_clothed_chibi_beside_mannequin.png",
        "coordinate_space": {
            "bind_world": "Humanoid v0 bind, root at the origin, +Y up, +X toward screen right, right-facing",
            "texture": {
                "width": DIAGNOSTIC_WIDTH,
                "height": DIAGNOSTIC_HEIGHT,
                "origin": "pixel (0,0) is U=0 V=0, the outer shoulder",
                "u": "0 outer side, 0.5 bone column, 1 inner side",
                "v": "0 shoulder joint, 1 wrist joint, increasing toward the wrist",
                "row_zero": "top of the PNG"
            },
            "attachment": "bone local, +Y up, the child bone lies toward -Y, pivot at the bone origin",
            "template_png": "+Y is up. Magenta marks an attachment pivot."
        },
        "mesh": {
            "rows": 7,
            "columns": 3,
            "note": "Current near-arm fixture, not an engine vertex limit.",
            "vertices": vertices,
            "triangles": triangles
        },
        "landmarks": {
            "shoulder": { "vertex": joints[ARM_ROW_SHOULDER], "position": shoulder, "color": "red" },
            "elbow": { "vertex": joints[ARM_ROW_ELBOW], "position": elbow, "color": "yellow" },
            "wrist": { "vertex": joints[ARM_ROW_WRIST], "position": wrist, "color": "blue" }
        },
        "textures": {
            "anatomical": ANATOMICAL_ARM_KEY,
            "sleeve": SLEEVE_ARM_KEY
        },
        "attachments": {
            "bracer": {
                "bone": "lower_arm_front",
                "behavior": "rigid",
                "local_corners": BRACER_LOCAL,
                "pivot": [0.0, 0.0]
            },
            "pauldron": {
                "bone": "upper_arm_front",
                "behavior": "rigid",
                "local_corners": PAULDRON_LOCAL,
                "pivot": [0.0, 0.0],
                "note": "Stays on the outer shoulder. +Y extent is 0.006 so a forward upper-arm swing does not enter the head. A large attack swing still carries this rigid plate across the torso; that is a parent-bone limit, not a second shoulder bone."
            }
        }
    });
    serde_json::to_string_pretty(&value).expect("authoring manifest serializes")
}

fn raster_arm(
    mesh: &super::weighted_mesh::WeightedMesh,
    joints: [usize; 7],
) -> (RgbaImage, RgbaImage, RgbaImage) {
    let points: Vec<[f32; 2]> = mesh
        .vertices()
        .iter()
        .map(|vertex| vertex.position)
        .collect();
    let (origin, scale, width, height) = frame(&points, 420.0, 28);
    let mut clean = RgbaImage::new(width, height);
    let mut mask = RgbaImage::new(width, height);
    let mut annotated = RgbaImage::new(width, height);
    for triangle in mesh.indices().chunks(3) {
        let a = px(points[usize::from(triangle[0])], origin, scale);
        let b = px(points[usize::from(triangle[1])], origin, scale);
        let c = px(points[usize::from(triangle[2])], origin, scale);
        fill_triangle(&mut clean, a, b, c, Rgba([196, 164, 138, 255]));
        fill_triangle(&mut mask, a, b, c, Rgba([255, 255, 255, 255]));
        fill_triangle(&mut annotated, a, b, c, Rgba([210, 186, 164, 255]));
    }
    for triangle in mesh.indices().chunks(3) {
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
        px(points[joints[ARM_ROW_SHOULDER]], origin, scale),
        Rgba([210, 48, 42, 255]),
    );
    paint_dot(
        &mut annotated,
        px(points[joints[ARM_ROW_ELBOW]], origin, scale),
        Rgba([230, 190, 40, 255]),
    );
    paint_dot(
        &mut annotated,
        px(points[joints[ARM_ROW_WRIST]], origin, scale),
        Rgba([40, 90, 210, 255]),
    );
    (clean, mask, annotated)
}

fn raster_uv(mesh: &super::weighted_mesh::WeightedMesh, joints: [usize; 7]) -> RgbaImage {
    let scale = 4u32;
    let mut image = RgbaImage::new(DIAGNOSTIC_WIDTH * scale, DIAGNOSTIC_HEIGHT * scale);
    let source = anatomical_arm_image();
    for y in 0..DIAGNOSTIC_HEIGHT {
        for x in 0..DIAGNOSTIC_WIDTH {
            let pixel = *source.get_pixel(x, y);
            for oy in 0..scale {
                for ox in 0..scale {
                    image.put_pixel(x * scale + ox, y * scale + oy, pixel);
                }
            }
        }
    }
    for vertex in mesh.vertices() {
        let x = (vertex.uv[0] * (DIAGNOSTIC_WIDTH - 1) as f32 * scale as f32).round() as i32;
        let y = (vertex.uv[1] * (DIAGNOSTIC_HEIGHT - 1) as f32 * scale as f32).round() as i32;
        paint_dot(&mut image, (x, y), Rgba([20, 20, 20, 255]));
    }
    for (index, color) in [
        (joints[ARM_ROW_SHOULDER], Rgba([210, 48, 42, 255])),
        (joints[ARM_ROW_ELBOW], Rgba([230, 190, 40, 255])),
        (joints[ARM_ROW_WRIST], Rgba([40, 90, 210, 255])),
    ] {
        let vertex = &mesh.vertices()[index];
        let x = (vertex.uv[0] * (DIAGNOSTIC_WIDTH - 1) as f32 * scale as f32).round() as i32;
        let y = (vertex.uv[1] * (DIAGNOSTIC_HEIGHT - 1) as f32 * scale as f32).round() as i32;
        paint_dot(&mut image, (x, y), color);
    }
    image
}

fn raster_character(
    mesh: &super::weighted_mesh::WeightedMesh,
    joints: [usize; 7],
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
    points.extend(mesh.vertices().iter().map(|vertex| vertex.position));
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
    let arm: Vec<[f32; 2]> = mesh
        .vertices()
        .iter()
        .map(|vertex| vertex.position)
        .collect();
    for triangle in mesh.indices().chunks(3) {
        let corners = [
            px(arm[usize::from(triangle[0])], origin, scale),
            px(arm[usize::from(triangle[1])], origin, scale),
            px(arm[usize::from(triangle[2])], origin, scale),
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
        px(arm[joints[ARM_ROW_SHOULDER]], origin, scale),
        Rgba([210, 48, 42, 255]),
    );
    paint_dot(
        &mut annotated,
        px(arm[joints[ARM_ROW_ELBOW]], origin, scale),
        Rgba([230, 190, 40, 255]),
    );
    paint_dot(
        &mut annotated,
        px(arm[joints[ARM_ROW_WRIST]], origin, scale),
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
        assert_eq!(value["status"], "diagnostic_template");
        assert_eq!(value["not_production_art"], true);
        assert_eq!(
            value["mesh"]["vertices"].as_array().unwrap().len(),
            near_arm_mesh().vertices().len()
        );
        assert_eq!(
            value["mesh"]["triangles"].as_array().unwrap().len() * 3,
            near_arm_mesh().indices().len()
        );
        assert_eq!(value["coordinate_space"]["texture"]["width"], 64);
        assert_eq!(value["coordinate_space"]["texture"]["height"], 160);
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
