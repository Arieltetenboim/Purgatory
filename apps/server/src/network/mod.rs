//! Headless dedicated-server networking (Quinn / QUIC).
//!
//! Packet arrival does not mutate [`purgatory_simulation::World`]. Connection
//! tasks hand off validated `InputCommand` values through bounded channels to
//! a simulation-thread [`gameplay::GameplayOwner`], which owns
//! `ConnectionId → EntityId` and applies FOOTNOTE on the fixed tick.
//!
//! The accept loop never awaits a client's handshake. Each Incoming is either
//! refused at the concurrency cap or spawned as a per-connection task.
//! Every remote peer remains untrusted after QUIC connect and Hello/Welcome.

mod abuse;
mod auth;
mod cert;
mod channel;
mod config;
mod connection_lifecycle;
mod cooldown_continuity;
mod dev_admin;
mod dialogue;
mod dialogue_actions;
mod durable_play;
mod endpoint;
mod gameplay;
mod handshake;
mod lease_clock;
mod load_pressure;
mod metrics_export;
mod narrative;
mod network_pressure;
mod persist;
mod replication;
mod replication_fanout;
mod replication_policy;
mod session;
mod snapshot;
mod stats;
mod tick_domains;
mod tick_histogram;

pub use config::ServerEndpointConfig;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use purgatory_protocol::DisconnectReasonCode;
use tokio::sync::Semaphore;

use purgatory_simulation::{SimulationClock, TICK_DURATION};

use metrics_export::{MetricsExportCtx, TickSampleRing, spawn_metrics_export};
use tick_domains::TickDomainAccounting;

pub(crate) struct IncomingDispatch {
    pub sessions: Arc<Mutex<session::SessionTable>>,
    pub ids: Arc<session::ConnectionIdAllocator>,
    pub abuse: abuse::NetworkAbuseConfig,
    pub limiter: Arc<Semaphore>,
    pub inflight: Arc<AtomicU64>,
    pub stats: Arc<stats::ServerNetStats>,
    pub gameplay: Option<gameplay::GameplayTx>,
    pub persist: Option<persist::PersistenceHandle>,
    pub lifecycle: Arc<connection_lifecycle::ConnectionLifecycleBook>,
    pub pressure: Arc<network_pressure::NetworkPressureBook>,
    /// False after this process loses its channel generation. New gameplay
    /// admission stops. File mode leaves this true.
    pub channel_live: Arc<AtomicBool>,
    /// Account service public keys. `None` refuses every session token.
    pub auth_keys: Option<Arc<purgatory_auth_token::VerifyingKeys>>,
    /// World Director ticket keys. `None` refuses every channel ticket.
    pub ticket_keys: Option<Arc<purgatory_auth_token::VerifyingKeys>>,
    /// This process's channel identity and Director link (ADR-0081).
    pub channel: Arc<channel::ChannelRuntime>,
}

pub(crate) fn dispatch_incoming(incoming: quinn::Incoming, ctx: IncomingDispatch) {
    // ADR-0080: prove the source address before it can hold an admission
    // slot. The client repeats its Initial with the Retry token; that second
    // attempt is validated.
    if ctx.abuse.require_address_validation && !incoming.remote_address_validated() {
        if incoming.may_retry() {
            ctx.stats.address_retries.fetch_add(1, Ordering::Relaxed);
            let _ = incoming.retry();
        } else {
            incoming.ignore();
        }
        return;
    }
    let limiter = ctx.limiter.clone();
    let inflight = ctx.inflight.clone();
    let Ok(permit) = limiter.try_acquire_owned() else {
        ctx.stats.admission_refused.fetch_add(1, Ordering::Relaxed);
        incoming.refuse();
        return;
    };
    let prev = inflight.fetch_add(1, Ordering::Relaxed);
    let current = prev.saturating_add(1);
    ctx.stats.max_inflight.fetch_max(current, Ordering::Relaxed);
    tokio::spawn(async move {
        handshake::handle_incoming(incoming, ctx).await;
        inflight.fetch_sub(1, Ordering::Relaxed);
        drop(permit);
    });
}

/// Bind, accept, handshake, and tick simulation until Ctrl+C.
pub fn run_blocking(config: ServerEndpointConfig) -> Result<(), String> {
    install_crypto_provider()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("purgatory-server")
        .build()
        .map_err(|err| format!("tokio runtime: {err}"))?;
    runtime.block_on(run(config))
}

#[cfg(feature = "dev-login")]
fn announce_dev_login(config: &ServerEndpointConfig) {
    if config.abuse.allow_dev_login {
        eprintln!(
            "PURGATORY WARNING: development logins are enabled (dev-login feature); a shipping build uses --no-default-features"
        );
    }
}

