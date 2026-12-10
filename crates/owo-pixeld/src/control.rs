//! `libexec/owo-pixeld` `owo-ctl` SemVer 2.0.0 control plane:
//! - Standalone `0600` `AF_UNIX` `control.sock` listener (`getpeereid()` + `LOCAL_PEERTOKEN`).
//! - Opportunistic `owod.sock` product registration bridge with exponential backoff fallback.
//! - Live-watchable `PixelEvent` / `DirtyRect` fan-out to subscribed `owo ui pixel` clients.
//! - Fail-closed `256 KiB` frame cap, `4 KiB` event cap, `64`-depth JSON cap, and bounded concurrency.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{ErrorKind, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use owo_ctl::logging::{LogContext, LogLevel, OwoLogger};
use serde_json::{Map, Value, json};

use crate::abilities::{PIXEL_SERVICE_ID, pixel_ability_manifest_with_approvals};
use crate::config::PixelConfig;
use crate::ctl::{
    CAPABILITY_LIFECYCLE, ClientIdentity, CtlClient, Envelope, ErrorCode, ErrorObject,
    EventLaggedParams, HANDSHAKE_TIMEOUT_MS, HelloParams, HelloSnapshot, LIVENESS_TIMEOUT_MS,
    LifecycleCloseWindowsParams, LifecycleCloseWindowsResult, LifecycleQuitParams,
    LifecycleQuitResult, MAX_CONNECTIONS, MAX_FRAME_BYTES, MIN_PROTOCOL_VERSION,
    MIN_PROTOCOL_VERSION_STR, PING_INTERVAL_MS, PROTOCOL_NAME, PROTOCOL_VERSION,
    PROTOCOL_VERSION_STR, PeerRole, ProtocolCompat, RESERVED_HEALTH_SLOTS, ServerConfig,
    ThemePreset, UpdateDrainParams, UpdateDrainResult, UpdatePrepareParams, UpdatePrepareResult,
    WRITE_TIMEOUT_MS, is_valid_topic_pattern, negotiate_hello_params, read_frame, write_frame,
};
use crate::engine::{PixelEngine, PixelEventNotification};
use crate::error::DaemonError;
use crate::logging::{
    emit_to, json_fields, reload_level_from_owo_config, resolve_active_logger,
    spawn_owo_config_watcher,
};
use crate::paths::{default_workspace_export_roots, ensure_state_dir, expand_tilde};
use crate::peer_auth::{VerifiedPeer, bind_secure_unix_listener, set_nosigpipe, verify_peer};
use crate::policy::ApprovalRequirements;

/// Daemon version reported in `hello`, `register`, and `health.get`.
pub const DAEMON_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Bounded per-subscriber notification queue capacity (`SPEC.md` §8: 64 frames).
pub const SUBSCRIBER_QUEUE_CAP: usize = 64;

/// Startup options for [`DaemonServer`].
#[derive(Debug, Clone)]
pub struct DaemonOptions {
    pub config: PixelConfig,
    /// Optional explicit `pixel.toml` path (e.g. from `--config <path>`) used as default target for `pixel.config_write`.
    pub config_path: Option<PathBuf>,
    pub state_dir: PathBuf,
    pub control_socket_path: PathBuf,
    pub owod_socket_path: Option<PathBuf>,
    /// Optional explicit workspace roots overriding `config.export.allowed_roots`.
    pub allowed_roots_override: Option<Vec<PathBuf>>,
    /// Live opt-in Pillar 5 Micro-Approval Card requirements derived from `mcp-policy.toml`.
    pub approval_requirements: ApprovalRequirements,
}

/// Outcome counts returned by [`EventHub::publish`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PublishReport {
    pub delivered: usize,
    pub dropped_lagged: usize,
    pub dropped_disconnected: usize,
}

impl PublishReport {
    /// Total subscribers dropped during this publish call.
    #[must_use]
    pub const fn dropped(&self) -> usize {
        self.dropped_lagged + self.dropped_disconnected
    }
}

#[derive(Debug)]
struct SubscriberQueue {
    queue: VecDeque<Envelope>,
    cap: usize,
    lag_notice: Option<Envelope>,
    closed: bool,
}

/// Race-free bounded subscriber notification queue supporting out-of-band `event.lagged` delivery.
#[derive(Debug, Clone)]
struct SubscriberChannel {
    inner: Arc<(Mutex<SubscriberQueue>, Condvar)>,
}

impl SubscriberChannel {
    fn new(cap: usize) -> Self {
        Self {
            inner: Arc::new((
                Mutex::new(SubscriberQueue {
                    queue: VecDeque::with_capacity(cap),
                    cap,
                    lag_notice: None,
                    closed: false,
                }),
                Condvar::new(),
            )),
        }
    }

    /// Push a notification, or on overflow drop stale queued frames and enqueue canonical `event.lagged`.
    fn try_push(&self, env: Envelope, seq: u64, ts_ms: u64) -> Result<(), TrySendError<()>> {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(|p| p.into_inner());
        if state.closed {
            return Err(TrySendError::Disconnected(()));
        }
        if state.queue.len() >= state.cap {
            let stale_dropped = state.queue.len() as u64;
            state.queue.clear();
            let lag_params = EventLaggedParams {
                dropped_count: stale_dropped.saturating_add(1),
                next_seq: seq,
            };
            let params_map = match serde_json::to_value(&lag_params) {
                Ok(Value::Object(map)) => map,
                _ => {
                    let mut map = Map::new();
                    map.insert(
                        "dropped_count".into(),
                        Value::from(lag_params.dropped_count),
                    );
                    map.insert("next_seq".into(), Value::from(lag_params.next_seq));
                    map
                }
            };
            state.lag_notice = Some(Envelope::Notify {
                method: "event.lagged".to_owned(),
                params: params_map,
                seq: Some(seq),
                ts_ms: Some(ts_ms),
            });
            cvar.notify_one();
            return Err(TrySendError::Full(()));
        }
        state.queue.push_back(env);
        cvar.notify_one();
        Ok(())
    }

