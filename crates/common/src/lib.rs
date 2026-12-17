//! Shared primitives for PURGATORY client, server, and tools.

pub mod capacity_accounting;
pub mod content_catalog;
pub mod dev_admin;
pub mod identity;
pub mod impairment;
pub mod load_metrics;
pub mod load_validation;
pub mod memory;
pub mod world_address;

pub use capacity_accounting::{
    CAPACITY_ARTIFACT_DIR_ENV, CAPACITY_DETAIL_ENV, CAPACITY_TICK_BUDGET_NS, CapacityLiveSnapshot,
    ClientPressureRow, ConnectionLifecycleSnapshot, ConnectionRampSnapshot, DomainTimingMs,
    FunnelInvariantReport, GameplayWorkloadSnapshot, HarnessConnectionSnapshot, IntDistribution,
    InterestLocalitySnapshot, NetworkPressureSnapshot, OwnerShareRow, ProcessResourceSnapshot,
    RampFunnel, RemainderResult, ReplicationFanoutSnapshot, SaturationClass, SaturationEvidence,
    TICK_DOMAIN_WINDOW_SAMPLES, TickDomainSnapshot, TickLeafMicros, TickOwnerId,
    capacity_detail_enabled, check_ramp_funnel_invariant, classify_saturation,
    compose_ramp_ownership, dominant_owner_from_means, int_distribution_from_micros,
    ramp_attainment_pct, worst_spike_owner_from_max,
};
pub use content_catalog::{
    ABILITY_BASIC_STRIKE, ABILITY_MOVEMENT_DASH, ABILITY_PRACTICE_SWORD_STRIKE, ITEM_CLOTH_CAP,
    ITEM_CLOTH_PANTS, ITEM_DEBUG_BANDANA_RED, ITEM_DEV_SAMPLE_SCRAP, ITEM_IRON_BOOTS,
    ITEM_IRON_SCRAP, ITEM_LEATHER_GLOVES, ITEM_PACKAGE, ITEM_PLATE_CUIRASS, ITEM_PRACTICE_SWORD,
    ITEM_REPAIR_HAMMER, ITEM_ROAD_MARKER_CLOTH_BUNDLE, ITEM_SMALL_POTION, ITEM_TUNIC,
    ITEM_UNADORNED, ITEM_WATCH_SIGNAL_LANTERN, MAP1, MAP2, MAP4, MAP5, MAP6, MAP7, MAP8,
    MONSTER_DEV_GUARANTEED_DROP, MONSTER_DEV_MIXED_DROPS, MONSTER_MOSS_CRAB, MONSTER_RED_SLIME,
    MONSTER_SHROOM, NPC_WELCOME_TRAVELER_STAYED, WORLD_OBJECT_CHEST, WORLD_OBJECT_MAP_B_SWITCH,
    WORLD_OBJECT_MAP1_PORTAL_001, WORLD_OBJECT_MAP1_PORTAL_002, WORLD_OBJECT_MAP2_PORTAL_001,
    WORLD_OBJECT_MAP4_PORTAL_001, WORLD_OBJECT_MAP4_PORTAL_002, WORLD_OBJECT_MAP5_PORTAL_001,
    WORLD_OBJECT_MAP5_PORTAL_002, WORLD_OBJECT_MAP5_PORTAL_003, WORLD_OBJECT_MAP6_PORTAL_001,
    WORLD_OBJECT_MAP7_PORTAL_001, WORLD_OBJECT_MAP7_PORTAL_002, WORLD_OBJECT_MAP8_PORTAL_001,
    WORLD_OBJECT_SWITCH, allocated_id_for_label, label_for_allocated_id, weapon_basic_attack,
};
pub use dev_admin::{
    DEFAULT_DEV_ADMIN_PORT, DEV_ADMIN_MAX_LINE_BYTES, DEV_ADMIN_MIN_TOKEN_BYTES,
    DEV_ADMIN_PORT_ENV, DEV_ADMIN_TOKEN_ENV, DevAdminAuth, DevAdminContentEntry, DevAdminMapEntry,
    DevAdminPlayer, DevAdminRequest, DevAdminResponse, DevAdminSnapshot, DevAdminToken,
};
pub use identity::{
    AuthoredIdError, CHARACTER_NAME_MAX_LEN, CHARACTER_NAME_MIN_LEN, CONTENT_ABILITY_END,
    CONTENT_ABILITY_START, CONTENT_ID_BLOCK_SIZE, CONTENT_ITEM_END, CONTENT_ITEM_START,
    CONTENT_MAP_END, CONTENT_MAP_START, CONTENT_MONSTER_END, CONTENT_MONSTER_START,
    CONTENT_NPC_END, CONTENT_NPC_START, CONTENT_WORLD_OBJECT_END, CONTENT_WORLD_OBJECT_START,
    CharacterId, CharacterName, CharacterNameError, ContentId, ContentKind, DEFAULT_DEV_LOGIN,
    DEFAULT_RESTORE_POINT, DEV_LOGIN_MAX_LEN, DEV_LOGIN_MIN_LEN, DevLogin, DevLoginError,
    InstanceExitContext, ItemInstanceId, MAP1_AUTHORED, MAP2_AUTHORED, MAX_AUTHORED_CONTENT_ID_LEN,
    PersistentId, RestoreIntent, fnv1a64, validate_authored_id,
};
pub use load_metrics::{
    DEFAULT_METRICS_PORT, LOAD_METRICS_SCHEMA_VERSION, LoadMetricsV1, METRICS_MAX_DATAGRAM_BYTES,
    METRICS_MAX_REQUEST_BYTES, METRICS_REQUEST_MAGIC, METRICS_REQUEST_VERSION,
    decode_metrics_response, encode_metrics_response, is_metrics_request, metrics_request_datagram,
};
pub use load_validation::{
    LOAD_MODE_ADMISSION_ENV, LOAD_VALIDATION_ENV, LoadValidationConfig, NpcWorkloadConfig,
    SchedulerPressure, SpawnPressure,
};
pub use memory::{
    ProcessCpu, ProcessMemory, ProcessResources, current_process_memory, current_process_resources,
    logical_cpu_count,
};
pub use world_address::{ChannelId, InstanceId, MapId, WorldAddress};

