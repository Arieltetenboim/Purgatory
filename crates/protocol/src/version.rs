//! Wire protocol version. Independent from crate / game release version.

/// Incompatible versions must be rejected at handshake. Never accept silently.
///
/// Protocol v2 adds `InputCommand`. Protocol v3 adds `WorldSnapshot`
/// (authoritative replication). Protocol v4 adds input epoch, per-recipient
/// acknowledgement / contact header fields, and `HeldCancel`. Protocol v5 adds
/// reliable interaction control envelopes and optional interactable snapshot
/// kinds. Protocol v6 adds observer `WorldAddress` (map/channel/instance) on
/// each snapshot; a change is a client replication baseline boundary.
/// Protocol v7 adds `ReplicatedKind::Portal` and client `PortalActivate`.
/// Protocol v8 replaces full `WorldSnapshot` on the gameplay uni stream with
/// `ReplicationFrame` (Enter/Update/Leave, `observer_baseline_epoch`, optional
/// health domain). Protocol v9 adds DEV-only `DevSetChannel` (tag 17) so a
/// ChannelId change is an authoritative `WorldAddress` boundary. Protocol v10
/// adds DEV `Hello.dev_login` (temporary lookup identity; not an account).
/// Protocol v11 adds `ReplicatedKind::Npc` so visible Generics/NPCs Enter
/// AOI on the wire (Phase 7.2). Protocol v12 adds equipment request envelopes
/// and an equipment domain on Enter/Update. Protocol v13 adds DEV presentation
/// Attack/Hurt oneshot control envelopes (tags 22/23); Enter/Update snapshot
/// layout unchanged (0 per-frame animation traffic). Protocol v14 adds DEV-only
/// `DevResetPlayer` (tag 24): server-authoritative spawn reset for the bound
/// player. Protocol v15 adds ability activation envelopes (tags 25–27): client
/// `AbilityActivate` (ability id + optional selected entity) and server
/// `Ability` accepted/rejected. Protocol v16 adds client `Respawn` (tag 28).
/// Protocol v17 adds the authoritative damage-immunity bit to replicated Health.
/// Protocol v18 adds DEV-authoritative player speed control (tag 29).
/// Protocol v19 adds DEV-authoritative player jump control (tag 30).
/// Protocol v21 removes the unused `jump_held` short-hop field from the input
/// intent after fixed-height jump behavior was retained. Protocol v22 adds the
/// reliable authoritative world-drop pickup contract.
/// Protocol v23 changes `EquipRequest` to carry the exact owned
/// `ItemInstanceId` rather than a client-selected `ContentId`.
/// Protocol v24 adds the Item world-drop replication kind used by Phase 11E.
/// Protocol v25 adds authoritative dialogue advance and active-line control
/// envelopes (tags 35–36). Text remains client-side presentation content.
/// Protocol v26 adds DEV-only `DevSpawnNpc` (tag 37), carrying stable NPC
/// `ContentId`; the server owns lookup, address, position and runtime identity.
/// Protocol v27 adds authored choice intent/acceptance (tags 38–39). The client
/// sends only session/Beat/choice indexes; the server owns continuation.
/// Protocol v28 adds the inventory `Drop` request and owner-private accepted /
/// rejected results (tags 40–42).
/// Protocol v29 adds DEV-only `DevSpawnMonster` (tag 43), carrying stable
/// Monster `ContentId`; the server owns lookup, placement and runtime identity.
/// Protocol v30 adds optional stable `ContentId` to replication Enter records so
/// client presentation can resolve each authored runtime entity independently.
/// Protocol v31 anchors ability activation to an input epoch/sequence, adds
/// owner-private grant baselines, admits semantic Dash presentation, and adds
/// authoritative local Dash state to replication frames for restore+replay.
/// Historical golden vectors remain frozen.
/// Protocol v32 adds pre-game session readiness and authoritative roster/create.
/// Protocol v33 adds explicit owned-character entry on the live pre-game session.
/// Protocol v34 rejects an unregistered development username before
/// `FrontendSessionReady`. The username is a development allowlist, not a password.
/// Protocol v35 adds semantic `RespawnRecovery` presentation oneshot kind `4`.
/// Protocol v36 replaces `Hello.dev_login` with a credential: a signed session
/// token from the account service, or a development login that only
/// dev-login server builds accept (ADR-0079). It adds disconnect reasons
/// `Unauthenticated` (8) and `PreGameTimeout` (9).
/// Protocol v37 adds player channel change (ADR-0081): client `ChangeChannel`
/// (tag 50), server `TransferTo` (tag 51) and `ChangeChannelRejected`
/// (tag 52), the `Hello` credential kind `3` = channel ticket, and disconnect
/// reason `TransferFailed` (10).
/// Protocol v38 adds requested channel to EnterCharacter. Tags 50/51/52
/// remain request, transfer ticket and refusal respectively.
/// Protocol v39 adds channel directory discovery: client `ListChannels`
/// (tag 53) and server `ChannelDirectory` (tag 54).
/// Protocol v40 adds `Hello` credential kind `4`, an admission ticket
/// (ADR-0089). The channel-hosted login and the channel-ticket kind stay.
pub const PROTOCOL_VERSION: u32 = 40;

/// `Hello` includes `dev_login` from this version onward. Older goldens omit it.
pub const HELLO_DEV_LOGIN_SINCE: u32 = 10;

/// `Hello` carries a typed credential (session token or development login)
/// from this version onward.
pub const HELLO_CREDENTIAL_SINCE: u32 = 36;

/// `Hello` may carry a channel ticket (credential kind `3`) from this version.
pub const HELLO_TRANSFER_TICKET_SINCE: u32 = 37;

/// `Hello` may carry an admission ticket (credential kind `4`) from this version.
pub const HELLO_ADMISSION_TICKET_SINCE: u32 = 40;

/// Highest `ChannelId` the DEV overlay may request. Not a capacity, allocation,
/// or persistence policy.
pub const DEV_CHANNEL_MAX: u32 = 1;