    fn recv_next(&self) -> Option<Envelope> {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if let Some(lag) = state.lag_notice.take() {
                return Some(lag);
            }
            if let Some(env) = state.queue.pop_front() {
                return Some(env);
            }
            if state.closed {
                return None;
            }
            state = cvar.wait(state).unwrap_or_else(|p| p.into_inner());
        }
    }

    fn close(&self) {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(|p| p.into_inner());
        state.closed = true;
        cvar.notify_all();
    }
}

#[derive(Debug)]
enum SubscriberSink {
    Channel(SubscriberChannel),
    Sync(SyncSender<Envelope>),
}

#[derive(Debug)]
struct SubscriberEntry {
    topics: BTreeSet<String>,
    sink: SubscriberSink,
}

/// Bounded live fan-out hub delivering `PixelEvent` notifications to subscribed clients.
#[derive(Default)]
pub struct EventHub {
    subscribers: Mutex<BTreeMap<u64, SubscriberEntry>>,
    dropped_total: AtomicU64,
    lagged_evictions_total: AtomicU64,
    disconnected_evictions_total: AtomicU64,
    publish_errors_total: AtomicU64,
    logger: Option<Arc<OwoLogger>>,
}

impl std::fmt::Debug for EventHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventHub")
            .field("dropped_total", &self.dropped_total())
            .field("lagged_evictions_total", &self.lagged_evictions_total())
            .field(
                "disconnected_evictions_total",
                &self.disconnected_evictions_total(),
            )
            .field("publish_errors_total", &self.publish_errors_total())
            .finish()
    }
}

impl EventHub {
    /// Register or update a subscriber's topic patterns, returning its active topic list.
    pub fn subscribe(
        &self,
        sub_id: u64,
        topics: &[String],
        tx: SyncSender<Envelope>,
    ) -> Result<Vec<String>, DaemonError> {
        self.subscribe_sink(sub_id, topics, SubscriberSink::Sync(tx))
    }

    fn subscribe_channel(
        &self,
        sub_id: u64,
        topics: &[String],
        channel: SubscriberChannel,
    ) -> Result<Vec<String>, DaemonError> {
        self.subscribe_sink(sub_id, topics, SubscriberSink::Channel(channel))
    }

    fn subscribe_sink(
        &self,
        sub_id: u64,
        topics: &[String],
        sink: SubscriberSink,
    ) -> Result<Vec<String>, DaemonError> {
        for pat in topics {
            if !is_valid_topic_pattern(pat) {
                return Err(DaemonError::InvalidParams(format!(
                    "invalid topic pattern '{pat}'"
                )));
            }
        }
        let mut guard = self
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = guard.entry(sub_id).or_insert_with(|| SubscriberEntry {
            topics: BTreeSet::new(),
            sink,
        });
        for pat in topics {
            entry.topics.insert(pat.clone());
        }
        Ok(entry.topics.iter().cloned().collect())
    }

    /// Remove specific topic patterns for a subscriber, returning remaining topics.
    pub fn unsubscribe(&self, sub_id: u64, topics: &[String]) -> Vec<String> {
        let mut guard = self
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = guard.get_mut(&sub_id) {
            for pat in topics {
                entry.topics.remove(pat);
            }
            let remaining: Vec<String> = entry.topics.iter().cloned().collect();
            if entry.topics.is_empty() {
                guard.remove(&sub_id);
            }
            remaining
        } else {
            Vec::new()
        }
    }

    /// Unconditionally remove a subscriber on disconnect.
    pub fn remove(&self, sub_id: u64) {
        let mut guard = self
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(&sub_id);
    }

    /// Current active subscriber count.
    #[must_use]
    pub fn subscriber_count(&self) -> usize {
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// Total notifications dropped due to slow or disconnected subscribers.
    #[must_use]
    pub fn dropped_total(&self) -> u64 {
        self.dropped_total.load(Ordering::Relaxed)
    }

    /// Total subscribers evicted because their bounded notification queue was full.
    #[must_use]
    pub fn lagged_evictions_total(&self) -> u64 {
        self.lagged_evictions_total.load(Ordering::Relaxed)
    }

    /// Total subscribers evicted because their channel disconnected.
    #[must_use]
    pub fn disconnected_evictions_total(&self) -> u64 {
        self.disconnected_evictions_total.load(Ordering::Relaxed)
    }

    /// Total event publish errors (e.g. serialization or payload-cap rejection).
    #[must_use]
    pub fn publish_errors_total(&self) -> u64 {
        self.publish_errors_total.load(Ordering::Relaxed)
    }

    /// Record a publish failure for observability in `health.get`.
    pub fn record_publish_error(&self) {
        self.publish_errors_total.fetch_add(1, Ordering::Relaxed);
    }

    /// Non-blocking fan-out of a [`PixelEventNotification`] to all matching subscribers.
    pub fn publish(&self, notif: &PixelEventNotification) -> Result<PublishReport, DaemonError> {
        let payload = notif.to_payload_map()?;
        let ts_ms = now_epoch_ms();
        let mut params_map = Map::new();
        params_map.insert("topic".into(), Value::String(notif.topic.clone()));
        params_map.insert(
            "source_service".into(),
            Value::String(PIXEL_SERVICE_ID.to_owned()),
        );
        params_map.insert("payload".into(), Value::Object(payload));

        let env = Envelope::Notify {
            method: "event.emit".to_owned(),
            params: params_map,
            seq: Some(notif.seq),
            ts_ms: Some(ts_ms),
        };

        let mut guard = self
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut evict: Vec<(u64, &'static str)> = Vec::new();
        let mut report = PublishReport::default();

        for (&sub_id, entry) in guard.iter() {
            if !entry
                .topics
                .iter()
                .any(|pat| topic_matches(&notif.topic, pat))
            {
                continue;
            }
            let send_res = match &entry.sink {
                SubscriberSink::Channel(ch) => ch.try_push(env.clone(), notif.seq, ts_ms),
                SubscriberSink::Sync(tx) => tx.try_send(env.clone()).map_err(|err| match err {
                    TrySendError::Full(_) => TrySendError::Full(()),
                    TrySendError::Disconnected(_) => TrySendError::Disconnected(()),
                }),
            };
            match send_res {
                Ok(()) => report.delivered += 1,
                Err(TrySendError::Full(())) => {
                    self.dropped_total.fetch_add(1, Ordering::Relaxed);
                    self.lagged_evictions_total.fetch_add(1, Ordering::Relaxed);
                    report.dropped_lagged += 1;
                    evict.push((sub_id, "lagged"));
                }
                Err(TrySendError::Disconnected(())) => {
                    self.dropped_total.fetch_add(1, Ordering::Relaxed);
                    self.disconnected_evictions_total
                        .fetch_add(1, Ordering::Relaxed);
                    report.dropped_disconnected += 1;
                    evict.push((sub_id, "disconnected"));
                }
            }
        }
        for &(id, _) in &evict {
            guard.remove(&id);
        }
        drop(guard);

        for (sub_id, reason) in evict {
            emit_to(
                self.logger.as_deref(),
                LogLevel::Warn,
                "pixel::event_hub",
                "event_hub.subscriber_evicted",
                LogContext::default(),
                json_fields(json!({
                    "reason": reason,
                    "sub_id": sub_id,
                    "topic": notif.topic,
                    "seq": notif.seq,
                    "queue_cap": SUBSCRIBER_QUEUE_CAP,
                })),
            );
        }
        Ok(report)
    }
}

/// Match a concrete dot-delimited topic against an exact topic or `<prefix>.*` wildcard.
#[must_use]
pub fn topic_matches(topic: &str, pattern: &str) -> bool {
    if pattern == topic {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix(".*")
        && let Some(rest) = topic.strip_prefix(prefix)
    {
        return rest.starts_with('.');
    }
    false
}

/// Shared daemon state across `control.sock` worker threads and `owod.sock` bridge.
pub struct DaemonState {
    pub state_dir: PathBuf,
    pub control_socket_path: PathBuf,
    pub started_at: Instant,
    pub shutdown: Arc<AtomicBool>,
    pub active_connections: Arc<AtomicUsize>,
    pub active_jobs: Arc<AtomicUsize>,
    pub owod_connected: Arc<AtomicBool>,
    pub engine: Mutex<PixelEngine>,
    pub hub: EventHub,
    pub logger: Option<Arc<OwoLogger>>,
    pub owo_config_path: Option<PathBuf>,
    next_session_seq: AtomicU64,
}

impl std::fmt::Debug for DaemonState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DaemonState")
            .field("state_dir", &self.state_dir)
            .field("control_socket_path", &self.control_socket_path)
            .field("active_connections", &self.active_connections)
            .field("owod_connected", &self.owod_connected)
            .field("hub", &self.hub)
            .finish()
    }
}

impl DaemonState {
    fn log(
        &self,
        level: LogLevel,
        target: &str,
        event: &str,
        ctx: LogContext<'_>,
        fields: Map<String, Value>,
    ) {
        emit_to(self.logger.as_deref(), level, target, event, ctx, fields);
    }
    fn uptime_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }

    fn next_session_seq(&self) -> u64 {
        self.next_session_seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn next_session_id(&self, pid: i32, seq: u64) -> String {
        format!("ses_{:08x}{:08x}", pid as u32, seq as u32)
    }

    /// Mark an export or render job as in-flight; decrements automatically on drop.
    #[must_use]
    pub fn begin_active_job(&self) -> ActiveJobGuard {
        self.active_jobs.fetch_add(1, Ordering::SeqCst);
        ActiveJobGuard(Arc::clone(&self.active_jobs))
    }

    /// Count of currently active export/render jobs.
    #[must_use]
    pub fn active_jobs(&self) -> usize {
        self.active_jobs.load(Ordering::SeqCst)
    }
}

/// RAII guard tracking an in-flight export or render job for `update.{prepare,drain}` readiness.
#[derive(Debug)]
pub struct ActiveJobGuard(Arc<AtomicUsize>);

impl Drop for ActiveJobGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct ConnectionGuard(Arc<AtomicUsize>);

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct SubscriberGuard {
    state: Arc<DaemonState>,
    sub_id: u64,
}

impl Drop for SubscriberGuard {
    fn drop(&mut self) {
        self.state.hub.remove(self.sub_id);
    }
}

/// Live `libexec/owo-pixeld` Zone B1 control-plane server.
pub struct DaemonServer {
    listener: UnixListener,
    state: Arc<DaemonState>,
    owod_socket_path: Option<PathBuf>,
}

impl DaemonServer {
    /// Validate config, ensure `0700` state dir, and bind `0600` `AF_UNIX` `control.sock`.
    pub fn bind(options: DaemonOptions) -> Result<Self, DaemonError> {
        options.config.validate()?;
        let state_dir = ensure_state_dir(&options.state_dir)?;
        let allowed_roots = match options.allowed_roots_override {
            Some(roots) => roots,
            None => match options.config.export.allowed_roots.as_deref() {
                Some(roots) => roots
                    .iter()
                    .map(|raw| expand_tilde(raw))
                    .collect::<Result<Vec<_>, _>>()?,
                None => default_workspace_export_roots(),
            },
        };
        let mut engine = PixelEngine::with_state_and_config_path(
            options.config,
            allowed_roots,
            &state_dir,
            options.config_path,
        )?;
        engine.set_approval_requirements(options.approval_requirements);

        let listener = bind_secure_unix_listener(&options.control_socket_path)?;
        listener.set_nonblocking(true)?;

        let state = Arc::new(DaemonState {
            state_dir,
            control_socket_path: options.control_socket_path,
            started_at: Instant::now(),
            shutdown: Arc::new(AtomicBool::new(false)),
            active_connections: Arc::new(AtomicUsize::new(0)),
            active_jobs: Arc::new(AtomicUsize::new(0)),
            owod_connected: Arc::new(AtomicBool::new(false)),
            engine: Mutex::new(engine),
            hub: EventHub::default(),
            logger: None,
            owo_config_path: None,
            next_session_seq: AtomicU64::new(0),
        });

        Ok(Self {
            listener,
            state,
            owod_socket_path: options.owod_socket_path,
        })
    }

    /// Attach an explicit [`OwoLogger`] instance (must be called before [`DaemonServer::state`]).
    pub fn with_logger(mut self, logger: Arc<OwoLogger>) -> Result<Self, DaemonError> {
        let st = Arc::get_mut(&mut self.state).ok_or_else(|| {
            DaemonError::ConfigInvalid("with_logger must be called before state() is shared".into())
        })?;
        st.hub.logger = Some(Arc::clone(&logger));
        st.logger = Some(logger);
        Ok(self)
    }