#[cfg(not(feature = "dev-login"))]
fn announce_dev_login(_config: &ServerEndpointConfig) {}

pub(crate) fn install_crypto_provider() -> Result<(), String> {
    // Err means a provider is already installed; that is fine for tests.
    let _ = rustls::crypto::ring::default_provider().install_default();
    Ok(())
}

/// Entropy for `World::with_item_mint_epoch`: wall clock mixed with the process
/// id. Lives here (composition root) because the simulation crate must not
/// read the clock. Durable non-reuse across restarts comes from the reserved
/// id ranges, not from this epoch.
fn item_mint_epoch() -> u32 {
    let nanos = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => duration.as_nanos(),
        Err(_) => 1,
    };
    let mixed = nanos ^ (u128::from(std::process::id()) << 32);
    let folded = (mixed as u64) ^ ((mixed >> 64) as u64);
    ((folded & 0xffff_ffff) as u32).max(1)
}

fn spawn_id_replenish(
    owner: &mut gameplay::GameplayOwner,
    persist: &persist::PersistenceHandle,
    gameplay_tx: &gameplay::GameplayTx,
) {
    let Some(count) = owner.begin_id_replenish() else {
        return;
    };
    let persist = persist.clone();
    let tx = gameplay_tx.clone();
    tokio::spawn(async move {
        let ids = persist.reserve_item_ids(count).await;
        let _ = tx
            .lifecycle
            .send(gameplay::LifecycleCmd::InstallReservedIds { ids })
            .await;
    });
}

fn spawn_durable_commits(
    owner: &mut gameplay::GameplayOwner,
    persist: &persist::PersistenceHandle,
    gameplay_tx: &gameplay::GameplayTx,
) {
    for submit in owner.take_durable_commits() {
        let persist = persist.clone();
        let tx = gameplay_tx.clone();
        tokio::spawn(async move {
            let result = persist.commit_durable(submit.command, submit.lease).await;
            let _ = tx
                .lifecycle
                .send(gameplay::LifecycleCmd::SettleDurable {
                    token: submit.token,
                    result,
                })
                .await;
        });
    }
    for (connection_id, character_id, revision) in owner.take_reconcile_jobs() {
        let persist = persist.clone();
        let tx = gameplay_tx.clone();
        tokio::spawn(async move {
            let mut attempts = 0u32;
            let restore = loop {
                match persist.read_owned_restore(character_id).await {
                    Ok(restore) => break Ok(restore),
                    Err(purgatory_persistence::PersistError::Storage { .. }) => {
                        attempts = attempts.saturating_add(1);
                        if tx.lifecycle.is_closed() {
                            return;
                        }
                        if attempts >= 2 {
                            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                        }
                    }
                    Err(err) => break Err(err),
                }
            };
            let _ = tx
                .lifecycle
                .send(gameplay::LifecycleCmd::ReconcileDurable {
                    connection_id,
                    revision,
                    restore,
                })
                .await;
        });
    }
}

