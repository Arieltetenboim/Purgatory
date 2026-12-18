//! This process as one player channel (MMO overhaul Phase 3, ADR-0081).
//!
//! | Variable | Meaning |
//! |---|---|
//! | `PURGATORY_CHANNEL_ID` | channel number, 1..=99, default 1; claimed in `channel_generations` |
//! | `PURGATORY_CHANNEL_NAME` | shown in channel lists, default `Channel <id>` |
//! | `PURGATORY_CHANNEL_PUBLIC_ADDR` | `host:port` clients connect to, default the bind address (loopback when bound to any) |
//! | `PURGATORY_CHANNEL_SERVER_NAME` | TLS name clients verify, default `localhost` |
//! | `PURGATORY_CHANNEL_CAPACITY` | player cap the Director uses for arrivals, default 200 |
//! | `PURGATORY_DIRECTOR_URL` | World Director, `http://` loopback only; unset = no heartbeats, no channel change |
//! | `PURGATORY_DIRECTOR_SERVICE_TOKEN` | bearer token for the Director, required with the URL |
//! | `PURGATORY_DIRECTOR_PUBLIC_KEYS` | Director ticket keys; required with the URL (a listed channel must admit arrivals); unset without a URL = channel tickets refused |
//! | `PURGATORY_DIRECTOR_GRACE_BANDS` | notice, degraded, and sustained seconds, default `10,30,120` |
//!
//! A channel change (protocol v37) runs in the connection task: freeze the
//! character, wait out a pending durable command, save under the lease, ask
//! the Director to move the lease, then either send `TransferTo` and remove
//! the character without a second save, or thaw it and refuse.
//!
//! Heartbeats stop for good once the channel generation is lost
//! (`channel_live` false): the Director then shows the channel down within
//! `CHANNEL_DOWN_AFTER` and login placement stops sending players to it.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use purgatory_protocol::{
    ChangeChannelRejection, ChannelDirectory, ChannelDirectoryAvailability, ChannelDirectoryRow,
    ChannelDirectoryRowStatus, ConnectionId, TransferTo, channel_id_valid,
};
use purgatory_world_link::{
    ChannelHeartbeat, ChannelState, DirectorClient, HEARTBEAT_INTERVAL, LinkError, MembershipEvent,
    MembershipMember, MembershipSnapshot, MembershipState, TransferRequest, membership_error,
    transfer_error,
};

use super::gameplay::{EnterError, GameplayTx};
use super::persist::PersistenceHandle;

/// Wait after arriving by transfer, and after a refused change, before another
/// change is accepted.
pub(crate) const CHANNEL_CHANGE_COOLDOWN: Duration = Duration::from_secs(5);
/// How long a change waits for a pending durable command to settle.
const PENDING_WAIT: Duration = Duration::from_secs(5);
const PENDING_POLL: Duration = Duration::from_millis(25);
/// Director request deadline during a change.
const DIRECTOR_TIMEOUT: Duration = Duration::from_secs(3);
const DEFAULT_CAPACITY: u32 = 200;
/// Accepted heartbeats required, with one current reconcile, before an incident ends.
const DIRECTOR_RECOVERY_HEARTBEATS: u32 = 3;

#[derive(Clone, Debug)]
struct LocalMember {
    character_id: u64,
    membership_generation: u64,
    state: MembershipState,
}

/// One Director incident for this process. The start does not move again
/// until a full recovery clears it.
#[derive(Debug)]
struct DirectorLink {
    bands: [Duration; 3],
    started: Option<std::time::Instant>,
    consecutive: u32,
    heartbeat_generation: Option<u64>,
    reconciled_generation: Option<u64>,
    last_band: u8,
    needs_reconcile: bool,
    /// Publication order for this process's current channel generation.
    /// Zero is the empty baseline. Each local membership change adds one.
    membership_epoch: u64,
    members: BTreeMap<String, LocalMember>,
}

impl DirectorLink {
    fn new(bands: [Duration; 3], needs_reconcile: bool) -> Self {
        Self {
            bands,
            started: None,
            consecutive: 0,
            heartbeat_generation: None,
            reconciled_generation: None,
            last_band: 0,
            needs_reconcile,
            membership_epoch: 0,
            members: BTreeMap::new(),
        }
    }

    fn next_epoch(&mut self) -> u64 {
        self.membership_epoch = self.membership_epoch.saturating_add(1);
        self.membership_epoch
    }

    fn transfers_blocked(&self) -> bool {
        self.started.is_some()
    }

    /// The first Director-specific failure starts the clock. A later failure
    /// does not move it. A flicker also drops the consecutive count and the
    /// reconcile that had not yet cleared the incident.
    fn note_director_failure(&mut self, now: std::time::Instant) {
        if self.started.is_none() {
            self.started = Some(now);
            self.last_band = 0;
        }
        self.consecutive = 0;
        self.reconciled_generation = None;
        self.needs_reconcile = true;
    }

    /// One accepted heartbeat. `director_reconcile` means this Director has
    /// no roster for the generation, so a snapshot accepted by a previous
    /// Director process is not recovery evidence. That evidence is dropped
    /// before the consecutive count is judged. The count itself stays: this
    /// call succeeded. A silent restart is not a failed heartbeat.
    ///
    /// `occupancy_known` is false when the slot count failed. That heartbeat
    /// still happened, but it is not evidence the channel's occupancy is
    /// valid, so it cannot continue or complete recovery. It does not start
    /// an incident and it does not move one that is already open.
    fn accept_director_heartbeat(
        &mut self,
        generation: u64,
        occupancy_known: bool,
        director_reconcile: bool,
    ) {
        if director_reconcile {
            self.reconciled_generation = None;
            self.needs_reconcile = true;
        }
        self.note_heartbeat_accepted(generation, occupancy_known);
    }

    fn note_heartbeat_accepted(&mut self, generation: u64, occupancy_known: bool) {
        if generation == 0 {
            return;
        }
        if !occupancy_known {
            self.consecutive = 0;
            return;
        }
        if self.heartbeat_generation != Some(generation) {
            self.consecutive = 0;
            self.heartbeat_generation = Some(generation);
        }
        self.consecutive = self.consecutive.saturating_add(1);
        self.try_clear(generation);
    }

    fn note_reconciled(&mut self, generation: u64) {
        if generation == 0 {
            return;
        }
        self.reconciled_generation = Some(generation);
        self.needs_reconcile = false;
        self.try_clear(generation);
    }

    fn try_clear(&mut self, generation: u64) {
        if self.started.is_some()
            && self.heartbeat_generation == Some(generation)
            && self.consecutive >= DIRECTOR_RECOVERY_HEARTBEATS
            && self.reconciled_generation == Some(generation)
        {
            self.started = None;
            self.consecutive = 0;
            self.last_band = 0;
        }
    }

    /// 0 clear, 1 notice, 2 degraded, 3 sustained. Reaching sustained does
    /// not disconnect players and does not move the start.
    fn band_at(&self, now: std::time::Instant) -> u8 {
        let Some(started) = self.started else {
            return 0;
        };
        let elapsed = now.saturating_duration_since(started);
        if elapsed >= self.bands[2] {
            3
        } else if elapsed >= self.bands[1] {
            2
        } else if elapsed >= self.bands[0] {
            1
        } else {
            0
        }
    }

    fn observe_band(&mut self, now: std::time::Instant) -> Option<&'static str> {
        let band = self.band_at(now);
        if band <= self.last_band {
            return None;
        }
        self.last_band = band;
        Some(match band {
            1 => "notice",
            2 => "degraded",
            _ => "sustained",
        })
    }
}

fn grace_bands(get: &impl Fn(&str) -> Option<String>) -> Result<[Duration; 3], String> {
    let raw = get("PURGATORY_DIRECTOR_GRACE_BANDS").unwrap_or_else(|| "10,30,120".to_string());
    let parts: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() != 3 {
        return Err(
            "PURGATORY_DIRECTOR_GRACE_BANDS must be three increasing seconds, for example 10,30,120"
                .into(),
        );
    }
    let mut secs = [0u64; 3];
    for (index, part) in parts.iter().enumerate() {
        secs[index] = part.parse::<u64>().map_err(|_| {
            "PURGATORY_DIRECTOR_GRACE_BANDS must be three increasing seconds, for example 10,30,120"
                .to_string()
        })?;
        if secs[index] == 0 {
            return Err(
                "PURGATORY_DIRECTOR_GRACE_BANDS must be three increasing seconds, for example 10,30,120"
                    .into(),
            );
        }
    }
    if secs[0] >= secs[1] || secs[1] >= secs[2] {
        return Err(
            "PURGATORY_DIRECTOR_GRACE_BANDS must be three increasing seconds, for example 10,30,120"
                .into(),
        );
    }
    Ok(secs.map(Duration::from_secs))
}