    /// Configure the `~/.config/owo/owo.toml` path monitored for live `[logging]` level reload
    /// (must be called before [`DaemonServer::state`]).
    pub fn with_owo_config_path(mut self, path: PathBuf) -> Result<Self, DaemonError> {
        let st = Arc::get_mut(&mut self.state).ok_or_else(|| {
            DaemonError::ConfigInvalid(
                "with_owo_config_path must be called before state() is shared".into(),
            )
        })?;
        st.owo_config_path = Some(path);
        Ok(self)
    }

    /// Shared handle to daemon state (for graceful shutdown or inspection in tests).
    #[must_use]
    pub fn state(&self) -> Arc<DaemonState> {
        Arc::clone(&self.state)
    }

    /// Run the synchronous `control.sock` accept loop (plus opportunistic `owod.sock` bridge)
    /// until `shutdown` is signalled.
    pub fn serve(self) -> Result<(), DaemonError> {
        let owod_handle = self.spawn_owod_bridge();
        let watcher_handle = self.state.owo_config_path.clone().and_then(|cfg_path| {
            spawn_owo_config_watcher(
                cfg_path,
                self.state.logger.clone(),
                Arc::clone(&self.state.owod_connected),
                Arc::clone(&self.state.shutdown),
            )
        });
        self.state.log(
            LogLevel::Info,
            "pixel::daemon",
            "daemon.started",
            LogContext::default(),
            json_fields(json!({
                "version": DAEMON_VERSION,
                "owod_bridge_enabled": self.owod_socket_path.is_some(),
                "config_watcher_enabled": watcher_handle.is_some(),
            })),
        );

        while !self.state.shutdown.load(Ordering::SeqCst) {
            match self.listener.accept() {
                Ok((stream, _addr)) => {
                    let _ = set_nosigpipe(&stream);
                    let Ok(peer) = verify_peer(&stream) else {
                        self.state.log(
                            LogLevel::Warn,
                            "pixel::control",
                            "client.peer_rejected",
                            LogContext::default(),
                            Map::new(),
                        );
                        drop(stream);
                        continue;
                    };
                    let max_total = MAX_CONNECTIONS + RESERVED_HEALTH_SLOTS;
                    let prev = self.state.active_connections.fetch_add(1, Ordering::SeqCst);
                    if prev >= max_total {
                        self.state.active_connections.fetch_sub(1, Ordering::SeqCst);
                        self.state.log(
                            LogLevel::Warn,
                            "pixel::control",
                            "client.connection_cap_reached",
                            LogContext::default(),
                            json_fields(json!({ "max_total": max_total })),
                        );
                        drop(stream);
                        continue;
                    }
                    // Construct RAII guard before spawn so failed spawns never leak a slot.
                    let guard = ConnectionGuard(Arc::clone(&self.state.active_connections));
                    let state = Arc::clone(&self.state);
                    let _ =
                        thread::Builder::new()
                            .name("owo-pixeld-conn".into())
                            .spawn(move || {
                                let _guard = guard;
                                handle_connection(stream, peer, state);
                            });
                }
                Err(ref err) if err.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(2));
                }
            }
        }

        if let Some(handle) = owod_handle {
            let _ = handle.join();
        }
        if let Some(handle) = watcher_handle {
            let _ = handle.join();
        }
        self.state.log(
            LogLevel::Info,
            "pixel::daemon",
            "daemon.stopped",
            LogContext::default(),
            json_fields(json!({ "uptime_secs": self.state.uptime_secs() })),
        );
        Ok(())
    }

    fn spawn_owod_bridge(&self) -> Option<JoinHandle<()>> {
        let owod_path = self.owod_socket_path.clone()?;
        let state = Arc::clone(&self.state);
        thread::Builder::new()
            .name("owo-pixeld-owod".into())
            .spawn(move || {
                run_owod_bridge(owod_path, state);
            })
            .ok()
    }
}

/// Build the canonical `owo-ctl` SemVer 2.0.0 [`ServerConfig`] for `owo-pixeld`.
#[must_use]
pub fn pixel_server_config() -> ServerConfig {
    ServerConfig {
        daemon_version: DAEMON_VERSION.to_owned(),
        protocol_version: PROTOCOL_VERSION,
        min_protocol_version: MIN_PROTOCOL_VERSION,
        allow_legacy_v1: false,
        max_frame_bytes: MAX_FRAME_BYTES as u32,
        ping_interval_ms: PING_INTERVAL_MS,
        idle_timeout_ms: LIVENESS_TIMEOUT_MS,
        capabilities: vec![
            "events".into(),
            "commands".into(),
            "health".into(),
            CAPABILITY_LIFECYCLE.into(),
            "update".into(),
        ],
    }
}