async fn run(config: ServerEndpointConfig) -> Result<(), String> {
    let auth_keys = auth::keys_from_env()?;
    match &auth_keys {
        Some(keys) => println!(
            "PURGATORY auth session tokens accepted keys={} audience={}",
            keys.len(),
            keys.audience()
        ),
        None => {
            println!("PURGATORY auth PURGATORY_AUTH_PUBLIC_KEYS unset; session tokens are refused")
        }
    }
    let ticket_keys = auth::ticket_keys_from_env()?;
    let channel = Arc::new(channel::ChannelRuntime::from_env(config.bind)?);
    println!(
        "PURGATORY channel id={} name={:?} public_addr={} director={} tickets={}",
        channel.id,
        channel.name,
        channel.public_addr,
        if channel.director.is_some() {
            "configured"
        } else {
            "none"
        },
        if ticket_keys.is_some() {
            "accepted"
        } else {
            "refused"
        }
    );
    announce_dev_login(&config);
    if auth_keys.is_none() && !config.abuse.allow_dev_login {
        return Err(
            "no way to log in: set PURGATORY_AUTH_PUBLIC_KEYS (this build has no development login)"
                .into(),
        );
    }
    let bound = endpoint::bind(&config)?;
    let persist = persist::PersistenceHandle::spawn_from_env().await?;
    println!("network listening on {}", bound.local_addr());
    println!("PURGATORY server pid={}", std::process::id());
    println!("PURGATORY persist backend=postgresql");
    let _ = std::io::Write::flush(&mut std::io::stdout());

    bound.stats.admission_cap.store(
        config.abuse.max_inflight_connection_tasks as u64,
        Ordering::Relaxed,
    );

    let (gameplay_tx, mut life_rx, mut input_rx) =
        gameplay::gameplay_channels(config.lifecycle_cap, config.input_cap);
    // Phase 0 (ADR-0085): the admin plane exists only in `dev-admin` builds.
    // `cfg!` keeps the handler type-checked in both builds without dead code.
    if cfg!(feature = "dev-admin") {
        if let Err(err) = dev_admin::spawn(gameplay_tx.clone(), bound.sessions.clone()) {
            eprintln!("DEV_ADMIN unavailable: {err}");
        }
    } else {
        println!("DEV_ADMIN not built (feature dev-admin is off)");
    }
    let channel_live = Arc::new(AtomicBool::new(true));
    let held_channel = claim_startup_channel(
        &persist,
        &channel_live,
        i64::from(channel.id),
        channel.capacity,
    )
    .await?;
    let (stop_channel_tx, stop_channel_rx) = tokio::sync::watch::channel(false);
    if let Some((_, generation, _)) = &held_channel {
        channel.set_generation(*generation);
        let _ = channel::spawn_heartbeat(
            channel.clone(),
            channel_live.clone(),
            stop_channel_rx.clone(),
            persist.clone(),
        );
    }
    let mut owner = gameplay::GameplayOwner::new();
    if channel.director.is_some() {
        owner.set_channel_capacity(channel.capacity);
    }
    if let Some((channel_id, generation, deadline)) = held_channel {
        owner.set_channel_deadline(Some(deadline));
        spawn_channel_renewal(
            persist.clone(),
            gameplay_tx.clone(),
            channel_live.clone(),
            stop_channel_rx,
            deadline,
            channel_id,
            generation,
        );
    }
    owner.set_persist(persist.clone());
    let rules = owner.durable_content_rules();
    if let Err(err) = persist.install_content_rules(rules).await {
        eprintln!("PURGATORY durable content rules were not installed: {err}");
    }
    let pressure = Arc::new(network_pressure::NetworkPressureBook::new());
    let lifecycle = Arc::new(connection_lifecycle::ConnectionLifecycleBook::new());
    owner.set_pressure(pressure.clone());

    spawn_metrics_export(
        config.metrics_port,
        MetricsExportCtx {
            stats: bound.stats.clone(),
            sessions: bound.sessions.clone(),
        },
    );

    let mut clock = SimulationClock::new();
    let mut last = Instant::now();
    let mut ticker = tokio::time::interval(Duration::from_millis(8));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut samples = TickSampleRing::new(120);
    let mut domains = TickDomainAccounting::new();
    domains.attach_live_sources(
        bound.stats.clone(),
        pressure.clone(),
        lifecycle.clone(),
        bound.sessions.clone(),
    );
    if let Some(dir) = domains.artifact_dir() {
        println!("PURGATORY capacity artifacts dir={}", dir.display());
    }
    let outer_period = Duration::from_millis(8);
    let (shutdown_file_tx, shutdown_file_rx) = tokio::sync::watch::channel(false);
    if let Some(path) = std::env::var_os("PURGATORY_SHUTDOWN_FILE") {
        let path = std::path::PathBuf::from(path);
        tokio::spawn(async move {
            loop {
                if path.is_file() {
                    let _ = shutdown_file_tx.send(true);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });
    }
    // Created and pinned once, outside the loop: a request that arrives while
    // the loop body runs a tick stays latched until the next `select!`.
    let shutdown = wait_for_shutdown(shutdown_file_rx, tokio::signal::ctrl_c());
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            incoming = bound.endpoint.accept() => {
                let Some(incoming) = incoming else {
                    println!("PURGATORY server endpoint closed");
                    break;
                };
                dispatch_incoming(
                    incoming,
                    IncomingDispatch {
                        sessions: bound.sessions.clone(),
                        ids: bound.ids.clone(),
                        abuse: config.abuse,
                        limiter: bound.limiter.clone(),
                        inflight: bound.inflight_tasks.clone(),
                        stats: bound.stats.clone(),
                        gameplay: Some(gameplay_tx.clone()),
                        persist: Some(persist.clone()),
                        lifecycle: lifecycle.clone(),
                        pressure: pressure.clone(),
                        channel_live: channel_live.clone(),
                        auth_keys: auth_keys.clone(),
                        ticket_keys: ticket_keys.clone(),
                        channel: channel.clone(),
                    },
                );
            }
            _ = ticker.tick() => {
                let wake = Instant::now();
                let elapsed = wake.saturating_duration_since(last);
                last = wake;
                let lateness = elapsed.saturating_sub(outer_period);

                let drain_start = Instant::now();
                owner.advance_ground_clock(elapsed);
                owner.drain(&mut life_rx, &mut input_rx);
                spawn_id_replenish(&mut owner, &persist, &gameplay_tx);
                spawn_durable_commits(&mut owner, &persist, &gameplay_tx);
                let input_depth = owner.input_depth_at_drain();
                bound.stats.input_queue_current.store(input_depth, Ordering::Relaxed);
                bound.stats.input_queue_max.fetch_max(input_depth, Ordering::Relaxed);

                let update = clock.advance(elapsed);
                bound.stats.catch_up_ticks.fetch_add(
                    u64::from(update.ticks_executed.saturating_sub(1)),
                    Ordering::Relaxed,
                );
                bound.stats.discarded_ns.fetch_add(
                    u64::try_from(update.discarded.as_nanos()).unwrap_or(u64::MAX),
                    Ordering::Relaxed,
                );

                let dt = TICK_DURATION.as_secs_f32();
                for _ in 0..update.ticks_executed {
                    let tick_start = Instant::now();
                    let mut domain = owner.simulate_tick(dt);
                    let work = tick_start.elapsed();
                    bound.stats.tick_count.fetch_add(1, Ordering::Relaxed);
                    if work > TICK_DURATION {
                        bound.stats.tick_overrun_count.fetch_add(1, Ordering::Relaxed);
                        domains.note_overrun();
                        owner.set_tick_overrun_hint(true);
                    } else {
                        owner.set_tick_overrun_hint(false);
                    }
                    samples.push(work, lateness);
                    domain.total = work;
                    domain.finalize(purgatory_common::capacity_detail_enabled());
                    // Artifact-only snapshots copy and sort rings: build them
                    // only on the tick that hands a batch to the writer.
                    domains.push_with(domain, |d| note_domain_snapshots(d, &owner));
                    // Drain between ticks so long snapshot work does not starve
                    // awaiting producers on the input handoff.
                    owner.drain(&mut life_rx, &mut input_rx);
                    spawn_id_replenish(&mut owner, &persist, &gameplay_tx);
                    spawn_durable_commits(&mut owner, &persist, &gameplay_tx);
                    let depth = owner.input_depth_at_drain();
                    bound.stats.input_queue_current.store(depth, Ordering::Relaxed);
                    bound.stats.input_queue_max.fetch_max(depth, Ordering::Relaxed);
                }
                // If no sim ticks this wake, still record lateness with zero work.
                if update.ticks_executed == 0 {
                    samples.push(drain_start.elapsed(), lateness);
                }
                samples.publish(&bound.stats);

                channel.population.store(owner.population(), Ordering::Relaxed);
                mirror_owner_stats(&bound.stats, &owner);
            }
            cause = &mut shutdown => {
                println!("PURGATORY server shutting down cause={}", cause.as_str());
                println!("PURGATORY channel stats id={} {}", channel.id, channel.summary());
                // Stop admission first. Closing QUIC wakes the connection tasks,
                // whose fenced logout handoffs still need the gameplay owner.
                channel_live.store(false, Ordering::Relaxed);
                bound.endpoint.close(
                    u32::from(DisconnectReasonCode::ServerShutdown.as_u8()).into(),
                    b"shutdown",
                );
                drain_connection_logouts(&bound.inflight_tasks, config.persistence_shutdown_timeout, || {
                    owner.drain(&mut life_rx, &mut input_rx);
                    spawn_durable_commits(&mut owner, &persist, &gameplay_tx);
                }).await;
                finish_shutdown(
                    &bound,
                    &mut owner,
                    &mut domains,
                    &stop_channel_tx,
                    &persist,
                    config.persistence_shutdown_timeout,
                    held_channel.as_ref().map(|(id, generation, _)| (*id, *generation)),
                )
                .await;
                break;
            }
        }
    }
    Ok(())
}

