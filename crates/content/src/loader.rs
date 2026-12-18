//! Filesystem JSON loader. Not used on the simulation tick.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::ability::{ABILITY_CONTENT_SCHEMA_VERSION, validate_ability_catalog_identity};
use crate::dialogue;
use crate::domain::ContentDomain;
use crate::equipment::{
    AnchorPoint, BoneTarget, CorrectionOffset, CoverageMode, EQUIPMENT_CONTENT_SCHEMA_VERSION,
    EquipmentDefinition, EquipmentPresentation, PresentationAttachment, ViewVisuals,
    validate_equipment_definition,
};
use crate::error::{ContentError, ValidationIssue};
use crate::item::{
    ITEM_CONTENT_SCHEMA_VERSION, ITEM_PRESENTATION_SCHEMA_VERSION, ItemCategory, ItemDefinition,
    ItemPresentation, validate_item_definition, validate_item_presentation,
};
use crate::map_authoring::{catalog_allocates_map, load_map_authoring};
use crate::map_gameplay_authoring::{
    FootholdKind, MAP_GAMEPLAY_AUTHORING_SCHEMA_VERSION, MapGameplayAuthoring,
};
use crate::monster::{
    MONSTER_CONTENT_SCHEMA_VERSION, MonsterBehavior, MonsterCollisionBounds, MonsterDefinition,
    MonsterDropEntry, MonsterPresentationDefinition, validate_monster_definition,
    validate_monster_presentation,
};
use crate::registry::ContentRegistry;
use crate::schema::{
    CONTENT_SCHEMA_VERSION, EntityDefinition, MapDefinition, MapPlatform, PLACEMENT_SCHEMA_VERSION,
    Placement, PlacementKind, PortalLink, RestorePolicy, SpawnPoint, TransitionRef,
};
use purgatory_common::{ContentId, ContentKind, allocated_id_for_label, validate_authored_id};
use purgatory_simulation::{
    AbilityActivation, AbilityDefinition, AbilityDelivery, AbilityEffect, AbilityPresentation,
    AbilityTiming, EquipmentSlot, InteractableKind, PlatformKind, WorldBounds,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoadMode {
    /// Client-safe: maps + shared entities + shared equipment + shared abilities.
    Shared,
    /// Server: shared + server-only entities and placements.
    Full,
}

#[must_use]
pub fn default_content_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("content")
}

pub fn load_registry(root: &Path, mode: LoadMode) -> Result<ContentRegistry, ContentError> {
    let mut registry = ContentRegistry::new();
    let mut issues = Vec::new();
    load_dir(
        &mut registry,
        &mut issues,
        &root.join("shared").join("entities"),
        ContentDomain::Shared,
        Kind::Entity,
    );
    let mut known_maps = HashMap::new();
    load_authored_maps(&mut registry, &mut issues, root, &mut known_maps);
    load_map_gameplay_tree(
        &mut registry,
        &mut issues,
        &root.join("authoring").join("maps"),
        &known_maps,
    );
    load_dir(
        &mut registry,
        &mut issues,
        &root.join("shared").join("items"),
        ContentDomain::Shared,
        Kind::Item,
    );
    load_dir(
        &mut registry,
        &mut issues,
        &root.join("shared").join("item_presentation"),
        ContentDomain::Shared,
        Kind::ItemPresentation,
    );
    load_dir(
        &mut registry,
        &mut issues,
        &root.join("shared").join("equipment"),
        ContentDomain::Shared,
        Kind::Equipment,
    );
    load_dir(
        &mut registry,
        &mut issues,
        &root.join("shared").join("equipment_presentation"),
        ContentDomain::Shared,
        Kind::EquipmentPresentation,
    );
    load_dir(
        &mut registry,
        &mut issues,
        &root.join("shared").join("abilities"),
        ContentDomain::Shared,
        Kind::Ability,
    );
    load_npc_authoring_tree(
        &mut registry,
        &mut issues,
        &root.join("authoring").join("npcs"),
        mode,
    );
    load_monster_tree(
        &mut registry,
        &mut issues,
        &root.join("definitions").join("monsters"),
        mode,
    );
    if mode == LoadMode::Full {
        load_dir(
            &mut registry,
            &mut issues,
            &root.join("server").join("entities"),
            ContentDomain::ServerOnly,
            Kind::Entity,
        );
        load_dir(
            &mut registry,
            &mut issues,
            &root.join("server").join("placements"),
            ContentDomain::ServerOnly,
            Kind::Placements,
        );
    }
    if !issues.is_empty() {
        return Err(ContentError { issues });
    }
    registry.finish()?;
    Ok(registry)
}

fn load_authored_maps(
    registry: &mut ContentRegistry,
    issues: &mut Vec<ValidationIssue>,
    root: &Path,
    known_maps: &mut HashMap<String, u32>,
) {
    let authoring = root.join("authoring").join("maps");
    let mut sidecars = match fs::read_dir(&authoring) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(".purgatory-map.json"))
            })
            .collect::<Vec<_>>(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => {
            issues.push(ValidationIssue::new(
                authoring.display().to_string(),
                "-",
                "io",
                error.to_string(),
            ));
            Vec::new()
        }
    };
    sidecars.sort();

    let catalog_path = root.join("CONTENT_ID_CATALOG.md");
    let catalog = if sidecars.is_empty() {
        None
    } else {
        match fs::read_to_string(&catalog_path) {
            Ok(text) => Some(text),
            Err(error) => {
                issues.push(ValidationIssue::new(
                    catalog_path.display().to_string(),
                    "-",
                    "io",
                    error.to_string(),
                ));
                None
            }
        }
    };

    for path in &sidecars {
        match load_map_authoring(path) {
            Ok(source) => {
                let allocated = catalog
                    .as_ref()
                    .is_some_and(|text| catalog_allocates_map(text, source.content_id, &source.id));
                if !allocated {
                    issues.push(ValidationIssue::new(
                        path.display().to_string(),
                        &source.id,
                        "content_id",
                        "ContentId allocation is not recorded in the catalog",
                    ));
                    continue;
                }
                known_maps.insert(source.id, source.content_id);
            }
            Err(error) => issues.extend(error.issues),
        }
    }

    let maps_dir = root.join("shared").join("maps");
    let mut projections = match fs::read_dir(&maps_dir) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect::<Vec<_>>(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => {
            issues.push(ValidationIssue::new(
                maps_dir.display().to_string(),
                "-",
                "io",
                error.to_string(),
            ));
            Vec::new()
        }
    };
    projections.sort();

    let mut inserted = HashSet::new();
    let mut failed = HashSet::new();
    for path in projections {
        let stem = path
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("-")
            .to_owned();
        if known_maps.contains_key(&stem) {
            failed.insert(stem.clone());
        }
        match fs::read_to_string(&path)
            .map_err(|error| ContentError::from_io(&path, &error))
            .and_then(|text| parse::<RawMap>(&path, &text))
            .and_then(|raw| raw.into_def(&path, ContentDomain::Shared))
        {
            Ok(mut def) => {
                failed.remove(&def.authored_id);
                let Some(content_id) = known_maps.get(&def.authored_id).copied() else {
                    issues.push(ValidationIssue::new(
                        path.display().to_string(),
                        &def.authored_id,
                        "id",
                        "runtime projection has no map sidecar",
                    ));
                    continue;
                };
                if def.content_id.raw() != Some(content_id) {
                    issues.push(ValidationIssue::new(
                        path.display().to_string(),
                        &def.authored_id,
                        "content_id",
                        "runtime projection does not match the map sidecar",
                    ));
                    failed.insert(def.authored_id);
                    continue;
                }
                def.spawn_points.clear();
                def.foothold_paths.clear();
                def.restore = None;
                def.debug_name = def.authored_id.clone();
                if let Err(error) = registry.insert_map(def) {
                    issues.extend(error.issues);
                    failed.insert(stem);
                    continue;
                }
                inserted.insert(stem);
            }
            Err(error) => issues.extend(error.issues),
        }
    }

    let mut missing: Vec<_> = known_maps
        .keys()
        .filter(|id| !inserted.contains(*id) && !failed.contains(*id))
        .cloned()
        .collect();
    missing.sort();
    for id in missing {
        issues.push(ValidationIssue::new(
            maps_dir.join(format!("{id}.json")).display().to_string(),
            &id,
            "bounds",
            "compiled map bounds are missing",
        ));
    }
}

fn load_map_gameplay_tree(
    registry: &mut ContentRegistry,
    issues: &mut Vec<ValidationIssue>,
    root: &Path,
    known_maps: &HashMap<String, u32>,
) {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            issues.push(ValidationIssue::new(
                root.display().to_string(),
                "-",
                "io",
                error.to_string(),
            ));
            return;
        }
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|name| name.ends_with(".gameplay.json"))
        })
        .collect();
    paths.sort();

    for path in paths {
        let result = fs::read_to_string(&path)
            .map_err(|error| ContentError::from_io(&path, &error))
            .and_then(|text| parse::<MapGameplayAuthoring>(&path, &text))
            .and_then(|gameplay| {
                if gameplay.schema_version != MAP_GAMEPLAY_AUTHORING_SCHEMA_VERSION {
                    return Err(ContentError::from_path(
                        path.clone(),
                        &gameplay.map_authored,
                        "schema_version",
                        format!(
                            "unsupported gameplay schema version {} (want {})",
                            gameplay.schema_version, MAP_GAMEPLAY_AUTHORING_SCHEMA_VERSION
                        ),
                    ));
                }
                let Some(map) = registry.map(&gameplay.map_authored) else {
                    if known_maps.contains_key(&gameplay.map_authored) {
                        return Err(ContentError::from_path(
                            path.clone(),
                            &gameplay.map_authored,
                            "map_authored",
                            "compiled map bounds are missing",
                        ));
                    }
                    return Err(ContentError::from_path(
                        path.clone(),
                        &gameplay.map_authored,
                        "map_authored",
                        "unknown map",
                    ));
                };
                let bounds = map.bounds;
                let mut ids = std::collections::HashSet::new();
                for foothold in &gameplay.foothold_paths {
                    if foothold.id.trim().is_empty() || !ids.insert(foothold.id.as_str()) {
                        return Err(ContentError::from_path(
                            path.clone(),
                            &gameplay.map_authored,
                            "foothold_paths.id",
                            "foothold path ids must be non-empty and unique",
                        ));
                    }
                    if foothold.points.len() < 2 {
                        return Err(ContentError::from_path(
                            path.clone(),
                            &gameplay.map_authored,
                            "foothold_paths.points",
                            format!("{} needs at least two points", foothold.id),
                        ));
                    }
                    if foothold.kind == FootholdKind::Solid && foothold.drop_through {
                        return Err(ContentError::from_path(
                            path.clone(),
                            &gameplay.map_authored,
                            "foothold_paths.drop_through",
                            format!("{}: Solid footholds cannot be drop-through", foothold.id),
                        ));
                    }
                    for point in &foothold.points {
                        if !point[0].is_finite()
                            || !point[1].is_finite()
                            || point[0] < bounds.min_x
                            || point[0] > bounds.max_x
                            || point[1] < bounds.min_y
                            || point[1] > bounds.max_y
                        {
                            return Err(ContentError::from_path(
                                path.clone(),
                                &gameplay.map_authored,
                                "foothold_paths.points",
                                format!("{} contains a point outside map bounds", foothold.id),
                            ));
                        }
                    }
                    if foothold.points.windows(2).any(|pair| pair[0] == pair[1]) {
                        return Err(ContentError::from_path(
                            path.clone(),
                            &gameplay.map_authored,
                            "foothold_paths.points",
                            format!("{} contains a zero-length segment", foothold.id),
                        ));
                    }
                }
                let mut spawn_ids = std::collections::HashSet::new();
                for spawn in &gameplay.spawn_points {
                    if spawn.id.trim().is_empty() || !spawn_ids.insert(spawn.id.as_str()) {
                        return Err(ContentError::from_path(
                            path.clone(),
                            &gameplay.map_authored,
                            "spawn_points.id",
                            "spawn point ids must be non-empty and unique",
                        ));
                    }
                    if !spawn.position[0].is_finite()
                        || !spawn.position[1].is_finite()
                        || spawn.position[0] < bounds.min_x
                        || spawn.position[0] > bounds.max_x
                        || spawn.position[1] < bounds.min_y
                        || spawn.position[1] > bounds.max_y
                    {
                        return Err(ContentError::from_path(
                            path.clone(),
                            &gameplay.map_authored,
                            "spawn_points.position",
                            format!("{} is outside map bounds", spawn.id),
                        ));
                    }
                }
                if !gameplay.spawn_points.is_empty()
                    && !gameplay
                        .spawn_points
                        .iter()
                        .any(|spawn| spawn.id == "default")
                {
                    return Err(ContentError::from_path(
                        path.clone(),
                        &gameplay.map_authored,
                        "spawn_points",
                        "gameplay-authored spawns require a 'default' point",
                    ));
                }
                if let Some(default_spawn) = gameplay
                    .spawn_points
                    .iter()
                    .find(|spawn| spawn.id == "default")
                {
                    let target_surface =
                        default_spawn.position[1] - purgatory_simulation::PLAYER_HALF_EXTENTS[1];
                    let supported = gameplay.foothold_paths.iter().any(|foothold| {
                        foothold.points.windows(2).any(|pair| {
                            let start = pair[0];
                            let end = pair[1];
                            let dx = end[0] - start[0];
                            if dx.abs() <= f32::EPSILON {
                                return false;
                            }
                            let min_x = start[0].min(end[0]);
                            let max_x = start[0].max(end[0]);
                            let x = default_spawn.position[0];
                            if x < min_x || x > max_x {
                                return false;
                            }
                            let t = (x - start[0]) / dx;
                            let surface_y = start[1] + (end[1] - start[1]) * t;
                            (surface_y - target_surface).abs() <= 0.05
                        })
                    });
                    if !supported {
                        return Err(ContentError::from_path(
                            path.clone(),
                            &gameplay.map_authored,
                            "spawn_points.default",
                            "default spawn must align to an authored FOOTNOTE surface",
                        ));
                    }
                }
                let spawn_points: Vec<SpawnPoint> = gameplay
                    .spawn_points
                    .iter()
                    .map(|spawn| SpawnPoint {
                        id: spawn.id.clone(),
                        position: spawn.position,
                    })
                    .collect();
                let restore = match &gameplay.restore {
                    None => None,
                    Some(raw) => Some(parse_restore(
                        &path,
                        &gameplay.map_authored,
                        &RawRestore {
                            policy: raw.policy.clone(),
                            point: raw.point.clone(),
                            fallback_map: raw.fallback_map.clone(),
                            fallback_point: raw.fallback_point.clone(),
                        },
                        &spawn_points,
                    )?),
                };
                registry.apply_map_gameplay(
                    &gameplay.map_authored,
                    &gameplay.name,
                    gameplay.foothold_paths,
                    gameplay.spawn_points,
                    restore,
                )
            });
        if let Err(error) = result {
            issues.extend(error.issues);
        }
    }
}

