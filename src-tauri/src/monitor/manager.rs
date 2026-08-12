use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, Mutex};

use super::app_server::{
    DisconnectReason, MonitorEvent, ReadOnlyAppServer, ReadOnlyAppServerConfig,
    ThreadTokenUsageUpdate,
};
use super::quota::normalize_quota_windows;
use super::session::{git_project_for_cwd, GitProject, LocalSessionProvider, LocalSessionSnapshot};
use super::tibo::fetch_tibo_intel;
use super::types::{
    ActivityStatus, ConnectionStatus, DataConfidence, DataState, MonitorContext, MonitorProject,
    MonitorSectionState, MonitorSnapshot,
};

const SNAPSHOT_EVENT: &str = "monitor://snapshot";
const SESSION_REFRESH_INTERVAL: Duration = Duration::from_secs(15);
const RECONNECT_INTERVAL_TICKS: u64 = 2;
const QUOTA_REFRESH_INTERVAL_TICKS: u64 = 20;
const GIT_CACHE_DURATION: Duration = Duration::from_secs(5 * 60);
const LIVE_CONTEXT_DURATION: Duration = Duration::from_secs(2 * 60);
const RECENT_DATA_DURATION: Duration = Duration::from_secs(5 * 60);
const TIBO_POLL_INTERVAL: Duration = Duration::from_secs(2 * 60 * 60);
const TIBO_MANUAL_DEBOUNCE: Duration = Duration::from_secs(30);
const TIBO_LAST_GOOD_DURATION: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MonitorPreferences {
    version: u32,
    always_on_top: bool,
}

impl Default for MonitorPreferences {
    fn default() -> Self {
        Self {
            version: 1,
            always_on_top: true,
        }
    }
}

#[derive(Debug, Clone)]
struct GitCache {
    cwd: String,
    project: Option<GitProject>,
    refreshed_at_ms: i64,
}

pub(crate) struct MonitorManager {
    app: AppHandle,
    snapshot: Mutex<MonitorSnapshot>,
    server: Mutex<Option<ReadOnlyAppServer>>,
    session_provider: Arc<LocalSessionProvider>,
    refresh_lock: Mutex<()>,
    tibo_refresh_lock: Mutex<()>,
    tibo_last_attempt_at_ms: Mutex<Option<i64>>,
    git_cache: Mutex<Option<GitCache>>,
    preferences_path: PathBuf,
    shutting_down: AtomicBool,
}

impl MonitorManager {
    pub(crate) fn new(app: AppHandle, app_data_dir: PathBuf) -> Arc<Self> {
        let preferences_path = app_data_dir.join("monitor-settings.json");
        let preferences = read_preferences(&preferences_path);
        let mut snapshot = MonitorSnapshot::default();
        snapshot.always_on_top = preferences.always_on_top;
        snapshot.captured_at = now_ms();
        Arc::new(Self {
            app,
            snapshot: Mutex::new(snapshot),
            server: Mutex::new(None),
            session_provider: Arc::new(LocalSessionProvider::new()),
            refresh_lock: Mutex::new(()),
            tibo_refresh_lock: Mutex::new(()),
            tibo_last_attempt_at_ms: Mutex::new(None),
            git_cache: Mutex::new(None),
            preferences_path,
            shutting_down: AtomicBool::new(false),
        })
    }

    pub(crate) fn start(self: &Arc<Self>) {
        let manager = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let _ = manager.refresh_all().await;
            let mut interval = tokio::time::interval(SESSION_REFRESH_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut tick = 0_u64;
            loop {
                interval.tick().await;
                if manager.shutting_down.load(Ordering::SeqCst) {
                    break;
                }
                tick = tick.wrapping_add(1);
                manager.refresh_local_session().await;

                let connected = manager.server.lock().await.is_some();
                if (!connected && tick % RECONNECT_INTERVAL_TICKS == 0)
                    || tick % QUOTA_REFRESH_INTERVAL_TICKS == 0
                {
                    let _ = manager.refresh_remote().await;
                }
            }
        });