/// What asked the server to stop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ShutdownCause {
    Signal,
    File,
}

impl ShutdownCause {
    fn as_str(self) -> &'static str {
        match self {
            Self::Signal => "signal",
            Self::File => "file",
        }
    }
}

/// Resolves once on Ctrl-C or once the shutdown-file watcher sets its flag.
///
/// The caller creates this future once and pins it outside its `select!`
/// loop. Before, the loop built a fresh `ctrl_c()` future each iteration (a
/// SIGINT that arrived while a tick ran had no listener) and guarded the file
/// arm with `if !*rx.borrow()` (a flag set while a tick ran disabled the arm
/// for good). `wait_for` checks the current value first, so a flag that is
/// already set resolves at once. A closed watch (no shutdown file configured)
/// waits only for the signal.
async fn wait_for_shutdown<S>(
    mut file: tokio::sync::watch::Receiver<bool>,
    signal: S,
) -> ShutdownCause
where
    S: std::future::Future,
{
    let file_flag = async move {
        if file.wait_for(|stop| *stop).await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        _ = signal => ShutdownCause::Signal,
        () = file_flag => ShutdownCause::File,
    }
}

async fn drain_connection_logouts(
    inflight: &AtomicU64,
    timeout: Duration,
    mut drain: impl FnMut(),
) {
    let mut ticker = tokio::time::interval(Duration::from_millis(8));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let _ = tokio::time::timeout(timeout, async {
        while inflight.load(Ordering::Relaxed) != 0 {
            ticker.tick().await;
            drain();
        }
    })
    .await;
    // A connection can enqueue its final detach just before exiting.
    drain();
}