fn run_owod_bridge(owod_path: PathBuf, state: Arc<DaemonState>) {
    let mut delay_ms: u64 = 50;
    while !state.shutdown.load(Ordering::SeqCst) {
        if let Ok(mut client) = CtlClient::connect(&owod_path, Duration::from_millis(500)) {
            let hello = HelloParams {
                protocol: PROTOCOL_NAME.to_owned(),
                protocol_version: PROTOCOL_VERSION,
                min_protocol_version: MIN_PROTOCOL_VERSION,
                spec_version: None,
                role: PeerRole::Product,
                client: ClientIdentity {
                    service_id: Some(PIXEL_SERVICE_ID.to_owned()),
                    version: DAEMON_VERSION.to_owned(),
                    pid: std::process::id(),
                    instance_id: format!("pixeld_{}", std::process::id()),
                },
                max_frame_bytes: MAX_FRAME_BYTES as u32,
                capabilities: vec![
                    "events".into(),
                    "commands".into(),
                    CAPABILITY_LIFECYCLE.into(),
                    "update".into(),
                ],
            };
            if let Ok(hello_res) = client.handshake(&hello) {
                let approval_reqs = state
                    .engine
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .approval_requirements();
                let reg_val = json!({
                    "service_id": PIXEL_SERVICE_ID,
                    "version": DAEMON_VERSION,
                    "protocol_version": PROTOCOL_VERSION_STR,
                    "negotiated_protocol_version": hello_res.negotiated_protocol_version.to_string(),
                    "pid": std::process::id(),
                    "capabilities": ["events", "commands", CAPABILITY_LIFECYCLE, "update"],
                    "direct_socket_path": state.control_socket_path.to_string_lossy(),
                    "abilities": pixel_ability_manifest_with_approvals(approval_reqs),
                });
                if let Value::Object(reg_map) = reg_val
                    && client.call("register", reg_map).is_ok()
                {
                    delay_ms = 50;
                    state.owod_connected.store(true, Ordering::SeqCst);
                    state.log(
                        LogLevel::Info,
                        "pixel::owod_bridge",
                        "owod.connected",
                        LogContext::default(),
                        json_fields(json!({
                            "negotiated_protocol_version": hello_res.negotiated_protocol_version.to_string(),
                        })),
                    );
                    let _ = send_health_report(&mut client, &state);
                    let _ = client.set_read_timeout(Some(Duration::from_millis(50)));

                    let mut last_hb = Instant::now();
                    while !state.shutdown.load(Ordering::SeqCst) {
                        match client.recv_envelope() {
                            Ok(Envelope::Ping { ts_ms }) => {
                                if client.send_envelope(&Envelope::Pong { ts_ms }).is_err() {
                                    break;
                                }
                            }
                            Ok(Envelope::Req { id, method, params }) => {
                                let dummy_ch = SubscriberChannel::new(1);
                                let req_id_str = id.to_string();
                                let (reply, shutdown_after_flush) =
                                    match handle_request(&method, params, 0, &dummy_ch, &state) {
                                        Ok(outcome) => {
                                            publish_events(&state, &outcome.events, "owod_bridge");
                                            (
                                                Envelope::ResOk {
                                                    id,
                                                    result: outcome.result,
                                                },
                                                outcome.shutdown_after_flush,
                                            )
                                        }
                                        Err(err) => {
                                            state.log(
                                                LogLevel::Warn,
                                                "pixel::rpc",
                                                "rpc.error",
                                                LogContext {
                                                    session_id: None,
                                                    request_id: Some(&req_id_str),
                                                },
                                                json_fields(json!({
                                                    "source": "owod_bridge",
                                                    "method": method,
                                                    "error_code": err.code(),
                                                })),
                                            );
                                            (
                                                Envelope::ResErr {
                                                    id,
                                                    error: err.to_error_object(),
                                                },
                                                false,
                                            )
                                        }
                                    };
                                let send_res = client.send_envelope(&reply);
                                if shutdown_after_flush {
                                    state.shutdown.store(true, Ordering::SeqCst);
                                    break;
                                }
                                if send_res.is_err() {
                                    break;
                                }
                            }
                            Ok(Envelope::Notify { method, params, .. }) => {
                                handle_owod_notify(&method, &params, &state);
                            }
                            Ok(_) => {}
                            Err(DaemonError::Io(ref err))
                                if err.kind() == ErrorKind::WouldBlock
                                    || err.kind() == ErrorKind::TimedOut => {}
                            Err(_) => break,
                        }
                        if last_hb.elapsed() >= Duration::from_millis(PING_INTERVAL_MS) {
                            if send_health_report(&mut client, &state).is_err() {
                                break;
                            }
                            last_hb = Instant::now();
                        }
                    }
                    state.owod_connected.store(false, Ordering::SeqCst);
                    state.log(
                        LogLevel::Info,
                        "pixel::owod_bridge",
                        "owod.disconnected",
                        LogContext::default(),
                        Map::new(),
                    );
                }
            }
        } else {
            state.owod_connected.store(false, Ordering::SeqCst);
        }

        if state.shutdown.load(Ordering::SeqCst) {
            break;
        }
        let deadline = Instant::now() + Duration::from_millis(delay_ms);
        delay_ms = (delay_ms.saturating_mul(2)).min(250);
        while Instant::now() < deadline && !state.shutdown.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(10));
        }
    }
    state.owod_connected.store(false, Ordering::SeqCst);
}

fn handle_owod_notify(method: &str, params: &Map<String, Value>, state: &DaemonState) {
    let is_config_changed = method == "config.changed"
        || (method == "event.emit"
            && params.get("topic").and_then(Value::as_str) == Some("config.changed"));
    if !is_config_changed {
        return;
    }
    let file = params.get("file").and_then(Value::as_str).or_else(|| {
        params
            .get("payload")
            .and_then(Value::as_object)
            .and_then(|p| p.get("file"))
            .and_then(Value::as_str)
    });
    if let Some(f) = file
        && f != "owo.toml"
    {
        return;
    }
    state.log(
        LogLevel::Debug,
        "pixel::owod_bridge",
        "owod.config_changed",
        LogContext::default(),
        json_fields(json!({ "file": file.unwrap_or("owo.toml") })),
    );
    if let (Some(logger), Some(cfg_path)) = (
        resolve_active_logger(state.logger.as_deref()),
        state.owo_config_path.as_deref(),
    ) {
        let _ = reload_level_from_owo_config(logger, cfg_path, "owod_config_changed");
    }
}

fn send_health_report(client: &mut CtlClient, state: &DaemonState) -> Result<(), DaemonError> {
    let val = json!({
        "service_id": PIXEL_SERVICE_ID,
        "status": "healthy",
        "version": DAEMON_VERSION,
        "uptime_secs": state.uptime_secs(),
        "subsystems": build_subsystems(state),
        "heartbeat_age_ms": 0,
        "ui_hang_count": 0,
    });
    let Value::Object(map) = val else {
        return Err(DaemonError::InvalidParams(
            "health.report not object".into(),
        ));
    };
    client.send_notify("health.report", None, Some(now_epoch_ms()), map)
}