fn load_npc_authoring_tree(
    registry: &mut ContentRegistry,
    issues: &mut Vec<ValidationIssue>,
    root: &Path,
    mode: LoadMode,
) {
    let mut paths = Vec::new();
    collect_json_paths(root, &mut paths, issues);
    paths.sort();
    let mut documents = Vec::new();
    for path in paths {
        let result = fs::read_to_string(&path)
            .map_err(|error| ContentError::from_io(&path, &error))
            .and_then(|text| dialogue::parse_raw(&path, &text));
        match result {
            Ok(document) => documents.push((path, document)),
            Err(error) => issues.extend(error.issues),
        }
    }

    let mut npc_beats = HashMap::new();
    for (path, document) in &documents {
        if npc_beats
            .insert(document.authored_id().to_string(), document.beat_ids())
            .is_some()
        {
            issues.push(ValidationIssue::new(
                path.display().to_string(),
                document.authored_id(),
                "id",
                "duplicate NPC authored id",
            ));
        }
    }

    for (path, document) in documents {
        let content_id = allocated_id_for_label(document.authored_id());
        let result = document
            .validate_npc_references(&path, &npc_beats)
            .and_then(|()| document.into_definitions(&path, content_id))
            .and_then(|definitions| {
                definitions.map_or(Ok(()), |(definition, presentation)| {
                    registry.insert_npc_dialogue_presentation(presentation)?;
                    if mode == LoadMode::Full {
                        registry.insert_npc_dialogue(definition)?;
                    }
                    Ok(())
                })
            });
        if let Err(error) = result {
            issues.extend(error.issues);
        }
    }
}

fn load_monster_tree(
    registry: &mut ContentRegistry,
    issues: &mut Vec<ValidationIssue>,
    root: &Path,
    mode: LoadMode,
) {
    let mut paths = Vec::new();
    collect_json_paths(root, &mut paths, issues);
    paths.sort();
    for path in paths {
        let result = fs::read_to_string(&path)
            .map_err(|error| ContentError::from_io(&path, &error))
            .and_then(|text| parse::<RawMonster>(&path, &text))
            .and_then(|raw| {
                let presentation = raw.presentation_def(&path)?;
                registry.insert_monster_presentation(presentation)?;
                if mode == LoadMode::Full {
                    registry.insert_monster(raw.into_def(&path)?)?;
                }
                Ok(())
            });
        if let Err(error) = result {
            issues.extend(error.issues);
        }
    }
}

fn collect_json_paths(dir: &Path, paths: &mut Vec<PathBuf>, issues: &mut Vec<ValidationIssue>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            issues.push(ValidationIssue::new(
                dir.display().to_string(),
                "-",
                "io",
                error.to_string(),
            ));
            return;
        }
    };
    let mut entries: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_json_paths(&path, paths, issues);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            paths.push(path);
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Entity,
    Placements,
    Item,
    ItemPresentation,
    Equipment,
    EquipmentPresentation,
    Ability,
}

fn load_dir(
    registry: &mut ContentRegistry,
    issues: &mut Vec<ValidationIssue>,
    dir: &Path,
    domain: ContentDomain,
    kind: Kind,
) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
        Err(err) => {
            issues.push(ValidationIssue::new(
                dir.display().to_string(),
                "-",
                "io",
                err.to_string(),
            ));
            return;
        }
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    for path in paths {
        if let Err(err) = load_file(registry, &path, domain, kind) {
            issues.extend(err.issues);
        }
    }
}

fn load_file(
    registry: &mut ContentRegistry,
    path: &Path,
    domain: ContentDomain,
    kind: Kind,
) -> Result<(), ContentError> {
    let text = fs::read_to_string(path).map_err(|e| ContentError::from_io(path, &e))?;
    match kind {
        Kind::Entity => {
            let raw: RawEntity = parse(path, &text)?;
            let def = raw.into_def(path, domain)?;
            registry.insert_entity(def)
        }
        Kind::Placements => {
            let raw: RawPlacements = parse(path, &text)?;
            let (map, placements) = placements_from_raw(path, raw)?;
            registry.insert_placements(map, placements)
        }
        Kind::Item => {
            let raw: RawItem = parse(path, &text)?;
            let def = raw.into_def(path, domain)?;
            registry.insert_item(def)
        }
        Kind::ItemPresentation => {
            let raw: RawItemPresentation = parse(path, &text)?;
            let def = raw.into_def(path)?;
            registry.insert_item_presentation(def)
        }
        Kind::Equipment => {
            let raw: RawEquipment = parse(path, &text)?;
            let def = raw.into_def(path, domain)?;
            registry.insert_equipment(def)
        }
        Kind::EquipmentPresentation => {
            let raw: RawEquipmentPresentation = parse(path, &text)?;
            let def = raw.into_def(path)?;
            registry.insert_equipment_presentation(def)
        }
        Kind::Ability => {
            let raw: RawAbility = parse(path, &text)?;
            let authored = raw.id.clone();
            let def = raw.into_def(path)?;
            registry.insert_ability(authored, def)
        }
    }
}

fn parse<'a, T: Deserialize<'a>>(path: &Path, text: &'a str) -> Result<T, ContentError> {
    serde_json::from_str(text)
        .map_err(|e| ContentError::from_path(path.to_path_buf(), "-", "json", e.to_string()))
}

pub fn load_placement_file(path: &Path) -> Result<(String, Vec<Placement>), ContentError> {
    let text = fs::read_to_string(path).map_err(|error| ContentError::from_io(path, &error))?;
    let raw: RawPlacements = parse(path, &text)?;
    placements_from_raw(path, raw)
}

pub fn serialize_placements_v2(
    map_authored: &str,
    placements: &[Placement],
) -> Result<Vec<u8>, ContentError> {
    let path = Path::new("placements");
    check_authored(path, map_authored)?;
    let mut ids = HashSet::new();
    let mut raw_placements = Vec::with_capacity(placements.len());
    for (index, placement) in placements.iter().enumerate() {
        check_placement_id(path, &placement.id)?;
        if placement.kind == PlacementKind::Portal {
            if placement.content_id.is_none() {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    map_authored,
                    &format!("placements[{index}].content_id"),
                    "portal requires a numeric ContentId",
                ));
            }
            if placement
                .content_id
                .is_some_and(|id| id.kind() != Some(ContentKind::WorldObject))
            {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    map_authored,
                    &format!("placements[{index}].content_id"),
                    "portal ContentId is outside the World Object block",
                ));
            }
        } else {
            check_authored(path, &placement.content_authored)?;
            if placement.content_id.is_some() {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    map_authored,
                    &format!("placements[{index}].content_id"),
                    "content_id is only valid on portal placements",
                ));
            }
        }
        if !placement.position.iter().all(|value| value.is_finite()) {
            return Err(ContentError::from_path(
                path.to_path_buf(),
                map_authored,
                &format!("placements[{index}].position"),
                "non-finite number",
            ));
        }
        if !ids.insert(placement.id.as_str()) {
            return Err(ContentError::from_path(
                path.to_path_buf(),
                map_authored,
                &format!("placements[{index}].id"),
                format!("duplicate placement id '{}'", placement.id),
            ));
        }
        let linked_portal = placement.portal_link.as_ref().map(|link| RawPortalLinkOut {
            map: &link.map_authored,
            portal: &link.portal_id,
        });
        raw_placements.push(RawPlacementV2Out {
            id: &placement.id,
            kind: placement.kind.as_str(),
            content: (placement.kind != PlacementKind::Portal)
                .then_some(placement.content_authored.as_str()),
            content_id: placement.content_id.and_then(ContentId::raw),
            position: placement.position,
            linked_portal,
        });
    }
    let raw = RawPlacementsV2Out {
        schema_version: PLACEMENT_SCHEMA_VERSION,
        map: map_authored,
        placements: raw_placements,
    };
    let mut bytes = serde_json::to_vec_pretty(&raw).map_err(|error| {
        ContentError::from_path(
            path.to_path_buf(),
            map_authored,
            "json",
            format!("serialize placements: {error}"),
        )
    })?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn placements_from_raw(
    path: &Path,
    raw: RawPlacements,
) -> Result<(String, Vec<Placement>), ContentError> {
    check_authored(path, &raw.map)?;
    if raw.schema_version != 1 && raw.schema_version != PLACEMENT_SCHEMA_VERSION {
        return Err(ContentError::from_path(
            path.to_path_buf(),
            &raw.map,
            "schema_version",
            format!(
                "unsupported placement schema version {} (want 1 or {})",
                raw.schema_version, PLACEMENT_SCHEMA_VERSION
            ),
        ));
    }

    let mut ids = HashSet::new();
    let mut portal_content_ids = HashSet::new();
    let mut placements = Vec::with_capacity(raw.placements.len());
    for (index, value) in raw.placements.into_iter().enumerate() {
        let field = format!("placements[{index}]");
        let placement = if raw.schema_version == 1 {
            let legacy: RawPlacementV1 = serde_json::from_value(value).map_err(|error| {
                ContentError::from_path(
                    path.to_path_buf(),
                    &raw.map,
                    &field,
                    format!("invalid legacy placement: {error}"),
                )
            })?;
            check_authored(path, &legacy.entity)?;
            Placement {
                id: format!("placement.legacy_{:04}", index + 1),
                kind: PlacementKind::Entity,
                content_authored: legacy.entity,
                content_id: None,
                position: pair(path, &format!("{field}.position"), legacy.position)?,
                portal_link: None,
            }
        } else {
            let authored: RawPlacementV2 = serde_json::from_value(value).map_err(|error| {
                ContentError::from_path(
                    path.to_path_buf(),
                    &raw.map,
                    &field,
                    format!("invalid placement v2: {error}"),
                )
            })?;
            check_placement_id(path, &authored.id)?;
            if authored.kind != "portal" && authored.content_id.is_some() {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    &raw.map,
                    &format!("{field}.content_id"),
                    "content_id is only valid on portal placements",
                ));
            }
            let (kind, content_authored, content_id, portal_link) = match authored.kind.as_str() {
                "entity" => {
                    let content = authored.content.ok_or_else(|| {
                        ContentError::from_path(
                            path.to_path_buf(),
                            &raw.map,
                            &format!("{field}.content"),
                            "entity placement requires content",
                        )
                    })?;
                    check_authored(path, &content)?;
                    (PlacementKind::Entity, content, None, None)
                }
                "monster" => {
                    let content = authored.content.ok_or_else(|| {
                        ContentError::from_path(
                            path.to_path_buf(),
                            &raw.map,
                            &format!("{field}.content"),
                            "monster placement requires content",
                        )
                    })?;
                    check_authored(path, &content)?;
                    (PlacementKind::Monster, content, None, None)
                }
                "portal" => {
                    if authored.content.is_some() {
                        return Err(ContentError::from_path(
                            path.to_path_buf(),
                            &raw.map,
                            &format!("{field}.content"),
                            "portal identity is content_id, not an authored content string",
                        ));
                    }
                    let raw_id = authored.content_id.ok_or_else(|| {
                        ContentError::from_path(
                            path.to_path_buf(),
                            &authored.id,
                            &format!("{field}.content_id"),
                            "portal requires a numeric ContentId",
                        )
                    })?;
                    let content_id = ContentId::from_raw(raw_id);
                    if content_id.kind() != Some(ContentKind::WorldObject) {
                        return Err(ContentError::from_path(
                            path.to_path_buf(),
                            &authored.id,
                            &format!("{field}.content_id"),
                            "portal ContentId is outside the World Object block",
                        ));
                    }
                    if !portal_content_ids.insert(content_id) {
                        return Err(ContentError::from_path(
                            path.to_path_buf(),
                            &authored.id,
                            &format!("{field}.content_id"),
                            format!("duplicate portal ContentId {raw_id}"),
                        ));
                    }
                    let link = authored
                        .linked_portal
                        .map(|link| {
                            check_authored(path, &link.map)?;
                            check_placement_id(path, &link.portal)?;
                            Ok(PortalLink {
                                map_authored: link.map,
                                portal_id: link.portal,
                            })
                        })
                        .transpose()?;
                    (PlacementKind::Portal, String::new(), Some(content_id), link)
                }
                other => {
                    return Err(ContentError::from_path(
                        path.to_path_buf(),
                        &raw.map,
                        &format!("{field}.kind"),
                        format!(
                            "unknown placement kind {other:?}; expected 'entity', 'monster', or 'portal'"
                        ),
                    ));
                }
            };
            Placement {
                id: authored.id,
                kind,
                content_authored,
                content_id,
                position: pair(path, &format!("{field}.position"), authored.position)?,
                portal_link,
            }
        };

        if !ids.insert(placement.id.clone()) {
            return Err(ContentError::from_path(
                path.to_path_buf(),
                &raw.map,
                &format!("{field}.id"),
                format!("duplicate placement id '{}'", placement.id),
            ));
        }
        placements.push(placement);
    }
    Ok((raw.map, placements))
}

