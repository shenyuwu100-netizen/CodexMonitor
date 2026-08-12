use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::env;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio::time::timeout;

use crate::shared::process_core::{kill_child_process_tree, tokio_command};

#[cfg(target_os = "windows")]
use crate::shared::process_core::{build_cmd_c_command, resolve_windows_executable};

const CODEX_CHECK_TIMEOUT: Duration = Duration::from_secs(5);
const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(30);

const STATE_STARTING: u8 = 0;
const STATE_CONNECTED: u8 = 1;
const STATE_DISCONNECTED: u8 = 2;

const READ_ONLY_METHODS: [&str; 5] = [
    "account/read",
    "account/rateLimits/read",
    "thread/list",
    "thread/read",
    "model/list",
];

#[derive(Debug, Clone)]
pub(crate) struct ReadOnlyAppServerConfig {
    pub(crate) codex_bin: Option<String>,
    pub(crate) codex_home: Option<PathBuf>,
    pub(crate) working_directory: Option<PathBuf>,
    pub(crate) client_version: String,
}

impl Default for ReadOnlyAppServerConfig {
    fn default() -> Self {
        Self {
            codex_bin: None,
            codex_home: None,
            working_directory: None,
            client_version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisconnectReason {
    EndOfStream,
    ReadFailed,
    InvalidProtocol,
    RequestTimedOut,
    WriteFailed,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RateLimitSource {
    Primary,
    Secondary,
    Named,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RateLimitWindowUpdate {
    pub(crate) limit_id: Option<String>,
    pub(crate) limit_name: Option<String>,
    pub(crate) source: RateLimitSource,
    pub(crate) used_percent: Option<f64>,
    pub(crate) window_duration_mins: Option<i64>,
    pub(crate) resets_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct TokenBreakdown {
    pub(crate) total_tokens: Option<u64>,
    pub(crate) input_tokens: Option<u64>,
    pub(crate) cached_input_tokens: Option<u64>,
    pub(crate) output_tokens: Option<u64>,
    pub(crate) reasoning_output_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ThreadTokenUsageUpdate {
    pub(crate) total: TokenBreakdown,
    pub(crate) last: TokenBreakdown,
    pub(crate) model_context_window: Option<u64>,
}

/// Internal monitor events. These deliberately cannot carry an arbitrary JSON value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MonitorEvent {
    Connected {
        codex_version: Option<String>,
    },
    Disconnected {
        reason: DisconnectReason,
    },
    RateLimitsUpdated {
        windows: Vec<RateLimitWindowUpdate>,
        plan_type: Option<String>,
    },
    ThreadTokenUsageUpdated {
        thread_id: String,
        usage: ThreadTokenUsageUpdate,
    },
    ThreadStatusChanged {
        thread_id: String,
        status: Option<String>,
    },
    TurnStarted {
        thread_id: String,
        turn_id: Option<String>,
        status: Option<String>,
    },
    TurnCompleted {
        thread_id: String,
        turn_id: Option<String>,
        status: Option<String>,
    },
    ThreadNameUpdated {
        thread_id: String,
        thread_name: Option<String>,
    },
}

#[allow(dead_code)] // all five read methods stay enumerated even when the dashboard uses only two
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RpcMethod {
    Initialize,
    AccountRead,
    RateLimitsRead,
    ThreadList,
    ThreadRead,
    ModelList,
}

impl RpcMethod {
    fn wire_name(self) -> &'static str {
        match self {
            Self::Initialize => "initialize",
            Self::AccountRead => "account/read",
            Self::RateLimitsRead => "account/rateLimits/read",
            Self::ThreadList => "thread/list",
            Self::ThreadRead => "thread/read",
            Self::ModelList => "model/list",
        }
    }

    fn is_read(self) -> bool {
        !matches!(self, Self::Initialize)
    }
}

type RpcReply = Result<Value, String>;

struct Inner {
    child: Mutex<Option<Child>>,
    stdin: Mutex<Option<ChildStdin>>,
    pending: Mutex<HashMap<u64, oneshot::Sender<RpcReply>>>,
    lifecycle: Mutex<()>,
    next_id: AtomicU64,
    state: AtomicU8,
    events: mpsc::UnboundedSender<MonitorEvent>,
    codex_version: Option<String>,
}

#[derive(Clone)]
pub(crate) struct ReadOnlyAppServer {
    inner: Arc<Inner>,
}

impl ReadOnlyAppServer {
    pub(crate) async fn spawn(
        config: ReadOnlyAppServerConfig,
    ) -> Result<(Self, mpsc::UnboundedReceiver<MonitorEvent>), String> {
        let codex_version = detect_codex_version(config.codex_bin.as_deref()).await?;
        let mut command = build_codex_command(config.codex_bin.as_deref(), &["app-server"])?;
        if let Some(directory) = config.working_directory.as_ref() {
            command.current_dir(directory);
        }
        if let Some(codex_home) = config.codex_home.as_ref() {
            command.env("CODEX_HOME", codex_home);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        let mut child = command.spawn().map_err(|error| {
            if error.kind() == ErrorKind::NotFound {
                "Codex CLI was not found.".to_string()
            } else {
                "Codex app-server could not be started.".to_string()
            }
        })?;

        let stdin = match child.stdin.take() {
            Some(stdin) => stdin,
            None => {
                kill_child_process_tree(&mut child).await;
                return Err("Codex app-server did not provide stdin.".to_string());
            }
        };
        let stdout = match child.stdout.take() {
            Some(stdout) => stdout,
            None => {
                kill_child_process_tree(&mut child).await;
                return Err("Codex app-server did not provide stdout.".to_string());
            }
        };

        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let client = Self {
            inner: Arc::new(Inner {
                child: Mutex::new(Some(child)),
                stdin: Mutex::new(Some(stdin)),
                pending: Mutex::new(HashMap::new()),
                lifecycle: Mutex::new(()),
                next_id: AtomicU64::new(1),
                state: AtomicU8::new(STATE_STARTING),
                events: event_tx,
                codex_version,
            }),
        };

        tokio::spawn(read_stdout(stdout, Arc::downgrade(&client.inner)));

        let initialize_result = client
            .request_internal(
                RpcMethod::Initialize,
                Some(build_initialize_params(&config.client_version)),
                INITIALIZE_TIMEOUT,
            )
            .await;
        if initialize_result.is_err() {
            client.abort_startup().await;
            return Err("Codex app-server initialization failed.".to_string());
        }

        if client.write_initialized().await.is_err() {
            client.abort_startup().await;
            return Err("Codex app-server initialization failed.".to_string());
        }

        if !client.inner.mark_connected().await {
            client.abort_startup().await;
            return Err("Codex app-server disconnected during initialization.".to_string());
        }
        Ok((client, event_rx))
    }

    pub(crate) fn codex_version(&self) -> Option<String> {
        self.inner.codex_version.clone()
    }

    pub(crate) async fn account_read(&self) -> Result<Value, String> {
        self.read(
            RpcMethod::AccountRead,
            Some(json!({ "refreshToken": false })),
        )
        .await
    }

    pub(crate) async fn rate_limits_read(&self) -> Result<Value, String> {
        self.read(RpcMethod::RateLimitsRead, None).await
    }

    #[allow(dead_code)]
    pub(crate) async fn thread_list(&self) -> Result<Value, String> {
        self.read(RpcMethod::ThreadList, Some(json!({}))).await
    }

    #[allow(dead_code)]
    pub(crate) async fn thread_read(&self, thread_id: &str) -> Result<Value, String> {
        let thread_id = thread_id.trim();
        if thread_id.is_empty() {
            return Err("threadId is required.".to_string());
        }
        self.read(
            RpcMethod::ThreadRead,
            Some(json!({ "threadId": thread_id })),
        )
        .await
    }

    #[allow(dead_code)]
    pub(crate) async fn model_list(&self) -> Result<Value, String> {
        self.read(RpcMethod::ModelList, Some(json!({}))).await
    }

    pub(crate) async fn shutdown(&self) {
        self.inner
            .disconnect(DisconnectReason::Shutdown, true)
            .await;
    }

    async fn read(&self, method: RpcMethod, params: Option<Value>) -> Result<Value, String> {
        debug_assert!(method.is_read());
        if !is_read_only_method(method.wire_name()) {
            return Err("RPC method is not permitted by the monitor transport.".to_string());
        }
        if self.inner.state.load(Ordering::SeqCst) != STATE_CONNECTED {
            return Err("Codex app-server is disconnected.".to_string());
        }
        self.request_internal(method, params, READ_TIMEOUT).await
    }

    async fn request_internal(
        &self,
        method: RpcMethod,
        params: Option<Value>,
        request_timeout: Duration,
    ) -> Result<Value, String> {
        let method_name = method.wire_name();
        if method.is_read() && !is_read_only_method(method_name) {
            return Err("RPC method is not permitted by the monitor transport.".to_string());
        }
        if self.inner.state.load(Ordering::SeqCst) == STATE_DISCONNECTED {
            return Err("Codex app-server is disconnected.".to_string());
        }

        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let (reply_tx, reply_rx) = oneshot::channel();
        self.inner.pending.lock().await.insert(id, reply_tx);

        let message = request_message(id, method_name, params);
        if self.inner.write_message(&message).await.is_err() {
            self.inner.pending.lock().await.remove(&id);
            self.inner
                .disconnect(DisconnectReason::WriteFailed, true)
                .await;
            return Err("Codex app-server request could not be written.".to_string());
        }

        match timeout(request_timeout, reply_rx).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Err("Codex app-server disconnected.".to_string()),
            Err(_) => {
                self.inner.pending.lock().await.remove(&id);
                let message = format!(
                    "Codex app-server request timed out after {} seconds.",
                    request_timeout.as_secs()
                );
                // A timed-out stdio peer is no longer trustworthy. Tear down the
                // process tree so the manager can establish a clean session.
                self.inner
                    .disconnect(DisconnectReason::RequestTimedOut, true)
                    .await;
                Err(message)
            }
        }
    }

    async fn write_initialized(&self) -> Result<(), String> {
        let message = json!({ "method": "initialized" });
        self.inner.write_message(&message).await
    }

    async fn abort_startup(&self) {
        self.inner
            .disconnect(DisconnectReason::InvalidProtocol, true)
            .await;
    }
}

impl Inner {
    async fn mark_connected(&self) -> bool {
        let _lifecycle = self.lifecycle.lock().await;
        if self
            .state
            .compare_exchange(
                STATE_STARTING,
                STATE_CONNECTED,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_err()
        {
            return false;
        }
        let _ = self.events.send(MonitorEvent::Connected {
            codex_version: self.codex_version.clone(),
        });
        true
    }

    async fn write_message(&self, value: &Value) -> Result<(), String> {
        if self.state.load(Ordering::SeqCst) == STATE_DISCONNECTED {
            return Err("Codex app-server is disconnected.".to_string());
        }
        let mut encoded = serde_json::to_vec(value)
            .map_err(|_| "Codex app-server request could not be encoded.".to_string())?;
        encoded.push(b'\n');

        let mut stdin_guard = self.stdin.lock().await;
        let stdin = stdin_guard
            .as_mut()
            .ok_or_else(|| "Codex app-server stdin is closed.".to_string())?;
        stdin
            .write_all(&encoded)
            .await
            .map_err(|_| "Codex app-server stdin write failed.".to_string())?;
        stdin
            .flush()
            .await
            .map_err(|_| "Codex app-server stdin flush failed.".to_string())
    }

    async fn disconnect(&self, reason: DisconnectReason, terminate_child: bool) {
        let _lifecycle = self.lifecycle.lock().await;
        let previous = self.state.swap(STATE_DISCONNECTED, Ordering::SeqCst);
        if previous == STATE_DISCONNECTED {
            return;
        }

        let pending = {
            let mut pending = self.pending.lock().await;
            std::mem::take(&mut *pending)
        };
        for sender in pending.into_values() {
            let _ = sender.send(Err("Codex app-server disconnected.".to_string()));
        }

        self.stdin.lock().await.take();
        let _ = self.events.send(MonitorEvent::Disconnected { reason });

        if terminate_child {
            if let Some(mut child) = self.child.lock().await.take() {
                kill_child_process_tree(&mut child).await;
                let _ = child.wait().await;
            }
        }
    }
}

async fn read_stdout(stdout: ChildStdout, inner: Weak<Inner>) {
    let mut lines = BufReader::new(stdout).lines();
    let reason = loop {
        match lines.next_line().await {
            Ok(Some(line)) => {
                if line.trim().is_empty() {
                    continue;
                }
                let value = match serde_json::from_str::<Value>(&line) {
                    Ok(value) => value,
                    Err(_) => break DisconnectReason::InvalidProtocol,
                };
                let Some(inner) = inner.upgrade() else {
                    return;
                };
                route_stdout_value(&inner, value).await;
            }
            Ok(None) => break DisconnectReason::EndOfStream,
            Err(_) => break DisconnectReason::ReadFailed,
        }
    };

    if let Some(inner) = inner.upgrade() {
        inner.disconnect(reason, true).await;
    }
}

async fn route_stdout_value(inner: &Inner, value: Value) {
    if let Some(id) = value.get("id").and_then(Value::as_u64) {
        if value.get("result").is_some() || value.get("error").is_some() {
            if let Some(sender) = inner.pending.lock().await.remove(&id) {
                let _ = sender.send(project_rpc_reply(&value));
            }
        }
        return;
    }

    if inner.state.load(Ordering::SeqCst) != STATE_CONNECTED {
        return;
    }
    if let Some(event) = project_notification(&value) {
        let _ = inner.events.send(event);
    }
}

fn project_rpc_reply(response: &Value) -> RpcReply {
    if let Some(result) = response.get("result") {
        return Ok(result.clone());
    }
    let code = response
        .get("error")
        .and_then(Value::as_object)
        .and_then(|error| error.get("code"))
        .and_then(Value::as_i64);
    match code {
        Some(code) => Err(format!("Codex app-server RPC failed with code {code}.")),
        None => Err("Codex app-server RPC failed.".to_string()),
    }
}

fn request_message(id: u64, method: &str, params: Option<Value>) -> Value {
    let mut request = Map::new();
    request.insert("id".to_string(), Value::from(id));
    request.insert("method".to_string(), Value::from(method));
    if let Some(params) = params {
        request.insert("params".to_string(), params);
    }
    Value::Object(request)
}

fn build_initialize_params(client_version: &str) -> Value {
    json!({
        "clientInfo": {
            "name": "codex_monitor",
            "title": "Codex Monitor",
            "version": client_version,
        },
        "capabilities": {
            "experimentalApi": true,
        },
    })
}

fn is_read_only_method(method: &str) -> bool {
    READ_ONLY_METHODS.contains(&method)
}

fn project_notification(value: &Value) -> Option<MonitorEvent> {
    if value.get("id").is_some() {
        return None;
    }
    let method = value.get("method")?.as_str()?;
    let params = value.get("params")?.as_object()?;
    match method {
        "account/rateLimits/updated" => project_rate_limits(params),
        "thread/tokenUsage/updated" => project_token_usage(params),
        "thread/status/changed" => project_thread_status(params),
        "turn/started" => project_turn(params, true),
        "turn/completed" => project_turn(params, false),
        "thread/name/updated" => project_thread_name(params),
        _ => None,
    }
}

fn project_rate_limits(params: &Map<String, Value>) -> Option<MonitorEvent> {
    let rate_limits = object_field(params, "rateLimits", "rate_limits")?;
    let mut windows = Vec::new();
    push_window(
        &mut windows,
        object_value(rate_limits, "primary"),
        RateLimitSource::Primary,
        None,
        None,
    );
    push_window(
        &mut windows,
        object_value(rate_limits, "secondary"),
        RateLimitSource::Secondary,
        None,
        None,
    );

    let named =
        object_field(params, "rateLimitsByLimitId", "rate_limits_by_limit_id").or_else(|| {
            object_field(
                rate_limits,
                "rateLimitsByLimitId",
                "rate_limits_by_limit_id",
            )
        });
    if let Some(named) = named {
        for (limit_id, value) in named {
            let limit_name = value
                .as_object()
                .and_then(|record| text_field(record, "limitName", "limit_name"));
            if let Some(record) = value.as_object() {
                let before = windows.len();
                push_window(
                    &mut windows,
                    object_value(record, "primary"),
                    RateLimitSource::Named,
                    Some(limit_id),
                    limit_name.as_deref(),
                );
                push_window(
                    &mut windows,
                    object_value(record, "secondary"),
                    RateLimitSource::Named,
                    Some(limit_id),
                    limit_name.as_deref(),
                );
                if windows.len() == before {
                    push_window(
                        &mut windows,
                        Some(value),
                        RateLimitSource::Named,
                        Some(limit_id),
                        limit_name.as_deref(),
                    );
                }
            }
        }
    }

    let plan_type = text_field(params, "planType", "plan_type")
        .or_else(|| text_field(rate_limits, "planType", "plan_type"));
    Some(MonitorEvent::RateLimitsUpdated { windows, plan_type })
}

fn push_window(
    windows: &mut Vec<RateLimitWindowUpdate>,
    value: Option<&Value>,
    source: RateLimitSource,
    limit_id: Option<&str>,
    inherited_name: Option<&str>,
) {
    let Some(record) = value.and_then(Value::as_object) else {
        return;
    };
    let used_percent = finite_number(field(record, "usedPercent", "used_percent"));
    let window_duration_mins = integer(field(record, "windowDurationMins", "window_duration_mins"));
    let resets_at = integer(field(record, "resetsAt", "resets_at"));
    if used_percent.is_none() && window_duration_mins.is_none() && resets_at.is_none() {
        return;
    }
    windows.push(RateLimitWindowUpdate {
        limit_id: limit_id.map(ToOwned::to_owned),
        limit_name: text_field(record, "limitName", "limit_name")
            .or_else(|| inherited_name.map(ToOwned::to_owned)),
        source,
        used_percent,
        window_duration_mins,
        resets_at,
    });
}

fn project_token_usage(params: &Map<String, Value>) -> Option<MonitorEvent> {
    let thread_id = text_field(params, "threadId", "thread_id")?;
    let usage = object_field(params, "tokenUsage", "token_usage")?;
    let total = object_value(usage, "total")
        .and_then(Value::as_object)
        .map(project_breakdown)
        .unwrap_or_default();
    let last = object_value(usage, "last")
        .and_then(Value::as_object)
        .map(project_breakdown)
        .unwrap_or_default();
    Some(MonitorEvent::ThreadTokenUsageUpdated {
        thread_id,
        usage: ThreadTokenUsageUpdate {
            total,
            last,
            model_context_window: unsigned(field(
                usage,
                "modelContextWindow",
                "model_context_window",
            )),
        },
    })
}

fn project_breakdown(value: &Map<String, Value>) -> TokenBreakdown {
    TokenBreakdown {
        total_tokens: unsigned(field(value, "totalTokens", "total_tokens")),
        input_tokens: unsigned(field(value, "inputTokens", "input_tokens")),
        cached_input_tokens: unsigned(field(value, "cachedInputTokens", "cached_input_tokens")),
        output_tokens: unsigned(field(value, "outputTokens", "output_tokens")),
        reasoning_output_tokens: unsigned(field(
            value,
            "reasoningOutputTokens",
            "reasoning_output_tokens",
        )),
    }
}

fn project_thread_status(params: &Map<String, Value>) -> Option<MonitorEvent> {
    let thread_id = text_field(params, "threadId", "thread_id")?;
    let status = params.get("status").and_then(status_text);
    Some(MonitorEvent::ThreadStatusChanged { thread_id, status })
}

fn project_turn(params: &Map<String, Value>, started: bool) -> Option<MonitorEvent> {
    let turn = params.get("turn").and_then(Value::as_object);
    let thread_id = text_field(params, "threadId", "thread_id")
        .or_else(|| turn.and_then(|turn| text_field(turn, "threadId", "thread_id")))?;
    let turn_id = turn
        .and_then(|turn| text_field(turn, "id", "id"))
        .or_else(|| text_field(params, "turnId", "turn_id"));
    let status = turn
        .and_then(|turn| turn.get("status"))
        .and_then(status_text)
        .or_else(|| params.get("status").and_then(status_text));
    if started {
        Some(MonitorEvent::TurnStarted {
            thread_id,
            turn_id,
            status,
        })
    } else {
        Some(MonitorEvent::TurnCompleted {
            thread_id,
            turn_id,
            status,
        })
    }
}

fn project_thread_name(params: &Map<String, Value>) -> Option<MonitorEvent> {
    let thread_id = text_field(params, "threadId", "thread_id")?;
    let thread_name = text_field(params, "threadName", "thread_name");
    Some(MonitorEvent::ThreadNameUpdated {
        thread_id,
        thread_name,
    })
}

fn status_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            value
                .as_object()
                .and_then(|value| text_field(value, "type", "type"))
        })
}

fn object_field<'a>(
    value: &'a Map<String, Value>,
    camel: &str,
    snake: &str,
) -> Option<&'a Map<String, Value>> {
    field(value, camel, snake)?.as_object()
}

fn object_value<'a>(value: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    value.get(key)
}