fn handle_connection(mut stream: UnixStream, peer: VerifiedPeer, state: Arc<DaemonState>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(HANDSHAKE_TIMEOUT_MS)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(WRITE_TIMEOUT_MS)));

    let seq = state.next_session_seq();
    let session_id = state.next_session_id(peer.pid, seq);

    // Mandatory frame #1 `hello` handshake.
    let Ok(first_env) = read_frame(&mut stream, MAX_FRAME_BYTES) else {
        return;
    };
    let max_frame_bytes = match first_env {
        Envelope::Req { id, method, params } if method == "hello" => {
            let server_cfg = pixel_server_config();
            let snapshot = HelloSnapshot {
                theme_preset: ThemePreset::OwoBrass,
                config_rev: 1,
            };
            match negotiate_hello_params(params, &server_cfg, session_id.clone(), snapshot) {
                Ok(res) => {
                    let negotiated = (res.max_frame_bytes as usize).clamp(4_096, MAX_FRAME_BYTES);
                    let Ok(Value::Object(res_map)) = serde_json::to_value(&res) else {
                        return;
                    };
                    if write_frame(
                        &mut stream,
                        &Envelope::ResOk {
                            id,
                            result: res_map,
                        },
                        negotiated,
                    )
                    .is_err()
                    {
                        return;
                    }
                    state.log(
                        LogLevel::Debug,
                        "pixel::control",
                        "client.connected",
                        LogContext {
                            session_id: Some(&session_id),
                            request_id: None,
                        },
                        json_fields(json!({
                            "peer_pid": peer.pid,
                            "sub_id": seq,
                        })),
                    );
                    negotiated
                }
                Err(err) => {
                    state.log(
                        LogLevel::Warn,
                        "pixel::control",
                        "client.handshake_failed",
                        LogContext {
                            session_id: Some(&session_id),
                            request_id: None,
                        },
                        json_fields(json!({
                            "peer_pid": peer.pid,
                            "error_code": format!("{:?}", err.to_error_object().code),
                        })),
                    );
                    let _ = write_frame(
                        &mut stream,
                        &Envelope::ResErr {
                            id,
                            error: err.to_error_object(),
                        },
                        MAX_FRAME_BYTES,
                    );
                    return;
                }
            }
        }
        Envelope::Req { id, .. } => {
            let _ = write_frame(
                &mut stream,
                &Envelope::ResErr {
                    id,
                    error: ErrorObject::new(ErrorCode::HandshakeRequired, "frame #1 must be hello"),
                },
                MAX_FRAME_BYTES,
            );
            return;
        }
        _ => return,
    };

    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(WRITE_TIMEOUT_MS)));

    let Ok(write_stream_clone) = stream.try_clone() else {
        return;
    };
    let write_lock = Arc::new(Mutex::new(write_stream_clone));

    let channel = SubscriberChannel::new(SUBSCRIBER_QUEUE_CAP);
    let writer_stream = Arc::clone(&write_lock);
    let writer_channel = channel.clone();
    let Ok(writer_handle) = thread::Builder::new()
        .name("owo-pixeld-ev".into())
        .spawn(move || {
            while let Some(env) = writer_channel.recv_next() {
                let mut guard = writer_stream
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if write_frame(&mut *guard, &env, max_frame_bytes).is_err() {
                    writer_channel.close();
                    break;
                }
            }
        })
    else {
        return;
    };

    let _sub_guard = SubscriberGuard {
        state: Arc::clone(&state),
        sub_id: seq,
    };

    while !state.shutdown.load(Ordering::SeqCst) {
        match read_frame(&mut stream, max_frame_bytes) {
            Ok(env) => {
                if !dispatch_envelope(
                    env,
                    seq,
                    &session_id,
                    &channel,
                    &write_lock,
                    max_frame_bytes,
                    &state,
                ) {
                    break;
                }
            }
            Err(DaemonError::Io(ref err))
                if err.kind() == ErrorKind::WouldBlock || err.kind() == ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => break,
        }
    }

    state.hub.remove(seq);
    channel.close();
    let _ = writer_handle.join();
    state.log(
        LogLevel::Debug,
        "pixel::control",
        "client.disconnected",
        LogContext {
            session_id: Some(&session_id),
            request_id: None,
        },
        json_fields(json!({ "sub_id": seq })),
    );
}

fn dispatch_envelope(
    env: Envelope,
    sub_id: u64,
    session_id: &str,
    channel: &SubscriberChannel,
    write_lock: &Arc<Mutex<UnixStream>>,
    max_frame_bytes: usize,
    state: &Arc<DaemonState>,
) -> bool {
    match env {
        Envelope::Ping { ts_ms } => {
            write_env(write_lock, &Envelope::Pong { ts_ms }, max_frame_bytes).is_ok()
        }
        Envelope::Req { id, method, params } => {
            let req_id_str = id.to_string();
            match handle_request(&method, params, sub_id, channel, state) {
                Ok(outcome) => {
                    let ok = write_env(
                        write_lock,
                        &Envelope::ResOk {
                            id,
                            result: outcome.result,
                        },
                        max_frame_bytes,
                    )
                    .is_ok();
                    publish_events(state, &outcome.events, "control_sock");
                    if outcome.shutdown_after_flush {
                        state.shutdown.store(true, Ordering::SeqCst);
                        return false;
                    }
                    ok
                }
                Err(err) => {
                    state.log(
                        LogLevel::Warn,
                        "pixel::rpc",
                        "rpc.error",
                        LogContext {
                            session_id: Some(session_id),
                            request_id: Some(&req_id_str),
                        },
                        json_fields(json!({
                            "source": "control_sock",
                            "method": method,
                            "error_code": err.code(),
                        })),
                    );
                    write_env(
                        write_lock,
                        &Envelope::ResErr {
                            id,
                            error: err.to_error_object(),
                        },
                        max_frame_bytes,
                    )
                    .is_ok()
                }
            }
        }
        _ => true,
    }
}

fn publish_events(state: &DaemonState, events: &[PixelEventNotification], source: &str) {
    for ev in events {
        if let Err(err) = state.hub.publish(ev) {
            state.hub.record_publish_error();
            state.log(
                LogLevel::Error,
                "pixel::event_hub",
                "event_hub.publish_error",
                LogContext::default(),
                json_fields(json!({
                    "source": source,
                    "topic": ev.topic,
                    "seq": ev.seq,
                    "error_code": err.code(),
                })),
            );
        }
    }
}

struct RequestOutcome {
    result: Map<String, Value>,
    events: Vec<PixelEventNotification>,
    shutdown_after_flush: bool,
}

