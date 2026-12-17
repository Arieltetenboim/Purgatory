//! Map Lab-owned gameplay authoring schema.
//!
//! Visual composition stays in Tiled. Gameplay authoring such as footholds
//! stays in PURGATORY-owned data and is compiled separately into runtime maps.

use serde::{Deserialize, Serialize};

pub const MAP_GAMEPLAY_AUTHORING_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FootholdKind {
    OneWay,
    Solid,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FootholdPath {
    pub id: String,
    pub kind: FootholdKind,
    pub drop_through: bool,
    pub points: Vec<[f32; 2]>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GameplaySpawnPoint {
    pub id: String,
    pub position: [f32; 2],
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GameplayRestore {
    pub policy: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_map: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_point: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MapGameplayAuthoring {
    pub schema_version: u32,
    pub map_authored: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub foothold_paths: Vec<FootholdPath>,
    #[serde(default)]
    pub spawn_points: Vec<GameplaySpawnPoint>,
    /// Login restore. Absent on a new map; not invented to satisfy runtime entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore: Option<GameplayRestore>,
}

impl MapGameplayAuthoring {
    #[must_use]
    pub fn empty(map_authored: impl Into<String>) -> Self {
        let map_authored = map_authored.into();
        Self {
            schema_version: MAP_GAMEPLAY_AUTHORING_SCHEMA_VERSION,
            name: map_authored.clone(),
            map_authored,
            foothold_paths: Vec::new(),
            spawn_points: Vec::new(),
            restore: None,
        }
    }
}

/// Match tolerance used when aligning spawn / floor-contact points to FOOTNOTE surfaces.
pub const FOOTHOLD_SURFACE_TOLERANCE: f32 = 0.05;

/// Surface Y values of non-vertical foothold segments that cover `x`.
#[must_use]
pub fn foothold_surface_ys_at(paths: &[FootholdPath], x: f32) -> Vec<f32> {
    let mut surfaces = Vec::new();
    for foothold in paths {
        for pair in foothold.points.windows(2) {
            let start = pair[0];
            let end = pair[1];
            let dx = end[0] - start[0];
            if dx.abs() <= f32::EPSILON {
                continue;
            }
            let min_x = start[0].min(end[0]);
            let max_x = start[0].max(end[0]);
            if x < min_x || x > max_x {
                continue;
            }
            let t = (x - start[0]) / dx;
            surfaces.push(start[1] + (end[1] - start[1]) * t);
        }
    }
    surfaces
}

/// True when `floor_position` is a ground-contact point on an authored foothold surface.
#[must_use]
pub fn is_foothold_floor_contact(
    paths: &[FootholdPath],
    floor_position: [f32; 2],
    tolerance: f32,
) -> bool {
    foothold_surface_ys_at(paths, floor_position[0])
        .into_iter()
        .any(|surface_y| (surface_y - floor_position[1]).abs() <= tolerance)
}

/// True when `position` sits inside a solid vertical foothold face (a wall).
///
/// Corner contact on a floor that meets a wall is allowed: only mid-face overlap counts.
#[must_use]
pub fn is_inside_solid_wall(paths: &[FootholdPath], position: [f32; 2], half_width: f32) -> bool {
    for foothold in paths {
        if foothold.kind != FootholdKind::Solid {
            continue;
        }
        for pair in foothold.points.windows(2) {
            let start = pair[0];
            let end = pair[1];
            let dx = end[0] - start[0];
            if dx.abs() > f32::EPSILON {
                continue;
            }
            let wall_x = start[0];
            if (position[0] - wall_x).abs() > half_width {
                continue;
            }
            let min_y = start[1].min(end[1]);
            let max_y = start[1].max(end[1]);
            // Strict interior of the vertical face — corners remain floor-legal.
            if position[1] > min_y + FOOTHOLD_SURFACE_TOLERANCE
                && position[1] < max_y - FOOTHOLD_SURFACE_TOLERANCE
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_authoring_is_versioned_and_map_owned() {
        let authoring = MapGameplayAuthoring::empty("map.map1");
        assert_eq!(
            authoring.schema_version,
            MAP_GAMEPLAY_AUTHORING_SCHEMA_VERSION
        );
        assert_eq!(authoring.map_authored, "map.map1");
        assert_eq!(authoring.name, "map.map1");
        assert!(authoring.foothold_paths.is_empty());
        assert!(authoring.spawn_points.is_empty());
    }

    #[test]
    fn spawn_point_serializes_stably() {
        let spawn = GameplaySpawnPoint {
            id: "default".to_owned(),
            position: [12.5, 3.0],
        };
        let json = serde_json::to_string(&spawn).unwrap();
        assert!(json.contains("\"id\":\"default\""));
        assert!(json.contains("\"position\":[12.5,3.0]"));
    }

    #[test]
    fn foothold_kind_serializes_stably() {
        assert_eq!(
            serde_json::to_string(&FootholdKind::OneWay).unwrap(),
            "\"one_way\""
        );
        assert_eq!(
            serde_json::to_string(&FootholdKind::Solid).unwrap(),
            "\"solid\""
        );
    }

    #[test]
    fn map4_proposed_monster_point_is_floating_until_snapped_to_surface() {
        // Horizontal-only solids (Issue #169): vertical step connectors are authored
        // as separate wall paths when needed, never as floor polyline corners.
        let paths = vec![
            FootholdPath {
                id: "foothold.floor".into(),
                kind: FootholdKind::Solid,
                drop_through: false,
                points: vec![[6.8, 4.08], [25.6, 4.08]],
            },
            FootholdPath {
                id: "foothold.wall".into(),
                kind: FootholdKind::Solid,
                drop_through: false,
                points: vec![[6.8, 5.28], [6.8, 4.08]],
            },
            FootholdPath {
                id: "foothold.one_way".into(),
                kind: FootholdKind::OneWay,
                drop_through: true,
                points: vec![[7.8, 6.48], [14.2, 6.48]],
            },
        ];
        let surfaces = foothold_surface_ys_at(&paths, 10.93);
        assert!(surfaces.iter().any(|y| (*y - 6.48).abs() < 1e-4));
        assert!(surfaces.iter().any(|y| (*y - 4.08).abs() < 1e-4));
        assert!(!is_foothold_floor_contact(
            &paths,
            [10.93, 6.8],
            FOOTHOLD_SURFACE_TOLERANCE
        ));
        assert!(is_foothold_floor_contact(
            &paths,
            [10.93, 6.48],
            FOOTHOLD_SURFACE_TOLERANCE
        ));
        assert!(!is_inside_solid_wall(&paths, [10.93, 6.48], 0.4));
        assert!(is_inside_solid_wall(&paths, [6.8, 4.7], 0.4));
    }
}