/// A lost channel generation is fenced immediately. It does not open grace.
fn lost_channel_generation(err: &LinkError) -> bool {
    matches!(
        err,
        LinkError::Rejected { code, .. } if code == membership_error::STALE_GENERATION
    )
}

/// A publication the Director rejected because it is older or has a gap.
/// The next snapshot repairs it. This is not a Director outage.
fn membership_needs_reconcile(err: &LinkError) -> bool {
    matches!(
        err,
        LinkError::Rejected { code, .. }
            if code == membership_error::STALE_MEMBERSHIP || code == membership_error::INCONSISTENT
    )
}

/// PostgreSQL reported through the Director, and an ordinary refusal, are not
/// this clock. Only a missing or timed-out Director call is.
fn director_link_outage(err: &LinkError) -> bool {
    matches!(err, LinkError::Unavailable(_))
}

#[derive(Clone, Debug)]
struct DirectorySnapshot {
    availability: ChannelDirectoryAvailability,
    channels: Vec<ChannelDirectoryRow>,
}

/// Channel identity and Director link of this process.
#[derive(Debug)]
pub(crate) struct ChannelRuntime {
    pub id: u32,
    pub name: String,
    pub public_addr: String,
    pub server_name: String,
    pub capacity: u32,
    pub(super) population: std::sync::atomic::AtomicUsize,
    pub director: Option<DirectorClient>,
    /// Set once the channel generation is claimed; sent in heartbeats.
    generation: AtomicU64,
    /// Transfers that left this channel / failed ambiguously (diagnostics).
    pub transfers_out: AtomicU64,
    pub transfers_lost: AtomicU64,
    pub transfers_in: AtomicU64,
    /// Shared process-local directory for ListChannels / post-Welcome push.
    directory: std::sync::RwLock<DirectorySnapshot>,
    /// Membership this process will publish, and the Director incident clock.
    link: Mutex<DirectorLink>,
}

impl ChannelRuntime {
    pub(crate) fn from_env(bind: SocketAddr) -> Result<Self, String> {
        Self::from_vars(bind, |key| std::env::var(key).ok())
    }