async fn finish_shutdown(
    bound: &endpoint::BoundEndpoint,
    owner: &mut gameplay::GameplayOwner,
    domains: &mut TickDomainAccounting,
    stop_channel_tx: &tokio::sync::watch::Sender<bool>,
    persist: &persist::PersistenceHandle,
    timeout: Duration,
    held_channel: Option<(i64, u64)>,
) {
    let (active, peak) = {
        let table = session::lock_sessions(&bound.sessions);
        (table.len(), table.high_water())
    };
    println!(
        "PURGATORY server stats {}",
        bound
            .stats
            .summary(active, bound.inflight_tasks.load(Ordering::Relaxed), peak,)
    );
    owner.flush_persistent_snapshots();
    note_domain_snapshots(domains, owner);
    domains.force_write();
    let run = domains.run_tick_percentiles();
    println!(
        "PURGATORY tick histogram run ticks={} mean_ms={:.3} p50_ms={:.3} p95_ms={:.3} p99_ms={:.3} p999_ms={:.3} max_ms={:.3} artifact_batches_dropped={}",
        run.count,
        run.mean_ms,
        run.p50_ms,
        run.p95_ms,
        run.p99_ms,
        run.p999_ms,
        run.max_ms,
        domains.dropped_artifact_batches()
    );
    let _ = stop_channel_tx.send(true);
    let status = persist.clone().shutdown(timeout, held_channel).await;
    match status {
        persist::PersistenceShutdown::Drained {
            save_failures,
            pending_handoffs_remaining,
            channel_release_failed,
        } => {
            let remaining = owner.population();
            let inflight = bound.inflight_tasks.load(Ordering::Relaxed);
            if pending_handoffs_remaining > 0
                || channel_release_failed
                || save_failures > 0
                || remaining > 0
                || inflight > 0
            {
                eprintln!(
                    "PURGATORY persistence shutdown drained with unresolved work pid={} characters={remaining} inflight={inflight} save_failures={save_failures} pending_handoffs_remaining={pending_handoffs_remaining} channel_release_failed={channel_release_failed}",
                    std::process::id()
                );
            } else {
                println!(
                    "PURGATORY persistence shutdown drained pid={} save_failures={save_failures} pending_handoffs_remaining={pending_handoffs_remaining} channel_release_failed={channel_release_failed}",
                    std::process::id()
                );
            }
        }
        persist::PersistenceShutdown::TimedOut {
            save_failures,
            pending_handoffs_remaining,
        } => {
            eprintln!(
                "PURGATORY persistence shutdown timed out pid={} save_failures={save_failures} pending_handoffs_remaining={pending_handoffs_remaining}",
                std::process::id()
            );
        }
        persist::PersistenceShutdown::WorkerClosed => {
            eprintln!(
                "PURGATORY persistence worker closed pid={}; snapshots were not confirmed",
                std::process::id()
            );
        }
    }
}

async fn claim_startup_channel(
    persist: &persist::PersistenceHandle,
    channel_live: &AtomicBool,
    channel_id: i64,
    capacity: u32,
) -> Result<Option<(i64, u64, lease_clock::LocalLeaseDeadline)>, String> {
    if purgatory_persistence::PostgresSettings::from_env()
        .map_err(|err| format!("postgresql settings: {err}"))?
        .is_none()
    {
        return Ok(None);
    }
    let sent = tokio::time::Instant::now();
    match persist
        .claim_channel(channel_id, capacity)
        .await
        .map_err(|err| format!("channel claim: {err}"))?
    {
        purgatory_persistence::ChannelClaim::Claimed {
            channel_id,
            generation,
            retired_ground,
        } => {
            let deadline = lease_clock::LocalLeaseDeadline::from_request(
                sent,
                purgatory_persistence::CHANNEL_GENERATION_EXPIRY,
            );
            if !deadline.reply_still_authorizes(tokio::time::Instant::now()) {
                channel_live.store(false, Ordering::Relaxed);
                if let Err(err) = persist.release_channel(channel_id, generation).await {
                    eprintln!("PURGATORY channel release after a late claim reply failed: {err}");
                }
                return Err(
                    "channel claim reply crossed the local generation deadline; refusing to start"
                        .into(),
                );
            }
            println!(
                "PURGATORY channel claimed id={channel_id} generation={generation} retired_ground={retired_ground}"
            );
            Ok(Some((channel_id, generation, deadline)))
        }
        purgatory_persistence::ChannelClaim::Busy {
            channel_id,
            generation,
        } => Err(format!(
            "channel {channel_id} generation {generation} is still live; refusing to start and refusing to retire its ground drops"
        )),
    }
}