fn text_field(value: &Map<String, Value>, camel: &str, snake: &str) -> Option<String> {
    field(value, camel, snake)?
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn field<'a>(value: &'a Map<String, Value>, camel: &str, snake: &str) -> Option<&'a Value> {
    value.get(camel).or_else(|| value.get(snake))
}

fn unsigned(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(number) => number.as_u64(),
        Value::String(value) => value.trim().parse().ok(),
        _ => None,
    }
}

fn finite_number(value: Option<&Value>) -> Option<f64> {
    let value = match value? {
        Value::Number(value) => value.as_f64(),
        Value::String(value) => value.trim().parse().ok(),
        _ => None,
    }?;
    value.is_finite().then_some(value)
}

fn integer(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(value) => value.as_i64(),
        Value::String(value) => value.trim().parse().ok(),
        _ => None,
    }
}

fn build_codex_path_env(codex_bin: Option<&str>) -> Option<String> {
    let mut paths: Vec<PathBuf> = env::var_os("PATH")
        .map(|value| env::split_paths(&value).collect())
        .unwrap_or_default();
    let mut extras = Vec::new();

    #[cfg(not(target_os = "windows"))]
    {
        extras.extend(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/usr/bin",
                "/bin",
                "/usr/sbin",
                "/sbin",
            ]
            .into_iter()
            .map(PathBuf::from),
        );
        if let Ok(home) = env::var("HOME") {
            let home = Path::new(&home);
            extras.push(home.join(".local/bin"));
            extras.push(home.join(".cargo/bin"));
            extras.push(home.join(".bun/bin"));
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(app_data) = env::var("APPDATA") {
            extras.push(Path::new(&app_data).join("npm"));
        }
        if let Ok(local_app_data) = env::var("LOCALAPPDATA") {
            extras.push(
                Path::new(&local_app_data)
                    .join("Microsoft")
                    .join("WindowsApps"),
            );
        }
        if let Ok(profile) = env::var("USERPROFILE").or_else(|_| env::var("HOME")) {
            let profile = Path::new(&profile);
            extras.push(profile.join(".cargo").join("bin"));
            extras.push(profile.join("scoop").join("shims"));
        }
        if let Ok(program_data) = env::var("PROGRAMDATA") {
            extras.push(Path::new(&program_data).join("chocolatey").join("bin"));
        }
    }

    if let Some(parent) = codex_bin
        .filter(|value| !value.trim().is_empty())
        .and_then(|value| Path::new(value).parent())
        .filter(|value| !value.as_os_str().is_empty())
    {
        extras.push(parent.to_path_buf());
    }
    for path in extras {
        if !paths.iter().any(|existing| existing == &path) {
            paths.push(path);
        }
    }
    env::join_paths(paths)
        .ok()
        .map(|value| value.to_string_lossy().into_owned())
}