    pub(crate) fn from_vars(
        bind: SocketAddr,
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let get = |key: &str| {
            get(key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let id = match get("PURGATORY_CHANNEL_ID") {
            Some(raw) => raw
                .parse::<u32>()
                .ok()
                .filter(|id| channel_id_valid(*id))
                .ok_or("PURGATORY_CHANNEL_ID must be 1..=99")?,
            None => 1,
        };
        let name = get("PURGATORY_CHANNEL_NAME").unwrap_or_else(|| format!("Channel {id}"));
        let public_addr = get("PURGATORY_CHANNEL_PUBLIC_ADDR").unwrap_or_else(|| {
            if bind.ip().is_unspecified() {
                format!("127.0.0.1:{}", bind.port())
            } else {
                bind.to_string()
            }
        });
        let server_name =
            get("PURGATORY_CHANNEL_SERVER_NAME").unwrap_or_else(|| "localhost".into());
        for (key, value) in [
            ("PURGATORY_CHANNEL_NAME", &name),
            ("PURGATORY_CHANNEL_PUBLIC_ADDR", &public_addr),
            ("PURGATORY_CHANNEL_SERVER_NAME", &server_name),
        ] {
            if value.len() > purgatory_protocol::MAX_LABEL_BYTES {
                return Err(format!("{key} is longer than 64 bytes"));
            }
        }
        let capacity = match get("PURGATORY_CHANNEL_CAPACITY") {
            Some(raw) => raw
                .parse::<u32>()
                .ok()
                .filter(|cap| *cap >= 1)
                .ok_or("PURGATORY_CHANNEL_CAPACITY must be a positive number")?,
            None => DEFAULT_CAPACITY,
        };
        let bands = grace_bands(&get)?;
        let director = match get("PURGATORY_DIRECTOR_URL") {
            Some(url) => {
                let token = get("PURGATORY_DIRECTOR_SERVICE_TOKEN")
                    .ok_or("PURGATORY_DIRECTOR_URL needs PURGATORY_DIRECTOR_SERVICE_TOKEN")?;
                // Without the ticket keys this channel would be listed by the
                // Director and then refuse every arrival.
                if get("PURGATORY_DIRECTOR_PUBLIC_KEYS").is_none() {
                    return Err(
                        "PURGATORY_DIRECTOR_URL needs PURGATORY_DIRECTOR_PUBLIC_KEYS (a channel without them refuses every arrival)"
                            .into(),
                    );
                }
                Some(
                    DirectorClient::new(&url, Some(token))
                        .map_err(|err| format!("PURGATORY_DIRECTOR_URL: {err}"))?
                        .with_timeout(DIRECTOR_TIMEOUT),
                )
            }
            None => None,
        };
        let needs_reconcile = director.is_some();
        Ok(Self {
            id,
            directory: std::sync::RwLock::new(DirectorySnapshot {
                availability: ChannelDirectoryAvailability::Ok,
                channels: vec![ChannelDirectoryRow {
                    id,
                    name: name.clone(),
                    players: 0,
                    capacity,
                    status: ChannelDirectoryRowStatus::Up,
                }],
            }),
            name,
            public_addr,
            server_name,
            capacity,
            director,
            population: Default::default(),
            generation: AtomicU64::new(0),
            transfers_out: AtomicU64::new(0),
            transfers_lost: AtomicU64::new(0),
            transfers_in: AtomicU64::new(0),
            link: Mutex::new(DirectorLink::new(bands, needs_reconcile)),
        })
    }

    /// Generation this process has claimed. `0` means it has not claimed one.
    pub(crate) fn claimed_generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    /// No Director, channel 1: the single-process default (tests).
    #[cfg(test)]
    pub(crate) fn standalone() -> Self {
        Self::from_vars(SocketAddr::from(([127, 0, 0, 1], 5001)), |_| None)
            .expect("default channel config")
    }

    pub(crate) fn set_generation(&self, generation: u64) {
        let previous = self.generation.swap(generation, Ordering::Relaxed);
        if previous == generation {
            return;
        }
        let mut link = self.link.lock().unwrap_or_else(|err| err.into_inner());
        link.members.clear();
        link.membership_epoch = 0;
        if self.director.is_some() {
            link.needs_reconcile = true;
        }
        if link.reconciled_generation != Some(generation) {
            link.reconciled_generation = None;
        }
    }

    pub(crate) fn transfers_blocked(&self) -> bool {
        self.link
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .transfers_blocked()
    }

    /// Installed gameplay is socially online and routable once the Director accepts it.
    pub(crate) async fn publish_online(
        &self,
        login: &str,
        character_id: u64,
        membership_generation: u64,
    ) {
        self.publish_state(
            login,
            character_id,
            membership_generation,
            MembershipState::Online,
        )
        .await;
    }

    /// The source keeps the character socially online and not routable until
    /// the destination publishes its own install.
    pub(crate) async fn publish_transferring(
        &self,
        login: &str,
        character_id: u64,
        membership_generation: u64,
    ) {
        self.publish_state(
            login,
            character_id,
            membership_generation,
            MembershipState::Transferring,
        )
        .await;
    }

    /// Logout or a completed leave. A login this process never published is a no-op.
    pub(crate) async fn publish_left(&self, login: &str) {
        if self.director.is_none() {
            return;
        }
        let generation = self.generation.load(Ordering::Relaxed);
        let event = {
            let mut link = self.link.lock().unwrap_or_else(|err| err.into_inner());
            let Some(member) = link.members.remove(login) else {
                return;
            };
            MembershipEvent {
                channel_id: self.id,
                channel_generation: generation,
                membership_generation: member.membership_generation,
                epoch: link.next_epoch(),
                login: login.to_string(),
                character_id: member.character_id,
                state: MembershipState::Left,
            }
        };
        self.post_membership(event).await;
    }

    async fn publish_state(
        &self,
        login: &str,
        character_id: u64,
        membership_generation: u64,
        state: MembershipState,
    ) {
        if self.director.is_none()
            || login.is_empty()
            || character_id == 0
            || membership_generation == 0
        {
            return;
        }
        let generation = self.generation.load(Ordering::Relaxed);
        if generation == 0 {
            return;
        }
        let epoch = {
            let mut link = self.link.lock().unwrap_or_else(|err| err.into_inner());
            link.members.insert(
                login.to_string(),
                LocalMember {
                    character_id,
                    membership_generation,
                    state,
                },
            );
            link.next_epoch()
        };
        self.post_membership(MembershipEvent {
            channel_id: self.id,
            channel_generation: generation,
            membership_generation,
            epoch,
            login: login.to_string(),
            character_id,
            state,
        })
        .await;
    }

    async fn post_membership(&self, event: MembershipEvent) {
        let Some(director) = &self.director else {
            return;
        };
        match director.publish_membership(&event).await {
            Ok(()) => {}
            Err(err) if lost_channel_generation(&err) => {
                eprintln!(
                    "PURGATORY director membership refused a lost channel generation channel={}: {err}",
                    self.id
                );
            }
            Err(err) if membership_needs_reconcile(&err) => {
                eprintln!(
                    "PURGATORY director membership is behind channel={}: {err}",
                    self.id
                );
                let mut link = self
                    .link
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                link.needs_reconcile = true;
            }
            Err(err) if director_link_outage(&err) => {
                eprintln!(
                    "PURGATORY director membership failed channel={}: {err}",
                    self.id
                );
                self.note_director_failure();
            }
            Err(err) => {
                eprintln!(
                    "PURGATORY director membership refused channel={}: {err}",
                    self.id
                );
            }
        }
    }

    fn note_director_failure(&self) {
        let now = std::time::Instant::now();
        let mut link = self.link.lock().unwrap_or_else(|err| err.into_inner());
        link.note_director_failure(now);
        if let Some(band) = link.observe_band(now) {
            log_director_band(self.id, band);
        }
    }

    fn membership_snapshot(&self, generation: u64) -> MembershipSnapshot {
        let link = self.link.lock().unwrap_or_else(|err| err.into_inner());
        MembershipSnapshot {
            channel_id: self.id,
            generation,
            epoch: link.membership_epoch,
            capacity: self.capacity,
            members: link
                .members
                .iter()
                .map(|(login, member)| MembershipMember {
                    login: login.clone(),
                    character_id: member.character_id,
                    membership_generation: member.membership_generation,
                    state: member.state,
                })
                .collect(),
        }
    }

    #[cfg(test)]
    fn open_incident_for_test(&self) {
        self.note_director_failure();
    }

    #[cfg(test)]
    fn mark_membership_current_for_test(&self) {
        self.link
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .needs_reconcile = false;
    }

    pub(crate) fn summary(&self) -> String {
        format!(
            "transfers_out={} transfers_lost={} transfers_in={}",
            self.transfers_out.load(Ordering::Relaxed),
            self.transfers_lost.load(Ordering::Relaxed),
            self.transfers_in.load(Ordering::Relaxed)
        )
    }

    /// Player-facing directory. Never includes addresses or credentials.
    pub(crate) fn directory_for_client(&self) -> ChannelDirectory {
        let snap = self
            .directory
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .clone();
        ChannelDirectory {
            availability: snap.availability,
            current_channel: self.id,
            channels: snap.channels,
        }
    }

    fn store_directory(
        &self,
        availability: ChannelDirectoryAvailability,
        channels: Vec<ChannelDirectoryRow>,
    ) {
        if let Ok(mut guard) = self.directory.write() {
            guard.availability = availability;
            guard.channels = channels;
        }
    }

    fn local_directory_row(&self, players: u32) -> ChannelDirectoryRow {
        let status = if players >= self.capacity {
            ChannelDirectoryRowStatus::Full
        } else {
            ChannelDirectoryRowStatus::Up
        };
        ChannelDirectoryRow {
            id: self.id,
            name: self.name.clone(),
            players,
            capacity: self.capacity,
            status,
        }
    }

    async fn refresh_directory(&self, director: &DirectorClient, local_players: u32) {
        match director.channels().await {
            Ok(list) => {
                let mut channels = Vec::new();
                for row in list.channels {
                    if !channel_id_valid(row.id) {
                        continue;
                    }
                    let status = match row.status {
                        ChannelState::Up => ChannelDirectoryRowStatus::Up,
                        ChannelState::Full => ChannelDirectoryRowStatus::Full,
                        ChannelState::Down => ChannelDirectoryRowStatus::Down,
                    };
                    channels.push(ChannelDirectoryRow {
                        id: row.id,
                        name: row.name,
                        players: row.players,
                        capacity: row.capacity,
                        status,
                    });
                    if channels.len() >= purgatory_protocol::MAX_CHANNEL_DIRECTORY_ROWS {
                        break;
                    }
                }
                if channels.is_empty() {
                    channels.push(self.local_directory_row(local_players));
                }
                self.store_directory(ChannelDirectoryAvailability::Ok, channels);
            }
            Err(_) => {
                self.store_directory(
                    ChannelDirectoryAvailability::Unavailable,
                    vec![self.local_directory_row(local_players)],
                );
            }
        }
    }
}

fn log_director_band(channel_id: u32, band: &str) {
    if band == "sustained" {
        eprintln!(
            "PURGATORY director outage channel={channel_id} band={band}; players stay connected and channel changes stay closed"
        );
    } else {
        eprintln!("PURGATORY director outage channel={channel_id} band={band}");
    }
}

/// Report this channel to the Director every [`HEARTBEAT_INTERVAL`] until
/// `stop` is set or the channel generation is lost (`channel_live` false).
pub(crate) fn spawn_heartbeat(
    channel: Arc<ChannelRuntime>,
    channel_live: Arc<AtomicBool>,
    stop: tokio::sync::watch::Receiver<bool>,
    persist: PersistenceHandle,
) -> Option<tokio::task::JoinHandle<()>> {
    let director = channel.director.clone()?;
    Some(tokio::spawn(heartbeat_loop(
        channel.clone(),
        director,
        move || channel.population.load(Ordering::Relaxed),
        channel_live,
        stop,
        Some(persist),
    )))
}

async fn heartbeat_loop(
    channel: Arc<ChannelRuntime>,
    director: DirectorClient,
    players: impl Fn() -> usize,
    channel_live: Arc<AtomicBool>,
    mut stop: tokio::sync::watch::Receiver<bool>,
    persist: Option<PersistenceHandle>,
) {
    let mut interval = tokio::time::interval(HEARTBEAT_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut failing = false;
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            _ = stop.changed() => break,
        }
        if *stop.borrow() {
            break;
        }
        // A channel that lost its generation admits nobody: stop reporting
        // so the Director shows it down instead of placing logins on it.
        if !channel_live.load(Ordering::Relaxed) {
            eprintln!(
                "PURGATORY director heartbeats stopped channel={}: the channel generation is lost",
                channel.id
            );
            break;
        }
        let players = players();
        let shown = u32::try_from(players).unwrap_or(u32::MAX);
        let (slots, occupancy_known) = match &persist {
            Some(persist) => match persist.channel_slot_count(i64::from(channel.id)).await {
                Ok(count) => (count, true),
                Err(err) => {
                    eprintln!(
                        "PURGATORY director heartbeat could not count reservations channel={}: {err}",
                        channel.id
                    );
                    // An unknown count must not make a full channel look open.
                    // It also must not be counted as a successful recovery beat.
                    (i64::from(channel.capacity), false)
                }
            },
            None => (0, true),
        };
        let heartbeat = ChannelHeartbeat {
            channel_id: channel.id,
            name: channel.name.clone(),
            address: channel.public_addr.clone(),
            server_name: channel.server_name.clone(),
            generation: channel.generation.load(Ordering::Relaxed),
            players: shown,
            capacity: channel.capacity,
            reserved: u32::try_from(slots)
                .unwrap_or(u32::MAX)
                .saturating_sub(shown),
        };
        match director.heartbeat(&heartbeat).await {
            Ok(director_reconcile) => {
                if failing {
                    failing = false;
                    println!(
                        "PURGATORY director heartbeat restored channel={}",
                        channel.id
                    );
                }
                let generation = heartbeat.generation;
                let reconcile = {
                    let mut link = channel.link.lock().unwrap_or_else(|err| err.into_inner());
                    link.accept_director_heartbeat(generation, occupancy_known, director_reconcile);
                    if let Some(band) = link.observe_band(std::time::Instant::now()) {
                        log_director_band(channel.id, band);
                    }
                    generation != 0 && link.needs_reconcile
                };
                if reconcile {
                    let snapshot = channel.membership_snapshot(generation);
                    match director.reconcile_membership(&snapshot).await {
                        Ok(()) => {
                            let mut link =
                                channel.link.lock().unwrap_or_else(|err| err.into_inner());
                            link.note_reconciled(generation);
                            if let Some(band) = link.observe_band(std::time::Instant::now()) {
                                log_director_band(channel.id, band);
                            }
                        }
                        Err(err) if lost_channel_generation(&err) => {
                            eprintln!(
                                "PURGATORY director reconcile refused a lost channel generation channel={}: {err}",
                                channel.id
                            );
                            channel_live.store(false, Ordering::Relaxed);
                            break;
                        }
                        Err(err) if director_link_outage(&err) => {
                            eprintln!(
                                "PURGATORY director reconcile failed channel={}: {err}",
                                channel.id
                            );
                            channel.note_director_failure();
                        }
                        Err(err) => {
                            eprintln!(
                                "PURGATORY director reconcile refused channel={}: {err}",
                                channel.id
                            );
                        }
                    }
                }
                channel
                    .refresh_directory(&director, heartbeat.players)
                    .await;
            }
            Err(err) if lost_channel_generation(&err) => {
                eprintln!(
                    "PURGATORY director heartbeats stopped channel={}: the channel generation is lost",
                    channel.id
                );
                channel_live.store(false, Ordering::Relaxed);
                break;
            }
            Err(err) => {
                if director_link_outage(&err) {
                    channel.note_director_failure();
                }
                if !failing {
                    failing = true;
                    eprintln!(
                        "PURGATORY director heartbeat failed channel={}: {err}",
                        channel.id
                    );
                }
                channel.store_directory(
                    ChannelDirectoryAvailability::Stale,
                    vec![channel.local_directory_row(heartbeat.players)],
                );
            }
        }
    }
}

/// Who is changing channel.
pub(crate) struct Mover<'a> {
    pub login: &'a purgatory_common::DevLogin,
    pub account_id: u64,
    pub session_id: &'a str,
    pub connection_id: ConnectionId,
}