pub(crate) fn spawn_channel_renewal(
    worker: persist::PersistenceHandle,
    gameplay: gameplay::GameplayTx,
    channel_live: Arc<AtomicBool>,
    stop: tokio::sync::watch::Receiver<bool>,
    deadline: lease_clock::LocalLeaseDeadline,
    channel_id: i64,
    generation: u64,
) {
    tokio::spawn(async move {
        let stop = lease_clock::supervise_renewal(
            move || {
                let worker = worker.clone();
                async move {
                    worker
                        .renew_channel(channel_id, generation)
                        .await
                        .map_err(|_| ())
                }
            },
            deadline,
            purgatory_persistence::CHANNEL_GENERATION_RENEWAL,
            stop,
            {
                let gameplay = gameplay.clone();
                move |extended| {
                    let _ = gameplay.try_note_channel_deadline(extended);
                }
            },
        )
        .await;
        if lease_clock::authority_ends(stop) {
            channel_live.store(false, Ordering::Relaxed);
            eprintln!("PURGATORY channel generation renewal stopped; gameplay admission stopped");
            let _ = gameplay.lose_all_authority().await;
        }
    });
}

fn note_domain_snapshots(domains: &mut TickDomainAccounting, owner: &gameplay::GameplayOwner) {
    domains.note_interest_locality(owner.world_interest_locality());
    domains.note_replication_fanout(owner.replication_fanout_snapshot());
    domains.note_gameplay_workload(gameplay_workload_from_runtime(owner.runtime_stats()));
}

fn gameplay_workload_from_runtime(
    rt: purgatory_simulation::RuntimeStats,
) -> purgatory_common::GameplayWorkloadSnapshot {
    purgatory_common::GameplayWorkloadSnapshot {
        schema: purgatory_common::GameplayWorkloadSnapshot::SCHEMA,
        wall_secs: 0.0,
        npcs_active: rt.npcs_active,
        npc_updates_total: rt.npc_updates_total,
        actions_attempted_total: rt.actions_attempted_total,
        actions_started_total: rt.actions_started_total,
        actions_completed_total: rt.actions_completed_total,
        actions_rejected_total: rt.actions_rejected_total,
        health_mutations_total: rt.health_mutations_total,
        deaths_total: rt.deaths_total,
        respawns_total: rt.respawns_total,
        pulse_ticks_total: rt.pulse_ticks_total,
        effects_active: rt.effects_active,
        effects_applied_total: rt.effects_applied_total,
        effects_expired_total: rt.effects_expired_total,
        actions_active: rt.actions_active,
        scheduler_queued: rt.scheduler_queued,
    }
}