        let manager = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            manager.refresh_tibo().await;
            let mut interval = tokio::time::interval(TIBO_POLL_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            // `interval` ticks immediately once; consume that tick because startup was
            // explicitly refreshed above.
            interval.tick().await;
            loop {
                interval.tick().await;
                if manager.shutting_down.load(Ordering::SeqCst) {
                    break;
                }
                manager.refresh_tibo().await;
            }
        });
    }

    pub(crate) async fn snapshot(&self) -> MonitorSnapshot {
        let mut snapshot = self.snapshot.lock().await.clone();
        snapshot.captured_at = now_ms();
        snapshot
    }

    pub(crate) async fn refresh_all(self: &Arc<Self>) -> MonitorSnapshot {
        let _refresh = self.refresh_lock.lock().await;
        self.refresh_remote_inner().await;
        self.refresh_local_session_inner().await;
        let snapshot = self.emit_snapshot().await;
        // Public-intel network I/O is intentionally detached so a slow or failed
        // third-party endpoint cannot delay Codex status refreshes.
        let manager = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            manager.refresh_tibo().await;
        });
        snapshot
    }

    pub(crate) async fn set_always_on_top(&self, enabled: bool) -> MonitorSnapshot {
        {
            let mut snapshot = self.snapshot.lock().await;
            snapshot.always_on_top = enabled;
            snapshot.captured_at = now_ms();
        }
        write_preferences(
            &self.preferences_path,
            &MonitorPreferences {
                always_on_top: enabled,
                ..MonitorPreferences::default()
            },
        );
        self.emit_snapshot().await
    }

    pub(crate) async fn shutdown(&self) {
        if self.shutting_down.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(server) = self.server.lock().await.take() {
            server.shutdown().await;
        }
    }

    async fn refresh_remote(self: &Arc<Self>) -> MonitorSnapshot {
        let _refresh = self.refresh_lock.lock().await;
        self.refresh_remote_inner().await;
        self.emit_snapshot().await
    }

    async fn refresh_tibo(self: &Arc<Self>) {
        let _refresh = self.tibo_refresh_lock.lock().await;
        let now = now_ms();
        {
            let mut last_attempt = self.tibo_last_attempt_at_ms.lock().await;
            if last_attempt.is_some_and(|last| {
                now.saturating_sub(last) < TIBO_MANUAL_DEBOUNCE.as_millis() as i64
            }) {
                return;
            }
            *last_attempt = Some(now);
        }

        let result = tauri::async_runtime::spawn_blocking(fetch_tibo_intel).await;
        let mut snapshot = self.snapshot.lock().await;
        match result {
            Ok(Ok(intel)) => snapshot.tibo_intel = intel,
            Ok(Err(error)) => {
                let last_success = snapshot.tibo_intel.state.updated_at;
                snapshot.tibo_intel.state =
                    tibo_failure_state(last_success, now, sanitize_tibo_error(&error));
                snapshot.tibo_intel.checked_at = Some(now);
                if last_success.is_none() {
                    snapshot.tibo_intel.signal = super::types::TiboSignal::Unknown;
                    snapshot.tibo_intel.summary = "暂时无法检查 Tibo 的公开动态".to_string();
                }
            }
            Err(_) => {
                let last_success = snapshot.tibo_intel.state.updated_at;
                snapshot.tibo_intel.state =
                    tibo_failure_state(last_success, now, "公开动态检查任务未完成".to_string());
                snapshot.tibo_intel.checked_at = Some(now);
                if last_success.is_none() {
                    snapshot.tibo_intel.signal = super::types::TiboSignal::Unknown;
                    snapshot.tibo_intel.summary = "暂时无法检查 Tibo 的公开动态".to_string();
                }
            }
        }
        snapshot.captured_at = now_ms();
        drop(snapshot);
        self.emit_snapshot().await;
    }

    async fn refresh_remote_inner(self: &Arc<Self>) {
        let server = match self.ensure_connected().await {
            Ok(server) => server,
            Err(error) => {
                let mut snapshot = self.snapshot.lock().await;
                snapshot.connection.status = ConnectionStatus::Error;
                snapshot.connection.codex_detected = error != "未检测到 Codex CLI";
                snapshot.connection.app_server_running = false;
                snapshot.connection.initialized = false;
                snapshot.connection.error = Some(error.clone());
                snapshot.quota_state =
                    failure_state(&snapshot.quota_state, !snapshot.quotas.is_empty(), error);
                snapshot.captured_at = now_ms();
                return;
            }
        };

        let account_result = server.account_read().await;
        {
            let mut snapshot = self.snapshot.lock().await;
            snapshot.connection.account_read_succeeded = Some(account_result.is_ok());
            if let Ok(account) = account_result.as_ref() {
                snapshot.connection.codex_logged_in = account_login_state(account);
                mark_rpc_success(&mut snapshot, "account/read");
            }
        }

        match server.rate_limits_read().await {
            Ok(response) => {
                let windows = normalize_quota_windows(&response);
                let now = now_ms();
                let mut snapshot = self.snapshot.lock().await;
                // A successful complete read is authoritative: an absent window is absent,
                // not a reason to resurrect an older cached lane.
                snapshot.quotas = windows;
                snapshot.quota_state = MonitorSectionState {
                    state: DataState::Fresh,
                    updated_at: Some(now),
                    error: None,
                };
                snapshot.connection.rate_limits_read_succeeded = Some(true);
                snapshot.connection.status = ConnectionStatus::Connected;
                snapshot.connection.error = None;
                mark_rpc_success(&mut snapshot, "account/rateLimits/read");
                snapshot.last_updated_at = Some(now);
                snapshot.captured_at = now;
            }
            Err(error) => {
                let mut snapshot = self.snapshot.lock().await;
                snapshot.connection.rate_limits_read_succeeded = Some(false);
                snapshot.quota_state = failure_state(
                    &snapshot.quota_state,
                    !snapshot.quotas.is_empty(),
                    format!("额度暂时无法更新：{error}"),
                );
                snapshot.captured_at = now_ms();
            }
        }
    }

    async fn ensure_connected(self: &Arc<Self>) -> Result<ReadOnlyAppServer, String> {
        let mut server_guard = self.server.lock().await;
        if let Some(server) = server_guard.as_ref() {
            return Ok(server.clone());
        }

        {
            let mut snapshot = self.snapshot.lock().await;
            snapshot.connection.status = ConnectionStatus::Connecting;
            snapshot.connection.error = None;
            snapshot.captured_at = now_ms();
        }

        let config = ReadOnlyAppServerConfig {
            working_directory: std::env::current_dir().ok(),
            ..ReadOnlyAppServerConfig::default()
        };
        let (server, events) = ReadOnlyAppServer::spawn(config)
            .await
            .map_err(classify_connection_error)?;
        let version = server.codex_version();
        *server_guard = Some(server.clone());
        drop(server_guard);

        {
            let mut snapshot = self.snapshot.lock().await;
            snapshot.connection.status = ConnectionStatus::Connected;
            snapshot.connection.codex_detected = true;
            snapshot.connection.codex_version = version;
            snapshot.connection.app_server_running = true;
            snapshot.connection.initialized = true;
            snapshot.connection.error = None;
            snapshot.captured_at = now_ms();
        }
        self.spawn_event_loop(events);
        Ok(server)
    }

    fn spawn_event_loop(self: &Arc<Self>, mut events: mpsc::UnboundedReceiver<MonitorEvent>) {
        let manager = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            while let Some(event) = events.recv().await {
                let disconnected = matches!(event, MonitorEvent::Disconnected { .. });
                manager.handle_event(event).await;
                if disconnected {
                    break;
                }
            }
        });
    }

    async fn handle_event(self: &Arc<Self>, event: MonitorEvent) {
        let now = now_ms();
        let mut refresh_quota = false;
        let disconnected = matches!(&event, MonitorEvent::Disconnected { .. });
        {
            let mut snapshot = self.snapshot.lock().await;
            match event {
                MonitorEvent::Connected { codex_version } => {
                    snapshot.connection.status = ConnectionStatus::Connected;
                    snapshot.connection.codex_detected = true;
                    snapshot.connection.codex_version = codex_version;
                    snapshot.connection.app_server_running = true;
                    snapshot.connection.initialized = true;
                    mark_event(&mut snapshot, "connection/connected", now);
                }
                MonitorEvent::Disconnected { reason } => {
                    snapshot.connection.status = ConnectionStatus::Disconnected;
                    snapshot.connection.app_server_running = false;
                    snapshot.connection.initialized = false;
                    snapshot.connection.error = Some(disconnect_message(reason));
                    if !snapshot.quotas.is_empty() {
                        snapshot.quota_state.state = DataState::LastGood;
                        snapshot.quota_state.error = Some("与本机 Codex 的连接已断开".to_string());
                        for window in &mut snapshot.quotas {
                            window.confidence = DataConfidence::Recent;
                        }
                    }
                    mark_app_server_context_last_good(&mut snapshot, now);
                    snapshot.activity = ActivityStatus::Unknown;
                    mark_event(&mut snapshot, "connection/disconnected", now);
                }
                MonitorEvent::RateLimitsUpdated { .. } => {
                    mark_event(&mut snapshot, "account/rateLimits/updated", now);
                    refresh_quota = true;
                }
                MonitorEvent::ThreadTokenUsageUpdated { thread_id, usage } => {
                    apply_live_context(&mut snapshot, &thread_id, usage, now);
                    mark_event(&mut snapshot, "thread/tokenUsage/updated", now);
                }
                MonitorEvent::ThreadStatusChanged { thread_id, status } => {
                    snapshot.activity = activity_from_status(status.as_deref());
                    attach_thread_id(&mut snapshot, &thread_id);
                    mark_event(&mut snapshot, "thread/status/changed", now);
                }
                MonitorEvent::TurnStarted { thread_id, .. } => {
                    snapshot.activity = ActivityStatus::Working;
                    attach_thread_id(&mut snapshot, &thread_id);
                    mark_event(&mut snapshot, "turn/started", now);
                }
                MonitorEvent::TurnCompleted { thread_id, .. } => {
                    snapshot.activity = ActivityStatus::Idle;
                    attach_thread_id(&mut snapshot, &thread_id);
                    mark_event(&mut snapshot, "turn/completed", now);
                }
                MonitorEvent::ThreadNameUpdated {
                    thread_id,
                    thread_name,
                } => {
                    attach_thread_id(&mut snapshot, &thread_id);
                    if let Some(project) = snapshot.project.as_mut() {
                        project.thread_name = thread_name.clone();
                        if thread_name.is_some() {
                            project.name = thread_name;
                        }
                    }
                    mark_event(&mut snapshot, "thread/name/updated", now);
                }
            }
            snapshot.captured_at = now;
        }

        if disconnected {
            self.server.lock().await.take();
        }
        self.emit_snapshot().await;
        if refresh_quota {
            let manager = Arc::clone(self);
            tauri::async_runtime::spawn(async move {
                let _ = manager.refresh_remote().await;
            });
        }
    }

    async fn refresh_local_session(&self) {
        self.refresh_local_session_inner().await;
        self.emit_snapshot().await;
    }

    async fn refresh_local_session_inner(&self) {
        let provider = Arc::clone(&self.session_provider);
        let result = tauri::async_runtime::spawn_blocking(move || provider.refresh_if_due()).await;
        match result {
            Ok(Ok(Some(session))) => self.apply_local_session(session).await,
            Ok(Ok(None)) => {
                let mut snapshot = self.snapshot.lock().await;
                let now = now_ms();
                age_snapshot_without_session(&mut snapshot, now);
                snapshot.captured_at = now;
            }
            Ok(Err(error)) => {
                let mut snapshot = self.snapshot.lock().await;
                if snapshot.context.is_some() {
                    snapshot.context_state =
                        failure_state(&snapshot.context_state, true, error.clone());
                }
                if snapshot.project.is_some() {
                    snapshot.project_state = failure_state(&snapshot.project_state, true, error);
                }
                snapshot.captured_at = now_ms();
            }
            Err(error) => {
                let error = error.to_string();
                let mut snapshot = self.snapshot.lock().await;
                if snapshot.context.is_some() {
                    snapshot.context_state =
                        failure_state(&snapshot.context_state, true, error.clone());
                }
                if snapshot.project.is_some() {
                    snapshot.project_state = failure_state(&snapshot.project_state, true, error);
                }
                snapshot.captured_at = now_ms();
            }
        }
        let mut snapshot = self.snapshot.lock().await;
        age_quota_cache(&mut snapshot, now_ms());
    }

    async fn apply_local_session(&self, session: LocalSessionSnapshot) {
        let git = self.git_for_session(session.cwd.as_deref()).await;
        let now = now_ms();
        let source = "local-session".to_string();
        let context = local_session_context(&session, source.clone());

        let project_name = session
            .thread_name
            .clone()
            .or_else(|| git.as_ref().map(|project| project.repository.clone()))
            .or_else(|| session.cwd.as_deref().and_then(path_last_component));
        let has_project = session.cwd.is_some()
            || session.model.is_some()
            || session.thread_id.is_some()
            || project_name.is_some();
        let project = has_project.then(|| MonitorProject {
            name: project_name,
            cwd: session.cwd.clone(),
            repository: git.as_ref().map(|project| project.repository.clone()),
            branch: git.as_ref().and_then(|project| project.branch.clone()),
            thread_id: session.thread_id,
            thread_name: session.thread_name,
            model: session.model,
            last_activity_at: session.last_activity_at_ms,
            confidence: session.confidence,
            source,
        });

        let mut snapshot = self.snapshot.lock().await;
        // A live app-server token event is fresher than the local JSONL fallback.
        let keep_live = snapshot.context.as_ref().is_some_and(|value| {
            value.confidence == DataConfidence::Live
                && value.updated_at.is_some_and(|updated_at| {
                    now.saturating_sub(updated_at) < LIVE_CONTEXT_DURATION.as_millis() as i64
                })
        });
        if !keep_live {
            snapshot.context = context;
            snapshot.context_state = section_for_confidence(
                snapshot.context.as_ref().map(|value| value.confidence),
                session.last_activity_at_ms,
            );
        }
        snapshot.project = project;
        snapshot.project_state = section_for_confidence(
            snapshot.project.as_ref().map(|value| value.confidence),
            session.last_activity_at_ms,
        );
        snapshot.last_updated_at =
            max_option(snapshot.last_updated_at, session.last_activity_at_ms);
        snapshot.captured_at = now;
    }

    async fn git_for_session(&self, cwd: Option<&str>) -> Option<GitProject> {
        let cwd = cwd?.trim();
        if cwd.is_empty() {
            return None;
        }
        let now = now_ms();
        {
            let cache = self.git_cache.lock().await;
            if let Some(cache) = cache.as_ref() {
                if cache.cwd == cwd
                    && now.saturating_sub(cache.refreshed_at_ms)
                        < GIT_CACHE_DURATION.as_millis() as i64
                {
                    return cache.project.clone();
                }
            }
        }
        let path = PathBuf::from(cwd);
        let project = tauri::async_runtime::spawn_blocking(move || git_project_for_cwd(&path))
            .await
            .ok()
            .flatten();
        *self.git_cache.lock().await = Some(GitCache {
            cwd: cwd.to_string(),
            project: project.clone(),
            refreshed_at_ms: now,
        });
        project
    }

    async fn emit_snapshot(&self) -> MonitorSnapshot {
        let snapshot = self.snapshot().await;
        let _ = self.app.emit(SNAPSHOT_EVENT, &snapshot);
        snapshot
    }
}