/// End of a channel change attempt.
#[derive(Debug)]
pub(crate) enum ChangeOutcome {
    /// Nothing moved; the character keeps playing here.
    Rejected(ChangeChannelRejection),
    /// The lease is on the target. The character has left `World`; send
    /// this and close the connection.
    Moved(TransferTo),
    /// The Director's answer was lost and the lease is no longer ours (or
    /// cannot be checked). The character has left `World` after its save;
    /// close with `TransferFailed`.
    Lost,
}

/// Run a channel change for an entered character.
pub(crate) async fn change_channel(
    channel: &ChannelRuntime,
    worker: &PersistenceHandle,
    tx: &GameplayTx,
    mover: &Mover<'_>,
    target: u32,
) -> ChangeOutcome {
    use ChangeChannelRejection as R;
    let Some(director) = &channel.director else {
        return ChangeOutcome::Rejected(R::Unavailable);
    };
    if !channel_id_valid(target) {
        return ChangeOutcome::Rejected(R::UnknownChannel);
    }
    if target == channel.id {
        return ChangeOutcome::Rejected(R::SameChannel);
    }
    if channel.transfers_blocked() {
        return ChangeOutcome::Rejected(R::DirectorUnavailable);
    }
    let id = mover.connection_id;
    // 1. Freeze, waiting out a pending durable command.
    let give_up = tokio::time::Instant::now() + PENDING_WAIT;
    let frozen = loop {
        match tx.freeze_for_transfer(id).await {
            Ok(Err(EnterError::Pending)) if tokio::time::Instant::now() < give_up => {
                tokio::time::sleep(PENDING_POLL).await;
            }
            other => break other,
        }
    };
    let (authority, snapshot) = match frozen {
        Ok(Ok(handoff)) => handoff,
        Ok(Err(_)) | Err(()) => return ChangeOutcome::Rejected(R::Busy),
    };
    // 2. Save under the lease while the character is still here. From here
    // on a thaw adopts the saved revision: the database already holds it.
    let saved = snapshot.persistence_revision;
    if let Err(err) = worker
        .save_final_character_handoff(authority.clone(), snapshot)
        .await
    {
        eprintln!("PURGATORY channel change save failed; the character stays: {err}");
        thaw(tx, id, None).await;
        return ChangeOutcome::Rejected(R::StorageFailure);
    }
    // 3. Record the transfer id, then ask the Director. The database lock is
    // not held across that call. The move commits only if this id is still set.
    let transfer_id = match purgatory_auth_token::random_id_hex() {
        Ok(id) => id,
        Err(_) => {
            thaw(tx, id, Some(saved)).await;
            return ChangeOutcome::Rejected(R::StorageFailure);
        }
    };
    match worker
        .begin_transfer(authority.clone(), transfer_id.clone())
        .await
    {
        Ok(true) => {
            channel
                .publish_transferring(
                    mover.login.as_str(),
                    authority.character_id.raw(),
                    authority.generation,
                )
                .await;
            log_transfer_evidence(worker, &authority, &transfer_id, "armed", channel, target).await;
        }
        Ok(false) => {
            log_transfer_evidence(
                worker,
                &authority,
                &transfer_id,
                "begin_lost",
                channel,
                target,
            )
            .await;
            channel.publish_left(mover.login.as_str()).await;
            let _ = tx.complete_transfer_stop(id, true, None).await;
            channel.transfers_lost.fetch_add(1, Ordering::Relaxed);
            return ChangeOutcome::Lost;
        }
        Err(err) => {
            eprintln!("PURGATORY channel change could not record the transfer: {err}");
            thaw(tx, id, Some(saved)).await;
            return ChangeOutcome::Rejected(R::StorageFailure);
        }
    }
    let request = TransferRequest {
        login: mover.login.as_str().to_string(),
        account_id: mover.account_id,
        session_id: mover.session_id.to_string(),
        character_id: authority.character_id.raw(),
        generation: authority.generation,
        from_channel: channel.id,
        to_channel: target,
        transfer_id: transfer_id.clone(),
    };
    match director.transfer(&request).await {
        Ok(grant) => {
            let transfer = TransferTo {
                channel: grant.channel,
                address: grant.address,
                server_name: grant.server_name,
                ticket: grant.ticket.into_bytes(),
            };
            channel.publish_left(mover.login.as_str()).await;
            if let Ok(Ok(())) = tx.complete_transfer_stop(id, true, None).await {
                log_transfer_evidence(worker, &authority, &transfer_id, "moved", channel, target)
                    .await;
                channel.transfers_out.fetch_add(1, Ordering::Relaxed);
                return ChangeOutcome::Moved(transfer);
            }
            // The owner refused the stop (it lost the binding meanwhile).
            // The lease is the target's; this connection ends.
            log_transfer_evidence(
                worker,
                &authority,
                &transfer_id,
                "moved_unstopped",
                channel,
                target,
            )
            .await;
            channel.transfers_lost.fetch_add(1, Ordering::Relaxed);
            ChangeOutcome::Lost
        }
        Err(err) => {
            if director_link_outage(&err) {
                channel.note_director_failure();
            }
            // A renew does not prove the lease stayed: it does not change the
            // generation, so a late move could still match. Clear the id only
            // when this process still holds that generation.
            let clear_refusal = matches!(
                &err,
                LinkError::Rejected { status, code }
                    if *status != 503
                        && !matches!(
                            code.as_str(),
                            transfer_error::LEASE_LOST | transfer_error::WRONG_HOLDER
                        )
            );
            let reason = match &err {
                LinkError::Rejected { code, .. } => match code.as_str() {
                    transfer_error::SAME_CHANNEL => R::SameChannel,
                    transfer_error::UNKNOWN_CHANNEL => R::UnknownChannel,
                    transfer_error::CHANNEL_DOWN => R::ChannelDown,
                    transfer_error::CHANNEL_FULL => R::ChannelFull,
                    _ => R::Unavailable,
                },
                _ => R::DirectorUnavailable,
            };
            if !clear_refusal {
                eprintln!(
                    "PURGATORY channel change: no proof the move was refused ({err}); checking the transfer"
                );
            }
            prove_transfer_and_finish(TransferProofAttempt {
                channel,
                worker,
                tx,
                id,
                authority,
                transfer_id: &transfer_id,
                saved,
                reason,
                target,
            })
            .await
        }
    }
}