fn check_schema(path: &Path, version: u32, def: &str) -> Result<(), ContentError> {
    if version != CONTENT_SCHEMA_VERSION {
        return Err(ContentError::from_path(
            path.to_path_buf(),
            def,
            "schema_version",
            format!("unsupported schema version {version} (want {CONTENT_SCHEMA_VERSION})"),
        ));
    }
    Ok(())
}

fn check_equipment_schema(path: &Path, version: u32, def: &str) -> Result<(), ContentError> {
    if version != EQUIPMENT_CONTENT_SCHEMA_VERSION {
        return Err(ContentError::from_path(
            path.to_path_buf(),
            def,
            "schema_version",
            format!(
                "unsupported equipment schema version {version} (want {EQUIPMENT_CONTENT_SCHEMA_VERSION})"
            ),
        ));
    }
    Ok(())
}

fn check_item_schema(path: &Path, version: u32, def: &str) -> Result<(), ContentError> {
    if version != ITEM_CONTENT_SCHEMA_VERSION {
        return Err(ContentError::from_path(
            path.to_path_buf(),
            def,
            "schema_version",
            format!(
                "unsupported item schema version {version} (want {ITEM_CONTENT_SCHEMA_VERSION})"
            ),
        ));
    }
    Ok(())
}

fn check_item_presentation_schema(
    path: &Path,
    version: u32,
    def: &str,
) -> Result<(), ContentError> {
    if version != ITEM_PRESENTATION_SCHEMA_VERSION {
        return Err(ContentError::from_path(
            path.to_path_buf(),
            def,
            "schema_version",
            format!(
                "unsupported item presentation schema version {version} (want {ITEM_PRESENTATION_SCHEMA_VERSION})"
            ),
        ));
    }
    Ok(())
}

fn check_ability_schema(path: &Path, version: u32, def: &str) -> Result<(), ContentError> {
    if version != ABILITY_CONTENT_SCHEMA_VERSION {
        return Err(ContentError::from_path(
            path.to_path_buf(),
            def,
            "schema_version",
            format!(
                "unsupported ability schema version {version} (want {ABILITY_CONTENT_SCHEMA_VERSION})"
            ),
        ));
    }
    Ok(())
}

fn check_placement_id(path: &Path, id: &str) -> Result<(), ContentError> {
    let valid = !id.is_empty()
        && id.len() <= purgatory_common::MAX_AUTHORED_CONTENT_ID_LEN
        && id.split('.').all(|segment| {
            !segment.is_empty()
                && segment
                    .chars()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
        })
        && id.chars().next().is_some_and(|ch| ch.is_ascii_lowercase());
    if valid {
        Ok(())
    } else {
        Err(ContentError::from_path(
            path.to_path_buf(),
            id,
            "id",
            "placement id must be lowercase ASCII segments separated by dots",
        ))
    }
}

fn check_authored(path: &Path, id: &str) -> Result<(), ContentError> {
    validate_authored_id(id)
        .map_err(|e| ContentError::from_path(path.to_path_buf(), id, "id", format!("{e:?}")))
}

fn pair(path: &Path, field: &str, value: [f32; 2]) -> Result<[f32; 2], ContentError> {
    if !value[0].is_finite() || !value[1].is_finite() {
        return Err(ContentError::from_path(
            path.to_path_buf(),
            "-",
            field,
            "non-finite number",
        ));
    }
    Ok(value)
}

#[derive(Deserialize)]
struct RawEntity {
    schema_version: u32,
    id: String,
    debug_name: String,
    #[serde(default)]
    visible: bool,
    #[serde(default)]
    interactable: Option<String>,
    #[serde(default)]
    transition: Option<RawTransition>,
}

#[derive(Deserialize)]
struct RawTransition {
    map: String,
    portal: String,
}

#[derive(Deserialize)]
struct RawMap {
    schema_version: u32,
    content_id: u32,
    id: String,
    debug_name: String,
    bounds: RawBounds,
    spawn_points: Vec<RawSpawn>,
    #[serde(default)]
    platforms: Vec<RawPlatform>,
    #[serde(default)]
    restore: Option<RawRestore>,
}

#[derive(Deserialize)]
struct RawBounds {
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
}

#[derive(Deserialize)]
struct RawSpawn {
    id: String,
    position: [f32; 2],
}

#[derive(Deserialize)]
struct RawRestore {
    policy: String,
    #[serde(default)]
    point: Option<String>,
    #[serde(default)]
    fallback_map: Option<String>,
    #[serde(default)]
    fallback_point: Option<String>,
}