fn local_session_context(session: &LocalSessionSnapshot, source: String) -> Option<MonitorContext> {
    let total = session.total_token_usage.as_ref();
    let last = session.last_token_usage.as_ref();
    let context_usage = last
        .filter(|usage| usage.total_tokens.is_some_and(|tokens| tokens > 0))
        .or(total);
    match (
        context_usage.and_then(|usage| usage.total_tokens),
        session.model_context_window.filter(|value| *value > 0),
    ) {
        (Some(total_tokens), Some(context_window)) if total_tokens >= 0 => Some(MonitorContext {
            total_tokens: Some(total_tokens),
            context_window: Some(context_window),
            input_tokens: context_usage.and_then(|usage| usage.input_tokens),
            cached_input_tokens: context_usage.and_then(|usage| usage.cached_input_tokens),
            output_tokens: context_usage.and_then(|usage| usage.output_tokens),
            reasoning_output_tokens: context_usage.and_then(|usage| usage.reasoning_output_tokens),
            confidence: session.confidence,
            source,
            updated_at: session.last_activity_at_ms,
        }),
        _ => None,
    }
}

fn apply_live_context(
    snapshot: &mut MonitorSnapshot,
    thread_id: &str,
    usage: ThreadTokenUsageUpdate,
    now: i64,
) {
    let context_usage = if usage.last.total_tokens.is_some_and(|tokens| tokens > 0) {
        &usage.last
    } else {
        &usage.total
    };
    let total_tokens = u64_to_i64(context_usage.total_tokens);
    let context_window = u64_to_i64(usage.model_context_window).filter(|value| *value > 0);
    snapshot.context = match (total_tokens, context_window) {
        (Some(total_tokens), Some(context_window)) => Some(MonitorContext {
            total_tokens: Some(total_tokens),
            context_window: Some(context_window),
            input_tokens: u64_to_i64(context_usage.input_tokens),
            cached_input_tokens: u64_to_i64(context_usage.cached_input_tokens),
            output_tokens: u64_to_i64(context_usage.output_tokens),
            reasoning_output_tokens: u64_to_i64(context_usage.reasoning_output_tokens),
            confidence: DataConfidence::Live,
            source: "app-server-event".to_string(),
            updated_at: Some(now),
        }),
        _ => None,
    };
    snapshot.context_state = if snapshot.context.is_some() {
        MonitorSectionState {
            state: DataState::Fresh,
            updated_at: Some(now),
            error: None,
        }
    } else {
        MonitorSectionState::unavailable()
    };
    attach_thread_id(snapshot, thread_id);
    snapshot.last_updated_at = Some(now);
}

