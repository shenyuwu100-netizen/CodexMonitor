use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum DataConfidence {
    Live,
    Recent,
    Stale,
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum DataState {
    #[serde(rename = "fresh")]
    Fresh,
    #[serde(rename = "last-good")]
    LastGood,
    #[serde(rename = "stale")]
    Stale,
    #[serde(rename = "error")]
    Error,
    #[serde(rename = "unavailable")]
    Unavailable,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ConnectionStatus {
    Connected,
    Connecting,
    Disconnected,
    Error,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ActivityStatus {
    Working,
    Idle,
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum QuotaSource {
    Primary,
    Secondary,
    Named,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QuotaWindow {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) used_percent: Option<f64>,
    pub(crate) remaining_percent: Option<f64>,
    pub(crate) window_duration_mins: Option<i64>,
    pub(crate) resets_at: Option<i64>,
    pub(crate) source: QuotaSource,
    pub(crate) available: bool,
    pub(crate) confidence: DataConfidence,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MonitorSectionState {
    pub(crate) state: DataState,
    pub(crate) updated_at: Option<i64>,
    pub(crate) error: Option<String>,
}

impl MonitorSectionState {
    pub(crate) fn unavailable() -> Self {
        Self {
            state: DataState::Unavailable,
            updated_at: None,
            error: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TiboSignal {
    Confirmed,
    Likely,
    None,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TiboPost {
    pub(crate) id: String,
    pub(crate) text: String,
    pub(crate) published_at: i64,
    pub(crate) url: String,
    pub(crate) signal: TiboSignal,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TiboIntel {
    pub(crate) account: String,
    pub(crate) source: String,
    pub(crate) signal: TiboSignal,
    pub(crate) summary: String,
    pub(crate) posts: Vec<TiboPost>,
    pub(crate) recent_posts_scanned: usize,
    pub(crate) checked_at: Option<i64>,
    pub(crate) poll_interval_mins: u32,
    pub(crate) state: MonitorSectionState,
}

impl Default for TiboIntel {
    fn default() -> Self {
        Self {
            account: "@thsottiaux".to_string(),
            source: "codex-reset-feed+x-oembed".to_string(),
            signal: TiboSignal::Unknown,
            summary: "尚未检查 Tibo 的公开动态".to_string(),
            posts: Vec::new(),
            recent_posts_scanned: 0,
            checked_at: None,
            poll_interval_mins: 120,
            state: MonitorSectionState::unavailable(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MonitorContext {
    pub(crate) total_tokens: Option<i64>,
    pub(crate) context_window: Option<i64>,
    pub(crate) input_tokens: Option<i64>,
    pub(crate) cached_input_tokens: Option<i64>,
    pub(crate) output_tokens: Option<i64>,
    pub(crate) reasoning_output_tokens: Option<i64>,
    pub(crate) confidence: DataConfidence,
    pub(crate) source: String,
    pub(crate) updated_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MonitorProject {
    pub(crate) name: Option<String>,
    pub(crate) cwd: Option<String>,
    pub(crate) repository: Option<String>,
    pub(crate) branch: Option<String>,
    pub(crate) thread_id: Option<String>,
    pub(crate) thread_name: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) last_activity_at: Option<i64>,
    pub(crate) confidence: DataConfidence,
    pub(crate) source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConnectionDiagnostics {
    pub(crate) status: ConnectionStatus,
    pub(crate) provider: String,
    pub(crate) codex_detected: bool,
    pub(crate) codex_version: Option<String>,
    pub(crate) app_server_running: bool,
    pub(crate) initialized: bool,
    pub(crate) protocol_source: Option<String>,
    pub(crate) codex_logged_in: Option<bool>,
    pub(crate) account_read_succeeded: Option<bool>,
    pub(crate) rate_limits_read_succeeded: Option<bool>,
    pub(crate) last_successful_rpc: Option<String>,
    pub(crate) last_successful_rpc_at: Option<i64>,
    pub(crate) last_event: Option<String>,
    pub(crate) last_event_at: Option<i64>,
    pub(crate) error: Option<String>,
}

impl Default for ConnectionDiagnostics {
    fn default() -> Self {
        Self {
            status: ConnectionStatus::Connecting,
            provider: "local-app-server".to_string(),
            codex_detected: false,
            codex_version: None,
            app_server_running: false,
            initialized: false,
            protocol_source: Some("codex app-server stdio".to_string()),
            codex_logged_in: None,
            account_read_succeeded: None,
            rate_limits_read_succeeded: None,
            last_successful_rpc: None,
            last_successful_rpc_at: None,
            last_event: None,
            last_event_at: None,
            error: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MonitorSnapshot {
    pub(crate) captured_at: i64,
    pub(crate) last_updated_at: Option<i64>,
    pub(crate) always_on_top: bool,
    pub(crate) connection: ConnectionDiagnostics,
    pub(crate) quotas: Vec<QuotaWindow>,
    pub(crate) quota_state: MonitorSectionState,
    pub(crate) context: Option<MonitorContext>,
    pub(crate) context_state: MonitorSectionState,
    pub(crate) project: Option<MonitorProject>,
    pub(crate) project_state: MonitorSectionState,
    pub(crate) activity: ActivityStatus,
    pub(crate) tibo_intel: TiboIntel,
}

impl Default for MonitorSnapshot {
    fn default() -> Self {
        Self {
            captured_at: 0,
            last_updated_at: None,
            always_on_top: true,
            connection: ConnectionDiagnostics::default(),
            quotas: Vec::new(),
            quota_state: MonitorSectionState::unavailable(),
            context: None,
            context_state: MonitorSectionState::unavailable(),
            project: None,
            project_state: MonitorSectionState::unavailable(),
            activity: ActivityStatus::Unknown,
            tibo_intel: TiboIntel::default(),
        }
    }
}
