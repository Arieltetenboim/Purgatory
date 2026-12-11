//! Local Developer Hub <-> dedicated-server admin control contract.
//!
//! This is a DEV-only loopback control plane. It is deliberately separate from
//! the public gameplay protocol: the Hub is not a fake player connection.

use serde::{Deserialize, Serialize};

pub const DEV_ADMIN_PORT_ENV: &str = "PURGATORY_DEV_ADMIN_PORT";
pub const DEFAULT_DEV_ADMIN_PORT: u16 = 7790;
/// Longest request line, newline excluded. The server stops reading a line at
/// this bound and closes the connection; it never buffers more.
pub const DEV_ADMIN_MAX_LINE_BYTES: usize = 16 * 1024;
/// Per-launch shared secret (Phase 0, B7/B8; ADR-0075). The launcher (the
/// Developer Hub) generates one for each server launch and passes it in this
/// variable. A server without it does not open DEV_ADMIN.
pub const DEV_ADMIN_TOKEN_ENV: &str = "PURGATORY_DEV_ADMIN_TOKEN";
/// Shortest token the server accepts in [`DEV_ADMIN_TOKEN_ENV`].
pub const DEV_ADMIN_MIN_TOKEN_BYTES: usize = 32;

/// DEV_ADMIN shared secret. `Debug` never prints the value. It has no
/// `PartialEq`: compare with [`DevAdminToken::matches`], which does not stop at
/// the first differing byte.
#[derive(Clone)]
pub struct DevAdminToken(String);

impl DevAdminToken {
    /// A fresh 256-bit hex token from the operating system's CSPRNG. This is a
    /// loopback development secret, not a production credential.
    ///
    /// # Panics
    ///
    /// Panics if the OS random source is unavailable. A launcher must not
    /// start a server with a guessable token, so there is no fallback.
    #[must_use]
    pub fn generate() -> Self {
        use std::fmt::Write as _;
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).expect("OS random source for the DEV_ADMIN token");
        let mut token = String::with_capacity(64);
        for byte in bytes {
            let _ = write!(token, "{byte:02x}");
        }
        Self(token)
    }

    /// Accepts a configured token only when it is long enough.
    #[must_use]
    pub fn from_configured(value: &str) -> Option<Self> {
        let value = value.trim();
        (value.len() >= DEV_ADMIN_MIN_TOKEN_BYTES).then(|| Self(value.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Length-and-content comparison that does not stop at the first
    /// differing byte.
    #[must_use]
    pub fn matches(&self, presented: &str) -> bool {
        let expected = self.0.as_bytes();
        let presented = presented.as_bytes();
        let mut diff = expected.len() ^ presented.len();
        for (index, byte) in expected.iter().enumerate() {
            let other = presented.get(index).copied().unwrap_or(0);
            diff |= usize::from(byte ^ other);
        }
        diff == 0
    }
}

impl std::fmt::Debug for DevAdminToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DevAdminToken(<redacted>)")
    }
}

/// First line on every DEV_ADMIN connection. The server answers a missing or
/// wrong token with one `unauthorized` error and closes the connection.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct DevAdminAuth {
    pub token: String,
}