fn attach_thread_id(snapshot: &mut MonitorSnapshot, thread_id: &str) {
    let thread_id = thread_id.trim();
    if thread_id.is_empty() {
        return;
    }
    if let Some(project) = snapshot.project.as_mut() {
        project.thread_id = Some(thread_id.to_string());
    }
}

fn activity_from_status(status: Option<&str>) -> ActivityStatus {
    match status.unwrap_or_default().to_ascii_lowercase().as_str() {
        "active" | "running" | "working" | "inprogress" | "in_progress" => ActivityStatus::Working,
        "idle" | "completed" | "complete" | "inactive" => ActivityStatus::Idle,
        _ => ActivityStatus::Unknown,
    }
}

fn account_login_state(value: &serde_json::Value) -> Option<bool> {
    let object = value.as_object()?;
    object
        .get("account")
        .or_else(|| object.get("currentAccount"))
        .or_else(|| object.get("current_account"))
        .map(|account| !account.is_null())
}

fn mark_rpc_success(snapshot: &mut MonitorSnapshot, method: &str) {
    let now = now_ms();
    snapshot.connection.last_successful_rpc = Some(method.to_string());
    snapshot.connection.last_successful_rpc_at = Some(now);
}

fn mark_event(snapshot: &mut MonitorSnapshot, method: &str, now: i64) {
    snapshot.connection.last_event = Some(method.to_string());
    snapshot.connection.last_event_at = Some(now);
}