fn build_codex_command(codex_bin: Option<&str>, args: &[&str]) -> Result<Command, String> {
    let bin = codex_bin
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("codex");
    let path_env = build_codex_path_env(codex_bin);
    let args: Vec<String> = args.iter().map(|value| (*value).to_string()).collect();

    #[cfg(target_os = "windows")]
    let mut command = {
        let resolved = resolve_windows_executable(bin, path_env.as_deref());
        let resolved = resolved.as_deref().unwrap_or_else(|| Path::new(bin));
        let extension = resolved
            .extension()
            .and_then(OsStr::to_str)
            .map(str::to_ascii_lowercase);
        if matches!(extension.as_deref(), Some("cmd") | Some("bat")) {
            let mut command = tokio_command("cmd");
            let command_line = build_cmd_c_command(resolved, &args)?;
            command.arg("/D").arg("/S").arg("/C");
            command.raw_arg(command_line);
            command
        } else {
            let mut command = tokio_command(resolved);
            command.args(&args);
            command
        }
    };

    #[cfg(not(target_os = "windows"))]
    let mut command = {
        let mut command = tokio_command(bin);
        command.args(&args);
        command
    };

    if let Some(path_env) = path_env {
        command.env("PATH", path_env);
    }
    Ok(command)
}

async fn detect_codex_version(codex_bin: Option<&str>) -> Result<Option<String>, String> {
    let mut command = build_codex_command(codex_bin, &["--version"])?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = match timeout(CODEX_CHECK_TIMEOUT, command.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) if error.kind() == ErrorKind::NotFound => {
            return Err("Codex CLI was not found.".to_string());
        }
        Ok(Err(_)) => return Err("Codex CLI version check failed.".to_string()),
        Err(_) => return Err("Codex CLI version check timed out.".to_string()),
    };
    if !output.status.success() {
        return Err("Codex CLI version check failed.".to_string());
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok((!version.is_empty()).then_some(version))
}