impl RequestOutcome {
    fn ok(result: Map<String, Value>) -> Self {
        Self {
            result,
            events: Vec::new(),
            shutdown_after_flush: false,
        }
    }

    fn with_events(result: Map<String, Value>, events: Vec<PixelEventNotification>) -> Self {
        Self {
            result,
            events,
            shutdown_after_flush: false,
        }
    }

    fn shutdown(result: Map<String, Value>) -> Self {
        Self {
            result,
            events: Vec::new(),
            shutdown_after_flush: true,
        }
    }
}

fn is_export_or_render_command(command: &str) -> bool {
    matches!(
        command,
        "pixel.frame_render"
            | "pixel.export_workspace"
            | "pixel.export_outside_workspace"
            | "pixel.baseline_overwrite"
            | "pixel.doc_save"
    )
}

fn to_obj<T: serde::Serialize>(val: &T) -> Result<Map<String, Value>, DaemonError> {
    let json_val = serde_json::to_value(val)
        .map_err(|err| DaemonError::InvalidParams(format!("encode response: {err}")))?;
    expect_obj(json_val)
}

fn handle_request(
    method: &str,
    params: Map<String, Value>,
    sub_id: u64,
    channel: &SubscriberChannel,
    state: &Arc<DaemonState>,
) -> Result<RequestOutcome, DaemonError> {
    match method {
        "health.get" => {
            let filter = params.get("service_id").and_then(Value::as_str);
            let services = if filter.is_none() || filter == Some(PIXEL_SERVICE_ID) {
                json!([{
                    "service_id": PIXEL_SERVICE_ID,
                    "status": "healthy",
                    "version": DAEMON_VERSION,
                    "protocol_version": PROTOCOL_VERSION_STR,
                    "negotiated_protocol_version": PROTOCOL_VERSION_STR,
                    "protocol_compat": ProtocolCompat::Current,
                    "uptime_secs": state.uptime_secs(),
                    "heartbeat_age_ms": 0,
                    "ui_hang_count": 0,
                    "subsystems": build_subsystems(state),
                }])
            } else {
                json!([])
            };
            let val = json!({
                "daemon_status": "healthy",
                "daemon_uptime_secs": state.uptime_secs(),
                "daemon_version": DAEMON_VERSION,
                "daemon_protocol_version": PROTOCOL_VERSION_STR,
                "daemon_min_protocol_version": MIN_PROTOCOL_VERSION_STR,
                "services": services,
            });
            Ok(RequestOutcome::ok(expect_obj(val)?))
        }
        "abilities.get" => {
            let filter = params.get("service_id").and_then(Value::as_str);
            let products = if filter.is_none() || filter == Some(PIXEL_SERVICE_ID) {
                let approval_reqs = state
                    .engine
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .approval_requirements();
                json!([{
                    "service_id": PIXEL_SERVICE_ID,
                    "online": true,
                    "version": DAEMON_VERSION,
                    "pid": std::process::id(),
                    "protocol_version": PROTOCOL_VERSION_STR,
                    "negotiated_protocol_version": PROTOCOL_VERSION_STR,
                    "protocol_compat": ProtocolCompat::Current,
                    "capabilities": ["events", "commands", "health", CAPABILITY_LIFECYCLE, "update"],
                    "abilities": pixel_ability_manifest_with_approvals(approval_reqs),
                }])
            } else {
                json!([])
            };
            Ok(RequestOutcome::ok(expect_obj(
                json!({ "products": products }),
            )?))
        }
        "lifecycle.close_windows" => {
            let req: LifecycleCloseWindowsParams = serde_json::from_value(Value::Object(params))
                .map_err(|err| {
                    DaemonError::InvalidParams(format!(
                        "invalid lifecycle.close_windows params: {err}"
                    ))
                })?;
            req.validate()?;
            let res = LifecycleCloseWindowsResult {
                closed_count: 0,
                hidden: None,
            };
            res.validate()?;
            Ok(RequestOutcome::ok(to_obj(&res)?))
        }
        "lifecycle.quit" => {
            let req: LifecycleQuitParams =
                serde_json::from_value(Value::Object(params)).map_err(|err| {
                    DaemonError::InvalidParams(format!("invalid lifecycle.quit params: {err}"))
                })?;
            req.validate()?;
            state.log(
                LogLevel::Info,
                "pixel::lifecycle",
                "lifecycle.quit",
                LogContext::default(),
                json_fields(json!({
                    "reason": req.reason,
                    "deadline_ms": req.deadline_ms,
                })),
            );
            let res = LifecycleQuitResult::ack();
            res.validate()?;
            Ok(RequestOutcome::shutdown(to_obj(&res)?))
        }
        "update.prepare" => {
            let req: UpdatePrepareParams =
                serde_json::from_value(Value::Object(params)).map_err(|err| {
                    DaemonError::InvalidParams(format!("invalid update.prepare params: {err}"))
                })?;
            req.validate()?;
            let force = req.force.unwrap_or(false);
            let res = if !force && state.active_jobs() > 0 {
                UpdatePrepareResult {
                    ready: false,
                    busy_reason: Some("active_export_or_render".into()),
                    retry_after_ms: Some(500),
                }
            } else {
                UpdatePrepareResult {
                    ready: true,
                    busy_reason: None,
                    retry_after_ms: None,
                }
            };
            res.validate()?;
            Ok(RequestOutcome::ok(to_obj(&res)?))
        }
        "update.drain" => {
            let req: UpdateDrainParams =
                serde_json::from_value(Value::Object(params)).map_err(|err| {
                    DaemonError::InvalidParams(format!("invalid update.drain params: {err}"))
                })?;
            req.validate()?;
            let force = req.force.unwrap_or(false);
            let deadline_ms = req.effective_deadline_ms().unwrap_or(500);
            // Leave a 100ms margin to flush the drain ACK before the caller's deadline expires.
            let wait_until =
                Instant::now() + Duration::from_millis(deadline_ms.saturating_sub(100));
            while !force && state.active_jobs() > 0 && Instant::now() < wait_until {
                thread::sleep(Duration::from_millis(10));
            }
            if !force && state.active_jobs() > 0 {
                let res = UpdateDrainResult {
                    ready: false,
                    flushed: Some(false),
                    exiting: Some(false),
                    busy_reason: Some("active_export_or_render".into()),
                };
                res.validate()?;
                return Ok(RequestOutcome::ok(to_obj(&res)?));
            }
            state.log(
                LogLevel::Info,
                "pixel::lifecycle",
                "update.drain",
                LogContext::default(),
                json_fields(json!({
                    "target_version": req.target_version,
                    "deadline_ms": deadline_ms,
                    "force": force,
                })),
            );
            let res = UpdateDrainResult {
                ready: true,
                flushed: Some(true),
                exiting: Some(true),
                busy_reason: None,
            };
            res.validate()?;
            Ok(RequestOutcome::shutdown(to_obj(&res)?))
        }
        "event.subscribe" => {
            let topics = extract_topics(&params)?;
            let subscribed = state
                .hub
                .subscribe_channel(sub_id, &topics, channel.clone())?;
            state.log(
                LogLevel::Debug,
                "pixel::event_hub",
                "event_hub.subscribed",
                LogContext::default(),
                json_fields(json!({
                    "sub_id": sub_id,
                    "topic_count": subscribed.len(),
                })),
            );
            Ok(RequestOutcome::ok(expect_obj(
                json!({ "subscribed": subscribed }),
            )?))
        }
        "event.unsubscribe" => {
            let topics = extract_topics(&params)?;
            let subscribed = state.hub.unsubscribe(sub_id, &topics);
            state.log(
                LogLevel::Debug,
                "pixel::event_hub",
                "event_hub.unsubscribed",
                LogContext::default(),
                json_fields(json!({
                    "sub_id": sub_id,
                    "remaining_topics": subscribed.len(),
                })),
            );
            Ok(RequestOutcome::ok(expect_obj(
                json!({ "subscribed": subscribed }),
            )?))
        }
        "command.invoke" => {
            let command = params
                .get("command")
                .and_then(Value::as_str)
                .ok_or_else(|| DaemonError::InvalidParams("missing command".into()))?
                .to_owned();
            let arguments = params
                .get("arguments")
                .and_then(Value::as_object)
                .ok_or_else(|| {
                    DaemonError::InvalidParams("arguments must be a JSON object".into())
                })?
                .clone();
            let started = Instant::now();
            let _job_guard =
                is_export_or_render_command(&command).then(|| state.begin_active_job());
            let (value, events) = {
                let mut eng = state
                    .engine
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                eng.dispatch_command(&command, &arguments, now_epoch_ms())?
            };
            let output = match value {
                Value::Object(map) => map,
                other => {
                    let mut map = Map::new();
                    map.insert("value".into(), other);
                    map
                }
            };
            let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            state.log(
                LogLevel::Debug,
                "pixel::rpc",
                "rpc.dispatch",
                LogContext::default(),
                json_fields(json!({
                    "command": command,
                    "duration_ms": duration_ms,
                    "event_count": events.len(),
                })),
            );
            if matches!(
                command.as_str(),
                "pixel.doc_open"
                    | "pixel.doc_save"
                    | "pixel.export_workspace"
                    | "pixel.export_outside_workspace"
                    | "pixel.baseline_overwrite"
            ) {
                state.log(
                    LogLevel::Debug,
                    "pixel::codec",
                    "codec.completed",
                    LogContext::default(),
                    json_fields(json!({
                        "command": command,
                        "duration_ms": duration_ms,
                    })),
                );
            }
            let res = json!({
                "command": command,
                "service_id": PIXEL_SERVICE_ID,
                "duration_ms": duration_ms,
                "output": output,
            });
            Ok(RequestOutcome::with_events(expect_obj(res)?, events))
        }
        other => Err(DaemonError::MethodNotFound(other.to_owned())),
    }
}