fn disconnect_message(reason: DisconnectReason) -> String {
    match reason {
        DisconnectReason::Shutdown => "本地 Codex 连接已关闭",
        DisconnectReason::EndOfStream => "本地 Codex app-server 已退出",
        DisconnectReason::ReadFailed | DisconnectReason::WriteFailed => "无法与本地 Codex 通信",
        DisconnectReason::RequestTimedOut => "本地 Codex 响应超时，正在重新连接",
        DisconnectReason::InvalidProtocol => "本地 Codex 协议响应无效",
    }
    .to_string()
}

fn classify_connection_error(error: String) -> String {
    if error.contains("not found") || error.contains("was not found") {
        "未检测到 Codex CLI".to_string()
    } else if error.contains("initialization") {
        "无法连接本机 Codex".to_string()
    } else {
        error
    }
}

fn failure_state(
    previous: &MonitorSectionState,
    has_last_good: bool,
    error: String,
) -> MonitorSectionState {
    MonitorSectionState {
        state: if previous.state == DataState::Stale {
            DataState::Stale
        } else if has_last_good {
            DataState::LastGood
        } else {
            DataState::Error
        },
        updated_at: previous.updated_at,
        error: Some(error),
    }
}

fn mark_app_server_context_last_good(snapshot: &mut MonitorSnapshot, now: i64) {
    let Some(context) = snapshot.context.as_mut() else {
        return;
    };
    if context.source != "app-server-event" {
        return;
    }
    context.confidence = confidence_for_age(context.updated_at, now);
    snapshot.context_state = state_for_cached_data(
        context.confidence,
        context.updated_at,
        "与本机 Codex 的实时连接已断开",
    );
}