struct TransferProofAttempt<'a> {
    channel: &'a ChannelRuntime,
    worker: &'a PersistenceHandle,
    tx: &'a GameplayTx,
    id: ConnectionId,
    authority: purgatory_persistence::LeaseAuthority,
    transfer_id: &'a str,
    saved: u64,
    reason: ChangeChannelRejection,
    target: u32,
}

/// Clear the pending transfer when this process still holds the generation.
/// A storage failure is retried briefly and does not thaw: a late move must
/// not find the id still set, and a move that already won must not be undone.
async fn prove_transfer_and_finish(attempt: TransferProofAttempt<'_>) -> ChangeOutcome {
    use purgatory_persistence::TransferProof;
    for try_index in 0..3 {
        match attempt
            .worker
            .clear_transfer(attempt.authority.clone(), attempt.transfer_id.to_string())
            .await
        {
            Ok(TransferProof::StillHeld) => {
                log_transfer_evidence(
                    attempt.worker,
                    &attempt.authority,
                    attempt.transfer_id,
                    "still_held",
                    attempt.channel,
                    attempt.target,
                )
                .await;
                thaw(attempt.tx, attempt.id, Some(attempt.saved)).await;
                attempt
                    .channel
                    .publish_online(
                        attempt.authority.login.as_str(),
                        attempt.authority.character_id.raw(),
                        attempt.authority.generation,
                    )
                    .await;
                return ChangeOutcome::Rejected(attempt.reason);
            }
            Ok(TransferProof::Lost) => {
                log_transfer_evidence(
                    attempt.worker,
                    &attempt.authority,
                    attempt.transfer_id,
                    "lost",
                    attempt.channel,
                    attempt.target,
                )
                .await;
                attempt
                    .channel
                    .publish_left(attempt.authority.login.as_str())
                    .await;
                let _ = attempt
                    .tx
                    .complete_transfer_stop(attempt.id, true, None)
                    .await;
                attempt
                    .channel
                    .transfers_lost
                    .fetch_add(1, Ordering::Relaxed);
                return ChangeOutcome::Lost;
            }
            Err(err) => {
                eprintln!(
                    "PURGATORY channel change could not prove the transfer (attempt {}): {err}",
                    try_index + 1
                );
                if try_index < 2 {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    }
    ChangeOutcome::Rejected(ChangeChannelRejection::DirectorUnavailable)
}

/// One line at the moment the lease row is read. The database read is its
/// own short transaction and is not held across the Director call.
async fn log_transfer_evidence(
    worker: &PersistenceHandle,
    authority: &purgatory_persistence::LeaseAuthority,
    transfer_id: &str,
    outcome: &str,
    channel: &ChannelRuntime,
    target: u32,
) {
    let login = evidence_token(authority.login.as_str());
    let transfer_id = evidence_token(transfer_id);
    let source_generation = authority.generation;
    let channel_generation = channel.generation.load(Ordering::Relaxed);
    match worker.observe_transfer(authority.login.clone()).await {
        Ok(observed) => {
            let continuity = evidence_token(&observed.continuity);
            let pending = evidence_token(&observed.pending_transfer_id);
            let phase = evidence_token(&observed.occupancy_phase);
            println!(
                "PURGATORY transfer evidence outcome={outcome} transfer_id={transfer_id} login={login} source_channel={} source_generation={source_generation} target_channel={target} channel_generation={channel_generation} rows={} live_rows={} lease_generation={} continuity={continuity} holder_channel={} pending={pending} occupancy_generation={} occupancy_phase={phase} reserved_on_holder={} holder_channel_generation={}",
                channel.id,
                observed.rows,
                observed.live_rows,
                observed.lease_generation,
                observed.holder_channel,
                observed.occupancy_generation,
                observed.reserved_on_holder,
                observed.holder_channel_generation,
            );
            let _ = std::io::Write::flush(&mut std::io::stdout());
        }
        Err(err) => {
            let err = evidence_token(&err.to_string());
            eprintln!(
                "PURGATORY transfer evidence outcome={outcome} transfer_id={transfer_id} login={login} source_channel={} source_generation={source_generation} target_channel={target} channel_generation={channel_generation} read_failed={err}",
                channel.id,
            );
            let _ = std::io::Write::flush(&mut std::io::stderr());
        }
    }
}

fn evidence_token(value: &str) -> String {
    if value.is_empty() {
        "-".to_string()
    } else {
        value.replace([' ', '\n', '\r', '='], "_")
    }
}

async fn thaw(tx: &GameplayTx, id: ConnectionId, saved_revision: Option<u64>) {
    if !matches!(
        tx.complete_transfer_stop(id, false, saved_revision).await,
        Ok(Ok(()))
    ) {
        eprintln!("PURGATORY channel change could not thaw connection={id}");
    }
}

/// A cooldown rejection must not move the existing deadline. Rate-limit
/// refusals stay on the transport limiter and do not start a gameplay cooldown.
#[must_use]
pub(crate) fn restart_channel_change_cooldown(
    reason: ChangeChannelRejection,
    rate_limited: bool,
) -> bool {
    !rate_limited && reason != ChangeChannelRejection::Cooldown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cooldown_rejection_does_not_restart_the_deadline() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut deadline = start + Duration::from_secs(5);
        let during = start + Duration::from_secs(1);
        for _ in 0..3 {
            assert!(!super::restart_channel_change_cooldown(
                ChangeChannelRejection::Cooldown,
                false
            ));
            if super::restart_channel_change_cooldown(ChangeChannelRejection::Cooldown, false) {
                deadline = during + super::CHANNEL_CHANGE_COOLDOWN;
            }
        }
        assert_eq!(deadline, start + Duration::from_secs(5));
        assert!(!super::restart_channel_change_cooldown(
            ChangeChannelRejection::Busy,
            true
        ));
        assert!(super::restart_channel_change_cooldown(
            ChangeChannelRejection::ChannelFull,
            false
        ));
        assert!(super::restart_channel_change_cooldown(
            ChangeChannelRejection::Unavailable,
            false
        ));
    }

    fn vars(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_string())
        }
    }

    const BIND: SocketAddr = SocketAddr::V4(std::net::SocketAddrV4::new(
        std::net::Ipv4Addr::UNSPECIFIED,
        5002,
    ));

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    /// One scripted answer of the fake Director per accepted connection.
    enum Reply {
        Json(u16, &'static str),
        /// Close without an answer: the caller cannot tell what happened.
        Hangup,
    }

    /// A loopback HTTP/1.1 stand-in for the World Director. Records the
    /// request paths it was sent.
    async fn fake_director(replies: Vec<Reply>) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = seen.clone();
        tokio::spawn(async move {
            for reply in replies {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut request = Vec::new();
                let mut buf = [0u8; 4096];
                let head_end = loop {
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        break None;
                    }
                    request.extend_from_slice(&buf[..n]);
                    if let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(at + 4);
                    }
                };
                let Some(head_end) = head_end else { continue };
                let head = String::from_utf8_lossy(&request[..head_end]).to_string();
                let length = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while request.len() < head_end + length {
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    request.extend_from_slice(&buf[..n]);
                }
                let path = head
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_string();
                record.lock().unwrap().push(path);
                match reply {
                    Reply::Json(status, body) => {
                        let response = format!(
                            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = socket.write_all(response.as_bytes()).await;
                        let _ = socket.shutdown().await;
                    }
                    Reply::Hangup => drop(socket),
                }
            }
        });
        (url, seen)
    }

    fn linked_channel(url: &str) -> ChannelRuntime {
        let url = url.to_string();
        ChannelRuntime::from_vars(BIND, move |key| match key {
            "PURGATORY_CHANNEL_ID" => Some("1".into()),
            "PURGATORY_DIRECTOR_URL" => Some(url.clone()),
            "PURGATORY_DIRECTOR_SERVICE_TOKEN" => Some(TOKEN.into()),
            "PURGATORY_DIRECTOR_PUBLIC_KEYS" => Some("present".into()),
            _ => None,
        })
        .unwrap()
    }

    const CHARACTER: u64 = 21;
    const CONNECTION: u64 = 5;

    /// An entered, leased character at committed revision 2.
    fn entered_owner() -> super::super::gameplay::GameplayOwner {
        use purgatory_common::CharacterId;
        let mut owner = super::super::gameplay::GameplayOwner::new();
        let id = ConnectionId::from_raw(CONNECTION);
        owner
            .enter(
                id,
                purgatory_persistence::PersistentCharacter::new_default(CharacterId::from_raw(
                    CHARACTER,
                )),
                None,
                None,
            )
            .unwrap();
        owner.set_authority(
            id,
            purgatory_persistence::LeaseAuthority {
                login: purgatory_common::DevLogin::parse("dev.local").unwrap(),
                character_id: CharacterId::from_raw(CHARACTER),
                generation: 3,
            },
        );
        assert!(owner.begin_durable(id));
        owner.finish_durable(id, 2);
        owner
    }

    /// Persistence answer to a lease renewal after an unclear Director reply.
    #[derive(Clone, Copy)]
    enum Renew {
        NotAsked,
        Renewed,
        Lost,
    }

    /// Run one channel change to channel 2 against the fake Director,
    /// driving the gameplay owner and answering the save (committed) and,
    /// if asked, the renewal.
    async fn run_change(
        owner: &mut super::super::gameplay::GameplayOwner,
        director: Vec<Reply>,
        renew: Renew,
    ) -> (ChangeOutcome, Arc<ChannelRuntime>, Vec<String>) {
        use super::super::persist::ScriptedLinkCall;
        let (url, seen) = fake_director(director).await;
        let channel = Arc::new(linked_channel(&url));
        channel.set_generation(3);
        let (tx, mut life_rx, mut input_rx) = super::super::gameplay::gameplay_channels(8, 8);
        let (persist, mut calls) = PersistenceHandle::scripted_durable_for_test();
        let script = tokio::spawn(async move {
            match calls.recv_link().await {
                ScriptedLinkCall::Save { revision, reply } => {
                    assert_eq!(revision, 3, "the handoff snapshot is the next revision");
                    reply
                        .send(Ok(purgatory_persistence::SnapshotSaveOutcome {
                            applied: true,
                            ignored_stale: false,
                            health_applied: true,
                        }))
                        .unwrap();
                }
                _ => panic!("expected the handoff save"),
            }
            match calls.recv_link().await {
                ScriptedLinkCall::Begin { reply } => reply.send(Ok(true)).unwrap(),
                _ => panic!("expected the transfer id"),
            }
            match renew {
                Renew::NotAsked => {}
                Renew::Renewed | Renew::Lost => match calls.recv_link().await {
                    ScriptedLinkCall::Clear { reply } => {
                        let answer = if matches!(renew, Renew::Renewed) {
                            Ok(purgatory_persistence::TransferProof::StillHeld)
                        } else {
                            Ok(purgatory_persistence::TransferProof::Lost)
                        };
                        reply.send(answer).unwrap();
                    }
                    _ => panic!("expected the transfer proof"),
                },
            }
        });
        let change = tokio::spawn({
            let channel = channel.clone();
            async move {
                let login = purgatory_common::DevLogin::parse("dev.local").unwrap();
                let mover = Mover {
                    login: &login,
                    account_id: 0,
                    session_id: "",
                    connection_id: ConnectionId::from_raw(CONNECTION),
                };
                change_channel(&channel, &persist, &tx, &mover, 2).await
            }
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !change.is_finished() {
            assert!(std::time::Instant::now() < deadline, "change timed out");
            owner.drain(&mut life_rx, &mut input_rx);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        script.await.expect("persistence script");
        let outcome = change.await.unwrap();
        let seen = seen.lock().unwrap().clone();
        (outcome, channel, seen)
    }

    #[tokio::test]
    async fn a_refused_change_thaws_at_the_saved_revision() {
        let mut owner = entered_owner();
        let id = ConnectionId::from_raw(CONNECTION);
        let entity = owner.entity_of(id).unwrap();
        let (outcome, channel, seen) = run_change(
            &mut owner,
            vec![
                Reply::Json(204, ""),
                Reply::Json(409, r#"{"error":"channel_full"}"#),
                Reply::Json(204, ""),
            ],
            // The refusal still has to clear the transfer id before the thaw.
            Renew::Renewed,
        )
        .await;
        assert!(
            matches!(
                outcome,
                ChangeOutcome::Rejected(ChangeChannelRejection::ChannelFull)
            ),
            "{outcome:?}"
        );
        assert_eq!(
            seen,
            vec![
                "/v1/membership".to_string(),
                "/v1/transfer".to_string(),
                "/v1/membership".to_string(),
            ]
        );
        assert!(owner.contains_entity(entity), "the character stays");
        assert_eq!(
            owner.committed_revision_of(id),
            Some(3),
            "the thaw adopts the committed handoff save"
        );
        assert!(owner.begin_durable(id), "the thawed character plays on");
        assert_eq!(channel.transfers_out.load(Ordering::Relaxed), 0);
        assert_eq!(channel.transfers_lost.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn an_unclear_answer_with_a_renewed_lease_thaws() {
        let mut owner = entered_owner();
        let id = ConnectionId::from_raw(CONNECTION);
        let entity = owner.entity_of(id).unwrap();
        let (outcome, channel, _) = run_change(
            &mut owner,
            vec![Reply::Json(204, ""), Reply::Hangup, Reply::Json(204, "")],
            Renew::Renewed,
        )
        .await;
        assert!(
            matches!(
                outcome,
                ChangeOutcome::Rejected(ChangeChannelRejection::DirectorUnavailable)
            ),
            "{outcome:?}"
        );
        assert!(owner.contains_entity(entity));
        assert_eq!(owner.committed_revision_of(id), Some(3));
        assert!(owner.begin_durable(id));
        assert_eq!(channel.transfers_lost.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn an_unclear_answer_with_a_lost_lease_leaves_world() {
        let mut owner = entered_owner();
        let id = ConnectionId::from_raw(CONNECTION);
        let entity = owner.entity_of(id).unwrap();
        let (outcome, channel, _) = run_change(
            &mut owner,
            vec![Reply::Json(204, ""), Reply::Hangup, Reply::Json(204, "")],
            Renew::Lost,
        )
        .await;
        assert!(matches!(outcome, ChangeOutcome::Lost), "{outcome:?}");
        assert!(!owner.contains_entity(entity), "the character left World");
        assert_eq!(channel.transfers_lost.load(Ordering::Relaxed), 1);
        assert_eq!(channel.transfers_out.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn a_granted_change_moves_the_character_out() {
        let mut owner = entered_owner();
        let id = ConnectionId::from_raw(CONNECTION);
        let entity = owner.entity_of(id).unwrap();
        let (outcome, channel, _) = run_change(
            &mut owner,
            vec![
                Reply::Json(204, ""),
                Reply::Json(
                    200,
                    r#"{"channel":2,"address":"127.0.0.1:5011","server_name":"localhost","ticket":"pgt1.t","generation":4}"#,
                ),
                Reply::Json(204, ""),
            ],
            Renew::NotAsked,
        )
        .await;
        let ChangeOutcome::Moved(transfer) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(transfer.channel, 2);
        assert_eq!(transfer.address, "127.0.0.1:5011");
        assert!(!owner.contains_entity(entity));
        assert_eq!(channel.transfers_out.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn heartbeats_stop_once_the_channel_generation_is_lost() {
        let (url, seen) = fake_director(vec![
            Reply::Json(200, r#"{"reconcile":false}"#),
            Reply::Json(200, r#"{"channels":[]}"#),
            Reply::Json(200, r#"{"reconcile":false}"#),
        ])
        .await;
        let channel = Arc::new(linked_channel(&url));
        let director = channel.director.clone().unwrap();
        let (_stop_tx, stop_rx) = tokio::sync::watch::channel(false);

        // A channel that is already lost never reports.
        let lost = Arc::new(AtomicBool::new(false));
        let quiet = tokio::spawn(heartbeat_loop(
            channel.clone(),
            director.clone(),
            || 0,
            lost,
            stop_rx.clone(),
            None,
        ));
        tokio::time::timeout(Duration::from_secs(5), quiet)
            .await
            .expect("a lost channel stops at once")
            .unwrap();
        assert!(seen.lock().unwrap().is_empty());

        // A live channel reports, and stops at the next beat after the loss.
        let live = Arc::new(AtomicBool::new(true));
        let beating = tokio::spawn(heartbeat_loop(
            channel.clone(),
            director,
            || 1,
            live.clone(),
            stop_rx,
            None,
        ));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while seen.lock().unwrap().is_empty() {
            assert!(std::time::Instant::now() < deadline, "no heartbeat");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        live.store(false, Ordering::Relaxed);
        tokio::time::timeout(HEARTBEAT_INTERVAL * 3, beating)
            .await
            .expect("heartbeats stop after the generation is lost")
            .unwrap();
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            [
                "/v1/channels/heartbeat".to_string(),
                "/v1/channels".to_string(),
            ]
        );
    }

    #[test]
    fn channel_config_defaults_and_bounds() {
        let channel = ChannelRuntime::from_vars(BIND, vars(&[])).unwrap();
        assert_eq!(channel.id, 1);
        assert_eq!(channel.name, "Channel 1");
        assert_eq!(channel.public_addr, "127.0.0.1:5002");
        assert_eq!(channel.capacity, DEFAULT_CAPACITY);
        assert!(channel.director.is_none());
        let channel = ChannelRuntime::from_vars(
            BIND,
            vars(&[
                ("PURGATORY_CHANNEL_ID", "3"),
                ("PURGATORY_DIRECTOR_URL", "http://127.0.0.1:7790"),
                (
                    "PURGATORY_DIRECTOR_SERVICE_TOKEN",
                    "0123456789abcdef0123456789abcdef",
                ),
                ("PURGATORY_DIRECTOR_PUBLIC_KEYS", "d1:key"),
            ]),
        )
        .unwrap();
        assert_eq!(channel.id, 3);
        assert!(channel.director.is_some());
        for bad in [
            &[("PURGATORY_CHANNEL_ID", "0")][..],
            &[("PURGATORY_CHANNEL_ID", "100")],
            &[("PURGATORY_CHANNEL_CAPACITY", "0")],
            &[("PURGATORY_DIRECTOR_URL", "http://127.0.0.1:7790")],
            // A listed channel without the ticket keys would refuse every
            // arrival: refused at startup.
            &[
                ("PURGATORY_DIRECTOR_URL", "http://127.0.0.1:7790"),
                (
                    "PURGATORY_DIRECTOR_SERVICE_TOKEN",
                    "0123456789abcdef0123456789abcdef",
                ),
            ],
            &[
                ("PURGATORY_DIRECTOR_URL", "http://10.1.1.1:7790"),
                (
                    "PURGATORY_DIRECTOR_SERVICE_TOKEN",
                    "0123456789abcdef0123456789abcdef",
                ),
            ],
            &[("PURGATORY_DIRECTOR_GRACE_BANDS", "10,10,120")],
            &[("PURGATORY_DIRECTOR_GRACE_BANDS", "30,10,120")],
            &[("PURGATORY_DIRECTOR_GRACE_BANDS", "0,30,120")],
        ] {
            assert!(
                ChannelRuntime::from_vars(BIND, vars(bad)).is_err(),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_flicker_does_not_move_the_sustained_outage_deadline() {
        let mut link = DirectorLink::new(
            [
                Duration::from_secs(10),
                Duration::from_secs(30),
                Duration::from_secs(120),
            ],
            true,
        );
        let start = std::time::Instant::now();
        link.note_director_failure(start);
        link.note_heartbeat_accepted(4, true);
        link.note_reconciled(4);
        assert!(link.transfers_blocked());
        assert_eq!(link.started, Some(start));
        link.note_director_failure(start + Duration::from_secs(2));
        assert_eq!(link.started, Some(start));
        assert!(link.reconciled_generation.is_none());
        assert_eq!(link.consecutive, 0);
        link.note_heartbeat_accepted(4, true);
        link.note_heartbeat_accepted(4, true);
        link.note_reconciled(4);
        assert!(
            link.transfers_blocked(),
            "two heartbeats do not clear grace"
        );
        assert_eq!(link.band_at(start + Duration::from_secs(9)), 0);
        assert_eq!(link.band_at(start + Duration::from_secs(10)), 1);
        assert_eq!(link.band_at(start + Duration::from_secs(30)), 2);
        assert_eq!(link.band_at(start + Duration::from_secs(120)), 3);
        assert_eq!(link.started, Some(start));
        assert!(link.transfers_blocked());
        link.note_heartbeat_accepted(4, true);
        assert!(!link.transfers_blocked());
        assert!(link.started.is_none());
    }

    #[test]
    fn recovery_needs_the_current_generation_and_a_reconcile() {
        let mut link = DirectorLink::new(
            [
                Duration::from_secs(10),
                Duration::from_secs(30),
                Duration::from_secs(120),
            ],
            true,
        );
        let start = std::time::Instant::now();
        link.note_director_failure(start);
        link.note_heartbeat_accepted(7, true);
        link.note_heartbeat_accepted(7, true);
        link.note_heartbeat_accepted(7, true);
        assert!(
            link.transfers_blocked(),
            "heartbeats alone do not clear grace"
        );
        link.note_reconciled(6);
        assert!(link.transfers_blocked());
        link.note_heartbeat_accepted(8, true);
        link.note_heartbeat_accepted(8, true);
        link.note_reconciled(8);
        assert!(link.transfers_blocked());
        link.note_heartbeat_accepted(8, true);
        assert!(!link.transfers_blocked());
    }

    #[test]
    fn unknown_occupancy_does_not_certify_recovery() {
        let mut link = DirectorLink::new(
            [
                Duration::from_secs(10),
                Duration::from_secs(30),
                Duration::from_secs(120),
            ],
            false,
        );
        let start = std::time::Instant::now();
        link.note_heartbeat_accepted(4, false);
        assert!(link.started.is_none());
        assert_eq!(link.consecutive, 0);

        link.note_director_failure(start);
        link.note_reconciled(4);
        link.note_heartbeat_accepted(4, false);
        link.note_heartbeat_accepted(4, false);
        link.note_heartbeat_accepted(4, false);
        assert_eq!(link.started, Some(start));
        assert_eq!(link.consecutive, 0);
        assert_eq!(link.reconciled_generation, Some(4));
        assert!(link.transfers_blocked());

        // A known count is valid evidence whether the channel is empty or full.
        link.note_heartbeat_accepted(4, true);
        link.note_heartbeat_accepted(4, true);
        link.note_heartbeat_accepted(4, false);
        assert_eq!(link.started, Some(start));
        assert_eq!(link.consecutive, 0);
        assert!(link.transfers_blocked());
        link.note_heartbeat_accepted(4, true);
        link.note_heartbeat_accepted(4, true);
        assert!(link.transfers_blocked());
        link.note_heartbeat_accepted(4, true);
        assert!(!link.transfers_blocked());
        assert!(link.started.is_none());
    }

    #[test]
    fn a_restarted_director_cannot_clear_before_its_snapshot_is_accepted() {
        let mut link = DirectorLink::new(
            [
                Duration::from_secs(10),
                Duration::from_secs(30),
                Duration::from_secs(120),
            ],
            true,
        );
        let start = std::time::Instant::now();
        link.note_director_failure(start);
        link.note_reconciled(4);
        link.accept_director_heartbeat(4, true, false);
        link.accept_director_heartbeat(4, true, false);
        assert!(link.transfers_blocked());
        assert_eq!(link.consecutive, 2);
        assert_eq!(link.started, Some(start));

        // The replacement Director has no roster. The snapshot is not in yet.
        link.accept_director_heartbeat(4, true, true);
        assert!(
            link.transfers_blocked(),
            "the previous snapshot cannot finish recovery"
        );
        assert_eq!(link.started, Some(start));
        assert!(link.needs_reconcile);
        assert!(link.reconciled_generation.is_none());
        assert_eq!(link.consecutive, 3);

        // The requested snapshot is still missing on the next beat.
        link.accept_director_heartbeat(4, true, false);
        assert!(link.transfers_blocked());
        assert_eq!(link.started, Some(start));

        // A second restart before that snapshot also leaves the incident open.
        link.accept_director_heartbeat(4, true, true);
        assert!(link.transfers_blocked());
        assert!(link.reconciled_generation.is_none());
        assert_eq!(link.started, Some(start));

        link.note_reconciled(4);
        assert!(!link.transfers_blocked());
        assert!(link.started.is_none());
    }

    #[test]
    fn unknown_occupancy_on_a_reconcile_request_cannot_clear() {
        let mut link = DirectorLink::new(
            [
                Duration::from_secs(10),
                Duration::from_secs(30),
                Duration::from_secs(120),
            ],
            true,
        );
        let start = std::time::Instant::now();
        link.note_director_failure(start);
        link.note_reconciled(4);
        link.accept_director_heartbeat(4, true, false);
        link.accept_director_heartbeat(4, true, false);
        link.accept_director_heartbeat(4, false, true);
        assert!(link.transfers_blocked());
        assert_eq!(link.started, Some(start));
        assert_eq!(link.consecutive, 0);
        assert!(link.reconciled_generation.is_none());
        link.note_reconciled(4);
        assert!(
            link.transfers_blocked(),
            "a snapshot without a known occupancy streak does not clear"
        );
        link.accept_director_heartbeat(4, true, false);
        link.accept_director_heartbeat(4, true, false);
        assert!(link.transfers_blocked());
        link.accept_director_heartbeat(4, true, false);
        assert!(!link.transfers_blocked());
        assert!(!link.needs_reconcile);
    }

    #[test]
    fn storage_and_a_lost_generation_are_not_the_director_clock() {
        assert!(director_link_outage(&LinkError::Unavailable(
            "timed out".into()
        )));
        assert!(!director_link_outage(&LinkError::Rejected {
            status: 503,
            code: "storage_failure".into(),
        }));
        assert!(lost_channel_generation(&LinkError::Rejected {
            status: 409,
            code: "stale_generation".into(),
        }));
        assert!(!director_link_outage(&LinkError::Rejected {
            status: 409,
            code: "stale_generation".into(),
        }));
        assert!(membership_needs_reconcile(&LinkError::Rejected {
            status: 409,
            code: "stale_membership".into(),
        }));
        assert!(membership_needs_reconcile(&LinkError::Rejected {
            status: 409,
            code: "inconsistent".into(),
        }));
        assert!(!membership_needs_reconcile(&LinkError::Rejected {
            status: 503,
            code: "storage_failure".into(),
        }));
        let link = DirectorLink::new(
            [
                Duration::from_secs(10),
                Duration::from_secs(30),
                Duration::from_secs(120),
            ],
            false,
        );
        assert!(link.started.is_none());
        assert!(!link.transfers_blocked());
    }

    #[tokio::test]
    async fn an_open_director_incident_refuses_a_change_without_calling_the_director() {
        let (url, seen) = fake_director(Vec::new()).await;
        let channel = linked_channel(&url);
        channel.set_generation(3);
        channel.open_incident_for_test();
        let (tx, _life, _input) = super::super::gameplay::gameplay_channels(4, 4);
        let (persist, _calls) =
            super::super::persist::PersistenceHandle::scripted_durable_for_test();
        let login = purgatory_common::DevLogin::parse("dev.local").unwrap();
        let outcome = change_channel(
            &channel,
            &persist,
            &tx,
            &Mover {
                login: &login,
                account_id: 0,
                session_id: "",
                connection_id: ConnectionId::from_raw(1),
            },
            2,
        )
        .await;
        assert!(
            matches!(
                outcome,
                ChangeOutcome::Rejected(ChangeChannelRejection::DirectorUnavailable)
            ),
            "{outcome:?}"
        );
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_stale_generation_heartbeat_stops_without_opening_grace() {
        let (url, seen) =
            fake_director(vec![Reply::Json(409, r#"{"error":"stale_generation"}"#)]).await;
        let channel = Arc::new(linked_channel(&url));
        channel.set_generation(4);
        let live = Arc::new(AtomicBool::new(true));
        let (_stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let beating = tokio::spawn(heartbeat_loop(
            channel.clone(),
            channel.director.clone().unwrap(),
            || 0,
            live.clone(),
            stop_rx,
            None,
        ));
        tokio::time::timeout(Duration::from_secs(5), beating)
            .await
            .expect("a stale generation stops the heartbeat")
            .unwrap();
        assert!(!live.load(Ordering::Relaxed));
        assert!(!channel.transfers_blocked());
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            ["/v1/channels/heartbeat".to_string()]
        );
    }

    #[tokio::test]
    async fn a_claimed_generation_reconciles_before_the_directory_refresh() {
        let (url, seen) = fake_director(vec![
            Reply::Json(204, ""),
            Reply::Json(204, ""),
            Reply::Json(200, r#"{"channels":[]}"#),
        ])
        .await;
        let channel = Arc::new(linked_channel(&url));
        channel.set_generation(3);
        let live = Arc::new(AtomicBool::new(true));
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let beating = tokio::spawn(heartbeat_loop(
            channel.clone(),
            channel.director.clone().unwrap(),
            || 1,
            live,
            stop_rx,
            None,
        ));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while seen.lock().unwrap().len() < 3 {
            assert!(
                std::time::Instant::now() < deadline,
                "membership reconcile did not run"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let _ = stop_tx.send(true);
        tokio::time::timeout(Duration::from_secs(5), beating)
            .await
            .expect("heartbeat stops")
            .unwrap();
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            [
                "/v1/channels/heartbeat".to_string(),
                "/v1/membership/reconcile".to_string(),
                "/v1/channels".to_string(),
            ]
        );
        assert!(!channel.transfers_blocked());
    }

    #[tokio::test]
    async fn a_restarted_director_requests_reconciliation_without_a_failed_call() {
        let (url, seen) = fake_director(vec![
            Reply::Json(200, r#"{"reconcile":true}"#),
            Reply::Json(204, ""),
            Reply::Json(200, r#"{"channels":[]}"#),
        ])
        .await;
        let channel = Arc::new(linked_channel(&url));
        channel.set_generation(3);
        channel.mark_membership_current_for_test();
        let live = Arc::new(AtomicBool::new(true));
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let beating = tokio::spawn(heartbeat_loop(
            channel.clone(),
            channel.director.clone().unwrap(),
            || 1,
            live,
            stop_rx,
            None,
        ));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while seen.lock().unwrap().len() < 3 {
            assert!(
                std::time::Instant::now() < deadline,
                "a reconcile request was ignored"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let _ = stop_tx.send(true);
        tokio::time::timeout(Duration::from_secs(5), beating)
            .await
            .expect("heartbeat stops")
            .unwrap();
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            [
                "/v1/channels/heartbeat".to_string(),
                "/v1/membership/reconcile".to_string(),
                "/v1/channels".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn a_steady_heartbeat_does_not_send_a_snapshot() {
        let (url, seen) = fake_director(vec![
            Reply::Json(200, r#"{"reconcile":false}"#),
            Reply::Json(200, r#"{"channels":[]}"#),
        ])
        .await;
        let channel = Arc::new(linked_channel(&url));
        channel.set_generation(3);
        channel.mark_membership_current_for_test();
        let live = Arc::new(AtomicBool::new(true));
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let beating = tokio::spawn(heartbeat_loop(
            channel.clone(),
            channel.director.clone().unwrap(),
            || 0,
            live,
            stop_rx,
            None,
        ));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while seen.lock().unwrap().len() < 2 {
            assert!(std::time::Instant::now() < deadline, "no heartbeat");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let _ = stop_tx.send(true);
        tokio::time::timeout(Duration::from_secs(5), beating)
            .await
            .expect("heartbeat stops")
            .unwrap();
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            [
                "/v1/channels/heartbeat".to_string(),
                "/v1/channels".to_string(),
            ]
        );
    }
}