#[cfg(test)]
mod tests {
    use super::{
        build_initialize_params, is_read_only_method, project_notification, request_message,
        MonitorEvent, RateLimitSource, ReadOnlyAppServer, ReadOnlyAppServerConfig,
        READ_ONLY_METHODS,
    };
    use serde_json::json;

    #[test]
    fn request_whitelist_contains_only_monitor_reads() {
        assert_eq!(READ_ONLY_METHODS.len(), 5);
        for method in READ_ONLY_METHODS {
            assert!(is_read_only_method(method));
        }
        for method in [
            "thread/start",
            "turn/start",
            "turn/steer",
            "thread/fork",
            "thread/compact/start",
            "review/start",
            "item/tool/requestUserInput",
        ] {
            assert!(!is_read_only_method(method));
        }
    }

    #[test]
    fn account_read_never_refreshes_tokens() {
        let request = request_message(7, "account/read", Some(json!({ "refreshToken": false })));
        assert_eq!(request["params"], json!({ "refreshToken": false }));
    }

    #[test]
    fn initialize_identifies_monitor_and_enables_experimental_api() {
        let params = build_initialize_params("1.2.3");
        assert_eq!(params["clientInfo"]["name"], "codex_monitor");
        assert_eq!(params["clientInfo"]["version"], "1.2.3");
        assert_eq!(params["capabilities"]["experimentalApi"], true);
    }