fn extract_topics(params: &Map<String, Value>) -> Result<Vec<String>, DaemonError> {
    let arr = params
        .get("topics")
        .and_then(Value::as_array)
        .ok_or_else(|| DaemonError::InvalidParams("topics must be an array of strings".into()))?;
    if arr.is_empty() || arr.len() > 32 {
        return Err(DaemonError::InvalidParams(
            "topics must contain 1..=32 entries".into(),
        ));
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| DaemonError::InvalidParams("topic must be a string".into()))?;
        out.push(s.to_owned());
    }
    Ok(out)
}

fn build_subsystems(state: &DaemonState) -> Value {
    let (doc_count, lock_active) = {
        let eng = state
            .engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (eng.document_count(), eng.takeover_snapshot().active)
    };
    json!([
        {
            "name": "documents",
            "status": "healthy",
            "detail": format!("open={doc_count}"),
        },
        {
            "name": "takeover_lock",
            "status": "healthy",
            "detail": if lock_active { "active" } else { "idle" },
        },
        {
            "name": "event_hub",
            "status": "healthy",
            "detail": format!(
                "subscribers={} dropped={} lagged={} disconnected={} publish_errors={}",
                state.hub.subscriber_count(),
                state.hub.dropped_total(),
                state.hub.lagged_evictions_total(),
                state.hub.disconnected_evictions_total(),
                state.hub.publish_errors_total()
            ),
        },
        {
            "name": "owod_bridge",
            "status": "healthy",
            "detail": if state.owod_connected.load(Ordering::Relaxed) { "connected" } else { "standalone" },
        }
    ])
}

fn expect_obj(val: Value) -> Result<Map<String, Value>, DaemonError> {
    match val {
        Value::Object(map) => Ok(map),
        _ => Err(DaemonError::InvalidParams("expected JSON object".into())),
    }
}

fn write_env(
    write_lock: &Arc<Mutex<UnixStream>>,
    env: &Envelope,
    max_frame_bytes: usize,
) -> Result<(), DaemonError> {
    let mut guard = write_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    write_frame(&mut *guard, env, max_frame_bytes)
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Write a raw length-prefixed frame (used by tests and CLI probes).
pub fn write_raw_frame<W: Write>(
    writer: &mut W,
    len_header: u32,
    body: &[u8],
) -> std::io::Result<()> {
    writer.write_all(&len_header.to_be_bytes())?;
    writer.write_all(body)?;
    writer.flush()
}