impl std::fmt::Debug for DevAdminAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DevAdminAuth { token: <redacted> }")
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DevAdminRequest {
    Snapshot,
    SpawnNpc {
        connection_id: u64,
        npc_content_id: u64,
    },
    SpawnMonster {
        connection_id: u64,
        monster_content_id: u64,
    },
    SpawnItem {
        connection_id: u64,
        item_content_id: u64,
        quantity: u32,
    },
    SetNarrativeFact {
        connection_id: u64,
        fact_id: String,
        value: bool,
    },
    ClearNarrativeFact {
        connection_id: u64,
        fact_id: String,
    },
    MarkNpcMet {
        connection_id: u64,
        npc_authored_id: String,
    },
    ResetNarrative {
        connection_id: u64,
    },
    ResetPlayer {
        connection_id: u64,
    },
    SetChannel {
        connection_id: u64,
        channel: u32,
    },
    TransitionPlayer {
        connection_id: u64,
        map_authored: String,
        #[serde(default)]
        portal_id: Option<String>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DevAdminPlayer {
    pub connection_id: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DevAdminContentEntry {
    pub content_id: u64,
    pub authored_id: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct DevAdminMapEntry {
    pub authored_id: String,
    #[serde(default)]
    pub portals: Vec<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct DevAdminSnapshot {
    pub players: Vec<DevAdminPlayer>,
    pub npcs: Vec<DevAdminContentEntry>,
    /// Authored runtime Monsters available to DEV spawn controls.
    #[serde(default)]
    pub monsters: Vec<DevAdminContentEntry>,
    /// Added after the original DEV-admin snapshot contract. Old server binaries
    /// omit this field, so Hub clients must decode that snapshot as an empty item
    /// catalogue rather than treating the whole admin channel as unavailable.
    #[serde(default)]
    pub items: Vec<DevAdminContentEntry>,
    /// Authored narrative fact ids discovered from the authoritative dialogue pack.
    /// Old server binaries omit this field; decode them as an empty catalogue.
    #[serde(default)]
    pub facts: Vec<String>,
    /// Authored maps and their placed portal ids. Every map supports Default Spawn.
    #[serde(default)]
    pub maps: Vec<DevAdminMapEntry>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DevAdminResponse {
    Snapshot { snapshot: DevAdminSnapshot },
    Command { ok: bool, message: String },
}

impl DevAdminResponse {
    #[must_use]
    pub fn command_ok(message: impl Into<String>) -> Self {
        Self::Command {
            ok: true,
            message: message.into(),
        }
    }

    #[must_use]
    pub fn command_err(message: impl Into<String>) -> Self {
        Self::Command {
            ok: false,
            message: message.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip_is_tagged_json() {
        let request = DevAdminRequest::SpawnItem {
            connection_id: 7,
            item_content_id: 10_001,
            quantity: 3,
        };
        let json = serde_json::to_string(&request).expect("encode");
        assert!(json.contains("spawn_item"));
        assert_eq!(
            serde_json::from_str::<DevAdminRequest>(&json).expect("decode"),
            request
        );
    }

    #[test]
    fn generated_tokens_are_long_distinct_and_redacted() {
        let a = DevAdminToken::generate();
        let b = DevAdminToken::generate();
        assert_eq!(a.as_str().len(), 64);
        assert!(a.as_str().len() >= DEV_ADMIN_MIN_TOKEN_BYTES);
        assert!(!a.matches(b.as_str()));
        assert!(a.as_str().bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(!format!("{a:?}").contains(a.as_str()));
        let auth = DevAdminAuth {
            token: a.as_str().to_owned(),
        };
        assert!(!format!("{auth:?}").contains(a.as_str()));
    }

    #[test]
    fn token_match_rejects_prefixes_and_short_configuration() {
        let token = DevAdminToken::generate();
        assert!(token.matches(token.as_str()));
        assert!(!token.matches(&token.as_str()[..63]));
        assert!(!token.matches(&format!("{}0", token.as_str())));
        assert!(!token.matches(""));
        assert!(DevAdminToken::from_configured("short").is_none());
        let configured = DevAdminToken::from_configured(token.as_str()).expect("long enough");
        assert!(configured.matches(token.as_str()));
        assert!(token.matches(configured.as_str()));
    }

    #[test]
    fn monster_spawn_request_roundtrip_is_typed_json() {
        let request = DevAdminRequest::SpawnMonster {
            connection_id: 7,
            monster_content_id: 10_003,
        };
        let json = serde_json::to_string(&request).expect("encode");
        assert!(json.contains("spawn_monster"));
        assert_eq!(
            serde_json::from_str::<DevAdminRequest>(&json).expect("decode"),
            request
        );
    }

    #[test]
    fn legacy_content_tokens_roundtrip_through_admin_catalog() {
        let token = crate::ContentId::from_authored("item.debug.small_potion")
            .expect("authored id")
            .token();
        assert!(token > u64::from(u32::MAX));
        let entry = DevAdminContentEntry {
            content_id: token,
            authored_id: "item.debug.small_potion".into(),
        };
        let json = serde_json::to_string(&entry).expect("encode");
        assert_eq!(
            serde_json::from_str::<DevAdminContentEntry>(&json).expect("decode"),
            entry
        );
    }

    #[test]
    fn narrative_request_roundtrip_is_typed_json() {
        let request = DevAdminRequest::SetNarrativeFact {
            connection_id: 9,
            fact_id: "welcome.workshop.package_delivered".into(),
            value: true,
        };
        let json = serde_json::to_string(&request).expect("encode");
        assert!(json.contains("set_narrative_fact"));
        assert_eq!(
            serde_json::from_str::<DevAdminRequest>(&json).expect("decode"),
            request
        );
    }

    #[test]
    fn transition_request_roundtrip_keeps_map_and_optional_portal() {
        let request = DevAdminRequest::TransitionPlayer {
            connection_id: 12,
            map_authored: "map.map2".into(),
            portal_id: Some("portal.001".into()),
        };
        let json = serde_json::to_string(&request).expect("encode");
        assert!(json.contains("transition_player"));
        assert_eq!(
            serde_json::from_str::<DevAdminRequest>(&json).expect("decode"),
            request
        );
    }

    #[test]
    fn snapshot_without_items_decodes_as_empty_catalogue() {
        let json = r#"{"type":"snapshot","snapshot":{"players":[],"npcs":[]}}"#;
        let decoded = serde_json::from_str::<DevAdminResponse>(json).expect("decode old snapshot");
        assert_eq!(
            decoded,
            DevAdminResponse::Snapshot {
                snapshot: DevAdminSnapshot::default()
            }
        );
    }
}