fn mirror_owner_stats(stats: &stats::ServerNetStats, owner: &gameplay::GameplayOwner) {
    stats
        .input_accepted
        .store(owner.input_accepted, Ordering::Relaxed);
    stats
        .input_duplicate
        .store(owner.input_duplicate, Ordering::Relaxed);
    stats
        .input_stale
        .store(owner.input_stale, Ordering::Relaxed);
    stats
        .input_queue_overflow
        .store(owner.input_queue_overflow, Ordering::Relaxed);
    stats
        .snapshots_built
        .store(owner.snapshots_built, Ordering::Relaxed);
    stats
        .snapshot_build_count
        .store(owner.snapshot_build_count, Ordering::Relaxed);
    stats
        .snapshot_sequence
        .store(u64::from(owner.snapshot_sequence), Ordering::Relaxed);
    stats
        .last_snapshot_entities
        .store(u64::from(owner.last_snapshot_entities), Ordering::Relaxed);
    stats
        .snapshot_send_failed
        .store(owner.snapshot_send_failed, Ordering::Relaxed);
    stats
        .player_entity_spawned
        .store(owner.player_entity_spawned, Ordering::Relaxed);
    stats
        .player_entity_despawned
        .store(owner.player_entity_despawned, Ordering::Relaxed);
    stats
        .duplicate_session_detected
        .store(owner.duplicate_session_detected, Ordering::Relaxed);
    stats
        .session_queue_max
        .store(owner.session_queue_max, Ordering::Relaxed);
    stats
        .snapshot_build_time_max_micros
        .store(owner.snapshot_build_time_max_us, Ordering::Relaxed);
    stats
        .interact_results_dropped
        .store(owner.interact_results_dropped(), Ordering::Relaxed);
    stats
        .oneshots_dropped
        .store(owner.oneshots_dropped(), Ordering::Relaxed);
    stats.aoi_enters.store(owner.aoi_enters, Ordering::Relaxed);
    stats.aoi_leaves.store(owner.aoi_leaves, Ordering::Relaxed);
    stats
        .aoi_updates
        .store(owner.aoi_updates, Ordering::Relaxed);
    stats
        .aoi_churn_reentry
        .store(owner.aoi_churn_reentry, Ordering::Relaxed);
    stats
        .aoi_update_bytes
        .store(owner.aoi_update_bytes, Ordering::Relaxed);
    stats
        .oldest_pending_ticks
        .store(owner.oldest_pending_ticks, Ordering::Relaxed);
    stats
        .max_deferred_ticks
        .store(owner.max_deferred_ticks, Ordering::Relaxed);
    stats
        .replication_queue_depth_max
        .store(owner.replication_queue_depth_max, Ordering::Relaxed);
    stats
        .command_rejects_gate
        .store(owner.command_rejects_gate, Ordering::Relaxed);
    stats
        .command_rejects_other
        .store(owner.command_rejects_other, Ordering::Relaxed);
    stats
        .observer_pending_updates
        .store(owner.observer_pending_updates, Ordering::Relaxed);
    stats
        .observer_pending_enters
        .store(owner.observer_pending_enters, Ordering::Relaxed);
    stats
        .cadence_deferred_updates
        .store(owner.cadence_deferred_updates, Ordering::Relaxed);
    let rt = owner.runtime_stats();
    stats
        .scheduler_queued
        .store(u64::from(rt.scheduler_queued), Ordering::Relaxed);
    stats
        .scheduler_due_critical
        .store(u64::from(rt.scheduler_due_critical), Ordering::Relaxed);
    stats
        .scheduler_due_deferred
        .store(u64::from(rt.scheduler_due_deferred), Ordering::Relaxed);
    stats
        .scheduler_critical_ceiling_hits
        .store(rt.scheduler_critical_ceiling_hits, Ordering::Relaxed);
    stats
        .scheduler_deferred_exhausted
        .store(rt.scheduler_deferred_exhausted, Ordering::Relaxed);
    stats
        .actions_active
        .store(u64::from(rt.actions_active), Ordering::Relaxed);
    stats
        .events_produced
        .store(rt.events_produced, Ordering::Relaxed);
    stats
        .events_processed
        .store(rt.events_processed, Ordering::Relaxed);
    stats
        .spawn_queue_depth
        .store(u64::from(rt.spawn_queue_depth), Ordering::Relaxed);
    stats
        .cadence_due
        .store(u64::from(rt.cadence_due), Ordering::Relaxed);
    stats
        .domain_rev_advances
        .store(rt.domain_rev_advances, Ordering::Relaxed);
    stats
        .scheduler_scheduled_total
        .store(rt.scheduler_scheduled_total, Ordering::Relaxed);
    stats
        .scheduler_cancelled_total
        .store(rt.scheduler_cancelled_total, Ordering::Relaxed);
    stats
        .scheduler_critical_executed_total
        .store(rt.scheduler_critical_executed_total, Ordering::Relaxed);
    stats
        .scheduler_deferred_executed_total
        .store(rt.scheduler_deferred_executed_total, Ordering::Relaxed);
    stats
        .actions_started_total
        .store(rt.actions_started_total, Ordering::Relaxed);
    stats
        .actions_completed_total
        .store(rt.actions_completed_total, Ordering::Relaxed);
    stats
        .effects_applied_total
        .store(rt.effects_applied_total, Ordering::Relaxed);
    stats
        .effects_expired_total
        .store(rt.effects_expired_total, Ordering::Relaxed);
    stats
        .spawn_requests_total
        .store(rt.spawn_requests_total, Ordering::Relaxed);
    stats
        .spawns_completed_total
        .store(rt.spawns_completed_total, Ordering::Relaxed);
    stats
        .despawns_completed_total
        .store(rt.despawns_completed_total, Ordering::Relaxed);
    stats
        .cadence_executions_total
        .store(rt.cadence_executions_total, Ordering::Relaxed);
    stats
        .entities_spawned_total
        .store(rt.entities_spawned_total, Ordering::Relaxed);
    let entities = owner.player_count() as u64;
    stats
        .active_player_entities
        .store(entities, Ordering::Relaxed);
    stats
        .peak_player_entities
        .fetch_max(entities, Ordering::Relaxed);
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod shutdown_tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::Poll;

    use super::{ShutdownCause, wait_for_shutdown};

    #[tokio::test]
    async fn shutdown_services_logout_before_persistence_stops() {
        use super::gameplay::{GameplayOwner, gameplay_channels};
        use std::sync::atomic::{AtomicU64, Ordering};
        let (tx, mut life, mut input) = gameplay_channels(4, 4);
        let mut owner = GameplayOwner::new();
        let id = purgatory_protocol::ConnectionId::from_raw(1);
        let character_id = purgatory_common::CharacterId::from_raw(7);
        let character = purgatory_persistence::PersistentCharacter::new_default(character_id);
        owner.enter(id, character, None, None).unwrap();
        owner.set_authority(
            id,
            purgatory_persistence::LeaseAuthority {
                login: purgatory_common::DevLogin::parse("dev.local").unwrap(),
                character_id,
                generation: 2,
            },
        );
        let inflight = AtomicU64::new(1);
        let logout = async {
            let (authority, _) = tx.stage_logout_handoff(id).await.unwrap().unwrap().unwrap();
            assert_eq!(authority.generation, 2);
            tx.confirm_staged_logout(id).await.unwrap().unwrap();
            inflight.store(0, Ordering::Relaxed);
        };
        let drain =
            super::drain_connection_logouts(&inflight, super::Duration::from_secs(1), || {
                owner.drain(&mut life, &mut input);
            });
        tokio::select! {
            _ = async { tokio::join!(logout, drain); } => {}
            _ = tokio::time::sleep(super::Duration::from_secs(2)) => panic!("logout stranded"),
        }
        assert_eq!(inflight.load(Ordering::Relaxed), 0);
        assert_eq!(owner.population(), 0);
    }

    /// Poll once without waiting, as one pass of the server's `select!` does.
    async fn poll_once<F: Future + ?Sized>(fut: Pin<&mut F>) -> Option<F::Output> {
        let mut fut = fut;
        std::future::poll_fn(|cx| match fut.as_mut().poll(cx) {
            Poll::Ready(value) => Poll::Ready(Some(value)),
            Poll::Pending => Poll::Ready(None),
        })
        .await
    }

    /// The race the old loop lost: the file watcher sets the flag while the
    /// loop body runs a tick, so nothing is polling the shutdown arm.
    #[tokio::test]
    async fn a_file_flag_set_between_polls_is_not_missed() {
        let (file, rx) = tokio::sync::watch::channel(false);
        let shutdown = wait_for_shutdown(rx, std::future::pending::<()>());
        tokio::pin!(shutdown);
        assert!(poll_once(shutdown.as_mut()).await.is_none());
        file.send(true).unwrap();
        assert_eq!(
            poll_once(shutdown.as_mut()).await,
            Some(ShutdownCause::File)
        );
    }

    #[tokio::test]
    async fn a_flag_already_set_resolves_on_the_first_poll() {
        let (_file, rx) = tokio::sync::watch::channel(true);
        let shutdown = wait_for_shutdown(rx, std::future::pending::<()>());
        tokio::pin!(shutdown);
        assert_eq!(
            poll_once(shutdown.as_mut()).await,
            Some(ShutdownCause::File)
        );
    }

    /// A signal that fires while nobody polls is kept by the one pinned
    /// future (the old loop made a new `ctrl_c()` each pass and lost it).
    #[tokio::test]
    async fn a_signal_between_polls_is_latched() {
        let (_file, rx) = tokio::sync::watch::channel(false);
        let (fire, signal) = tokio::sync::oneshot::channel::<()>();
        let shutdown = wait_for_shutdown(rx, signal);
        tokio::pin!(shutdown);
        assert!(poll_once(shutdown.as_mut()).await.is_none());
        fire.send(()).unwrap();
        assert_eq!(
            poll_once(shutdown.as_mut()).await,
            Some(ShutdownCause::Signal)
        );
    }

    /// No shutdown file configured: the watch sender is gone, and only the
    /// signal stops the server (a closed watch must not read as a request).
    #[tokio::test]
    async fn without_a_shutdown_file_only_the_signal_stops_the_server() {
        let (file, rx) = tokio::sync::watch::channel(false);
        drop(file);
        let (fire, signal) = tokio::sync::oneshot::channel::<()>();
        let shutdown = wait_for_shutdown(rx, signal);
        tokio::pin!(shutdown);
        assert!(poll_once(shutdown.as_mut()).await.is_none());
        assert!(poll_once(shutdown.as_mut()).await.is_none());
        fire.send(()).unwrap();
        assert_eq!(
            poll_once(shutdown.as_mut()).await,
            Some(ShutdownCause::Signal)
        );
    }
}