#[derive(Deserialize)]
struct RawPlatform {
    position: [f32; 2],
    half_extents: [f32; 2],
    kind: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlacements {
    schema_version: u32,
    map: String,
    placements: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlacementV1 {
    entity: String,
    position: [f32; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlacementV2 {
    id: String,
    kind: String,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    content_id: Option<u32>,
    position: [f32; 2],
    #[serde(default)]
    linked_portal: Option<RawPortalLink>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPortalLink {
    map: String,
    portal: String,
}

#[derive(serde::Serialize)]
struct RawPlacementsV2Out<'a> {
    schema_version: u32,
    map: &'a str,
    placements: Vec<RawPlacementV2Out<'a>>,
}

#[derive(serde::Serialize)]
struct RawPlacementV2Out<'a> {
    id: &'a str,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    content_id: Option<u32>,
    position: [f32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    linked_portal: Option<RawPortalLinkOut<'a>>,
}

#[derive(serde::Serialize)]
struct RawPortalLinkOut<'a> {
    map: &'a str,
    portal: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEquipment {
    schema_version: u32,
    id: u32,
    label: String,
    equipment_slot: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawItem {
    schema_version: u32,
    id: u32,
    label: String,
    category: String,
    stack_limit: u32,
    #[serde(default)]
    drop_requires_confirmation: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawItemPresentation {
    schema_version: u32,
    id: u32,
    label: String,
    icon: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    description: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEquipmentPresentation {
    schema_version: u32,
    id: u32,
    label: String,
    #[serde(default)]
    attachments: Vec<RawAttachment>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAttachment {
    id: String,
    bone: String,
    anchor: String,
    coverage: String,
    #[serde(default)]
    hide_base: Vec<String>,
    #[serde(default)]
    correction: RawCorrection,
    visuals: RawVisuals,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawCorrection {
    #[serde(default)]
    x: f32,
    #[serde(default)]
    y: f32,
    #[serde(default)]
    rotation: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawVisuals {
    side: String,
    #[serde(default)]
    back: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMonster {
    schema_version: u32,
    id: String,
    debug_name: String,
    sprite: String,
    health_max: f32,
    collision_bounds: RawMonsterCollisionBounds,
    movement_speed: f32,
    behavior: RawMonsterBehavior,
    #[serde(default)]
    drops: Vec<RawMonsterDrop>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMonsterDrop {
    item: u32,
    chance_bps: u32,
    quantity_min: u32,
    quantity_max: u32,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMonsterCollisionBounds {
    left: f32,
    right: f32,
    bottom: f32,
    top: f32,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMonsterBehavior {
    kind: String,
    aggro: String,
    home_leash_radius: f32,
}

impl RawMonster {
    fn validated_content_id(&self, path: &Path) -> Result<ContentId, ContentError> {
        if self.schema_version != MONSTER_CONTENT_SCHEMA_VERSION {
            return Err(ContentError::from_path(
                path.to_path_buf(),
                &self.id,
                "schema_version",
                format!(
                    "unsupported monster schema version {} (want {})",
                    self.schema_version, MONSTER_CONTENT_SCHEMA_VERSION
                ),
            ));
        }
        check_authored(path, &self.id)?;
        check_authored(path, &self.sprite)?;
        let content_id = allocated_id_for_label(&self.id).ok_or_else(|| {
            ContentError::from_path(
                path.to_path_buf(),
                &self.id,
                "id",
                "monster requires a numeric ContentId allocation",
            )
        })?;
        if content_id.kind() != Some(ContentKind::Monster) {
            return Err(ContentError::from_path(
                path.to_path_buf(),
                &self.id,
                "id",
                "monster ContentId must be allocated in the Monster block",
            ));
        }
        Ok(content_id)
    }

    fn presentation_def(&self, path: &Path) -> Result<MonsterPresentationDefinition, ContentError> {
        let def = MonsterPresentationDefinition {
            content_id: self.validated_content_id(path)?,
            authored_id: self.id.clone(),
            sprite_id: self.sprite.clone(),
        };
        validate_monster_presentation(&def)?;
        Ok(def)
    }

    fn into_def(self, path: &Path) -> Result<MonsterDefinition, ContentError> {
        let content_id = self.validated_content_id(path)?;
        let behavior = match (self.behavior.kind.as_str(), self.behavior.aggro.as_str()) {
            ("chase_contact", "when_attacked") => MonsterBehavior::ChaseContactWhenAttacked,
            (kind, aggro) => {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    &self.id,
                    "behavior",
                    format!("unsupported monster behavior kind='{kind}' aggro='{aggro}'"),
                ));
            }
        };
        let def = MonsterDefinition {
            content_id,
            authored_id: self.id,
            debug_name: self.debug_name,
            health_max: self.health_max,
            collision_bounds: MonsterCollisionBounds {
                left: self.collision_bounds.left,
                right: self.collision_bounds.right,
                bottom: self.collision_bounds.bottom,
                top: self.collision_bounds.top,
            },
            movement_speed: self.movement_speed,
            behavior,
            home_leash_radius: self.behavior.home_leash_radius,
            drops: self
                .drops
                .into_iter()
                .map(|entry| MonsterDropEntry {
                    item: ContentId::from_raw(entry.item),
                    chance_bps: entry.chance_bps,
                    quantity_min: entry.quantity_min,
                    quantity_max: entry.quantity_max,
                })
                .collect(),
        };
        validate_monster_definition(&def)?;
        Ok(def)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAbility {
    schema_version: u32,
    content_id: u32,
    id: String,
    timing: RawAbilityTiming,
    activation: String,
    delivery: RawAbilityDelivery,
    effects: Vec<RawAbilityEffect>,
    #[serde(default = "default_ability_presentation")]
    presentation: String,
}

fn default_ability_presentation() -> String {
    "attack".to_owned()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAbilityTiming {
    windup_ticks: u64,
    active_ticks: u64,
    recovery_ticks: u64,
    cooldown_ticks: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAbilityDelivery {
    kind: String,
    #[serde(default)]
    range: Option<f32>,
    #[serde(default)]
    half_height: Option<f32>,
    #[serde(default)]
    max_targets: Option<u8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAbilityEffect {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    amount: Option<f32>,
    #[serde(default)]
    speed: Option<f32>,
    #[serde(default)]
    duration_ticks: Option<u16>,
}

impl RawAbility {
    fn into_def(self, path: &Path) -> Result<AbilityDefinition, ContentError> {
        check_ability_schema(path, self.schema_version, &self.id)?;
        check_authored(path, &self.id)?;
        let content_id = ContentId::from_raw(self.content_id);
        if let Err(reason) = validate_ability_catalog_identity(content_id, &self.id) {
            return Err(ContentError::from_path(
                path.to_path_buf(),
                &self.id,
                "content_id",
                reason,
            ));
        }
        let activation = match self.activation.as_str() {
            "independent" => AbilityActivation::Independent,
            "selected_entity" => AbilityActivation::SelectedEntity,
            other => {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    &self.id,
                    "activation",
                    format!("unknown activation '{other}'"),
                ));
            }
        };
        let delivery = match self.delivery.kind.as_str() {
            "self" => AbilityDelivery::SelfTarget,
            "forward_query" => AbilityDelivery::ForwardQuery {
                range: self.delivery.range.ok_or_else(|| {
                    ContentError::from_path(
                        path.to_path_buf(),
                        &self.id,
                        "delivery.range",
                        "required for forward_query",
                    )
                })?,
                half_height: self.delivery.half_height.ok_or_else(|| {
                    ContentError::from_path(
                        path.to_path_buf(),
                        &self.id,
                        "delivery.half_height",
                        "required for forward_query",
                    )
                })?,
                max_targets: self.delivery.max_targets.ok_or_else(|| {
                    ContentError::from_path(
                        path.to_path_buf(),
                        &self.id,
                        "delivery.max_targets",
                        "required for forward_query",
                    )
                })?,
            },
            "selected_entity" => AbilityDelivery::SelectedEntity,
            other => {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    &self.id,
                    "delivery.kind",
                    format!("unknown delivery '{other}'"),
                ));
            }
        };
        let mut effects = Vec::new();
        for raw in self.effects {
            match raw.kind.as_str() {
                "damage" => {
                    let amount = raw.amount.ok_or_else(|| {
                        ContentError::from_path(
                            path.to_path_buf(),
                            &self.id,
                            "effects.amount",
                            "required for damage",
                        )
                    })?;
                    effects.push(AbilityEffect::Damage { amount });
                }
                "dash" => {
                    let speed = raw.speed.ok_or_else(|| {
                        ContentError::from_path(
                            path.to_path_buf(),
                            &self.id,
                            "effects.speed",
                            "required for dash",
                        )
                    })?;
                    let duration_ticks = raw.duration_ticks.ok_or_else(|| {
                        ContentError::from_path(
                            path.to_path_buf(),
                            &self.id,
                            "effects.duration_ticks",
                            "required for dash",
                        )
                    })?;
                    effects.push(AbilityEffect::Dash {
                        speed,
                        duration_ticks,
                    });
                }
                other => {
                    return Err(ContentError::from_path(
                        path.to_path_buf(),
                        &self.id,
                        "effects.type",
                        format!("unknown effect '{other}'"),
                    ));
                }
            }
        }
        let presentation = match self.presentation.as_str() {
            "attack" => AbilityPresentation::Attack,
            "dash" => AbilityPresentation::Dash,
            other => {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    &self.id,
                    "presentation",
                    format!("unknown presentation '{other}'"),
                ));
            }
        };
        let def = AbilityDefinition {
            id: content_id,
            timing: AbilityTiming {
                windup_ticks: self.timing.windup_ticks,
                active_ticks: self.timing.active_ticks,
                recovery_ticks: self.timing.recovery_ticks,
                cooldown_ticks: self.timing.cooldown_ticks,
            },
            activation,
            delivery,
            effects,
            presentation,
        };
        def.validate().map_err(|e| {
            ContentError::from_path(path.to_path_buf(), &self.id, "ability", format!("{e:?}"))
        })?;
        Ok(def)
    }
}

impl RawEquipment {
    fn into_def(
        self,
        path: &Path,
        domain: ContentDomain,
    ) -> Result<EquipmentDefinition, ContentError> {
        check_equipment_schema(path, self.schema_version, &self.label)?;
        check_authored(path, &self.label)?;
        let slot = EquipmentSlot::parse(&self.equipment_slot).ok_or_else(|| {
            ContentError::from_path(
                path.to_path_buf(),
                &self.label,
                "equipment_slot",
                format!(
                    "rule=schema: unknown equipment slot '{}'",
                    self.equipment_slot
                ),
            )
        })?;
        let def = EquipmentDefinition {
            content_id: ContentId::from_raw(self.id),
            authored_id: self.label,
            slot,
            domain,
        };
        validate_equipment_definition(&def)?;
        Ok(def)
    }
}

impl RawItem {
    fn into_def(self, path: &Path, domain: ContentDomain) -> Result<ItemDefinition, ContentError> {
        check_item_schema(path, self.schema_version, &self.label)?;
        check_authored(path, &self.label)?;
        let category = ItemCategory::parse(&self.category).ok_or_else(|| {
            ContentError::from_path(
                path.to_path_buf(),
                &self.label,
                "category",
                format!("rule=schema: unknown item category '{}'", self.category),
            )
        })?;
        let def = ItemDefinition {
            content_id: ContentId::from_raw(self.id),
            authored_id: self.label,
            domain,
            category,
            stack_limit: self.stack_limit,
            drop_requires_confirmation: self
                .drop_requires_confirmation
                .unwrap_or(matches!(category, ItemCategory::Equipment)),
        };
        validate_item_definition(&def)?;
        Ok(def)
    }
}

impl RawItemPresentation {
    fn into_def(self, path: &Path) -> Result<ItemPresentation, ContentError> {
        check_item_presentation_schema(path, self.schema_version, &self.label)?;
        check_authored(path, &self.label)?;
        let def = ItemPresentation {
            content_id: ContentId::from_raw(self.id),
            authored_id: self.label,
            icon: self.icon,
            display_name: self.display_name,
            description: self.description,
        };
        validate_item_presentation(&def)?;
        Ok(def)
    }
}

impl RawEquipmentPresentation {
    fn into_def(self, path: &Path) -> Result<EquipmentPresentation, ContentError> {
        check_equipment_schema(path, self.schema_version, &self.label)?;
        check_authored(path, &self.label)?;
        let mut attachments = Vec::new();
        for (i, raw) in self.attachments.into_iter().enumerate() {
            attachments.push(parse_attachment(path, &self.label, i, raw)?);
        }
        Ok(EquipmentPresentation {
            content_id: ContentId::from_raw(self.id),
            authored_id: self.label,
            attachments,
        })
    }
}

fn parse_attachment(
    path: &Path,
    def: &str,
    index: usize,
    raw: RawAttachment,
) -> Result<PresentationAttachment, ContentError> {
    let field = |name: &str| format!("attachments[{index}].{name}");
    let bone = BoneTarget::parse(&raw.bone).ok_or_else(|| {
        ContentError::from_path(
            path.to_path_buf(),
            def,
            &field("bone"),
            format!("rule=schema: unknown BoneTarget '{}'", raw.bone),
        )
    })?;
    let anchor = AnchorPoint::parse(&raw.anchor).ok_or_else(|| {
        ContentError::from_path(
            path.to_path_buf(),
            def,
            &field("anchor"),
            format!("rule=schema: unknown AnchorPoint '{}'", raw.anchor),
        )
    })?;
    let coverage = CoverageMode::parse(&raw.coverage).ok_or_else(|| {
        ContentError::from_path(
            path.to_path_buf(),
            def,
            &field("coverage"),
            format!("rule=schema: unknown CoverageMode '{}'", raw.coverage),
        )
    })?;
    let mut hide_base = Vec::new();
    for (h, name) in raw.hide_base.iter().enumerate() {
        let bone = BoneTarget::parse(name).ok_or_else(|| {
            ContentError::from_path(
                path.to_path_buf(),
                def,
                &format!("attachments[{index}].hide_base[{h}]"),
                format!("rule=schema: unknown base visual '{name}'"),
            )
        })?;
        hide_base.push(bone);
    }
    Ok(PresentationAttachment {
        id: raw.id,
        bone,
        anchor,
        coverage,
        hide_base,
        correction: CorrectionOffset {
            x: raw.correction.x,
            y: raw.correction.y,
            rotation: raw.correction.rotation,
        },
        visuals: ViewVisuals {
            side: raw.visuals.side,
            back: raw.visuals.back,
        },
    })
}

impl RawEntity {
    fn into_def(
        self,
        path: &Path,
        domain: ContentDomain,
    ) -> Result<EntityDefinition, ContentError> {
        check_schema(path, self.schema_version, &self.id)?;
        check_authored(path, &self.id)?;
        let interactable = match self.interactable.as_deref() {
            None => None,
            Some("generic") => Some(InteractableKind::Generic),
            Some("npc") => Some(InteractableKind::Npc),
            Some("portal") => Some(InteractableKind::Portal),
            Some("chest") => Some(InteractableKind::Chest),
            Some("switch") => Some(InteractableKind::Switch),
            Some(other) => {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    &self.id,
                    "interactable",
                    format!("unknown kind {other}"),
                ));
            }
        };
        let transition = if let Some(tr) = self.transition {
            check_authored(path, &tr.map)?;
            check_placement_id(path, &tr.portal)?;
            Some(TransitionRef {
                map_authored: tr.map,
                portal_authored: tr.portal,
            })
        } else {
            None
        };
        let content_id = if interactable == Some(InteractableKind::Npc) {
            let content_id = allocated_id_for_label(&self.id).ok_or_else(|| {
                ContentError::from_path(
                    path.to_path_buf(),
                    &self.id,
                    "id",
                    "NPC entity requires a numeric ContentId allocation",
                )
            })?;
            if content_id.kind() != Some(ContentKind::Npc) {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    &self.id,
                    "id",
                    "NPC entity ContentId must be allocated in the NPC block",
                ));
            }
            content_id
        } else {
            let content_id = allocated_id_for_label(&self.id).ok_or_else(|| {
                ContentError::from_path(
                    path.to_path_buf(),
                    &self.id,
                    "id",
                    "world object requires a numeric ContentId allocation",
                )
            })?;
            if content_id.kind() != Some(ContentKind::WorldObject) {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    &self.id,
                    "id",
                    "world object ContentId must be allocated in the World Object block",
                ));
            }
            content_id
        };
        Ok(EntityDefinition {
            content_id,
            authored_id: self.id,
            debug_name: self.debug_name,
            domain,
            visible: self.visible,
            interactable,
            transition,
        })
    }
}

impl RawMap {
    fn into_def(self, path: &Path, domain: ContentDomain) -> Result<MapDefinition, ContentError> {
        check_schema(path, self.schema_version, &self.id)?;
        check_authored(path, &self.id)?;
        let content_id = ContentId::from_raw(self.content_id);
        if content_id.kind() != Some(ContentKind::Map) {
            return Err(ContentError::from_path(
                path.to_path_buf(),
                &self.id,
                "content_id",
                "map ContentId must be allocated in the 50,000-59,999 map block",
            ));
        }
        if domain != ContentDomain::Shared {
            return Err(ContentError::from_path(
                path.to_path_buf(),
                &self.id,
                "domain",
                "map definitions are shared content",
            ));
        }
        let bounds = WorldBounds {
            min_x: self.bounds.min_x,
            max_x: self.bounds.max_x,
            min_y: self.bounds.min_y,
            max_y: self.bounds.max_y,
        };
        if !bounds.min_x.is_finite()
            || !bounds.max_x.is_finite()
            || !bounds.min_y.is_finite()
            || !bounds.max_y.is_finite()
            || bounds.max_x <= bounds.min_x
            || bounds.max_y <= bounds.min_y
        {
            return Err(ContentError::from_path(
                path.to_path_buf(),
                &self.id,
                "bounds",
                "invalid bounds",
            ));
        }
        let mut spawn_points = Vec::new();
        for sp in self.spawn_points {
            spawn_points.push(SpawnPoint {
                id: sp.id,
                position: pair(path, "spawn_points.position", sp.position)?,
            });
        }
        let mut platforms = Vec::new();
        for (i, p) in self.platforms.iter().enumerate() {
            let kind = match p.kind.as_str() {
                "solid" => PlatformKind::Solid,
                "one_way" => PlatformKind::OneWay,
                other => {
                    return Err(ContentError::from_path(
                        path.to_path_buf(),
                        &self.id,
                        &format!("platforms[{i}].kind"),
                        format!("unknown {other}"),
                    ));
                }
            };
            if p.half_extents[0] <= 0.0 || p.half_extents[1] <= 0.0 {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    &self.id,
                    &format!("platforms[{i}].half_extents"),
                    "extents must be positive",
                ));
            }
            platforms.push(MapPlatform {
                position: pair(path, &format!("platforms[{i}].position"), p.position)?,
                half_extents: pair(
                    path,
                    &format!("platforms[{i}].half_extents"),
                    p.half_extents,
                )?,
                kind,
            });
        }
        let restore = match &self.restore {
            Some(raw) => Some(parse_restore(path, &self.id, raw, &spawn_points)?),
            None => None,
        };
        Ok(MapDefinition {
            content_id,
            authored_id: self.id,
            debug_name: self.debug_name,
            domain,
            bounds,
            spawn_points,
            platforms,
            foothold_paths: Vec::new(),
            restore,
        })
    }
}

fn parse_restore(
    path: &Path,
    map_id: &str,
    raw: &RawRestore,
    spawn_points: &[SpawnPoint],
) -> Result<RestorePolicy, ContentError> {
    let has_point = |id: &str| spawn_points.iter().any(|s| s.id == id);
    match raw.policy.as_str() {
        "safe_point" => {
            let point_id = raw.point.clone().ok_or_else(|| {
                ContentError::from_path(path.to_path_buf(), map_id, "restore.point", "required")
            })?;
            if !has_point(&point_id) {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    map_id,
                    "restore.point",
                    format!("unknown spawn point {point_id}"),
                ));
            }
            Ok(RestorePolicy::SafePoint { point_id })
        }
        "checkpoint" => {
            let point_id = raw.point.clone().ok_or_else(|| {
                ContentError::from_path(path.to_path_buf(), map_id, "restore.point", "required")
            })?;
            if !has_point(&point_id) {
                return Err(ContentError::from_path(
                    path.to_path_buf(),
                    map_id,
                    "restore.point",
                    format!("unknown spawn point {point_id}"),
                ));
            }
            Ok(RestorePolicy::Checkpoint { point_id })
        }
        "non_reenterable" => {
            let fallback_map = raw.fallback_map.clone().ok_or_else(|| {
                ContentError::from_path(
                    path.to_path_buf(),
                    map_id,
                    "restore.fallback_map",
                    "required",
                )
            })?;
            let fallback_point = raw.fallback_point.clone().ok_or_else(|| {
                ContentError::from_path(
                    path.to_path_buf(),
                    map_id,
                    "restore.fallback_point",
                    "required",
                )
            })?;
            check_authored(path, &fallback_map)?;
            Ok(RestorePolicy::NonReenterable {
                fallback_map,
                fallback_point,
            })
        }
        other => Err(ContentError::from_path(
            path.to_path_buf(),
            map_id,
            "restore.policy",
            format!("unknown {other}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_file(dir: &Path, name: &str, body: &str) {
        fs::create_dir_all(dir).unwrap();
        let mut f = fs::File::create(dir.join(name)).unwrap();
        f.write_all(body.as_bytes()).unwrap();
    }

    /// Rules 1–4 for maps that connect into the platform chain (map1↔map4–map8, map2↔map1).
    fn assert_platform_portal_invariants(registry: &ContentRegistry) {
        let maps = [
            "map.map1", "map.map2", "map.map4", "map.map5", "map.map6", "map.map7", "map.map8",
        ];
        for map_authored in maps {
            let map = registry
                .map(map_authored)
                .unwrap_or_else(|| panic!("{map_authored}"));
            let placements = registry.placements(map_authored);
            for placement in placements {
                if placement.kind != PlacementKind::Portal {
                    continue;
                }
                // Rule 1–2: map-local portal id + numeric ContentId for {map}.{portal}.
                assert!(
                    !placement.id.starts_with("map."),
                    "{map_authored}/{} must use a map-local portal id",
                    placement.id
                );
                assert_eq!(
                    placement.content_id,
                    Some(
                        crate::catalog_portal_content_id(map_authored, &placement.id)
                            .unwrap_or_else(|| {
                                panic!("{map_authored}/{} missing catalog ContentId", placement.id)
                            })
                    ),
                    "{map_authored}/{} ContentId must match catalog label {{map}}.{{portal}}",
                    placement.id
                );
                if map.is_gameplay_ready() && map_authored != "map.map1" {
                    let surface_y =
                        placement.position[1] - purgatory_simulation::PLAYER_HALF_EXTENTS[1];
                    assert!(
                        crate::is_foothold_floor_contact(
                            &map.foothold_paths,
                            [placement.position[0], surface_y],
                            crate::FOOTHOLD_SURFACE_TOLERANCE,
                        ),
                        "{map_authored}/{} must stand on a FOOTNOTE surface (center {:?})",
                        placement.id,
                        placement.position
                    );
                }
                let Some(link) = &placement.portal_link else {
                    continue;
                };
                let dest = registry
                    .placements(&link.map_authored)
                    .iter()
                    .find(|candidate| {
                        candidate.kind == PlacementKind::Portal && candidate.id == link.portal_id
                    })
                    .unwrap_or_else(|| {
                        panic!(
                            "{map_authored}/{} links to missing {}/{}",
                            placement.id, link.map_authored, link.portal_id
                        )
                    });
                // Rule 3: return only works when the destination also links back.
                // Every currently authored platform-chain portal is an intended return path.
                let back = dest.portal_link.as_ref().unwrap_or_else(|| {
                    panic!(
                        "{}/{} has no return link for {}/{}",
                        link.map_authored, link.portal_id, map_authored, placement.id
                    )
                });
                assert_eq!(
                    (back.map_authored.as_str(), back.portal_id.as_str()),
                    (map_authored, placement.id.as_str()),
                    "{map_authored}/{} ↔ {}/{} must be reciprocal",
                    placement.id,
                    link.map_authored,
                    link.portal_id
                );
                // Rule 4 (content side): transition resolves to the destination portal placement
                // identity, not a spawn-point id. Runtime arrival uses that portal's pose.
                let transition = registry
                    .portal_transition_by_id(placement.content_id.expect("portal content_id"))
                    .unwrap_or_else(|| {
                        panic!("{map_authored}/{} missing transition", placement.id)
                    });
                assert_eq!(transition.map_authored, link.map_authored);
                assert_eq!(transition.portal_authored, link.portal_id);
                assert_eq!(dest.id, link.portal_id);
            }
            // Rule 5 for any committed platform-map monsters (none yet on map4–map8).
            if matches!(
                map_authored,
                "map.map4" | "map.map5" | "map.map6" | "map.map7" | "map.map8"
            ) {
                for placement in placements
                    .iter()
                    .filter(|p| p.kind == PlacementKind::Monster)
                {
                    assert!(
                        crate::is_foothold_floor_contact(
                            &map.foothold_paths,
                            placement.position,
                            crate::FOOTHOLD_SURFACE_TOLERANCE,
                        ),
                        "{map_authored}/{} must be a FOOTNOTE ground-contact point",
                        placement.id
                    );
                }
            }
        }
    }

    #[test]
    fn gameplay_authored_spawn_overrides_bootstrap_map_spawn() {
        let root = default_content_root();
        let registry = load_registry(&root, LoadMode::Shared).expect("shared content");
        let gameplay_path = root
            .join("authoring")
            .join("maps")
            .join("map.map1.gameplay.json");
        let gameplay_text = fs::read_to_string(&gameplay_path).expect("MAP1 gameplay authoring");
        let gameplay: MapGameplayAuthoring =
            serde_json::from_str(&gameplay_text).expect("valid MAP1 gameplay authoring");
        let authored_default = gameplay
            .spawn_points
            .iter()
            .find(|spawn| spawn.id == "default")
            .expect("authored default spawn");
        let runtime_default = registry
            .map("map.map1")
            .expect("MAP1 runtime definition")
            .spawn_points
            .iter()
            .find(|spawn| spawn.id == "default")
            .expect("runtime default spawn");

        assert_eq!(runtime_default.position, authored_default.position);
    }

    #[test]
    fn malformed_json_fails() {
        let tmp = std::env::temp_dir().join(format!("purgatory-content-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(&tmp.join("shared/maps"), "bad.json", "{ not json");
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("malformed");
        assert!(err.to_string().contains("json") || err.to_string().contains("expected"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sidecar_is_known_without_a_hand_written_spawn_and_typos_stay_unknown() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-content-map-owner-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::write(
            {
                fs::create_dir_all(&tmp).unwrap();
                tmp.join("CONTENT_ID_CATALOG.md")
            },
            "# Content ID Catalog\n\n### Maps — 50,000–59,999\n\n| ID | Label | Status |\n| ---: | --- | --- |\n| `50009` | `map.map9` | active |\n\n### Items — 30,000–39,999\n",
        )
        .unwrap();
        let source = crate::MapAuthoringSource {
            schema_version: crate::MAP_AUTHORING_SCHEMA_VERSION,
            content_id: 50_009,
            id: "map.map9".into(),
            visual_source: "../../../Graphic/assets/maps/50009.tmx".into(),
            pixels_per_world_unit: 100.0,
        };
        let gameplay = MapGameplayAuthoring::empty("map.map9");
        let projection =
            crate::serialize_runtime_map_projection(&source, [0.0, 0.0, 23.2, 13.0], &gameplay)
                .unwrap();
        assert_eq!(
            projection,
            crate::serialize_runtime_map_projection(&source, [0.0, 0.0, 23.2, 13.0], &gameplay)
                .unwrap()
        );
        let authoring = tmp.join("authoring").join("maps");
        write_file(&authoring, "map.map9.purgatory-map.json", &{
            let mut bytes = serde_json::to_vec_pretty(&source).unwrap();
            bytes.push(b'\n');
            String::from_utf8(bytes).unwrap()
        });
        write_file(
            &authoring,
            "map.map9.gameplay.json",
            &String::from_utf8(serde_json::to_vec_pretty(&gameplay).unwrap()).unwrap(),
        );
        write_file(
            &tmp.join("shared").join("maps"),
            "map.map9.json",
            &String::from_utf8(projection.clone()).unwrap(),
        );

        let registry = load_registry(&tmp, LoadMode::Shared).expect("known authored map");
        let map = registry.map("map.map9").expect("map.map9");
        assert_eq!(map.content_id.raw(), Some(50_009));
        assert!(map.spawn_points.is_empty());
        assert!(map.restore.is_none());
        assert!(!map.is_gameplay_ready());
        assert!((map.bounds.max_x - 23.2).abs() < 1.0e-5);
        let err = crate::map_plan(
            &registry,
            "map.map9",
            crate::world_address_for_map(
                &registry,
                map.content_id,
                purgatory_common::ChannelId::DEFAULT,
                purgatory_common::InstanceId::DEFAULT,
            )
            .unwrap(),
        )
        .expect_err("not enterable");
        assert!(err.to_string().contains("GAMEPLAY NOT READY"));
        assert!(!err.to_string().contains("unknown map"));

        write_file(
            &authoring,
            "map.mpa999.gameplay.json",
            r#"{"schema_version":1,"map_authored":"map.mpa999","name":"typo","foothold_paths":[],"spawn_points":[]}"#,
        );
        let unknown = load_registry(&tmp, LoadMode::Shared).expect_err("typo");
        assert!(unknown.to_string().contains("unknown map"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn unsupported_schema_version_fails() {
        let tmp = std::env::temp_dir().join(format!("purgatory-content-v-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/maps"),
            "x.json",
            r#"{"schema_version":99,"content_id":50099,"id":"map.test.x","debug_name":"x","bounds":{"min_x":0,"max_x":1,"min_y":0,"max_y":1},"spawn_points":[{"id":"default","position":[0,0]}],"restore":{"policy":"safe_point","point":"default"},"platforms":[{"position":[0,0],"half_extents":[1,0.2],"kind":"solid"}]}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("version");
        assert!(err.to_string().contains("unsupported schema"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn placement_v1_loads_as_legacy_entity_with_compatibility_id() {
        let raw: RawPlacements = serde_json::from_str(
            r#"{
                "schema_version": 1,
                "map": "map.test.fixture",
                "placements": [
                    { "entity": "entity.portal.test", "position": [1.0, 2.0] }
                ]
            }"#,
        )
        .unwrap();
        let (map, placements) =
            placements_from_raw(Path::new("placements.json"), raw).expect("legacy placement");
        assert_eq!(map, "map.test.fixture");
        assert_eq!(
            placements,
            vec![Placement {
                id: "placement.legacy_0001".into(),
                kind: PlacementKind::Entity,
                content_authored: "entity.portal.test".into(),
                content_id: None,
                position: [1.0, 2.0],
                portal_link: None,
            }]
        );
    }

    #[test]
    fn placement_v2_accepts_stable_entity_and_monster_references() {
        let raw: RawPlacements = serde_json::from_str(
            r#"{
                "schema_version": 2,
                "map": "map.test.fixture",
                "placements": [
                    {
                        "id": "placement.portal_entry",
                        "kind": "entity",
                        "content": "entity.portal.test",
                        "position": [1.0, 2.0]
                    },
                    {
                        "id": "placement.mob_001",
                        "kind": "monster",
                        "content": "monster.moss_crab",
                        "position": [4.0, 2.0]
                    }
                ]
            }"#,
        )
        .unwrap();
        let (_, placements) =
            placements_from_raw(Path::new("placements.json"), raw).expect("placement v2");
        assert_eq!(placements[0].kind, PlacementKind::Entity);
        assert_eq!(placements[1].kind, PlacementKind::Monster);
        assert_eq!(placements[1].id, "placement.mob_001");
        assert_eq!(placements[1].content_authored, "monster.moss_crab");
    }

    #[test]
    fn placement_v2_accepts_map_owned_portal_link() {
        let raw: RawPlacements = serde_json::from_str(
            r#"{
                "schema_version": 2,
                "map": "map.test.fixture",
                "placements": [
                    {
                        "id": "portal.001",
                        "kind": "portal",
                        "content_id": 60004,
                        "position": [3.0, 2.0],
                        "linked_portal": {
                            "map": "map.test.other",
                            "portal": "portal.002"
                        }
                    }
                ]
            }"#,
        )
        .unwrap();
        let (_, placements) =
            placements_from_raw(Path::new("placements.json"), raw).expect("portal placement");
        assert_eq!(placements[0].kind, PlacementKind::Portal);
        assert_eq!(placements[0].id, "portal.001");
        assert_eq!(
            placements[0].content_id.and_then(ContentId::raw),
            Some(60_004)
        );
        assert_eq!(
            placements[0].portal_link,
            Some(PortalLink {
                map_authored: "map.test.other".into(),
                portal_id: "portal.002".into(),
            })
        );
    }

    #[test]
    fn placement_v2_rejects_duplicate_ids_and_unknown_kinds() {
        for (body, needle) in [
            (
                r#"{
                    "schema_version": 2,
                    "map": "map.test.fixture",
                    "placements": [
                        { "id": "placement.same", "kind": "entity", "content": "entity.portal.test", "position": [0, 0] },
                        { "id": "placement.same", "kind": "entity", "content": "entity.portal.other", "position": [1, 0] }
                    ]
                }"#,
                "duplicate placement id",
            ),
            (
                r#"{
                    "schema_version": 2,
                    "map": "map.test.fixture",
                    "placements": [
                        { "id": "placement.bad_kind", "kind": "npc", "content": "npc.welcome.traveler_stayed", "position": [0, 0] }
                    ]
                }"#,
                "unknown placement kind",
            ),
            (
                r#"{
                    "schema_version": 2,
                    "map": "map.test.fixture",
                    "placements": [
                        { "id": "portal.001", "kind": "portal", "position": [0, 0] }
                    ]
                }"#,
                "portal requires a numeric ContentId",
            ),
            (
                r#"{
                    "schema_version": 2,
                    "map": "map.map1",
                    "placements": [
                        { "id": "portal.001", "kind": "portal", "content_id": 50001, "position": [0, 0] }
                    ]
                }"#,
                "outside the World Object block",
            ),
            (
                r#"{
                    "schema_version": 2,
                    "map": "map.map1",
                    "placements": [
                        { "id": "portal.001", "kind": "portal", "content_id": 60004, "position": [0, 0] },
                        { "id": "portal.002", "kind": "portal", "content_id": 60004, "position": [1, 0] }
                    ]
                }"#,
                "duplicate portal ContentId",
            ),
        ] {
            let raw: RawPlacements = serde_json::from_str(body).unwrap();
            let error = placements_from_raw(Path::new("placements.json"), raw)
                .expect_err("invalid placement");
            assert!(error.to_string().contains(needle), "{error}");
        }
    }

    fn minimal_npc_json(beats: &str) -> String {
        format!(
            r#"{{
                "schema_version": 1,
                "id": "npc.welcome.traveler_stayed",
                "interaction": {{ "beats": [{beats}] }}
            }}"#
        )
    }

    fn minimal_beat(id: &str, priority: i32) -> String {
        format!(
            r#"{{
                "id": "{id}",
                "priority": {priority},
                "entry": true,
                "pool": "mandatory",
                "conditions": [],
                "lines": [{{ "text": "Hello", "voice": "ignored.voice", "animation": "wave" }}],
                "choices": []
            }}"#
        )
    }

    #[test]
    fn workspace_pack_projects_traveler_dialogue_by_numeric_id() {
        use crate::{DialogueAction, DialogueCondition, DialoguePool, DialogueSelectionRole};
        use purgatory_common::{ContentKind, NPC_WELCOME_TRAVELER_STAYED};

        let registry = load_registry(&default_content_root(), LoadMode::Full).expect("pack");
        let traveler = registry
            .npc_dialogue_by_id(NPC_WELCOME_TRAVELER_STAYED)
            .expect("numeric Traveler dialogue");
        assert_eq!(traveler.authored_id, "npc.welcome.traveler_stayed");
        assert_eq!(traveler.content_id.kind(), Some(ContentKind::Npc));
        let traveler_entity = registry
            .entity_by_id(NPC_WELCOME_TRAVELER_STAYED)
            .expect("numeric Traveler entity");
        assert_eq!(traveler_entity.authored_id, traveler.authored_id);
        assert_eq!(traveler_entity.content_id, traveler.content_id);
        assert_eq!(registry.npc_dialogue_count(), 4);
        let spawn_catalog: Vec<_> = registry.iter_npc_dialogue_presentations().collect();
        assert_eq!(spawn_catalog.len(), 4);
        assert!(
            spawn_catalog
                .iter()
                .any(|npc| npc.content_id == NPC_WELCOME_TRAVELER_STAYED)
        );
        for npc in &spawn_catalog {
            let entity = registry
                .entity_by_id(npc.content_id)
                .expect("every DEV-spawnable authored NPC has an entity definition");
            assert_eq!(entity.authored_id, npc.authored_id);
            assert_eq!(entity.content_id, npc.content_id);
        }

        let intro = &traveler.beats[0];
        assert_eq!(intro.id, "intro");
        assert_eq!(intro.selection_role, DialogueSelectionRole::Entry);
        assert_eq!(intro.priority, 100);
        assert_eq!(intro.pool, DialoguePool::Mandatory);
        assert_eq!(intro.lines.len(), 1);
        assert!(intro.lines[0].text.ends_with("there's always work."));
        assert!(matches!(
            &intro.conditions[0],
            DialogueCondition::NpcMet {
                npc_authored,
                equals: false
            } if npc_authored == "npc.welcome.traveler_stayed"
        ));
        assert!(matches!(
            &intro.choices[0].actions[0],
            DialogueAction::MarkNpcMet { npc_authored }
                if npc_authored == "npc.welcome.traveler_stayed"
        ));
        let next = intro.choices[0].next.expect("resolved continuation");
        assert_eq!(traveler.beat(next).expect("beat").id, "intro_place");

        let shared = load_registry(&default_content_root(), LoadMode::Shared).expect("shared");
        assert_eq!(shared.npc_dialogue_count(), 0);
        let presentation = shared
            .npc_dialogue_presentation_by_id(NPC_WELCOME_TRAVELER_STAYED)
            .expect("client-safe Traveler lines");
        assert_eq!(
            presentation
                .beat(crate::DialogueBeatIndex::from_raw(0))
                .expect("intro beat")
                .display_text,
            intro.lines[0].text
        );
        let intro_presentation = presentation
            .beat(crate::DialogueBeatIndex::from_raw(0))
            .expect("intro presentation");
        assert_eq!(
            intro_presentation.lines[0].animation.as_deref(),
            Some("dialogue_talk")
        );
        assert_eq!(intro_presentation.choices.len(), 3);
        assert_eq!(intro_presentation.choices[0].text, "What's here?");
        let lore = presentation
            .beat(crate::DialogueBeatIndex::from_raw(8))
            .expect("multi-line lore Beat");
        assert!(lore.display_text.contains("\n\n"));
    }

    #[test]
    fn monster_projection_separates_gameplay_from_client_sprite_selection() {
        use purgatory_common::{MONSTER_MOSS_CRAB, MONSTER_SHROOM};

        let full = load_registry(&default_content_root(), LoadMode::Full).expect("full pack");
        let moss = full
            .monster_by_id(MONSTER_MOSS_CRAB)
            .expect("server Moss Crab gameplay definition");
        let moss_presentation = full
            .monster_presentation_by_id(MONSTER_MOSS_CRAB)
            .expect("Moss Crab presentation projection");
        assert_eq!(moss.authored_id, moss_presentation.authored_id);
        assert_eq!(moss_presentation.sprite_id, "creature.moss_crab");

        let shroom_presentation = full
            .monster_presentation_by_id(MONSTER_SHROOM)
            .expect("Shroom presentation projection");
        assert_eq!(shroom_presentation.sprite_id, "creature.shroom");
        assert_ne!(moss_presentation.sprite_id, shroom_presentation.sprite_id);

        let shared = load_registry(&default_content_root(), LoadMode::Shared).expect("shared pack");
        assert_eq!(shared.monster_count(), 0);
        assert_eq!(
            shared
                .monster_presentation_by_id(MONSTER_MOSS_CRAB)
                .expect("client-safe Moss Crab presentation")
                .sprite_id,
            "creature.moss_crab"
        );
        assert_eq!(
            shared
                .monster_presentation_by_id(MONSTER_SHROOM)
                .expect("client-safe Shroom presentation")
                .sprite_id,
            "creature.shroom"
        );
    }

    #[test]
    fn social_npc_entity_without_catalog_allocation_fails_clearly() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-content-npc-entity-allocation-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("server/entities"),
            "unallocated.json",
            r#"{
                "schema_version": 1,
                "id": "npc.welcome.unallocated",
                "debug_name": "Unallocated NPC",
                "visible": true,
                "interactable": "npc"
            }"#,
        );

        let error = load_registry(&tmp, LoadMode::Full).expect_err("missing NPC allocation");
        assert!(
            error
                .to_string()
                .contains("NPC entity requires a numeric ContentId allocation")
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn world_object_entity_without_catalog_allocation_fails_clearly() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-content-world-object-allocation-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("server/entities"),
            "unallocated.json",
            r#"{
                "schema_version": 1,
                "id": "entity.interactable.unallocated",
                "debug_name": "Unallocated",
                "visible": true,
                "interactable": "chest"
            }"#,
        );
        let error =
            load_registry(&tmp, LoadMode::Full).expect_err("missing world object allocation");
        assert!(
            error
                .to_string()
                .contains("world object requires a numeric ContentId allocation")
        );

        write_file(
            &tmp.join("server/entities"),
            "wrong-domain.json",
            r#"{
                "schema_version": 1,
                "id": "npc.welcome.traveler_stayed",
                "debug_name": "Wrong domain",
                "visible": true,
                "interactable": "chest"
            }"#,
        );
        let _ = fs::remove_file(tmp.join("server/entities/unallocated.json"));
        let error = load_registry(&tmp, LoadMode::Full).expect_err("wrong domain");
        assert!(
            error
                .to_string()
                .contains("must be allocated in the World Object block")
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn npc_projection_separates_gameplay_from_client_presentation_cues() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-content-npc-order-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let beats = format!("{},{}", minimal_beat("first", 5), minimal_beat("second", 5));
        write_file(
            &tmp.join("authoring/npcs/welcome"),
            "traveler.json",
            &minimal_npc_json(&beats),
        );

        let registry = load_registry(&tmp, LoadMode::Full).expect("valid NPC dialogue");
        let traveler = registry
            .npc_dialogue_by_id(purgatory_common::NPC_WELCOME_TRAVELER_STAYED)
            .expect("Traveler");
        assert_eq!(traveler.beats[0].id, "first");
        assert_eq!(traveler.beats[1].id, "second");
        assert_eq!(traveler.beats[0].lines[0].text, "Hello");
        let presentation = registry
            .npc_dialogue_presentation_by_id(purgatory_common::NPC_WELCOME_TRAVELER_STAYED)
            .expect("Traveler presentation");
        assert_eq!(
            presentation.beats[0].lines[0].animation.as_deref(),
            Some("wave")
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn broken_npc_continuation_fails_clearly() {
        let tmp =
            std::env::temp_dir().join(format!("purgatory-content-npc-next-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let beat = r#"{
            "id": "intro",
            "priority": 1,
            "entry": true,
            "conditions": [],
            "lines": [{ "text": "Hello" }],
            "choices": [{ "id": "go", "text": "Go", "next": "missing", "actions": [] }]
        }"#;
        write_file(
            &tmp.join("authoring/npcs/welcome"),
            "traveler.json",
            &minimal_npc_json(beat),
        );

        let error = load_registry(&tmp, LoadMode::Full).expect_err("broken next");
        assert!(
            error
                .to_string()
                .contains("references missing beat 'missing'")
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn unresolved_npc_reference_fails_clearly() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-content-npc-reference-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let beat = r#"{
            "id": "intro",
            "priority": 1,
            "entry": true,
            "conditions": [{ "npc_met": "npc.welcome.missing", "equals": false }],
            "lines": [{ "text": "Hello" }],
            "choices": []
        }"#;
        write_file(
            &tmp.join("authoring/npcs/welcome"),
            "traveler.json",
            &minimal_npc_json(beat),
        );

        let error = load_registry(&tmp, LoadMode::Full).expect_err("unresolved NPC");
        assert!(
            error
                .to_string()
                .contains("references missing authored NPC 'npc.welcome.missing'")
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn unresolved_dialogue_item_reference_fails_clearly() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-content-dialogue-item-reference-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let beat = r#"{
            "id": "intro",
            "priority": 1,
            "entry": true,
            "conditions": [{ "item_owned": "item.missing", "equals": false }],
            "lines": [{ "text": "Hello" }],
            "choices": [{
                "id": "take",
                "text": "Take it",
                "next": null,
                "actions": [{ "give_item": { "item": "item.missing", "quantity": 1 } }]
            }]
        }"#;
        write_file(
            &tmp.join("authoring/npcs/welcome"),
            "traveler.json",
            &minimal_npc_json(beat),
        );

        let error = load_registry(&tmp, LoadMode::Full).expect_err("unresolved item");
        assert!(
            error
                .to_string()
                .contains("unresolved item reference 'item.missing'")
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn duplicate_npc_beat_id_fails_clearly() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-content-npc-duplicate-beat-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let beats = format!("{},{}", minimal_beat("same", 2), minimal_beat("same", 1));
        write_file(
            &tmp.join("authoring/npcs/welcome"),
            "traveler.json",
            &minimal_npc_json(&beats),
        );

        let error = load_registry(&tmp, LoadMode::Full).expect_err("duplicate beat");
        assert!(error.to_string().contains("duplicate beat id 'same'"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn duplicate_allocated_npc_definition_fails_clearly() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-content-npc-duplicate-definition-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let document = minimal_npc_json(&minimal_beat("intro", 1));
        write_file(
            &tmp.join("authoring/npcs/first"),
            "traveler.json",
            &document,
        );
        write_file(
            &tmp.join("authoring/npcs/second"),
            "traveler.json",
            &document,
        );

        let error = load_registry(&tmp, LoadMode::Full).expect_err("duplicate NPC");
        assert!(error.to_string().contains("duplicate ContentId"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn malformed_npc_condition_fails_clearly() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-content-npc-condition-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let beat = r#"{
            "id": "intro",
            "priority": 1,
            "entry": true,
            "conditions": [{
                "fact": "welcome.ready",
                "npc_met": "npc.welcome.traveler_stayed",
                "equals": true
            }],
            "lines": [{ "text": "Hello" }],
            "choices": []
        }"#;
        write_file(
            &tmp.join("authoring/npcs/welcome"),
            "traveler.json",
            &minimal_npc_json(beat),
        );

        let error = load_registry(&tmp, LoadMode::Full).expect_err("malformed condition");
        assert!(
            error
                .to_string()
                .contains("exactly one supported typed check")
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn workspace_pack_loads_numeric_maps_and_shared_content() {
        let registry = load_registry(&default_content_root(), LoadMode::Full).expect("pack");
        assert_eq!(registry.map_count(), 8);
        assert!(registry.entity_count() >= 4);

        let map1 = registry.map(purgatory_common::MAP1_AUTHORED).expect("MAP1");
        let map2 = registry.map(purgatory_common::MAP2_AUTHORED).expect("MAP2");
        let map3 = registry.map("map.map3").expect("MAP3");
        let map4 = registry.map("map.map4").expect("MAP4");
        let map5 = registry.map("map.map5").expect("MAP5");
        let map6 = registry.map("map.map6").expect("MAP6");
        let map7 = registry.map("map.map7").expect("MAP7");
        let map8 = registry.map("map.map8").expect("MAP8");
        assert_eq!(map1.content_id, purgatory_common::MAP1);
        assert_eq!(map2.content_id, purgatory_common::MAP2);
        assert_eq!(map3.content_id.raw(), Some(50_003));
        assert_eq!(map4.content_id, purgatory_common::MAP4);
        assert_eq!(map5.content_id, purgatory_common::MAP5);
        assert_eq!(map6.content_id, purgatory_common::MAP6);
        assert_eq!(map7.content_id, purgatory_common::MAP7);
        assert_eq!(map8.content_id, purgatory_common::MAP8);
        assert!(map1.is_gameplay_ready());
        assert!(map2.is_gameplay_ready());
        assert!(!map3.is_gameplay_ready());
        assert!(map3.spawn_points.is_empty());
        assert!(map3.restore.is_none());
        assert!(map4.is_gameplay_ready());
        assert!(map5.is_gameplay_ready());
        assert!(map6.is_gameplay_ready());
        assert!(map7.is_gameplay_ready());
        assert!(map8.is_gameplay_ready());
        assert!((map1.bounds.max_x - 23.2).abs() < 1e-4);
        assert!((map1.bounds.max_y - 15.2).abs() < 1e-4);
        assert!((map2.bounds.max_x - 40.0).abs() < 1e-4);
        assert!((map2.bounds.max_y - 13.0).abs() < 1e-4);
        assert!((map4.bounds.max_x - 28.8).abs() < 1e-4);
        assert!((map4.bounds.max_y - 13.0).abs() < 1e-4);
        assert!((map5.bounds.max_x - 43.2).abs() < 1e-4);
        assert!((map6.bounds.max_y - 26.0).abs() < 1e-4);
        assert!((map7.bounds.max_x - 36.0).abs() < 1e-4);
        assert!((map8.bounds.max_x - 32.4).abs() < 1e-4);
        assert!((map8.bounds.max_y - 15.6).abs() < 1e-4);
        assert!(matches!(
            map2.restore,
            Some(RestorePolicy::SafePoint { ref point_id }) if point_id == "default"
        ));
        let restored = crate::resolve_restore(
            &registry,
            &purgatory_common::RestoreIntent {
                map_authored: "map.map2".into(),
                point_id: "default".into(),
                checkpoint_id: None,
            },
        );
        assert_eq!(restored.map_authored, "map.map2");
        assert_eq!(restored.point_id, "default");
        assert_eq!(
            registry.map_id(purgatory_common::MAP1),
            Some(purgatory_common::MapId::from_raw(1))
        );
        assert_eq!(
            registry.map_id(purgatory_common::MAP2),
            Some(purgatory_common::MapId::from_raw(2))
        );
        assert_eq!(
            registry.map_id(map3.content_id),
            Some(purgatory_common::MapId::from_raw(3))
        );

        let shared = load_registry(&default_content_root(), LoadMode::Shared).expect("shared");
        assert_eq!(shared.map_count(), 8);
        assert_eq!(shared.entity_count(), 0);
        assert!(shared.item_count() >= 11);
        assert!(shared.item("item.package").is_some());
        assert!(
            shared
                .item("item.welcome.road_marker_cloth_bundle")
                .is_some()
        );
        assert!(shared.item("item.welcome.watch_signal_lantern").is_some());
        assert!(shared.equipment_count() >= 8);
        assert!(shared.ability_count() >= 1);
        assert!(shared.ability("skill.basic.strike").is_some());
        let dash = shared
            .ability("skill.movement.dash")
            .expect("grantable Dash ability");
        assert_eq!(dash.id, purgatory_common::ABILITY_MOVEMENT_DASH);
        assert_eq!(
            shared
                .ability_by_id(purgatory_common::ABILITY_MOVEMENT_DASH)
                .map(|definition| definition.id),
            Some(dash.id)
        );
        assert_eq!(dash.presentation, AbilityPresentation::Dash);
        assert_eq!(dash.delivery, AbilityDelivery::SelfTarget);
        let [
            AbilityEffect::Dash {
                speed,
                duration_ticks,
            },
        ] = dash.effects.as_slice()
        else {
            panic!("Dash pack definition must contain exactly one Dash effect");
        };
        assert!((*speed - 9.0).abs() < f32::EPSILON);
        assert_eq!(*duration_ticks, 5);

        let chest = registry
            .entity("entity.interactable.chest")
            .expect("chest world object");
        let map_b_switch = registry
            .entity("entity.interactable.map_b_switch")
            .expect("map b switch");
        let switch = registry
            .entity("entity.interactable.switch")
            .expect("switch world object");
        assert_eq!(chest.content_id, purgatory_common::WORLD_OBJECT_CHEST);
        assert_eq!(
            map_b_switch.content_id,
            purgatory_common::WORLD_OBJECT_MAP_B_SWITCH
        );
        assert_eq!(switch.content_id, purgatory_common::WORLD_OBJECT_SWITCH);
        for id in [chest.content_id, map_b_switch.content_id, switch.content_id] {
            assert_eq!(id.kind(), Some(purgatory_common::ContentKind::WorldObject));
        }
        assert_eq!(
            registry.portal_content_id(purgatory_common::MAP1_AUTHORED, "portal.001"),
            Some(purgatory_common::WORLD_OBJECT_MAP1_PORTAL_001)
        );
        assert_eq!(
            registry.portal_content_id(purgatory_common::MAP1_AUTHORED, "portal.002"),
            Some(purgatory_common::WORLD_OBJECT_MAP1_PORTAL_002)
        );
        assert_eq!(
            registry.portal_content_id(purgatory_common::MAP2_AUTHORED, "portal.001"),
            Some(purgatory_common::WORLD_OBJECT_MAP2_PORTAL_001)
        );
        assert_eq!(
            registry.portal_content_id("map.map4", "portal.001"),
            Some(purgatory_common::WORLD_OBJECT_MAP4_PORTAL_001)
        );
        assert_eq!(
            registry.portal_content_id("map.map4", "portal.002"),
            Some(purgatory_common::WORLD_OBJECT_MAP4_PORTAL_002)
        );
        assert_eq!(
            registry.portal_content_id("map.map5", "portal.002"),
            Some(purgatory_common::WORLD_OBJECT_MAP5_PORTAL_002)
        );
        assert_eq!(
            registry.portal_content_id("map.map8", "portal.001"),
            Some(purgatory_common::WORLD_OBJECT_MAP8_PORTAL_001)
        );
        assert_eq!(
            registry
                .portal_transition_by_id(purgatory_common::WORLD_OBJECT_MAP1_PORTAL_002)
                .map(|link| (link.map_authored, link.portal_authored)),
            Some(("map.map4".into(), "portal.002".into()))
        );
        assert_eq!(
            registry
                .portal_transition_by_id(purgatory_common::WORLD_OBJECT_MAP4_PORTAL_002)
                .map(|link| (link.map_authored, link.portal_authored)),
            Some((purgatory_common::MAP1_AUTHORED.into(), "portal.002".into()))
        );
        assert_eq!(
            registry
                .portal_transition_by_id(purgatory_common::WORLD_OBJECT_MAP4_PORTAL_001)
                .map(|link| (link.map_authored, link.portal_authored)),
            Some(("map.map5".into(), "portal.001".into()))
        );
        assert_eq!(
            registry
                .portal_transition_by_id(purgatory_common::WORLD_OBJECT_MAP5_PORTAL_002)
                .map(|link| (link.map_authored, link.portal_authored)),
            Some(("map.map6".into(), "portal.001".into()))
        );
        assert_eq!(
            registry
                .portal_transition_by_id(purgatory_common::WORLD_OBJECT_MAP8_PORTAL_001)
                .map(|link| (link.map_authored, link.portal_authored)),
            Some(("map.map7".into(), "portal.002".into()))
        );
        assert_platform_portal_invariants(&registry);
        assert!(registry.entity("entity.portal.to_footnote").is_none());
        assert!(registry.entity("entity.portal.to_second").is_none());

        let cap = registry
            .equipment("equipment.debug.cloth_cap")
            .expect("headwear gameplay");
        assert_eq!(cap.slot, purgatory_simulation::EquipmentSlot::Headwear);
        let cap_p = registry
            .equipment_presentation("equipment.debug.cloth_cap")
            .expect("headwear presentation");
        assert_eq!(cap_p.attachments.len(), 1);
        assert!(cap_p.attachments[0].completeness().has_back);
        let gloves = registry
            .equipment_presentation("equipment.debug.leather_gloves")
            .expect("gloves");
        assert_eq!(gloves.attachments.len(), 2);
        assert!(!gloves.attachments[0].completeness().has_back);
        let unadorned = registry
            .equipment_presentation("equipment.debug.unadorned")
            .expect("empty attachments");
        assert!(unadorned.attachments.is_empty());
    }

    fn minimal_ability_json(content_id: u32, id: &str) -> String {
        format!(
            r#"{{"schema_version":2,"content_id":{content_id},"id":"{id}","timing":{{"windup_ticks":1,"active_ticks":1,"recovery_ticks":1,"cooldown_ticks":1}},"activation":"independent","delivery":{{"kind":"self"}},"effects":[{{"type":"damage","amount":1.0}}]}}"#
        )
    }

    #[test]
    fn ability_pack_loads_allocated_numeric_ids() {
        let registry = load_registry(&default_content_root(), LoadMode::Shared).expect("pack");
        assert_eq!(
            registry.ability("skill.basic.strike").expect("strike").id,
            purgatory_common::ABILITY_BASIC_STRIKE
        );
        assert_eq!(
            registry
                .ability("skill.debug.practice_sword_strike")
                .expect("practice sword strike")
                .id,
            purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE
        );
        assert_eq!(
            registry.ability("skill.movement.dash").expect("dash").id,
            purgatory_common::ABILITY_MOVEMENT_DASH
        );
        assert_eq!(
            registry
                .ability_by_id(purgatory_common::ABILITY_MOVEMENT_DASH)
                .map(|definition| definition.presentation),
            Some(AbilityPresentation::Dash)
        );
    }

    #[test]
    fn ability_wrong_domain_content_id_is_rejected() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-ability-wrong-domain-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/abilities"),
            "skill.basic.strike.json",
            &minimal_ability_json(30_011, "skill.basic.strike"),
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("item id");
        assert!(err.to_string().contains("Ability block"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ability_mismatched_catalog_allocation_is_rejected() {
        let tmp =
            std::env::temp_dir().join(format!("purgatory-ability-mismatch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/abilities"),
            "skill.basic.strike.json",
            &minimal_ability_json(40_002, "skill.basic.strike"),
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("mismatched allocation");
        assert!(err.to_string().contains("not allocated to label"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ability_duplicate_numeric_allocation_is_rejected() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-ability-duplicate-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let body = minimal_ability_json(40_001, "skill.basic.strike");
        write_file(
            &tmp.join("shared/abilities"),
            "skill.basic.strike.json",
            &body,
        );
        write_file(
            &tmp.join("shared/abilities"),
            "skill.basic.strike.copy.json",
            &body,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("duplicate allocation");
        assert!(err.to_string().contains("duplicate ContentId"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn equipment_unknown_target_fails() {
        let tmp = std::env::temp_dir().join(format!("purgatory-eq-bad-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","equipment_slot":"headwear"}"#,
        );
        write_file(
            &tmp.join("shared/equipment_presentation"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","attachments":[{"id":"x","bone":"root","anchor":"bone_origin","coverage":"overlay","visuals":{"side":"equipment.debug.cloth_cap.side"}}]}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("unknown bone");
        assert!(err.to_string().contains("unknown BoneTarget"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn equipment_presentation_without_gameplay_fails() {
        let tmp = std::env::temp_dir().join(format!("purgatory-eq-orphan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/equipment_presentation"),
            "equipment.debug.orphan.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","attachments":[]}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("orphan");
        assert!(err.to_string().contains("no matching equipment gameplay"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn item_definition_loads_and_resolves_by_content_id() {
        let tmp = std::env::temp_dir().join(format!("purgatory-item-ok-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/items"),
            "item.debug.small_potion.json",
            r#"{"schema_version":3,"id":30011,"label":"item.debug.small_potion","category":"consumable","stack_limit":20}"#,
        );
        let registry = load_registry(&tmp, LoadMode::Shared).expect("valid item");
        let id = purgatory_common::ITEM_SMALL_POTION;
        let item = registry.item_by_id(id).expect("lookup by ContentId");
        assert_eq!(item.authored_id, "item.debug.small_potion");
        assert_eq!(item.category, ItemCategory::Consumable);
        assert_eq!(item.stack_limit, 20);
        assert!(!item.drop_requires_confirmation);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn item_drop_confirmation_defaults_by_category_and_accepts_overrides() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-item-drop-confirmation-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/items"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":3,"id":30001,"label":"equipment.debug.cloth_cap","category":"equipment","stack_limit":1}"#,
        );
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","equipment_slot":"headwear"}"#,
        );
        write_file(
            &tmp.join("shared/items"),
            "item.package.json",
            r#"{"schema_version":3,"id":30012,"label":"item.package","category":"misc","stack_limit":1}"#,
        );
        write_file(
            &tmp.join("shared/items"),
            "equipment.debug.unadorned.json",
            r#"{"schema_version":3,"id":30008,"label":"equipment.debug.unadorned","category":"equipment","stack_limit":1,"drop_requires_confirmation":false}"#,
        );
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.unadorned.json",
            r#"{"schema_version":2,"id":30008,"label":"equipment.debug.unadorned","equipment_slot":"headwear"}"#,
        );
        write_file(
            &tmp.join("shared/items"),
            "item.welcome.watch_signal_lantern.json",
            r#"{"schema_version":3,"id":30014,"label":"item.welcome.watch_signal_lantern","category":"misc","stack_limit":1,"drop_requires_confirmation":true}"#,
        );
        let registry = load_registry(&tmp, LoadMode::Shared).expect("valid item policies");
        assert!(
            registry
                .item("equipment.debug.cloth_cap")
                .is_some_and(|item| item.drop_requires_confirmation)
        );
        assert!(
            registry
                .item("item.package")
                .is_some_and(|item| !item.drop_requires_confirmation)
        );
        assert!(
            registry
                .item("equipment.debug.unadorned")
                .is_some_and(|item| !item.drop_requires_confirmation)
        );
        assert!(
            registry
                .item("item.welcome.watch_signal_lantern")
                .is_some_and(|item| item.drop_requires_confirmation)
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn invalid_item_invariants_are_rejected() {
        let tmp = std::env::temp_dir().join(format!("purgatory-item-bad-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/items"),
            "item.debug.zero.json",
            r#"{"schema_version":3,"id":30012,"label":"item.package","category":"misc","stack_limit":0}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("zero stack limit");
        assert!(err.to_string().contains("stack_limit"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn unknown_item_category_is_rejected() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-item-category-bad-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/items"),
            "item.debug.quest.json",
            r#"{"schema_version":3,"id":30012,"label":"item.package","category":"quest","stack_limit":1}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("unknown category");
        assert!(err.to_string().contains("unknown item category 'quest'"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn item_presentation_resolves_by_the_item_content_id() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-item-presentation-ok-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/items"),
            "item.debug.small_potion.json",
            r#"{"schema_version":3,"id":30011,"label":"item.debug.small_potion","category":"consumable","stack_limit":20}"#,
        );
        write_file(
            &tmp.join("shared/item_presentation"),
            "item.debug.small_potion.json",
            r#"{"schema_version":2,"id":30011,"label":"item.debug.small_potion","icon":"item.placeholder"}"#,
        );
        let registry = load_registry(&tmp, LoadMode::Shared).expect("valid presentation");
        let id = purgatory_common::ITEM_SMALL_POTION;
        assert_eq!(
            registry.item_presentation_by_id(id).unwrap().icon,
            "item.placeholder"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn item_presentation_without_item_definition_fails() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-item-presentation-orphan-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/item_presentation"),
            "item.package.json",
            r#"{"schema_version":2,"id":30012,"label":"item.package","icon":"item.placeholder"}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("orphan presentation");
        assert!(
            err.to_string()
                .contains("item presentation has no matching item definition")
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn equipment_requires_matching_item_definition() {
        let tmp =
            std::env::temp_dir().join(format!("purgatory-item-equipment-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","equipment_slot":"headwear"}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("missing matching item");
        assert!(
            err.to_string()
                .contains("requires a matching item definition")
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn equipment_item_requires_the_equipment_category() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-item-equipment-category-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/items"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":3,"id":30001,"label":"equipment.debug.cloth_cap","category":"misc","stack_limit":1}"#,
        );
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","equipment_slot":"headwear"}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("wrong category");
        assert!(
            err.to_string()
                .contains("equipment item must use category 'equipment'")
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn matching_item_and_equipment_content_is_accepted() {
        let tmp = std::env::temp_dir().join(format!(
            "purgatory-item-equipment-ok-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/items"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":3,"id":30001,"label":"equipment.debug.cloth_cap","category":"equipment","stack_limit":1}"#,
        );
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","equipment_slot":"headwear"}"#,
        );
        let registry = load_registry(&tmp, LoadMode::Shared).expect("matching definitions");
        let id = purgatory_common::ITEM_CLOTH_CAP;
        assert_eq!(
            registry.item_by_id(id).unwrap().content_id,
            registry.equipment_by_id(id).unwrap().content_id
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn equipment_load_order_is_path_sorted() {
        let registry = load_registry(&default_content_root(), LoadMode::Shared).expect("pack");
        let ids: Vec<&str> = registry
            .iter_equipment()
            .map(|e| e.authored_id.as_str())
            .collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);
        let cap = registry
            .equipment("equipment.debug.cloth_cap")
            .expect("cloth_cap gameplay");
        let pres = registry
            .equipment_presentation_by_id(cap.content_id)
            .expect("cloth_cap presentation");
        assert_eq!(pres.authored_id, cap.authored_id);
        assert_eq!(pres.attachments.len(), 1);
    }

    #[test]
    fn equipment_overlay_hide_base_fails() {
        let tmp = std::env::temp_dir().join(format!("purgatory-eq-ov-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","equipment_slot":"headwear"}"#,
        );
        write_file(
            &tmp.join("shared/equipment_presentation"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","attachments":[{"id":"crown","bone":"head","anchor":"crown","coverage":"overlay","hide_base":["head"],"visuals":{"side":"equipment.debug.cloth_cap.side"}}]}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("overlay hide");
        assert!(err.to_string().contains("Overlay requires hide_base"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn equipment_missing_side_json_fails() {
        let tmp = std::env::temp_dir().join(format!("purgatory-eq-side-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","equipment_slot":"headwear"}"#,
        );
        write_file(
            &tmp.join("shared/equipment_presentation"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","attachments":[{"id":"crown","bone":"head","anchor":"crown","coverage":"overlay","visuals":{"back":"equipment.debug.cloth_cap.back"}}]}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("missing side");
        let text = err.to_string();
        assert!(text.contains("missing field") || text.contains("Side visual"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn equipment_illegal_hide_unknown_base_fails() {
        let tmp = std::env::temp_dir().join(format!("purgatory-eq-hide-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.plate_cuirass.json",
            r#"{"schema_version":2,"id":30005,"label":"equipment.debug.plate_cuirass","equipment_slot":"bodywear"}"#,
        );
        write_file(
            &tmp.join("shared/equipment_presentation"),
            "equipment.debug.plate_cuirass.json",
            r#"{"schema_version":2,"id":30005,"label":"equipment.debug.plate_cuirass","attachments":[{"id":"shell","bone":"torso","anchor":"chest","coverage":"replace_base","hide_base":["weapon"],"visuals":{"side":"equipment.debug.plate_cuirass.side"}}]}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("illegal hide");
        assert!(err.to_string().contains("unknown base visual"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn equipment_incompatible_anchor_fails() {
        let tmp = std::env::temp_dir().join(format!("purgatory-eq-anchor-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.practice_sword.json",
            r#"{"schema_version":2,"id":30006,"label":"equipment.debug.practice_sword","equipment_slot":"weapon"}"#,
        );
        write_file(
            &tmp.join("shared/equipment_presentation"),
            "equipment.debug.practice_sword.json",
            r#"{"schema_version":2,"id":30006,"label":"equipment.debug.practice_sword","attachments":[{"id":"blade","bone":"foot_front","anchor":"grip_front","coverage":"overlay","visuals":{"side":"equipment.debug.practice_sword.side"}}]}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("bad anchor");
        let text = err.to_string();
        assert!(text.contains("bone_anchor") || text.contains("slot_target"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn equipment_excessive_correction_fails() {
        let tmp = std::env::temp_dir().join(format!("purgatory-eq-corr-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","equipment_slot":"headwear"}"#,
        );
        write_file(
            &tmp.join("shared/equipment_presentation"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","attachments":[{"id":"crown","bone":"head","anchor":"crown","coverage":"overlay","correction":{"x":9.0},"visuals":{"side":"equipment.debug.cloth_cap.side"}}]}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("correction");
        assert!(err.to_string().contains("correction"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn equipment_duplicate_attachment_id_fails() {
        let tmp = std::env::temp_dir().join(format!("purgatory-eq-dup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.leather_gloves.json",
            r#"{"schema_version":2,"id":30004,"label":"equipment.debug.leather_gloves","equipment_slot":"gloves"}"#,
        );
        write_file(
            &tmp.join("shared/equipment_presentation"),
            "equipment.debug.leather_gloves.json",
            r#"{"schema_version":2,"id":30004,"label":"equipment.debug.leather_gloves","attachments":[{"id":"hand","bone":"hand_front","anchor":"bone_origin","coverage":"overlay","visuals":{"side":"equipment.debug.leather_gloves.a"}},{"id":"hand","bone":"hand_back","anchor":"bone_origin","coverage":"overlay","visuals":{"side":"equipment.debug.leather_gloves.b"}}]}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("dup id");
        assert!(err.to_string().contains("duplicate attachment id"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn equipment_slot_mismatch_fails() {
        let tmp = std::env::temp_dir().join(format!("purgatory-eq-slot-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","equipment_slot":"headwear"}"#,
        );
        write_file(
            &tmp.join("shared/equipment_presentation"),
            "equipment.debug.cloth_cap.json",
            r#"{"schema_version":2,"id":30001,"label":"equipment.debug.cloth_cap","attachments":[{"id":"shell","bone":"torso","anchor":"chest","coverage":"overlay","visuals":{"side":"equipment.debug.cloth_cap.side"}}]}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("slot mismatch");
        assert!(err.to_string().contains("slot_target"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn equipment_unknown_json_field_fails() {
        let tmp = std::env::temp_dir().join(format!("purgatory-eq-unk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.unk.json",
            r#"{"schema_version":1,"id":"equipment.debug.unk","equipment_slot":"headwear","png":"cap.png"}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("unknown field");
        let text = err.to_string();
        assert!(text.contains("unknown field") || text.contains("json"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn equipment_gameplay_rejects_scale_correction() {
        let tmp = std::env::temp_dir().join(format!("purgatory-eq-scale-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        write_file(
            &tmp.join("shared/equipment"),
            "equipment.debug.scale.json",
            r#"{"schema_version":1,"id":"equipment.debug.scale","equipment_slot":"boots"}"#,
        );
        write_file(
            &tmp.join("shared/equipment_presentation"),
            "equipment.debug.scale.json",
            r#"{"schema_version":1,"id":"equipment.debug.scale","attachments":[{"id":"foot_front","bone":"foot_front","anchor":"foot_front","coverage":"overlay","correction":{"x":0,"y":0,"rotation":0,"scale":2},"visuals":{"side":"equipment.debug.scale.side"}}]}"#,
        );
        let err = load_registry(&tmp, LoadMode::Shared).expect_err("scale");
        assert!(err.to_string().contains("unknown field") || err.to_string().contains("json"));
        let _ = fs::remove_dir_all(&tmp);
    }
}