    #[test]
    fn notification_filter_drops_unknown_content_and_server_requests() {
        assert_eq!(
            project_notification(&json!({
                "method": "item/agentMessage/delta",
                "params": { "delta": "private text" }
            })),
            None
        );
        assert_eq!(
            project_notification(&json!({
                "id": 9,
                "method": "item/tool/requestUserInput",
                "params": { "questions": [{ "text": "private text" }] }
            })),
            None
        );
        assert_eq!(
            project_notification(&json!({
                "id": 10,
                "result": { "thread": { "turns": ["private text"] } }
            })),
            None
        );
    }

    #[test]
    fn rate_limit_notification_is_projected_to_numeric_windows() {
        let event = project_notification(&json!({
            "method": "account/rateLimits/updated",
            "params": {
                "rateLimits": {
                    "primary": {
                        "usedPercent": 25.5,
                        "windowDurationMins": 300,
                        "resetsAt": 1_730_947_200,
                        "unexpected": "private text"
                    },
                    "secondary": null
                },
                "rateLimitsByLimitId": {
                    "weekly": {
                        "limitName": "Weekly",
                        "used_percent": "40",
                        "window_duration_mins": "10080"
                    }
                }
            }
        }))
        .expect("rate limit event");

        let MonitorEvent::RateLimitsUpdated { windows, .. } = event else {
            panic!("unexpected event");
        };
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].source, RateLimitSource::Primary);
        assert_eq!(windows[0].used_percent, Some(25.5));
        assert_eq!(windows[1].source, RateLimitSource::Named);
        assert_eq!(windows[1].limit_id.as_deref(), Some("weekly"));
        assert_eq!(windows[1].window_duration_mins, Some(10_080));
        assert!(!format!("{windows:?}").contains("private text"));
    }

    #[test]
    fn token_usage_notification_accepts_camel_and_snake_case_numbers() {
        let event = project_notification(&json!({
            "method": "thread/tokenUsage/updated",
            "params": {
                "thread_id": "thread-1",
                "token_usage": {
                    "total": {
                        "totalTokens": 120,
                        "input_tokens": "80",
                        "cachedInputTokens": 20,
                        "output_tokens": 40,
                        "reasoningOutputTokens": 5,
                        "content": "private text"
                    },
                    "last": { "total_tokens": 12 },
                    "model_context_window": "258000"
                }
            }
        }))
        .expect("token event");

        let MonitorEvent::ThreadTokenUsageUpdated { thread_id, usage } = event else {
            panic!("unexpected event");
        };
        assert_eq!(thread_id, "thread-1");
        assert_eq!(usage.total.total_tokens, Some(120));
        assert_eq!(usage.total.input_tokens, Some(80));
        assert_eq!(usage.last.total_tokens, Some(12));
        assert_eq!(usage.model_context_window, Some(258_000));
        assert!(!format!("{usage:?}").contains("private text"));
    }

    #[test]
    fn thread_and_turn_notifications_keep_only_identifiers_and_status() {
        let status = project_notification(&json!({
            "method": "thread/status/changed",
            "params": {
                "threadId": "thread-1",
                "status": { "type": "active", "detail": "private text" }
            }
        }));
        assert_eq!(
            status,
            Some(MonitorEvent::ThreadStatusChanged {
                thread_id: "thread-1".to_string(),
                status: Some("active".to_string()),
            })
        );

        let started = project_notification(&json!({
            "method": "turn/started",
            "params": {
                "threadId": "thread-1",
                "turn": {
                    "id": "turn-1",
                    "status": "inProgress",
                    "items": [{ "content": "private text" }]
                }
            }
        }));
        assert_eq!(
            started,
            Some(MonitorEvent::TurnStarted {
                thread_id: "thread-1".to_string(),
                turn_id: Some("turn-1".to_string()),
                status: Some("inProgress".to_string()),
            })
        );

        let renamed = project_notification(&json!({
            "method": "thread/name/updated",
            "params": { "thread_id": "thread-1", "thread_name": "Monitor work" }
        }));
        assert_eq!(
            renamed,
            Some(MonitorEvent::ThreadNameUpdated {
                thread_id: "thread-1".to_string(),
                thread_name: Some("Monitor work".to_string()),
            })
        );
    }

    #[test]
    #[ignore = "uses the installed Codex CLI and the current local login"]
    fn live_read_only_smoke_test() {
        if std::env::var("CODEX_MONITOR_LIVE_TEST").as_deref() != Ok("1") {
            return;
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build Tokio runtime");
        runtime.block_on(async {
            let (server, _events) = ReadOnlyAppServer::spawn(ReadOnlyAppServerConfig::default())
                .await
                .expect("connect to local Codex app-server");
            let account = server.account_read().await.expect("account/read");
            assert!(account.is_object(), "account/read must return an object");
            let logged_in = account
                .get("account")
                .is_some_and(|value| !value.is_null());
            println!("LIVE_LOGIN={logged_in}");
            let rate_limits = server
                .rate_limits_read()
                .await
                .expect("account/rateLimits/read");
            assert!(
                rate_limits.is_object(),
                "account/rateLimits/read must return an object"
            );
            let windows = crate::monitor::quota::normalize_quota_windows(&rate_limits);
            println!("LIVE_QUOTA_WINDOWS={}", windows.len());
            for window in windows {
                println!(
                    "LIVE_QUOTA id={} label={} duration_mins={} used_percent={} remaining_percent={} resets_at_ms={}",
                    window.id,
                    window.label,
                    window.window_duration_mins.map_or_else(|| "null".to_string(), |value| value.to_string()),
                    window.used_percent.map_or_else(|| "null".to_string(), |value| value.to_string()),
                    window.remaining_percent.map_or_else(|| "null".to_string(), |value| value.to_string()),
                    window.resets_at.map_or_else(|| "null".to_string(), |value| value.to_string()),
                );
            }
            server.shutdown().await;
        });
    }
}