fn age_snapshot_without_session(snapshot: &mut MonitorSnapshot, now: i64) {
    if let Some(context) = snapshot.context.as_mut() {
        let live_is_current = context.confidence == DataConfidence::Live
            && context.updated_at.is_some_and(|updated_at| {
                now.saturating_sub(updated_at) < LIVE_CONTEXT_DURATION.as_millis() as i64
            })
            && snapshot.connection.status == ConnectionStatus::Connected;
        if !live_is_current {
            context.confidence = confidence_for_age(context.updated_at, now);
            snapshot.context_state = state_for_cached_data(
                context.confidence,
                context.updated_at,
                "没有检测到更新中的本地会话",
            );
        }
    } else {
        snapshot.context_state = MonitorSectionState::unavailable();
    }

    if let Some(project) = snapshot.project.as_mut() {
        project.confidence = confidence_for_age(project.last_activity_at, now);
        snapshot.project_state = state_for_cached_data(
            project.confidence,
            project.last_activity_at,
            "没有检测到更新中的本地会话",
        );
    } else {
        snapshot.project_state = MonitorSectionState::unavailable();
    }
}

fn age_quota_cache(snapshot: &mut MonitorSnapshot, now: i64) {
    if snapshot.quotas.is_empty()
        || !matches!(
            snapshot.quota_state.state,
            DataState::LastGood | DataState::Stale
        )
    {
        return;
    }

    let confidence = confidence_for_age(snapshot.quota_state.updated_at, now);
    if confidence == DataConfidence::Recent {
        for window in &mut snapshot.quotas {
            window.confidence = DataConfidence::Recent;
        }
        return;
    }

    snapshot.quota_state.state = DataState::Stale;
    snapshot.quota_state.error = Some("额度数据可能已过期".to_string());
    for window in &mut snapshot.quotas {
        window.confidence = DataConfidence::Stale;
    }
}

fn confidence_for_age(updated_at: Option<i64>, now: i64) -> DataConfidence {
    let Some(updated_at) = updated_at else {
        return DataConfidence::Unknown;
    };
    let tolerance = RECENT_DATA_DURATION.as_millis() as i64;
    if updated_at > now.saturating_add(tolerance) {
        return DataConfidence::Unknown;
    }
    if now.saturating_sub(updated_at) <= tolerance {
        DataConfidence::Recent
    } else {
        DataConfidence::Stale
    }
}

fn state_for_cached_data(
    confidence: DataConfidence,
    updated_at: Option<i64>,
    last_good_error: &str,
) -> MonitorSectionState {
    match confidence {
        DataConfidence::Live => MonitorSectionState {
            state: DataState::Fresh,
            updated_at,
            error: None,
        },
        DataConfidence::Recent => MonitorSectionState {
            state: DataState::LastGood,
            updated_at,
            error: Some(last_good_error.to_string()),
        },
        DataConfidence::Stale => MonitorSectionState {
            state: DataState::Stale,
            updated_at,
            error: Some("数据可能已过期".to_string()),
        },
        DataConfidence::Unknown => MonitorSectionState::unavailable(),
    }
}

fn section_for_confidence(
    confidence: Option<DataConfidence>,
    updated_at: Option<i64>,
) -> MonitorSectionState {
    match confidence {
        Some(DataConfidence::Live | DataConfidence::Recent) => MonitorSectionState {
            state: DataState::Fresh,
            updated_at,
            error: None,
        },
        Some(DataConfidence::Stale) => MonitorSectionState {
            state: DataState::Stale,
            updated_at,
            error: Some("数据可能已过期".to_string()),
        },
        Some(DataConfidence::Unknown) | None => MonitorSectionState::unavailable(),
    }
}

