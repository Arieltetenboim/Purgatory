//! Presentation scale helpers shared by Master V1 deform.

/// Baseline character presentation scale (game default).
pub const CHARACTER_VISUAL_SCALE_115: f32 = 1.15;
pub const CHARACTER_VISUAL_SCALE_1: f32 = 1.0;
pub const CHARACTER_VISUAL_SCALE_2: f32 = 2.0;
pub const CHARACTER_VISUAL_SCALE_3: f32 = 3.0;
pub const CHARACTER_VISUAL_SCALE_4: f32 = 4.0;

/// Snap unknown scales to the nearest known preview scale (default 1.15×).
#[must_use]
pub fn sanitize_preview_scale(scale: f32) -> f32 {
    const KNOWN: [f32; 5] = [
        CHARACTER_VISUAL_SCALE_1,
        CHARACTER_VISUAL_SCALE_2,
        CHARACTER_VISUAL_SCALE_3,
        CHARACTER_VISUAL_SCALE_4,
        CHARACTER_VISUAL_SCALE_115,
    ];
    for known in KNOWN {
        if (scale - known).abs() < 1.0e-4 {
            return known;
        }
    }
    CHARACTER_VISUAL_SCALE_115
}

/// Scale a world point about the skeleton root.
#[must_use]
pub fn scale_about_root(point: [f32; 2], root: [f32; 2], scale: f32) -> [f32; 2] {
    let s = sanitize_preview_scale(scale);
    [
        root[0] + (point[0] - root[0]) * s,
        root[1] + (point[1] - root[1]) * s,
    ]
}

/// Inverse of [`scale_about_root`].
#[must_use]
pub fn unscale_about_root(point: [f32; 2], root: [f32; 2], scale: f32) -> [f32; 2] {
    let s = sanitize_preview_scale(scale);
    if s.abs() < 1.0e-8 {
        return root;
    }
    [
        root[0] + (point[0] - root[0]) / s,
        root[1] + (point[1] - root[1]) / s,
    ]
}