/// Human-facing PURGATORY release version. Source of truth: repo-root `VERSION`.
///
/// Scheme is `MAJOR.MINOR.PATCH` (see `docs/VERSIONING.md`). Shared by client and
/// server builds from this workspace.
pub fn version() -> &'static str {
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../VERSION")).trim()
}

/// Technical Cargo package version for this crate.
pub fn cargo_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Current master-plan phase. Source of truth: repo-root `PHASE`.
pub fn phase() -> &'static str {
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../PHASE")).trim()
}

/// Compact label for logs, window titles, and the dev launcher.
#[must_use]
pub fn identity() -> String {
    format!("v{}  phase {}", version(), phase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_nonempty() {
        assert!(!version().is_empty());
        assert!(!cargo_version().is_empty());
    }

    #[test]
    fn version_is_major_minor_patch() {
        let parts: Vec<_> = version().split('.').collect();
        assert_eq!(parts.len(), 3, "VERSION must be MAJOR.MINOR.PATCH");
        for part in &parts {
            assert!(
                !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()),
                "VERSION segment {part:?} must be decimal digits"
            );
        }
        // When PHASE is a bare phase number, VERSION major must match it
        // (docs/VERSIONING.md: MAJOR = development Phase).
        let phase = phase();
        if !phase.is_empty() && phase.chars().all(|c| c.is_ascii_digit()) {
            assert_eq!(
                parts[0], phase,
                "VERSION major must match numeric PHASE marker"
            );
        }
    }

    #[test]
    fn phase_is_nonempty() {
        assert!(!phase().is_empty());
        assert!(
            phase()
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.'),
            "PHASE must be a simple token like 5.4"
        );
    }
}