fn path_last_component(path: &str) -> Option<String> {
    Path::new(path)
        .file_name()
        .and_then(|value| value.to_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn u64_to_i64(value: Option<u64>) -> Option<i64> {
    value.and_then(|value| i64::try_from(value).ok())
}

fn max_option(left: Option<i64>, right: Option<i64>) -> Option<i64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

fn tibo_failure_state(
    last_success_at: Option<i64>,
    now: i64,
    error: String,
) -> MonitorSectionState {
    let Some(last_success_at) = last_success_at else {
        return MonitorSectionState {
            state: DataState::Error,
            updated_at: None,
            error: Some(error),
        };
    };
    let age = now.saturating_sub(last_success_at);
    MonitorSectionState {
        state: if age <= TIBO_LAST_GOOD_DURATION.as_millis() as i64 {
            DataState::LastGood
        } else {
            DataState::Stale
        },
        updated_at: Some(last_success_at),
        error: Some(error),
    }
}

fn sanitize_tibo_error(error: &str) -> String {
    let value: String = error
        .chars()
        .filter(|ch| !ch.is_control())
        .take(160)
        .collect();
    if value.trim().is_empty() {
        "公开动态暂时无法更新".to_string()
    } else {
        value
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}

fn read_preferences(path: &Path) -> MonitorPreferences {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_preferences(path: &Path, preferences: &MonitorPreferences) {
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(data) = serde_json::to_vec_pretty(preferences) else {
        return;
    };
    let _ = fs::write(path, data);
}

#[cfg(test)]
mod tests {
    use super::{
        account_login_state, activity_from_status, age_quota_cache, age_snapshot_without_session,
        apply_live_context, confidence_for_age, failure_state, local_session_context,
        path_last_component, section_for_confidence, tibo_failure_state, RECENT_DATA_DURATION,
    };
    use crate::monitor::app_server::{ThreadTokenUsageUpdate, TokenBreakdown};
    use crate::monitor::session::{LocalSessionSnapshot, LocalSessionSource, LocalTokenUsage};
    use crate::monitor::types::{
        ActivityStatus, ConnectionStatus, DataConfidence, DataState, MonitorContext,
        MonitorProject, MonitorSectionState, MonitorSnapshot,
    };

    #[test]
    fn activity_mapping_is_conservative() {
        assert_eq!(
            activity_from_status(Some("running")),
            ActivityStatus::Working
        );
        assert_eq!(
            activity_from_status(Some("completed")),
            ActivityStatus::Idle
        );
        assert_eq!(
            activity_from_status(Some("mystery")),
            ActivityStatus::Unknown
        );
    }

    #[test]
    fn stale_session_never_presents_as_fresh() {
        assert_eq!(
            section_for_confidence(Some(DataConfidence::Stale), Some(1)).state,
            DataState::Stale
        );
        assert_eq!(
            section_for_confidence(Some(DataConfidence::Unknown), None).state,
            DataState::Unavailable
        );
    }

    #[test]
    fn project_fallback_uses_only_path_component() {
        assert_eq!(
            path_last_component(r"C:\work\monitor"),
            Some("monitor".to_string())
        );
    }

    #[test]
    fn cached_data_ages_from_recent_to_stale_without_becoming_zero() {
        let now = 1_000_000_i64;
        let old = now - RECENT_DATA_DURATION.as_millis() as i64 - 1;
        let mut snapshot = MonitorSnapshot::default();
        snapshot.connection.status = ConnectionStatus::Disconnected;
        snapshot.context = Some(MonitorContext {
            total_tokens: Some(51_700),
            context_window: Some(258_400),
            input_tokens: None,
            cached_input_tokens: None,
            output_tokens: None,
            reasoning_output_tokens: None,
            confidence: DataConfidence::Live,
            source: "app-server-event".to_string(),
            updated_at: Some(old),
        });
        snapshot.project = Some(MonitorProject {
            name: Some("Monitor".to_string()),
            cwd: Some(r"C:\work\monitor".to_string()),
            repository: Some("monitor".to_string()),
            branch: Some("main".to_string()),
            thread_id: None,
            thread_name: None,
            model: None,
            last_activity_at: Some(old),
            confidence: DataConfidence::Recent,
            source: "local-session".to_string(),
        });

        age_snapshot_without_session(&mut snapshot, now);

        assert_eq!(snapshot.context_state.state, DataState::Stale);
        assert_eq!(snapshot.project_state.state, DataState::Stale);
        assert_eq!(snapshot.context.unwrap().total_tokens, Some(51_700));
    }

    #[test]
    fn failed_refresh_preserves_an_existing_stale_state() {
        let previous = MonitorSectionState {
            state: DataState::Stale,
            updated_at: Some(10),
            error: None,
        };
        let state = failure_state(&previous, true, "temporary failure".to_string());
        assert_eq!(state.state, DataState::Stale);
        assert_eq!(state.updated_at, Some(10));
    }

    #[test]
    fn quota_last_good_ages_independently_of_local_session_presence() {
        let now = 1_000_000_i64;
        let old = now - RECENT_DATA_DURATION.as_millis() as i64 - 1;
        let mut snapshot = MonitorSnapshot::default();
        snapshot.quota_state = MonitorSectionState {
            state: DataState::LastGood,
            updated_at: Some(old),
            error: Some("temporary failure".to_string()),
        };
        snapshot.quotas.push(crate::monitor::types::QuotaWindow {
            id: "weekly".to_string(),
            label: "Weekly".to_string(),
            used_percent: Some(40.0),
            remaining_percent: Some(60.0),
            window_duration_mins: Some(10_080),
            resets_at: None,
            source: crate::monitor::types::QuotaSource::Secondary,
            available: true,
            confidence: DataConfidence::Live,
        });

        age_quota_cache(&mut snapshot, now);

        assert_eq!(snapshot.quota_state.state, DataState::Stale);
        assert_eq!(snapshot.quotas[0].confidence, DataConfidence::Stale);
        assert_eq!(snapshot.quotas[0].remaining_percent, Some(60.0));
    }

    #[test]
    fn future_or_missing_timestamps_are_unknown() {
        let tolerance = RECENT_DATA_DURATION.as_millis() as i64;
        assert_eq!(confidence_for_age(None, 100), DataConfidence::Unknown);
        assert_eq!(
            confidence_for_age(Some(100 + tolerance + 1), 100),
            DataConfidence::Unknown
        );
    }

    #[test]
    fn account_login_state_uses_only_presence_metadata() {
        assert_eq!(
            account_login_state(&serde_json::json!({ "account": { "type": "chatgpt" } })),
            Some(true)
        );
        assert_eq!(
            account_login_state(&serde_json::json!({ "account": null })),
            Some(false)
        );
        assert_eq!(account_login_state(&serde_json::json!({})), None);
    }

    #[test]
    fn context_capacity_prefers_last_usage_over_lifetime_total() {
        let mut snapshot = MonitorSnapshot::default();
        apply_live_context(
            &mut snapshot,
            "thread-1",
            ThreadTokenUsageUpdate {
                total: TokenBreakdown {
                    total_tokens: Some(35_000_000),
                    ..TokenBreakdown::default()
                },
                last: TokenBreakdown {
                    total_tokens: Some(190_000),
                    input_tokens: Some(180_000),
                    ..TokenBreakdown::default()
                },
                model_context_window: Some(258_400),
            },
            100,
        );

        let context = snapshot.context.expect("context");
        assert_eq!(context.total_tokens, Some(190_000));
        assert_eq!(context.input_tokens, Some(180_000));
        assert_eq!(context.context_window, Some(258_400));
    }

    #[test]
    fn local_context_also_prefers_last_usage_over_lifetime_total() {
        let session = LocalSessionSnapshot {
            thread_id: None,
            thread_name: None,
            cwd: None,
            model: None,
            last_activity_at_ms: Some(100),
            total_token_usage: Some(LocalTokenUsage {
                total_tokens: Some(35_000_000),
                input_tokens: None,
                cached_input_tokens: None,
                output_tokens: None,
                reasoning_output_tokens: None,
            }),
            last_token_usage: Some(LocalTokenUsage {
                total_tokens: Some(190_000),
                input_tokens: Some(180_000),
                cached_input_tokens: None,
                output_tokens: None,
                reasoning_output_tokens: None,
            }),
            model_context_window: Some(258_400),
            confidence: DataConfidence::Recent,
            source: LocalSessionSource::Sessions,
        };

        let context =
            local_session_context(&session, "local-session".to_string()).expect("context");
        assert_eq!(context.total_tokens, Some(190_000));
        assert_eq!(context.input_tokens, Some(180_000));
    }

    #[test]
    fn tibo_failure_ages_last_good_without_erasing_it() {
        let now = 50_000_000;
        let recent = tibo_failure_state(Some(now - 60 * 60 * 1000), now, "offline".to_string());
        assert_eq!(recent.state, DataState::LastGood);
        assert_eq!(recent.updated_at, Some(now - 60 * 60 * 1000));

        let stale = tibo_failure_state(Some(now - 7 * 60 * 60 * 1000), now, "offline".to_string());
        assert_eq!(stale.state, DataState::Stale);

        let first_failure = tibo_failure_state(None, now, "offline".to_string());
        assert_eq!(first_failure.state, DataState::Error);
        assert_eq!(first_failure.updated_at, None);
    }
}
